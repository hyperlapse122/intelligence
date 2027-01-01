import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { createServer } from 'node:http';
import { createInterface } from 'node:readline';
import { after, before, test } from 'node:test';
import { setTimeout as delay } from 'node:timers/promises';

const calls = [];
function deferred() {
  let resolve;
  const promise = new Promise(done => { resolve = done; });
  return {promise, resolve};
}
const arrived = deferred(), release = deferred();
function tool(name, args, id = name) {
  return { id, type: 'function', function: { name, arguments: JSON.stringify(args) } };
}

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
  if (['remember', 'question'].includes(goal)) return { content: messages.at(-1).content };
  return { content: 'answer to ' + goal };
}

const provider = createServer(async (req, res) => {
  let body = '';
  req.setEncoding('utf8');
  for await (const chunk of req) body += chunk;
  const data = JSON.parse(body);
  if (req.url.endsWith('/embeddings')) {
    return res.end(JSON.stringify({ data: [{ embedding: [0.1, 0.8] }] }));
  }
  const { model, messages, max_tokens } = data;
  const goal = (messages[1] ?? messages[0]).content;
  if(goal==="hold request"){arrived.resolve();await release.promise;}
  if(data.stream) return res.end("data: "+JSON.stringify({choices:[{delta:{content:goal},finish_reason:"stop"}]})+"\n\ndata: [DONE]\n\n");
  calls.push([model, max_tokens ?? data.max_completion_tokens, 'tools' in data, data.reasoning_effort]);
  if (goal === 'fallback' && model === 'test') return res.writeHead(503).end();
  res.end(JSON.stringify({
    model, choices: [{ message: reply(goal, messages) }], usage: { total_tokens: 5 },
  }));
});

let native, endpoint;
async function stop() {
  if (native && native.exitCode === null && native.signalCode === null) {
    const exited = once(native, 'exit');
    native.kill();
    await exited;
  }
}

async function restart(routes) {
  await stop();
  const socket = createServer().listen(0, '127.0.0.1');
  await once(socket, 'listening');
  const bind = '127.0.0.1:' + socket.address().port;
  socket.close();
  await once(socket, 'close');
  endpoint = 'http://' + bind;
  native = spawn(process.env.TEST_NATIVE_BIN, [], {
    stdio: 'inherit',
    env: {
      INTELLIGENCE_BIND: bind, DATABASE_URL: process.env.TEST_DATABASE_URL,
      OPENAI_BASE_URL: 'http://127.0.0.1:' + provider.address().port + '/v1',
      OPENAI_MODEL: 'test', OPENAI_FALLBACK_MODEL: 'backup',
      OPENAI_EMBEDDING_MODEL: 'test', OPENAI_API_KEY: '',
      INTELLIGENCE_TENANT_TOKENS: JSON.stringify({ a: 'a'.repeat(32), b: 'b'.repeat(32) }),
      MODEL_ROUTES: JSON.stringify(routes),
    },
  });
  await once(native, 'spawn');
  const deadline = Date.now() + 15000;
  while (native.exitCode === null && native.signalCode === null && Date.now() < deadline) {
    const response = await fetch(endpoint + '/readyz', { signal: AbortSignal.timeout(1000) }).catch(() => null);
    if (response?.ok) return;
    await delay(50);
  }
  assert.fail('Native service did not become ready');
}

before(async () => {
  provider.listen(0, '127.0.0.1');
  await once(provider, 'listening');
  await restart();
});
after(async () => {
  provider.close();
  await stop();
});

async function request(id, {
  tenant = 'a', space, goal, route = 'default', action, version, receipt,
  expected = goal ? 201 : 200,
} = {}) {
  const headers = { Authorization: 'Bearer ' + tenant.repeat(32) };
  if (space) headers['X-Intelligence-Space'] = space;
  if (goal) headers['Content-Type'] = 'application/json';
  if (action) headers['If-Match'] = '"' + version + '"';
  const path = '/runs/' + id + (action ? '/' + action : '');
  const response = await fetch(endpoint + path, {
    method: action || goal ? 'POST' : 'GET', headers,
    body: goal ? JSON.stringify({ goal, route }) : receipt,
    signal: AbortSignal.timeout(10000), redirect: 'error',
  });
  const body = await response.text();
  assert.equal(response.status, expected, path + ' ' + body);
  if (response.ok) return JSON.parse(body);
}

async function drive(id, view) {
  for (let i = 0; view.run.status === 'Ready'; i++) {
    assert.ok(i < 12, 'Run did not settle');
    view = await request(id, { action: 'step', version: view.version });
  }
  return view;
}

test('wrong workspace is rejected before creation', async () => {
  await request('wrong', { tenant: 'b', space: 'a', goal: 'must not be saved', expected: 403 });
  const fresh = await request('wrong', { tenant: 'b', goal: 'fresh' });
  assert.equal(fresh.run.status, 'Ready');
});

test('tenants can independently own and cancel the same run ID', async () => {
  const mine = await request('shared', { goal: 'personal' });
  const cancel = { tenant: 'b', action: 'cancel' };
  await request('shared', { ...cancel, version: mine.version, expected: 404 });
  const theirs = await request('shared', { tenant: 'b', goal: 'separate' });
  await request('shared', { ...cancel, version: theirs.version });
  assert.deepEqual(await request('shared'), mine);
  const other = await request('shared', { tenant: 'b' });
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
  await request(id, { tenant: 'b', expected: 404 });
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
  assert.deepEqual(run.messages, [...view.run.messages.slice(0, 2), ...view.run.messages.slice(-2)]);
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

test('locked runs reject concurrent steps and remain readable after rollback', async t => {
  const id = 'row_lock';
  const view = await request(id, {goal: 'hold'});
  const sql = session(t);
  await sql("BEGIN; SELECT version FROM intelligence_runs WHERE tenant='a' AND id='row_lock' FOR UPDATE");
  await request(id, {action:'cancel', version:view.version, expected:409});
  assert.deepEqual(await request(id),view);
  await sql('ROLLBACK');
  const result = await request(id, {action:'cancel', version:view.version});
  assert.equal(result.run.status,'Cancelled');
});

test('memory and artifact reads remain scoped even with identical keys and mixed vector sizes', async t => {
  const sql = session(t);
  await sql(`INSERT INTO intelligence_memory VALUES
    ('a','scope','"owner-only"','test','[1,1]'),
    ('b','scope','"private-b"','test','[1,1]'),
    ('b','foreign-size','"wrong-size"','test','[1,1,1]'),
    ('b','foreign-model','"wrong-model"','other','[1,1]');
    INSERT INTO intelligence_artifacts VALUES
    ('a','scope','"owner-only"',NULL),('b','scope','"private-b"',NULL)`);
  const id='scoped';
  let view=await request(id,{goal:'scoped reads',tenant:'b'});
  for (let i=0; i<5 && view.run.status==='Ready'; i++) {
    view=await request(id,{tenant:'b',action:'step',version:view.version});
  }
  assert.equal(view.run.status.Completed,'answer to scoped reads');
  const outputs=view.run.messages.filter(m=>m.role==='tool').map(m=>JSON.parse(m.content));
  assert.deepEqual(outputs,[{found:true,value:'private-b'},{found:true,value:'private-b'},
    {matches:[{key:'scope',value:'private-b'}]}]);
});

test('route permissions and model limits apply to delegation and revocation', async () => {
  const entry = {
    alias: 'review', tenants: ['a'], tools: ['delegate'],
    primary: { model: 'primary', max_tokens: 512, reasoning_effort: 'high' },
    delegate: { model: 'helper', max_tokens: 128, reasoning_effort: 'low' },
  };
  await restart([entry]);
  calls.length = 0;
  const options = { goal: 'route test', route: 'review' };
  await request('route', { ...options, tenant: 'b', expected: 403 });
  await drive('route', await request('route', options));
  assert.deepEqual(calls, [['primary', 512, true, 'high'], ['helper', 128, false, 'low'], ['primary', 512, true, 'high']]);
  const view = await request('revoked', { goal: 'remember', route: 'review' });
  entry.primary.reasoning_effort = 'medium';
  await restart([entry]);
  await request('revoked', { action: 'step', version: view.version, expected: 403 });
  assert.equal(calls.length, 3);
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

const place = `
WITH heads AS (
    SELECT t.id FROM timers t
    WHERE t.state='scheduled' AND t.due <= statement_timestamp()
      AND NOT EXISTS (
          SELECT 1 FROM timers earlier
          WHERE earlier.session=t.session AND earlier.state='scheduled'
          AND (earlier.due,earlier.id)<(t.due,t.id))
    ORDER BY t.due,t.id LIMIT 100 FOR UPDATE OF t SKIP LOCKED
), placed AS (
    UPDATE timers SET state='placed' FROM heads
    WHERE timers.id=heads.id RETURNING timers.id,timers.session
)
INSERT INTO turns(timer,session) SELECT id,session FROM placed RETURNING timer
`;

test('a locked timer blocks its session only and rollback allows replay', async t => {
  const a = session(t);
  const b = session(t);
  const settings = "SET statement_timeout='3s'; SET search_path TO timer_test";
  await a(`CREATE SCHEMA timer_test; ${settings};
    CREATE TABLE timers(id bigint PRIMARY KEY, session text, due timestamptz,
                        state text DEFAULT 'scheduled');
    CREATE TABLE turns(timer bigint PRIMARY KEY, session text);
    INSERT INTO timers(id,session,due) VALUES
      (1,'a',now()),(2,'a',now()),(3,'b',now()),(4,'c',now()+interval '1 day')`);
  await b(settings);
  assert.deepEqual(await a('BEGIN; SELECT id FROM timers WHERE id=1 FOR UPDATE'), ['1']);
  assert.deepEqual(await b(place), ['3']);
  await a('ROLLBACK');
  assert.deepEqual(await a('BEGIN; ' + place), ['1']);
  assert.deepEqual(await b(place), []);
  await a('ROLLBACK');
  assert.deepEqual(await b(place), ['1']);
  assert.deepEqual(await a(place), ['2']);
  assert.deepEqual(await b(place), []);
  assert.deepEqual(await b('SELECT count(*) FROM turns'), ['3']);
});

test('text stream uses revised goal and commits only after DONE', async () => {
  const target={model:'test',max_tokens:128};
  await restart([{alias:'text',tenants:['a'],primary:target,delegate:target,tools:[]}]);
  const start=await request('live',{goal:'before',route:'text'});
  const changed=await request('live',{action:'steer',receipt:'after',version:start.version});
  const stream=await fetch(endpoint+'/runs/live/step',{method:'POST',headers:{
    Authorization:'Bearer '+'a'.repeat(32),Accept:'application/x-ndjson','If-Match':'"'+changed.version+'"'
  },signal:AbortSignal.timeout(10000)});
  assert.deepEqual((await stream.text()).trim().split('\n').map(JSON.parse),[{delta:'after'},{status:200}]);
  assert.equal((await request('live')).run.status.Completed,'after');
});

test('inbox accepts retries during inference and survives a restart', async () => {
  await restart();
  const row=await request('queued',{goal:'hold request'});
  const enqueue=(message_id,content,expected=202,tenant='a')=>request('queued',{
    tenant,action:'enqueue',receipt:JSON.stringify({message_id,content}),expected
  });
  const pending=request('queued',{action:'step',version:row.version});
  await Promise.race([arrived.promise,pending.then(()=>assert.fail('provider did not wait'))]);
  try {
    await enqueue('m1','first',404,'b');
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
