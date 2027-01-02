// Both model providers as one server, and what every host must do with them.
import assert from 'node:assert/strict';
import { before, test } from 'node:test';
import { HELD } from './model.mjs';
import { authorization, createKey, registration, runKey } from './sign.mjs';

const target = provider => ({ provider, model: provider + '-main', fallback: provider + '-backup', max_tokens: 300, reasoning_effort: 'medium' });
/** A host under test needs these routes. */
export const providerRoutes = ['anthropic', 'openrouter'].map(alias => ({
  alias, tenants: ['*'], tools: ['memory_get'], primary: target(alias), delegate: target(alias),
}));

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

function openrouter({ model, stream }, { content = null, tool_calls }, usage) {
  const counts = { total_tokens: usage };
  if (stream) {
    const chunks = [{ model, choices: [{ delta: { content }, finish_reason: 'stop' }] }, { choices: [], usage: counts }];
    return ': OPENROUTER PROCESSING\n\n' + chunks.map(chunk => 'data: ' + JSON.stringify(chunk) + '\n\n').join('') + 'data: [DONE]\n\n';
  }
  const message = { role: 'assistant', content, ...(tool_calls && { tool_calls, reasoning_details: [details] }) };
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
    /** Returns the vector for an embedding request, or nothing for the usual one. */
    embed: undefined,
    /** What the next calls for this goal get: a message, `{ status, body }`, or `null` for a lost reply. */
    script: (goal, ...replies) => scripts.set(goal, replies),
    of: goal => calls.filter(call => call.goal === goal),
    async handle(request, response) {
      let text = '';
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
        return response.end(JSON.stringify({ data: [{ embedding }] }));
      }
      assert.equal(path.join('/'), provider === 'anthropic' ? 'v1/messages' : 'chat/completions');
      const scripted = scripts.get(goal)?.shift();
      if (scripted === null) return response.destroy();
      if (scripted?.status) return response.writeHead(scripted.status, scripted.headers).end(scripted.body);
      const message = scripted ?? (goal.startsWith(HELD) ? await held.answered(goal) : await reply(goal, messages, body));
      if (message === null) return response.destroy();
      if (message.status) return response.writeHead(message.status).end();
      response.end(answer(provider, body, message));
    },
  };
  return mock;
}

/** `host.providers` is the mock that the host calls. The rest is as in `sealedRunTests`. */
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
      const uncertain = [['lost', null], ['timeout', { status: 504, body: '{}' }], ['gateway', { status: 524 }]];
      for (const [name, reply] of uncertain) {
        const { run, calls } = await drive(provider, name + ' ' + provider, reply);
        assert.equal(run.status, 'Unknown', name);
        assert.equal(run.unmetered_requests, 1);
        assert.deepEqual(models(calls), [main]);
      }
      const { run, calls } = await drive(provider, 'lost backup ' + provider, { status: 503 }, null);
      assert.equal(run.status, 'Unknown');
      assert.deepEqual(models(calls), [main, backup]);
      const late = await drive(provider, 'late ' + provider, { status: 200, body: '{"error":{"code":503,"message":"overloaded"}}' });
      assert.match(JSON.stringify(late.run.status), /^\{"Failed"/);
      assert.deepEqual(models(late.calls), [main]);
    });

    check('an error of ' + provider + ' keeps its kind but not its text', async () => {
      const text = 'private-text-91c2 ' + host.secrets.join(' ');
      const error = { type: 'invalid_request_error', message: text, metadata: { error_type: 'invalid_request', raw: text } };
      const { run, calls } = await drive(provider, 'refused ' + provider, { status: 400, body: JSON.stringify({ error }) });
      const kind = provider === 'anthropic' ? 'invalid_request_error' : 'invalid_request';
      assert.equal(run.status.Failed, 'Upstream returned HTTP 400 (' + kind + ')');
      assert.equal(calls.length, 1);
      const seen = JSON.stringify(run) + await host.dump() + host.logs();
      for (const secret of ['private-text-91c2', ...host.secrets]) assert.ok(!seen.includes(secret), secret);
    });
  }
}
