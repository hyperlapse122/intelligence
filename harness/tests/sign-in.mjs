// What both hosts must do with a signed request. Each host runs the whole list.
import assert from 'node:assert/strict';
import { before, test } from 'node:test';
import { authorization, createKey, registration } from './sign.mjs';

/**
 * `host.send(path, init)` performs one HTTP request, `host.sql(text)` runs statements in the
 * database of the host, and `host.environment` is the name of the deployment.
 */
export function signInTests(host) {
  const check = (title, run) => test(title + ' (' + host.name + ')', run);
  const seal = 'A'.repeat(43);
  let notes, tasks;

  async function app(id, space) {
    const { secret, publicKey } = await createKey();
    await host.sql(registration(id, 'k1', publicKey, ['default']));
    return { app: id, environment: host.environment, space, routes: ['default'], keyId: 'k1', secret };
  }
  async function send(token, { method, path, version, body }, headers = {}) {
    if (token) headers.Authorization = token;
    headers['X-Intelligence-Seal'] = seal;
    if (version !== undefined) headers['If-Match'] = '"' + version + '"';
    if (body) headers['Content-Type'] = 'application/json';
    const response = await host.send(path, { method, headers, body });
    const text = await response.text();
    return { status: response.status, value: response.ok ? JSON.parse(text) : null };
  }
  const call = async (who, request, claims, headers) =>
    send(await authorization(who, request, claims), request, headers);
  const read = id => ({ method: 'GET', path: '/runs/' + id });
  const create = (id, goal = 'goal') =>
    ({ method: 'POST', path: '/runs/' + id, body: JSON.stringify({ goal, route: 'default' }) });
  const act = (id, action, version) => ({ method: 'POST', path: '/runs/' + id + '/' + action, version });
  async function start(who, id, goal) {
    const created = await call(who, create(id, goal));
    assert.equal(created.status, 201);
    return created.value;
  }

  before(async () => {
    notes = await app('notes', 'team');
    tasks = await app('tasks', 'team');
  });

  check('a token works once and a new token answers a lost reply', async () => {
    const request = create('once');
    const token = await authorization(notes, request);
    assert.equal((await send(token, request)).status, 201);
    assert.equal((await send(token, request)).status, 401);
    const status = await call(notes, read('once'));
    assert.equal(status.value.version, 0);
    assert.equal(status.value.run.messages[1].content, 'goal');
  });

  check('a token is refused for another body, path, method or run version', async () => {
    await start(notes, 'bound');
    await start(notes, 'other');
    const cancel = act('bound', 'cancel', 0);
    const token = await authorization(notes, cancel);
    for (const changed of [
      { body: 'x' }, { path: '/runs/other/cancel' }, { path: cancel.path + '?force=1' },
      { version: 1 }, { version: undefined },
    ]) {
      assert.equal((await send(token, { ...cancel, ...changed })).status, 401, JSON.stringify(changed));
    }
    const status = await authorization(notes, read('bound'));
    assert.equal((await send(status, { ...read('bound'), method: 'POST' })).status, 401);
    // The refused attempts neither ran nor used up the token.
    assert.equal((await call(notes, read('other'))).value.version, 0);
    assert.equal((await send(token, cancel)).value.run.status, 'Cancelled');
  });

  check('a token is refused after it expires, before it is issued and when it lives too long', async () => {
    await start(notes, 'timed');
    const now = Math.floor(Date.now() / 1000);
    const at = (issued, expires) => call(notes, read('timed'), { issued: now + issued, expires: now + expires });
    assert.equal((await at(-120, -60)).status, 401);
    assert.equal((await at(120, 180)).status, 401);
    assert.equal((await at(0, 301)).status, 401);
    assert.equal((await at(0, 300)).status, 200);
    assert.equal((await at(15, 60)).status, 200, 'a clock that runs slightly ahead is fine');
  });

  check('two keys work during a rotation and a removed key stops at the next request', async () => {
    const old = await app('rotate', 'team');
    const { secret, publicKey } = await createKey();
    const next = { ...old, keyId: 'k2', secret };
    await start(old, 'run');
    assert.equal((await call(next, read('run'))).status, 401);
    await host.sql(`INSERT INTO app_keys (app, id, public_key) VALUES ('rotate', 'k2', '${publicKey}')`);
    for (const who of [old, next]) assert.equal((await call(who, read('run'))).status, 200);
    const signedBefore = await authorization(old, read('run'));
    await host.sql("DELETE FROM app_keys WHERE app = 'rotate' AND id = 'k1'");
    assert.equal((await send(signedBefore, read('run'))).status, 401);
    assert.equal((await call(next, read('run'))).status, 200);
  });

  check('only the registered key of an app can sign for it', async () => {
    await start(notes, 'forged');
    const request = read('forged');
    assert.equal((await call({ ...notes, secret: tasks.secret }, request)).status, 401);
    assert.equal((await call({ ...notes, app: 'missing' }, request)).status, 401);
    const token = await authorization(notes, request);
    const [prefix, key, claims, signature] = token.split('.');
    const edited = btoa(atob(claims.replaceAll('-', '+').replaceAll('_', '/')).replace('"team"', '"root"'))
      .replaceAll('+', '-').replaceAll('/', '_').replaceAll('=', '');
    assert.equal((await send([prefix, key, edited, signature].join('.'), request)).status, 401);
    assert.equal((await send(undefined, request)).status, 401);
    assert.equal((await send('Bearer ' + 'a'.repeat(32), request)).status, 401);
    assert.equal((await send(token, request)).status, 200);
  });

  check('a token for another space reads and creates nothing', async () => {
    await start(notes, 'private');
    const foreign = { ...notes, space: 'guest' };
    assert.equal((await call(foreign, read('private'))).status, 404);
    assert.equal((await call(foreign, act('private', 'cancel', 0))).status, 404);
    const named = await call(foreign, create('named'), {}, { 'X-Intelligence-Space': 'notes_team' });
    assert.equal(named.status, 403);
    for (const who of [notes, foreign]) assert.equal((await call(who, read('named'))).status, 404);
  });

  check('a token of another environment is refused', async () => {
    const foreign = { ...notes, environment: 'elsewhere' };
    assert.equal((await call(foreign, create('moved'))).status, 401);
    assert.equal((await call(notes, read('moved'))).status, 404);
  });

  check('two apps with the same space name and run ID stay apart', async () => {
    const mine = await start(notes, 'same', 'my notes');
    const theirs = await start(tasks, 'same', 'my tasks');
    assert.equal((await call(tasks, act('same', 'cancel', theirs.version))).value.run.status, 'Cancelled');
    assert.deepEqual((await call(notes, read('same'))).value, mine);
    // "notes_x" with "y" would name the space "x_y" of the app "notes".
    await start({ ...notes, space: 'x_y' }, 'joined');
    const joined = await app('notes_x', 'y');
    assert.equal((await call(joined, read('joined'))).status, 401);
  });

  check('one of several concurrent uses of a token wins', async () => {
    await start(notes, 'race');
    for (let round = 0; round < 5; round++) {
      const token = await authorization(notes, read('race'));
      const uses = await Promise.all(Array.from({ length: 6 }, () => send(token, read('race'))));
      assert.deepEqual(uses.map(use => use.status).sort(), [200, 401, 401, 401, 401, 401]);
    }
  });

  check('a route needs both the token and the registry', async () => {
    const narrow = { ...tasks, routes: [] };
    assert.equal((await call(narrow, create('route'))).status, 403);
    const run = await start(tasks, 'route');
    const step = act('route', 'step', run.version);
    assert.equal((await call(narrow, step)).status, 403);
    await host.sql("UPDATE apps SET routes = '[]' WHERE id = 'tasks'");
    assert.equal((await call(tasks, step)).status, 403);
    assert.equal((await call(tasks, create('route2'))).status, 403);
    await host.sql(`UPDATE apps SET routes = '["default"]' WHERE id = 'tasks'`);
    assert.equal((await call(tasks, create('route2'))).status, 201);
  });

  check('a body above the limit is refused', async () => {
    const message = length => ({ ...act('missing', 'enqueue'), body: 'a'.repeat(length) });
    assert.equal((await call(notes, message(100001))).status, 413);
    assert.equal((await call(notes, message(100000))).status, 404);
  });

  check('a body without a length has the same limit', async () => {
    const streamed = async request => {
      const body = new Blob([request.body]).stream();
      const headers = { Authorization: await authorization(notes, request), 'Content-Type': 'application/json',
        'X-Intelligence-Seal': seal };
      return (await host.send(request.path, { method: request.method, headers, body, duplex: 'half' })).status;
    };
    assert.equal(await streamed(create('streamed')), 201);
    assert.equal((await call(notes, read('streamed'))).value.run.messages[1].content, 'goal');
    assert.equal(await streamed({ ...act('missing', 'enqueue'), body: 'a'.repeat(100001) }), 413);
  });
}
