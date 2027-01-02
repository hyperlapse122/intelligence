// What a search of memory finds while the embedding model of a deployment comes, goes and changes.
import assert from 'node:assert/strict';
import { before, test } from 'node:test';
import { toolCall } from './providers.mjs';
import { authorization, createKey, registration, runKey } from './sign.mjs';

/**
 * `host.embedding(model)` restarts the host with this embedding model, `''` for none, and without
 * an argument with its own. `host.found(result)` returns the keys in the result of a search.
 * A host with an index of its own, which shows each change late, has `host.index.settle()` to show
 * them now, `host.index.most` to limit what one query returns and `host.repair()` to embed waiting
 * entries.
 * The rest is as in `providerTests`.
 */
export function memoryTests(host) {
  const check = (title, run) => test(title + ' (' + host.name + ')', async t => {
    t.after(() => {
      providers.embed = undefined;
      if (host.index) host.index.most = 50;
      return host.embedding();
    });
    await run();
  });
  const { providers } = host;
  const identity = {};
  let goals = 0, width = 2;
  before(async () => {
    const { secret, publicKey, seal } = await createKey();
    await host.sql(registration('keeper', 'k1', publicKey, ['memory']));
    Object.assign(identity, { app: 'keeper', environment: host.environment, routes: ['memory'], keyId: 'k1', secret, seal });
  });
  // The two models put the same meaning on opposite axes, so a comparison across them misleads.
  const embed = ({ model, input, dimensions }) => {
    const vector = Array(dimensions ?? width).fill(0);
    vector[/orchid/i.test(input) === (model === 'model-a') ? 0 : 1] = 1;
    return vector;
  };
  async function use(model) {
    providers.embed = embed;
    await host.embedding(model);
  }

  async function run(space, ...tools) {
    const who = { ...identity, space };
    const goal = 'memory goal ' + ++goals, id = 'memory_' + goals;
    providers.script(goal, { tool_calls: tools }, { content: 'done' });
    async function post(action, version, body) {
      const path = '/runs/' + id + action;
      const headers = { Authorization: await authorization(who, { method: 'POST', path, version, body }), 'X-Intelligence-Seal': await runKey(who, id) };
      if (version !== undefined) headers['If-Match'] = '"' + version + '"';
      if (body) headers['Content-Type'] = 'application/json';
      const response = await host.send(path, { method: 'POST', headers, body });
      assert.ok(response.ok, path + ' ' + response.status);
      return response.json();
    }
    let view = await post('', undefined, JSON.stringify({ goal, route: 'memory' }));
    while (!view.run.status.Completed) {
      assert.ok(['Ready', 'Approval'].includes(view.run.status), JSON.stringify(view.run.status));
      view = await post(view.run.status === 'Ready' ? '/step' : '/approve', view.version);
    }
    return view.run.messages.at(-1).content;
  }
  async function save(space, entries) {
    const calls = Object.entries(entries).map(([key, value]) => toolCall('memory_put', { key, value }, key));
    // A model may ask for 16 calls at once.
    while (calls.length) await run(space, ...calls.splice(0, 16));
  }
  const search = async (space, query) => host.found(JSON.parse(await run(space, toolCall('memory_search', { query }))));
  const settle = () => host.index?.settle();
  const many = (count, value) => Object.fromEntries(Array.from({ length: count }, (_, i) => ['other' + i, value]));
  const flower = { flower: 'the orchid is on the balcony' };
  const embedded = () => providers.calls.filter(({ path }) => path === 'embeddings').length;

  check('memory is found at once after embeddings are turned on and off', async () => {
    await use('');
    await save('switched', { a: 'soup', b: 'bread', c: 'the orchid is on the balcony' });
    await use('model-a');
    const before = embedded();
    assert.ok((await search('switched', 'orchid')).includes('c'));
    assert.ok(embedded() - before <= 2, 'a search embeds its query and repairs at most one entry');
    for (let i = 0; i < 3; i++) assert.ok((await search('switched', 'orchid')).includes('c'));
    settle();
    assert.ok((await search('switched', 'orchid')).includes('c'));
    await use('');
    assert.deepEqual(await search('switched', 'orchid'), ['c']);
    assert.deepEqual(await search('switched', 'bread'), ['b']);
  });

  check('a new embedding model never ranks vectors of the old one', async () => {
    await use('model-a');
    await save('changed', { ...flower, meal: 'soup', tool: 'hammer' });
    settle();
    assert.equal((await search('changed', 'orchid'))[0], 'flower');
    await use('model-b');
    assert.equal((await search('changed', 'orchid'))[0], 'flower');
    if (!host.index) return;
    // Each search embeds one entry again, in any order.
    for (let i = 0; i < 3; i++) {
      settle();
      assert.ok((await search('changed', 'orchid')).includes('flower'));
      assert.ok((await search('changed', 'hammer')).includes('tool'));
    }
    settle();
    // No entry has this word, so only a vector of the new model finds the flower.
    assert.equal((await search('changed', 'orchids'))[0], 'flower');
  });

  if (host.index) check('an entry is found by its words until the index shows its current text', async () => {
    await use('model-a');
    // More entries than both ways have places for, and their keys come before `recent`.
    await save('late', { ...many(11, 'an orchid'), changed: 'soup' });
    settle();
    await save('late', { changed: 'a white orchid', recent: 'a black orchid' });
    assert.ok((await search('late', 'black orchid')).includes('recent'));
    assert.ok((await search('late', 'orchid')).includes('recent'));
    assert.ok((await search('late', 'white orchid')).includes('changed'));
  });

  check('an entry that the model refuses holds back no other', async () => {
    const entries = { a_long: 'log of a day', ...flower };
    await use('');
    await save('refused', entries);
    await save('scheduled', entries);
    await use('model-a');
    providers.embed = body => body.input.startsWith('log') ? { status: 400 } : embed(body);
    for (let i = 0; i < 2; i++) assert.ok((await search('refused', 'orchid')).includes('flower'));
    if (!host.index) return;
    async function indexed(space, attempt) {
      for (let i = 0; i < 40; i++) {
        await attempt();
        settle();
        if (await host.value(`SELECT count(*) FROM memory WHERE tenant='keeper_${space}' AND embedding_model='model-a'`)) return;
      }
      assert.fail('no entry of ' + space + ' got a vector');
    }
    await indexed('refused', () => search('refused', 'orchid'));
    await indexed('scheduled', () => host.repair());
    for (const space of ['refused', 'scheduled']) assert.deepEqual(await search(space, 'orchids'), ['flower']);
  });

  check('vectors of overwritten entries take no place among the nearest', async () => {
    for (const space of ['outdated', 'deleted']) {
      await use('model-a');
      await save(space, many(7, 'orchid'));
      await save(space, flower);
      settle();
      await use('');
      await save(space, many(7, 'soup'));
      await use('model-a');
      if (space === 'deleted') {
        if (host.index) host.index.most = 7;
        settle();
      }
      assert.ok((await search(space, 'orchids')).includes('flower'), space);
    }
  });

  check('vectors of another model or space take no place among the nearest', async () => {
    if (host.index) host.index.most = 7;
    await use('model-a');
    await save('mixed', many(7, 'soup'));
    await use('model-b');
    await save('mixed', flower);
    settle();
    assert.ok((await search('mixed', 'orchids')).includes('flower'));
    await save('neighbor', many(7, 'orchid'));
    await save('quiet', flower);
    settle();
    assert.deepEqual(await search('quiet', 'orchids'), ['flower']);
  });

  if (host.freeWidth) check('a model with another width leaves older entries to their words', async () => {
    width = 3;
    await use('model-a');
    await save('resized', { ...flower, meal: 'soup' });
    width = 2;
    assert.deepEqual(await search('resized', 'orchid'), ['flower']);
  });

  check('large unrelated entries do not push a word match out of a result', async () => {
    await use('');
    await save('crowded', { aside: 'nothing', note: 'orchid ' + 'n'.repeat(4000) });
    await use('model-a');
    const large = Array.from({ length: 5 }, (_, i) => ['large' + i, String(i).repeat(4000)]);
    await save('crowded', Object.fromEntries(large));
    settle();
    assert.ok((await search('crowded', 'orchid')).includes('note'));
  });
}
