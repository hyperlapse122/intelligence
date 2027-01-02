import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { createServer } from 'node:http';
import { createServer as createSecureServer } from 'node:https';
import { readFileSync } from 'node:fs';
import { createInterface } from 'node:readline';
import { after, test } from 'node:test';
import { setTimeout as delay } from 'node:timers/promises';
import { memoryTests } from './memory.mjs';
import { HELD, deferred, heldModel, until as eventually } from './model.mjs';
import { longest, mockProviders, providerRoutes, providerTests, toolCall as tool } from './providers.mjs';
import { sealedRunTests } from './sealed.mjs';
import { signInTests } from './sign-in.mjs';
import { authorization, createKey, registration, runKey } from './sign.mjs';

const environment = 'test';
const identities = {};
const held = heldModel();
const arrived = deferred(), release = deferred();
const keys = { anthropic: 'anthropic-key-4d1f', openrouter: 'openrouter-key-4d1f' };

function reply(goal, messages) {
  const first = messages.length === 2;
  if (goal === 'compact' && [2, 4].includes(messages.length)) {
    return { tool_calls: [tool('memory_get', { key: 'note' }, 'read' + messages.length)] };
  }
  if (first && goal === 'scoped reads') return {tool_calls:[
    tool('memory_get',{key:'scope'}),tool('artifact_get',{key:'scope'}),tool('memory_search',{query:'scope'})
  ]};
  if (first && goal === 'route test') return { tool_calls: [tool('delegate', { goal: 'helper' })] };
  if (first && goal === 'list skills') return { tool_calls: [tool('skill_list', {})] };
  if (first && goal === 'question') return { tool_calls: [tool('ask_user', { question: 'Which color?' })] };
  if (first && goal === 'remember') {
    return { tool_calls: [
      tool('memory_put', { key: 'note', value: 'orchid' }),
      tool('memory_search', { query: 'flower' }),
    ] };
  }
  if (first && goal === 'remember late') return { tool_calls: [tool('memory_put', { key: 'late', value: 'late orchid' })] };
  if (['remember', 'question'].includes(goal)) return { content: messages.at(-1).content };
  return { content: 'answer to ' + goal };
}

const providers = mockProviders({
  held,
  credentials(provider, headers) {
    const { authorization, 'x-api-key': key, 'anthropic-version': version } = headers;
    assert.deepEqual([authorization, key, version], provider === 'anthropic'
      ? [undefined, keys.anthropic, '2026-10-21'] : ['Bearer ' + keys.openrouter, undefined, undefined]);
  },
  async reply(goal, messages, body) {
    if (goal === 'hold request') { arrived.resolve(); await release.promise; }
    if (goal === 'fallback' && body.model === 'test') return { status: 503 };
    return body.stream ? { content: goal } : reply(goal, messages);
  },
});
const provider = createSecureServer({
  key: readFileSync(process.env.TEST_TLS + '/server.key'), cert: readFileSync(process.env.TEST_TLS + '/server.pem'),
}, providers.handle);

const basic = { provider: 'openrouter', model: 'test', fallback: 'backup', max_tokens: 2048 };
const defaults = [{ alias: 'default', tenants: ['*'], primary: basic, delegate: basic }, ...providerRoutes];

function settings(routes = defaults) {
  const address = 'https://127.0.0.1:' + provider.address().port;
  return {
    DATABASE_URL: process.env.TEST_DATABASE_URL, SSL_CERT_FILE: process.env.TEST_TLS + '/ca.pem',
    ANTHROPIC_BASE_URL: address + '/anthropic', ANTHROPIC_API_KEY: keys.anthropic,
    OPENROUTER_BASE_URL: address + '/openrouter', OPENROUTER_API_KEY: keys.openrouter,
    INTELLIGENCE_EMBEDDING_MODEL: embedding, INTELLIGENCE_ENVIRONMENT: environment,
    MODEL_ROUTES: JSON.stringify(routes),
  };
}

let embedding = 'test';
let native, endpoint, printed = '';
async function stop(signal) {
  if (native && native.exitCode === null && native.signalCode === null) {
    const exited = once(native, 'exit');
    native.kill(signal);
    await exited;
  }
}

async function restart(routes, signal) {
  await stop(signal);
  const socket = createServer().listen(0, '127.0.0.1');
  await once(socket, 'listening');
  const bind = '127.0.0.1:' + socket.address().port;
  socket.close();
  await once(socket, 'close');
  endpoint = 'http://' + bind;
  native = spawn(process.env.TEST_NATIVE_BIN, [], {
    stdio: ['ignore', 'pipe', 'pipe'],
    env: { ...settings(routes), INTELLIGENCE_BIND: bind },
  });
  for (const output of [native.stdout, native.stderr]) {
    output.on('data', data => {
      printed += data;
      process.stdout.write(data);
    });
  }
  await once(native, 'spawn');
  const deadline = Date.now() + 15000;
  while (native.exitCode === null && native.signalCode === null && Date.now() < deadline) {
    const response = await fetch(endpoint + '/readyz', { signal: AbortSignal.timeout(1000) }).catch(() => null);
    if (response?.ok) return;
    await delay(50);
  }
  assert.fail('Native service did not become ready');
}

after(async () => {
  provider.close();
  await stop();
});

// Not in a before hook: Node runs several of those at once, and the next one needs the tables.
process.on('exit', () => native?.kill());
provider.listen(0, '127.0.0.1');
await once(provider, 'listening');
await restart();
for (const app of ['alpha', 'beta']) {
  const { secret, publicKey, seal } = await createKey();
  const routes = ['default', 'review', 'text'];
  await psql(registration(app, 'k1', publicKey, routes));
  identities[app] = { app, environment, space: 'home', routes, keyId: 'k1', secret, seal };
}

const host = {
  name: 'native',
  environment,
  model: held,
  providers,
  secrets: Object.values(keys),
  send: (path, init) => fetch(endpoint + path, { signal: AbortSignal.timeout(10000), ...init }),
  sql: psql,
  value: psql,
  dump: () => inDatabase(['pg_dump', '-U', 'postgres', '--data-only', '--inserts']),
  logs: () => printed,
  restart: () => restart(undefined, 'SIGKILL'),
  stream: async (who, id) => (await openStream(who, id, 0)).text(),
  async embedding(model = 'test') {
    embedding = model;
    await restart();
  },
  found: ({ matches }) => matches.map(match => match.key),
  // The model decides how long a vector is.
  freeWidth: true,
  // The first removal comes with the start.
  expire: () => restart(),
};
signInTests(host);
sealedRunTests(host);
providerTests(host);
memoryTests(host);

async function openStream(who, id, version) {
  const step = { method: 'POST', path: '/runs/' + id + '/step', version };
  return fetch(endpoint + step.path, { method: step.method, signal: AbortSignal.timeout(10000), headers: {
    Authorization: await authorization(who, step), Accept: 'application/x-ndjson',
    'X-Intelligence-Seal': await runKey(who, id), 'If-Match': '"' + version + '"',
  } });
}

async function request(id, {
  app = 'alpha', space, goal, route = 'default', action, version, receipt,
  method = action || goal ? 'POST' : 'GET', expected = goal ? 201 : 200,
} = {}) {
  const path = '/runs/' + id + (action ? '/' + action : '');
  const body = goal ? JSON.stringify({ goal, route }) : receipt;
  const headers = {
    Authorization: await authorization(identities[app], { method, path, version, body }),
    'X-Intelligence-Seal': await runKey(identities[app], id),
  };
  if (space) headers['X-Intelligence-Space'] = space;
  if (goal) headers['Content-Type'] = 'application/json';
  if (version !== undefined) headers['If-Match'] = '"' + version + '"';
  const response = await fetch(endpoint + path, {
    method, headers, body, signal: AbortSignal.timeout(10000), redirect: 'error',
  });
  const text = await response.text();
  assert.equal(response.status, expected, path + ' ' + text);
  if (text && response.ok) return JSON.parse(text);
}

async function drive(id, view) {
  for (let i = 0; view.run.status === 'Ready'; i++) {
    assert.ok(i < 12, 'Run did not settle');
    view = await request(id, { action: 'step', version: view.version });
  }
  return view;
}

test('wrong workspace is rejected before creation', async () => {
  await request('wrong', { app: 'beta', space: 'alpha_home', goal: 'must not be saved', expected: 403 });
  const fresh = await request('wrong', { app: 'beta', goal: 'fresh' });
  assert.equal(fresh.run.status, 'Ready');
});

test('tenants can independently own and cancel the same run ID', async () => {
  const mine = await request('shared', { goal: 'personal' });
  const cancel = { app: 'beta', action: 'cancel' };
  await request('shared', { ...cancel, version: mine.version, expected: 404 });
  const theirs = await request('shared', { app: 'beta', goal: 'separate' });
  await request('shared', { ...cancel, version: theirs.version });
  assert.deepEqual(await request('shared'), mine);
  const other = await request('shared', { app: 'beta' });
  assert.equal(other.run.status, 'Cancelled');
  assert.doesNotMatch(JSON.stringify(other), /personal/);
});

test('approval survives restart and memory search returns the approved write', async () => {
  const id = 'memory';
  const view = await drive(id, await request(id, { goal: 'remember' }));
  assert.equal(view.run.status, 'Approval');
  const version = view.version;
  await request(id, { action: 'compact', version, expected: 409 });
  assert.deepEqual(await request(id), view);
  await request(id, { app: 'beta', expected: 404 });
  await restart();
  assert.deepEqual(await request(id), view);
  const approved = await request(id, { action: 'approve', version });
  await request(id, { action: 'approve', version, expected: 412 });
  const final = await drive(id, approved);
  assert.match(final.run.status.Completed, /orchid/);
  await request(id, { goal: 'remember', expected: 409 });
  assert.deepEqual(await request(id), final);
});

test('compaction retains message boundaries and usage and rejects replay', async () => {
  const id = 'compact';
  let view = await request(id, { goal: 'compact' });
  for (let i = 0; i < 4; i++) view = await request(id, { action: 'step', version: view.version });
  const options = { action: 'compact', version: view.version };
  const { run } = await request(id, options);
  assert.equal(run.omitted_messages, 2);
  // The reasoning belongs to the longer history, so it goes too.
  const [{ replay, ...turn }, result] = view.run.messages.slice(-2);
  assert.equal(replay.provider, 'openrouter');
  assert.deepEqual(run.messages, [...view.run.messages.slice(0, 2), turn, result]);
  assert.deepEqual(run.usage, view.run.usage);
  await request(id, { ...options, expected: 412 });
});

test('pending tool approvals and questions can be cancelled after restart', async () => {
  const pending = [];
  for (const goal of ['remember', 'question']) {
    const id = 'cancel_' + goal;
    const view = await drive(id, await request(id, { goal }));
    assert.equal(view.run.status, 'Approval');
    pending.push([id, view.version]);
  }
  await restart();
  for (const [id, version] of pending) {
    const cancelled = await request(id, { action: 'cancel', version });
    assert.equal(cancelled.run.status, 'Cancelled');
    assert.deepEqual(await request(id), cancelled);
  }
});

test('fallback usage identifies the backup model', async () => {
  const result = await drive('fallback', await request('fallback', { goal: 'fallback' }));
  assert.equal(result.run.usage[0].model, 'backup');
});

for (const [id, goal, name, receipt] of [
  ['question', 'question', 'ask_user', 'blue'],
  ['skills', 'list skills', 'skill_list', '[]'],
]) {
  test(name + ' accepts one receipt for the approved claim', async () => {
    const view = await drive(id, await request(id, { goal }));
    assert.equal(view.run.status, 'Approval');
    assert.equal(view.run.pending[0].name, name);
    const claim = await request(id, { action: 'approve', version: view.version });
    assert.equal(claim.run.status, 'External');
    assert.deepEqual(claim.run.pending[0], view.run.pending[0]);
    if (id === 'skills') await restart();
    assert.deepEqual(await request(id), claim);
    const delivery = { action: 'receipt', version: claim.version, receipt };
    const updated = await request(id, delivery);
    assert.equal(updated.run.status, 'Ready');
    assert.equal(updated.run.messages.at(-1).content, receipt);
    await request(id, { ...delivery, expected: 412 });
    const result = await drive(id, updated);
    assert.equal(result.run.status.Completed, id === 'question' ? 'blue' : 'answer to list skills');
  });
}

test('memory and artifact reads remain scoped even with identical keys and mixed vector sizes', async t => {
  const sql = session(t);
  await sql(`INSERT INTO intelligence_memory VALUES
    ('alpha_home','scope','"owner-only"','test','[1,1]'),
    ('beta_home','scope','"private-b"','test','[1,1]'),
    ('beta_home','foreign-size','"wrong-size"','test','[1,1,1]'),
    ('beta_home','foreign-model','"wrong-model"','other','[1,1]');
    INSERT INTO intelligence_artifacts VALUES
    ('alpha_home','scope','"owner-only"',NULL),('beta_home','scope','"private-b"',NULL)`);
  const id='scoped';
  let view=await request(id,{goal:'scoped reads',app:'beta'});
  for (let i=0; i<5 && view.run.status==='Ready'; i++) {
    view=await request(id,{app:'beta',action:'step',version:view.version});
  }
  assert.equal(view.run.status.Completed,'answer to scoped reads');
  const outputs=view.run.messages.filter(m=>m.role==='tool').map(m=>JSON.parse(m.content));
  assert.deepEqual(outputs,[{found:true,value:'private-b'},{found:true,value:'private-b'},
    {matches:[{key:'scope',value:'private-b'}]}]);
});

test('memory without an embedding model is searched by its words', async t => {
  t.after(() => { embedding = 'test'; });
  embedding = '';
  providers.calls.length = 0;
  await restart();
  await psql(`INSERT INTO intelligence_memory VALUES ('beta_home','foreign','"orchid"',NULL,NULL),
    ('alpha_home','embedded','"blue orchid"','test','[1,1]')`);
  const search = { tool_calls: [tool('memory_put', { key: 'plain', value: 'A red Orchid' }), tool('memory_search', { query: 'red ORCHID' })] };
  const goal = 'search by words';
  providers.script(goal, search, { content: 'done' });
  const waiting = await drive('words', await request('words', { goal }));
  const { run } = await drive('words', await request('words', { action: 'approve', version: waiting.version }));
  const { matches } = JSON.parse(run.messages.at(-1).content);
  assert.deepEqual(matches.slice(0, 2), [{ key: 'plain', value: 'A red Orchid' }, { key: 'embedded', value: 'blue orchid' }]);
  assert.doesNotMatch(JSON.stringify(matches), /foreign/);
  assert.ok(providers.calls.every(({ path }) => path !== 'embeddings'));

  // With a model again, what has no vector is still found after what has one.
  embedding = 'test';
  await restart();
  providers.script(goal + ' again', { tool_calls: [tool('memory_search', { query: 'orchid' })] }, { content: 'done' });
  const again = await drive('words2', await request('words2', { goal: goal + ' again' }));
  const keys = JSON.parse(again.run.messages.at(-1).content).matches.map(match => match.key);
  assert.ok(keys.indexOf('embedded') < keys.indexOf('plain') && keys.includes('embedded'), keys.join());
});

test('route permissions and model limits apply to delegation and revocation', async () => {
  const entry = {
    alias: 'review', tenants: ['alpha_home'], tools: ['delegate'],
    primary: { provider: 'openrouter', model: 'primary', max_tokens: 512, reasoning_effort: 'high' },
    delegate: { provider: 'anthropic', model: 'helper', max_tokens: 128, reasoning_effort: 'low' },
  };
  await restart([entry]);
  providers.calls.length = 0;
  const limits = () => providers.calls.map(({ provider, body }) => [provider, body.model,
    body.max_tokens ?? body.max_completion_tokens, 'tools' in body, (body.output_config ?? body.reasoning).effort]);
  const options = { goal: 'route test', route: 'review' };
  await request('route', { ...options, app: 'beta', expected: 403 });
  await drive('route', await request('route', options));
  assert.deepEqual(limits(), [['openrouter', 'primary', 512, true, 'high'], ['anthropic', 'helper', 128, false, 'low'],
    ['openrouter', 'primary', 512, true, 'high']]);
  const view = await request('revoked', { goal: 'remember', route: 'review' });
  entry.primary.reasoning_effort = 'medium';
  await restart([entry]);
  await request('revoked', { action: 'step', version: view.version, expected: 403 });
  assert.equal(providers.calls.length, 3);
  const restricted = await request('restricted', {goal:'remember',route:'review'});
  const denied = await request('restricted', {action:'step',version:restricted.version});
  assert.match(denied.run.status.Failed,/Tool denied/);
  assert.deepEqual(denied.run.pending,[]);
  entry.tools = ['memory_put','memory_search'];
  await restart([entry]);
  const waiting=await drive('revoke_tool',await request('revoke_tool',{goal:'remember',route:'review'}));
  assert.equal(waiting.run.status,'Approval');
  entry.tools = [];
  await restart([entry]);
  await request('revoke_tool',{action:'approve',version:waiting.version,expected:403});
  assert.deepEqual(await request('revoke_tool'),waiting);
});

// Keep each transaction on its own connection. The marker also distinguishes
// an empty result from an early psql exit.
function session(t) {
  const child = spawn('docker', [
    'exec', '-i', process.env.TEST_CONTAINER, 'psql', '-XqAt', '-U', 'postgres', '-v', 'ON_ERROR_STOP=1',
  ], { stdio: ['pipe', 'pipe', 'inherit'] });
  const lines = createInterface({ input: child.stdout })[Symbol.asyncIterator]();
  const closed = once(child, 'close');
  t.after(async () => {
    child.stdin.end();
    assert.equal((await closed)[0], 0);
  });
  return async sql => {
    child.stdin.write(sql + ';\n\\echo done\n');
    const rows = [];
    while (true) {
      const line = await lines.next();
      assert.ok(!line.done, 'psql exited during ' + sql);
      if (line.value === 'done') return rows;
      rows.push(line.value);
    }
  };
}

async function inDatabase(command, input = '') {
  const child = spawn('docker', ['exec', '-i', process.env.TEST_CONTAINER, ...command], {
    stdio: ['pipe', 'pipe', 'inherit'],
  });
  child.stdin.end(input);
  const closed = once(child, 'close');
  let output = '';
  for await (const chunk of child.stdout) output += chunk;
  assert.equal((await closed)[0], 0, input || command.join(' '));
  return output.trim();
}

// One statement list on its own connection.
function psql(sql) {
  return inDatabase(['psql', '-XqAt', '-U', 'postgres', '-v', 'ON_ERROR_STOP=1'], sql);
}

test('repeated starts apply each migration once', async () => {
  const applied = () => psql('SELECT version FROM seaql_migrations ORDER BY version');
  const before = await applied();
  assert.equal(before.split('\n').length, 4);
  await restart();
  await restart();
  assert.equal(await applied(), before);
});

function jobSettings() {
  const { app, space, keyId, secret, seal } = identities.alpha;
  return {
    JOB_MODE: 'conversations', JOB_DATABASE_URL: process.env.TEST_DATABASE_URL,
    JOB_ENDPOINT: endpoint, JOB_APP: app, JOB_ENVIRONMENT: environment, JOB_SPACE: space,
    JOB_KEY_ID: keyId, JOB_KEY: secret.d, JOB_SEAL: seal,
    JOB_DAILY_MICROS: '1000', JOB_CALL_MICROS: '10',
  };
}

async function conversations(t) {
  const worker = spawn(process.env.TEST_JOBS_BIN, [], { stdio: 'inherit', env: jobSettings() });
  const exited = once(worker, 'exit');
  const stop = async () => {
    worker.kill();
    await exited;
  };
  t.after(stop);
  return stop;
}

const until = (sql, expected) => eventually(async () => await psql(sql) === expected, sql, 30);

test('a locked timer blocks its session only and rollback allows replay', async t => {
  const stop = await conversations(t);
  await until("SELECT to_regclass('agent_jobs.conversation_timers') IS NOT NULL", 't');
  await until('SELECT count(*) FROM agent_jobs.conversation_owner', '1');
  await stop();
  await psql(`INSERT INTO agent_jobs.conversation_timers (session, operation, input, run, due, state) VALUES
    ('a','one','first','timer_1',1,'scheduled'), ('a','two','second','timer_2',1,'scheduled'), ('b','one','other','timer_3',1,'scheduled'),
    ('c','one','later','timer_4',extract(epoch FROM now() + interval '1 day')::bigint,'scheduled')`);
  // Another replica that places the first timer and then fails.
  const replica = session(t);
  await replica("BEGIN; UPDATE agent_jobs.conversation_timers SET state='placed' WHERE run='timer_1'");
  await conversations(t);
  const turns = "SELECT string_agg(run || ':' || state, ' ' ORDER BY position) FROM agent_jobs.turns";
  await until(turns, 'timer_3:completed');
  await replica('ROLLBACK');
  await until(turns, 'timer_3:completed timer_1:completed timer_2:completed');
  const last = await request('timer_2');
  assert.match(last.run.messages[1].content, /\["first", "answer to first"\]/);
  assert.equal(await psql("SELECT state FROM agent_jobs.conversation_timers WHERE run='timer_4'"), 'scheduled');
});

test('a conversation keeps the longest answer and goes on', async t => {
  providers.script('write a book', { content: longest() });
  await conversations(t);
  await psql(`INSERT INTO agent_jobs.conversation_timers (session, operation, input, run, due, state) VALUES
    ('book','one','write a book','book_1',1,'scheduled'), ('book','two','and then','book_2',1,'scheduled')`);
  await until("SELECT string_agg(state || ' ' || octet_length(answer), ',' ORDER BY position) FROM agent_jobs.turns WHERE session='book'",
    'completed 131072,completed 18');
});

test('wrong model rates stop the job worker with the name of their variable', async () => {
  for (const rates of ['{"m":[3,15]}', '{"m":{"input":3,"output":15,"cached":1}}', '{"m":{"input":3,"output":2000000000}}']) {
    const env = { ...jobSettings(), JOB_MODEL_RATES: rates };
    const child = spawn(process.env.TEST_JOBS_BIN, [], { stdio: ['ignore', 'ignore', 'pipe'], env, timeout: 15000 });
    const exited = once(child, 'exit');
    let output = '';
    for await (const chunk of child.stderr) output += chunk;
    assert.equal((await exited)[0], 1, rates);
    assert.match(output, /JOB_MODEL_RATES/);
  }
});

for (const provider of ['anthropic','openrouter']) test('text stream of '+provider+' uses revised goal and commits only at its end', async t => {
  const target={provider,model:'test',max_tokens:128};
  t.after(()=>restart());
  const live='live_'+provider, unread='unread_'+provider;
  await restart([{alias:'text',tenants:['alpha_home'],primary:target,delegate:target,tools:[]}]);
  const start=await request(live,{goal:'before',route:'text'});
  const changed=await request(live,{action:'steer',receipt:'after',version:start.version});
  const open=(id,version)=>openStream(identities.alpha,id,version);
  const stream=await open(live,changed.version);
  assert.deepEqual((await stream.text()).trim().split('\n').map(JSON.parse),[{delta:'after'},{status:200}]);
  assert.equal((await request(live)).run.status.Completed,'after');

  // The reader leaves before the answer.
  const goal=HELD+unread;
  const left=await open(unread,(await request(unread,{goal,route:'text'})).version);
  await held.arrived(goal);
  await left.body.cancel();
  held.answer(goal,'saved');
  await eventually(async()=>(await request(unread)).run.status.Completed==='saved','the unread answer');
});

test('inbox accepts retries during inference and survives a restart', async () => {
  const row=await request('queued',{goal:'hold request'});
  const enqueue=(message_id,content,expected=202,app='alpha')=>request('queued',{
    app,action:'enqueue',receipt:JSON.stringify({message_id,content}),expected
  });
  const pending=request('queued',{action:'step',version:row.version});
  await Promise.race([arrived.promise,pending.then(()=>assert.fail('provider did not wait'))]);
  try {
    await enqueue('m1','first',404,'beta');
    const duplicates=await Promise.all([enqueue('m1','first'),enqueue('m1','first')]);
    assert.deepEqual(duplicates,[{position:0},{position:0}]);
    await enqueue('m1','changed',409);
    assert.equal((await enqueue('m2','second')).position,1);
  } finally {release.resolve();}
  let saved=await pending;
  await restart();
  for (const [i,text] of ['first','second'].entries()){
    saved=await request('queued',{action:'step',version:saved.version});
    assert.equal(saved.run.inbox_cursor,i+1);
    assert.equal(saved.run.messages.at(-1).content,text);
  }
  await request('queued',{action:'step',version:saved.version,expected:409});
});

// How many statements wait for a lock, those of `hold` included.
const waiting = async () => Number(await psql("SELECT count(*) FROM pg_stat_activity WHERE wait_event_type = 'Lock'"));

// Holds every insert into a table after PostgreSQL took the view of the data that it works with.
async function hold(t, table) {
  const sql = session(t);
  await sql(`CREATE FUNCTION hold() RETURNS trigger LANGUAGE plpgsql
    AS $$ BEGIN PERFORM pg_advisory_xact_lock(7); RETURN NEW; END $$`);
  await sql(`CREATE TRIGGER hold BEFORE INSERT ON ${table} FOR EACH ROW EXECUTE FUNCTION hold()`);
  await sql('SELECT pg_advisory_lock(7)');
  return async () => {
    await sql('SELECT pg_advisory_unlock(7)');
    await sql('DROP FUNCTION hold CASCADE');
  };
}

test('a create that overlaps a delete does not bring the run back', async t => {
  await request('overlapped', { goal: 'first' });
  const free = await hold(t, 'runs');
  const repeated = request('overlapped', { goal: 'first', expected: 410 });
  await eventually(waiting, 'the create');
  await request('overlapped', { method: 'DELETE', version: 0, expected: 204 });
  await free();
  await repeated;
  await request('overlapped', { expected: 404 });
});

test('a message that overlaps a delete leaves nothing behind', async t => {
  await request('messaged', { goal: 'first' });
  const free = await hold(t, 'run_inbox');
  const receipt = JSON.stringify({ message_id: 'm1', content: 'late' });
  // Its answer depends on which of both comes first.
  const queued = request('messaged', { action: 'enqueue', receipt }).catch(() => null);
  await eventually(waiting, 'the message');
  let deleted = false;
  const removal = request('messaged', { method: 'DELETE', version: 0, expected: 204 }).then(() => { deleted = true; });
  await eventually(async () => deleted || await waiting() > 1, 'the delete');
  await free();
  await Promise.all([queued, removal]);
  assert.equal(await psql("SELECT count(*) FROM run_inbox WHERE run_id = 'messaged'"), '0');
});

test('a tool writes nothing when its run was deleted in the meantime', async t => {
  const indexing = deferred(), indexed = deferred();
  providers.embed = () => { indexing.resolve(); return indexed.promise; };
  t.after(() => { providers.embed = undefined; });
  const waiting = await drive('unwanted', await request('unwanted', { goal: 'remember late' }));
  const { version } = await request('unwanted', { action: 'approve', version: waiting.version });
  const step = request('unwanted', { action: 'step', version, expected: 409 });
  await indexing.promise;
  await request('unwanted', { method: 'DELETE', version: version + 1, expected: 204 });
  indexed.resolve();
  await step;
  assert.equal(await psql("SELECT count(*) FROM intelligence_memory WHERE key = 'late'"), '0');
});

test('a run that ends while another host removes expired runs keeps its ID used', async t => {
  for (const id of ['over', 'ending']) await request(id, { goal: 'first' });
  await psql("UPDATE runs SET expires = 1 WHERE id = 'over'");
  const other = session(t);
  await other('BEGIN');
  await other("UPDATE runs SET state = NULL, expires = 9999999999 WHERE id = 'over'");
  await restart();
  await eventually(waiting, 'the removal');
  await psql("UPDATE runs SET expires = 1 WHERE id = 'ending'");
  await other('COMMIT');
  await eventually(async () => await waiting() === 0, 'the end of the removal');
  for (const id of ['over', 'ending']) await request(id, { goal: 'first', expected: 410 });
});

test('compose passes every variable that the guide lists', async () => {
  const guide = readFileSync('deploy/README.md', 'utf8').match(/## Configuration\n([^]*?)\n## /)[1];
  const listed = guide.split('\n').filter(line => line.startsWith('| `'))
    .flatMap(line => line.split('|')[1].match(/[A-Z][A-Z0-9_]+/g));
  assert.ok(listed.length > 10);
  const set = Object.fromEntries(listed.map(name => [name, 'set-' + name]));
  const service = async env => {
    const child = spawn('docker', ['compose', '-f', 'deploy/compose.yaml', 'config', '--format', 'json'], {
      stdio: ['ignore', 'pipe', 'inherit'], env: { PATH: process.env.PATH, HOME: process.env.HOME, ...env },
    });
    let output = '';
    for await (const chunk of child.stdout) output += chunk;
    return JSON.parse(output).services.native;
  };
  const given = (await service(set)).environment;
  // Compose owns the database and the address inside of the container.
  const own = ['DATABASE_URL', 'INTELLIGENCE_BIND'];
  assert.deepEqual(listed.filter(name => !own.includes(name) && given[name] !== set[name]), []);
  // The service refuses some empty values, so what is not set must stay away.
  const bare = (await service({ INTELLIGENCE_ENVIRONMENT: 'x', MODEL_ROUTES: 'x' })).environment;
  assert.deepEqual(Object.entries(bare).filter(([, value]) => value === ''), []);
  // Kubernetes passes a whole Secret, and nothing may shadow an entry of it.
  for (const [file, secret] of [['workload', 'intelligence-native'], ['jobs', 'intelligence-jobs'], ['conversations', 'intelligence-conversations']]) {
    const manifest = readFileSync('deploy/' + file + '.yaml', 'utf8');
    assert.match(manifest, new RegExp('envFrom:\\n +- secretRef:\\n +name: ' + secret + '\\n'));
    assert.doesNotMatch(manifest, /name: (ANTHROPIC|OPENROUTER|MODEL|DATABASE|INTELLIGENCE)_/);
  }
});

test('a start needs routes, the key of each named provider and HTTPS addresses', async () => {
  const start = async change => {
    // Nothing may reach the database, so an accepted start would fail there with another message.
    const env = { ...settings(), DATABASE_URL: 'postgres://127.0.0.1:1/none', ...change };
    const child = spawn(process.env.TEST_NATIVE_BIN, [], { stdio: ['ignore', 'ignore', 'pipe'], env, timeout: 15000 });
    let output = '';
    for await (const chunk of child.stderr) output += chunk;
    assert.notEqual(child.exitCode, 0);
    return output;
  };
  const unnamed = JSON.stringify([{ alias: 'default', tenants: ['*'], primary: { model: 'm', max_tokens: 1 }, delegate: { model: 'm', max_tokens: 1 } }]);
  for (const name of ['ANTHROPIC', 'OPENROUTER']) {
    const address = name + '_BASE_URL';
    for (const url of ['http://api.example.com', 'http://127.0.0.1:8080', 'http://localhost', 'https://user:hidden-5e@api.example.com',
      'https://user@api.example.com', 'https://api.example.com:99999', 'https://api.example.com/?key=hidden-5e', 'api.example.com']) {
      const output = await start({ [address]: url });
      assert.match(output, new RegExp(address + ' must be an HTTPS URL'), url);
      assert.doesNotMatch(output, /hidden-5e/);
    }
    assert.match(await start({ [name + '_API_KEY']: '' }), new RegExp(name + '_API_KEY is required'));
  }
  assert.match(await start({ MODEL_ROUTES: '' }), /MODEL_ROUTES is required/);
  assert.match(await start({ MODEL_ROUTES: unnamed }), /MODEL_ROUTES: Invalid model catalog/);
  const anthropic = JSON.stringify(providerRoutes.filter(route => route.alias === 'anthropic'));
  const alone = { MODEL_ROUTES: anthropic, OPENROUTER_API_KEY: '', INTELLIGENCE_EMBEDDING_MODEL: '' };
  assert.match(await start({ ...alone, INTELLIGENCE_EMBEDDING_MODEL: 'test' }), /OPENROUTER_API_KEY is required/);
  for (const accepted of [{}, alone]) assert.doesNotMatch(await start(accepted), /required|HTTPS|catalog/);
});
