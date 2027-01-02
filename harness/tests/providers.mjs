// Both model providers as one server, and what every host must do with them.
import assert from 'node:assert/strict';
import { before, test } from 'node:test';
import { HELD } from './model.mjs';
import { authorization, createKey, registration, runKey } from './sign.mjs';

const target = provider => ({ provider, model: provider + '-main', fallback: provider + '-backup', max_tokens: 300, reasoning_effort: 'medium' });
/** A host under test needs these routes. */
const route = (alias, provider, tools) => ({ alias, tenants: ['*'], tools, primary: target(provider), delegate: target(provider) });
export const providerRoutes = [
  ...['anthropic', 'openrouter'].flatMap(name => [route(name, name, ['memory_get']), route(name + '-text', name, [])]),
  route('memory', 'openrouter', ['memory_put', 'memory_search']),
];

export function toolCall(name, args, id = name) {
  return { id, type: 'function', function: { name, arguments: JSON.stringify(args) } };
}

// Blocks that a host must return unchanged. The text looks like the real thing but is not.
const thinking = { type: 'thinking', thinking: '', signature: 'signed+/==' };
const details = { type: 'reasoning.encrypted', data: 'sealed+/==', index: 0 };

function anthropic({ model, stream }, { content, tool_calls }, usage) {
  const blocks = [thinking];
  if (content) blocks.push({ type: 'text', text: content });
  for (const { id, function: f } of tool_calls ?? []) {
    blocks.push({ type: 'tool_use', id, name: f.name, input: JSON.parse(f.arguments) });
  }
  const stop_reason = tool_calls ? 'tool_use' : 'end_turn';
  const counts = { input_tokens: 1, cache_read_input_tokens: 2, output_tokens: usage - 3 };
  if (!stream) return JSON.stringify({ type: 'message', role: 'assistant', model, content: blocks, stop_reason, usage: counts });
  return [
    { type: 'message_start', message: { model, usage: { ...counts, output_tokens: 1 } } },
    { type: 'content_block_start', index: 0, content_block: thinking },
    { type: 'content_block_start', index: 1, content_block: { type: 'text', text: '' } },
    { type: 'content_block_delta', index: 1, delta: { type: 'text_delta', text: content } },
    { type: 'message_delta', delta: { stop_reason }, usage: { output_tokens: counts.output_tokens } },
    { type: 'message_stop' },
  ].map(event => 'event: ' + event.type + '\ndata: ' + JSON.stringify(event) + '\n\n').join('');
}

function openrouter({ model, stream }, { content = null, tool_calls, reasoning }, usage) {
  const counts = { total_tokens: usage };
  if (stream) {
    const chunks = [{ model, choices: [{ delta: { content }, finish_reason: 'stop' }] }, { choices: [], usage: counts }];
    return ': OPENROUTER PROCESSING\n\n' + chunks.map(chunk => 'data: ' + JSON.stringify(chunk) + '\n\n').join('') + 'data: [DONE]\n\n';
  }
  const message = { role: 'assistant', content, ...(tool_calls && { tool_calls, ...(reasoning ? { reasoning } : { reasoning_details: [details] }) }) };
  return JSON.stringify({ model, choices: [{ message, finish_reason: tool_calls ? 'tool_calls' : 'stop' }], usage: counts });
}

/**
 * `credentials(provider, headers)` throws unless a request carries what its host must send.
 * `reply(goal, messages, body)` returns the message of the model for a goal without a script.
 */
export function mockProviders({ held, credentials, reply }) {
  const calls = [], scripts = new Map();
  const answer = (provider, body, message, usage = 5) =>
    (provider === 'anthropic' ? anthropic : openrouter)(body, message, usage);
  const mock = {
    calls,
    /** The vector of a request for one, or `{ status }`, when a test needs more than equal vectors. */
    embed: undefined,
    /**
     * What the next calls for this goal get: a message, `{ status, body }`, or `null` for a lost
     * reply. With `cut` the connection breaks after the body, one byte before its announced end.
     */
    script: (goal, ...replies) => scripts.set(goal, replies),
    of: goal => calls.filter(call => call.goal === goal),
    async handle(request, response) {
      let text = '';
      // A character may arrive in two chunks.
      request.setEncoding('utf8');
      for await (const chunk of request) text += chunk;
      const body = JSON.parse(text);
      const [, provider, ...path] = request.url.split('/');
      const messages = body.system ? [{ role: 'system', content: body.system }, ...body.messages] : body.messages;
      const goal = messages && (messages.length > 1 ? messages[1] : messages[0]).content;
      calls.push({ provider, path: path.join('/'), headers: request.headers, body, goal });
      try {
        credentials(provider, request.headers);
        if (provider === 'openrouter') assert.deepEqual(body.provider, { data_collection: 'deny' });
      } catch (error) {
        console.error(error.message);
        return response.writeHead(400).end();
      }
      if (path.at(-1) === 'embeddings') {
        const embedding = await mock.embed?.(body) ?? Array(body.dimensions ?? 2).fill(0.25);
        if (embedding.status) return response.writeHead(embedding.status).end('{}');
        return response.end(JSON.stringify({ data: [{ embedding }] }));
      }
      assert.equal(path.join('/'), provider === 'anthropic' ? 'v1/messages' : 'chat/completions');
      const scripted = scripts.get(goal)?.shift();
      if (scripted === null) return response.destroy();
      if (scripted?.cut) {
        response.writeHead(200, { 'Content-Length': Buffer.byteLength(scripted.body) + 1 });
        return response.write(scripted.body, () => response.destroy());
      }
      if (scripted?.status) return response.writeHead(scripted.status, scripted.headers).end(scripted.body);
      const message = scripted ?? (goal.startsWith(HELD) ? await held.answered(goal) : await reply(goal, messages, body));
      if (message === null) return response.destroy();
      if (message.status) return response.writeHead(message.status).end();
      response.end(answer(provider, body, message));
    },
  };
  return mock;
}

const sse = events => events.map(event => 'data: ' + (typeof event === 'string' ? event : JSON.stringify(event)) + '\n\n').join('');
// 30 tokens: 9 plain, 6 written to a cache and 12 read from one, and 3 of output.
const reported = {
  anthropic: { input_tokens: 9, cache_creation_input_tokens: 6, cache_read_input_tokens: 12, output_tokens: 3 },
  openrouter: { prompt_tokens: 27, completion_tokens: 3, total_tokens: 30, prompt_tokens_details: { cached_tokens: 12, cache_write_tokens: 6 } },
};
const recorded = { model: 'dated', prompt_tokens: 27, completion_tokens: 3, total_tokens: 30, cache_read_tokens: 12, cache_write_tokens: 6 };
/** Raw replies of each provider with this text. `stream` leaves out the end marker. */
const raw = {
  anthropic: {
    json: (text, stop_reason) => JSON.stringify({ type: 'message', model: 'dated', content: [{ type: 'text', text }], stop_reason, usage: reported.anthropic }),
    stream: (text, stop_reason) => sse([
      { type: 'message_start', message: { model: 'dated', usage: { ...reported.anthropic, output_tokens: 1 } } },
      { type: 'content_block_delta', index: 0, delta: { type: 'text_delta', text } },
      // The documentation allows several of these. One without a reason takes none back.
      { type: 'message_delta', delta: { stop_reason: null }, usage: { output_tokens: 1 } },
      { type: 'message_delta', delta: { stop_reason }, usage: { output_tokens: 2 } },
      { type: 'message_delta', delta: { stop_reason: null }, usage: { output_tokens: 3 } },
    ]),
    end: sse([{ type: 'message_stop' }]),
    refused: 'refusal', truncated: 'max_tokens', done: 'end_turn',
    error: type => ({ type: 'error', error: { type, message: 'private-text-91c2' } }),
  },
  openrouter: {
    json: (content, finish_reason) => JSON.stringify({ model: 'dated', choices: [{ message: { content }, finish_reason }], usage: reported.openrouter }),
    stream: (content, finish_reason) => sse([
      { model: 'dated', choices: [{ delta: { content }, finish_reason: null }] },
      { model: 'dated', choices: [{ delta: { content: '' }, finish_reason }] },
      { model: 'dated', choices: [{ delta: { content: '' }, finish_reason }], usage: reported.openrouter },
      { model: 'dated', choices: [{ delta: { content: '' }, finish_reason: null }] },
    ]),
    end: sse(['[DONE]']),
    refused: 'content_filter', truncated: 'length', done: 'stop',
    error: (error_type, code = 504) => ({ error: { code, message: 'private-text-91c2', metadata: { error_type } } }),
  },
};

/** An answer of the 128 KiB that a run takes. */
export function longest() {
  const line = '긴답변입니다\n', size = Buffer.byteLength(line), rest = 128 * 1024 % size;
  return line.repeat(Math.floor(128 * 1024 / size)) + 'x'.repeat(rest);
}

/**
 * `host.providers` is the mock that the host calls. `host.stream(who, id)` steps a new run, reads
 * the live text to its end and returns it. The rest is as in `sealedRunTests`.
 */
export function providerTests(host) {
  const check = (title, run) => test(title + ' (' + host.name + ')', run);
  const { providers } = host;
  let who;
  before(async () => {
    const { secret, publicKey, seal } = await createKey();
    const routes = providerRoutes.map(route => route.alias);
    await host.sql(registration('caller', 'k1', publicKey, routes));
    who = { app: 'caller', environment: host.environment, space: 'desk', routes, keyId: 'k1', secret, seal };
  });
  async function post(id, action, { version, body } = {}) {
    const path = '/runs/' + id + (action ? '/' + action : '');
    const headers = {
      Authorization: await authorization(who, { method: 'POST', path, version, body }),
      'X-Intelligence-Seal': await runKey(who, id),
    };
    if (version !== undefined) headers['If-Match'] = '"' + version + '"';
    if (body) headers['Content-Type'] = 'application/json';
    const response = await host.send(path, { method: 'POST', headers, body });
    assert.ok(response.ok, path + ' ' + response.status);
    return response.json();
  }
  async function drive(provider, goal, ...replies) {
    providers.script(goal, ...replies);
    const id = goal.replaceAll(' ', '_');
    let view = await post(id, '', { body: JSON.stringify({ goal, route: provider }) });
    while (view.run.status === 'Ready') view = await post(id, 'step', { version: view.version });
    return { ...view, id, calls: providers.of(goal) };
  }
  /** One streamed step. */
  async function live(provider, goal, body, options) {
    providers.script(goal, { status: 200, body, ...options });
    const id = goal.replaceAll(' ', '_');
    await post(id, '', { body: JSON.stringify({ goal, route: provider + '-text' }) });
    const text = await host.stream(who, id);
    const headers = { Authorization: await authorization(who, { method: 'GET', path: '/runs/' + id }), 'X-Intelligence-Seal': await runKey(who, id) };
    return { text, ...await (await host.send('/runs/' + id, { headers })).json(), calls: providers.of(goal) };
  }
  const models = calls => calls.map(({ provider, body }) => [provider, body.model]);

  for (const provider of ['anthropic', 'openrouter']) {
    const main = [provider, provider + '-main'], backup = [provider, provider + '-backup'];

    check(provider + ' gets its own reasoning back with the result of a tool', async () => {
      const { run, calls } = await drive(provider, 'loop ' + provider,
        { tool_calls: [toolCall('memory_get', { key: 'missing' })] }, { content: 'finished' });
      assert.equal(run.status.Completed, 'finished');
      assert.equal(run.tokens, 10);
      const [first, second] = calls.map(call => call.body);
      assert.deepEqual(second.tools, first.tools);
      if (provider === 'anthropic') {
        assert.deepEqual(second.messages[1].content[0], thinking);
        assert.equal(second.messages[2].content[0].type, 'tool_result');
        assert.deepEqual([first.max_tokens, first.output_config], [300, { effort: 'medium' }]);
      } else {
        assert.deepEqual(second.messages[2].reasoning_details, [details]);
        assert.deepEqual([first.max_completion_tokens, first.reasoning], [300, { effort: 'medium' }]);
      }
    });

    check('a refusal by ' + provider + ' falls back to its other model only', async () => {
      for (const status of [429, 503, 529]) {
        const { run, calls } = await drive(provider, 'busy ' + status + ' ' + provider, { status }, { content: 'from backup' });
        assert.equal(run.status.Completed, 'from backup');
        assert.equal(run.usage[0].model, provider + '-backup');
        assert.deepEqual(models(calls), [main, backup]);
      }
      const { run, calls } = await drive(provider, 'both busy ' + provider, { status: 503 }, { status: 503 });
      assert.equal(run.status.Failed, 'Upstream returned HTTP 503');
      assert.deepEqual(models(calls), [main, backup]);
    });

    check('a reply of ' + provider + ' that may have been paid for is never followed by a fallback', async () => {
      // AI Gateway got no answer from the provider.
      const silent = [{ code: 2005, message: 'Failed to get response from provider' }];
      const uncertain = [['lost', null], ['timeout', { status: 504, body: '{}' }], ['gateway', { status: 524 }],
        ['silent', { status: 400, body: JSON.stringify({ success: false, error: silent }) }],
        ['silent too', { status: 400, body: JSON.stringify({ success: false, errors: silent }) }]];
      for (const [name, reply] of uncertain) {
        const { run, calls } = await drive(provider, name + ' ' + provider, reply);
        assert.equal(run.status, 'Unknown', name);
        assert.equal(run.unmetered_requests, 1);
        assert.deepEqual(models(calls), [main]);
      }
      const { run, calls } = await drive(provider, 'lost backup ' + provider, { status: 503 }, null);
      assert.equal(run.status, 'Unknown');
      assert.deepEqual(models(calls), [main, backup]);
    });

    check('a timeout or a broken answer inside a reply of ' + provider + ' is uncertain', async () => {
      const { json, stream, error, done } = raw[provider];
      const inside = [
        ['timeout kind', { status: 500, body: JSON.stringify(error('timeout_error')) }],
        ['accepted error', { status: 200, body: JSON.stringify(error('timeout_error')) }],
        ['cut json', { cut: true, body: json('private-text-91c2', done).slice(0, -9) }],
        ['ended json', { status: 200, body: json('private-text-91c2', done).slice(0, -9) }],
      ];
      if (provider === 'openrouter') {
        inside[0][1].body = JSON.stringify(error('timeout'));
        inside.push(['accepted choice', { status: 200, body: JSON.stringify({ choices: [{ finish_reason: 'error', ...error('timeout') }] }) }],
          ['accepted busy', { status: 200, body: JSON.stringify(error('provider_overloaded', 503)) }]);
      }
      const streams = [
        ['error event', sse([error(provider === 'openrouter' ? 'timeout' : 'timeout_error')])],
        ['late event', stream('part', done) + sse([error('overloaded_error', 503)])],
        ['no end', stream('part', done)],
        // The end marker of the other provider ends nothing.
        ['wrong end', stream('part', done) + raw[provider === 'openrouter' ? 'anthropic' : 'openrouter'].end],
      ];
      const views = [];
      for (const [name, reply] of inside) views.push([name, await drive(provider, name + ' ' + provider, reply)]);
      for (const [name, body] of streams) views.push([name, await live(provider, name + ' ' + provider, body)]);
      const seen = views.map(([name, { run, calls }]) => [name, run.status, run.unmetered_requests, models(calls)]);
      assert.deepEqual(seen, views.map(([name]) => [name, 'Unknown', 1, [main]]));
      assert.doesNotMatch(JSON.stringify(views.map(([, { run }]) => run)), /private-text/);
    });

    check('an error that ' + provider + ' reports before it ran a model stays a failure without a fallback', async () => {
      const kind = provider === 'anthropic' ? 'api_error' : 'server';
      const { run, calls } = await drive(provider, 'broken ' + provider, { status: 500, body: JSON.stringify(raw[provider].error(kind, 500)) });
      assert.deepEqual([run.status, run.unmetered_requests], [{ Failed: 'Upstream returned HTTP 500 (' + kind + ')' }, 0]);
      assert.deepEqual(models(calls), [main]);
    });

    check('what ' + provider + ' reports as used counts, also without an answer', async () => {
      const { json, stream, end, refused, truncated, done } = raw[provider];
      const views = [];
      for (const [name, reason] of Object.entries({ refused, truncated, done })) {
        views.push([name, await drive(provider, name + ' json ' + provider, { status: 200, body: json('part-3e', reason) })]);
        views.push([name, await live(provider, name + ' stream ' + provider, stream('part-3e', reason) + end)]);
      }
      const seen = views.map(([name, { run }]) => [name, Object.keys(run.status)[0], run.tokens, run.unmetered_requests, run.usage]);
      assert.deepEqual(seen, views.map(([name]) => [name, name === 'done' ? 'Completed' : 'Failed', 30, 0, [recorded]]));
      for (const [name, { run }] of views) if (name !== 'done') assert.doesNotMatch(JSON.stringify(run), /part-3e/);
    });

    check('a streamed answer of ' + provider + ' is complete at its end marker', async () => {
      const { stream, end, done } = raw[provider];
      const { run, text, calls } = await live(provider, 'broken end ' + provider, stream('whole', done) + end, { cut: true });
      assert.equal(run.status.Completed, 'whole');
      assert.match(text, /"delta":"whole"/);
      assert.deepEqual([run.tokens, run.unmetered_requests, calls.length], [30, 0, 1]);
    });

    check('the longest answer of ' + provider + ' is saved and stays in the next requests', async () => {
      const { json, stream, end, done } = raw[provider];
      const text = longest();
      const streamed = await live(provider, 'long stream ' + provider, stream(text, done) + end);
      assert.ok(streamed.run.status.Completed === text, JSON.stringify(streamed.run.status).slice(0, 80));

      // Some servers escape every character outside of ASCII.
      const escaped = json(text, done).replace(/[^\0-\x7f]/g, c => '\\u' + c.charCodeAt(0).toString(16).padStart(4, '0'));
      let { run, version, id, calls } = await drive(provider, 'long ' + provider, { status: 200, body: escaped },
        { tool_calls: [toolCall('memory_get', { key: 'missing' })] }, { content: 'finished' });
      assert.ok(run.status.Completed === text, JSON.stringify(run.status).slice(0, 80));
      await post(id, 'enqueue', { body: JSON.stringify({ message_id: 'next', content: 'Shorten it.' }) });
      do ({ run, version } = await post(id, 'step', { version })); while (run.status === 'Ready');
      assert.equal(run.status.Completed, 'finished');
      calls = providers.of('long ' + provider);
      assert.equal(calls.length, 3);
      for (const { body } of calls.slice(1)) assert.ok(body.messages.some(({ content }) => content === text));
    });

    check('text that ' + provider + ' writes beside a tool call stays in the history', async () => {
      const text = 'I will check the note first.';
      const call = { content: text, tool_calls: [toolCall('memory_get', { key: 'missing' })] };
      const written = ({ body }) => provider === 'anthropic'
        ? body.messages[1].content.filter(block => block.type === 'text').map(block => block.text) : [body.messages[2].content];
      const same = await drive(provider, 'beside ' + provider, call, { content: 'finished' });
      assert.deepEqual(written(same.calls[1]), [text]);

      const goal = 'before ' + provider, next = 'after ' + provider, id = 'steered_' + provider;
      providers.script(goal, call);
      let view = await post(id, '', { body: JSON.stringify({ goal, route: provider }) });
      for (const action of ['step', 'step', 'steer', 'step']) {
        view = await post(id, action, { version: view.version, ...(action === 'steer' && { body: next }) });
      }
      const [steered] = providers.of(next);
      assert.deepEqual(written(steered), [text]);
      assert.doesNotMatch(JSON.stringify(steered.body), /signed|sealed/);
    });

    check('an error of ' + provider + ' keeps its kind but not its text', async () => {
      const text = 'private-text-91c2 ' + host.secrets.join(' ');
      const error = { type: 'invalid_request_error', message: text, metadata: { error_type: 'invalid_request', raw: text } };
      const { run, calls } = await drive(provider, 'refused ' + provider, { status: 400, body: JSON.stringify({ error }) });
      const kind = provider === 'anthropic' ? 'invalid_request_error' : 'invalid_request';
      assert.equal(run.status.Failed, 'Upstream returned HTTP 400 (' + kind + ')');
      assert.equal(calls.length, 1);
      // A kind that the provider does not document could be any text.
      const unknown = { type: 'odd_private_kind', metadata: { error_type: 'odd_private_kind' } };
      const other = await drive(provider, 'refused oddly ' + provider, { status: 400, body: JSON.stringify({ error: unknown }) });
      assert.equal(other.run.status.Failed, 'Upstream returned HTTP 400');
      const seen = JSON.stringify(run) + await host.dump() + host.logs();
      for (const secret of ['private-text-91c2', 'odd_private_kind', ...host.secrets]) assert.ok(!seen.includes(secret), secret);
    });
  }

  check('a long reasoning before a streamed answer does not lose it', async () => {
    const thought = { model: 'dated', choices: [{ index: 0, delta: { role: 'assistant', content: '', reasoning: ' the',
      reasoning_details: [{ type: 'reasoning.text', text: ' the', format: 'anthropic-claude-v1', index: 0 }] }, finish_reason: null }] };
    const { stream, end, done } = raw.openrouter;
    const body = sse([thought]).repeat(25000) + stream('The answer.', done) + end;
    assert.ok(body.length > 5e6);
    const { run, calls } = await live('openrouter', 'long reasoning', body);
    assert.deepEqual([run.status, calls.length], [{ Completed: 'The answer.' }, 1]);
  });

  check('openrouter gets reasoning without details back as it came', async () => {
    const { run, calls } = await drive('openrouter', 'raw reasoning',
      { reasoning: 'Check the note first.', tool_calls: [toolCall('memory_get', { key: 'missing' })] }, { content: 'finished' });
    assert.equal(run.status.Completed, 'finished');
    const turn = calls[1].body.messages[2];
    assert.deepEqual([turn.reasoning, turn.reasoning_details], ['Check the note first.', undefined]);
  });
}
