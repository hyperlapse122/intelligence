// The probe and the harness in one local Workers runtime, with D1 and Cloudflare Access.
//   HARNESS_WORKER      the folder with the built harness Worker
//   HARNESS_MIGRATIONS  the folder with its D1 migrations
//   APP_SERVER          the native example, which prints the schema
import { Miniflare, Response } from 'miniflare';
import { execFileSync } from 'node:child_process';
import { mkdtempSync, readdirSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { resolve } from 'node:path';
import { after } from 'node:test';
import { probeTests } from './flow.mjs';
import { createIssuer, createModel, register, ROUTES, settings, TEAM } from './world.mjs';

const flags = { compatibilityDate: '2026-12-17', compatibilityFlags: ['nodejs_compat'] };
const text = values => Object.fromEntries(Object.entries(values).map(([name, value]) => [name, { type: 'text', value }]));
function manifest(folder, more = {}) {
  const root = resolve(folder);
  const files = readdirSync(root, { recursive: true }).filter(name => /\.(js|wasm)$/.test(name));
  const modules = files.map(name => [name, { type: name.endsWith('.wasm') ? 'wasm' : 'esm', contents: readFileSync(resolve(root, name)) }]);
  return { mainModule: 'index.js', modulesRoot: root, modules: Object.fromEntries(modules), ...more };
}
// The first id that the Worker draws is that of the first person. It is the same in every copy.
const sameIds = `
  const draw = crypto.getRandomValues.bind(crypto);
  let drawn = false;
  crypto.getRandomValues = out => {
    if (out.length !== 16 || drawn) return draw(out);
    drawn = true;
    return out.fill(7);
  };
  export * from './index.js';
  export { default } from './index.js';`;

const issuer = await createIssuer(), model = createModel();
async function outside(request) {
  try {
    if (!request.url.startsWith('https://gateway.ai.cloudflare.com/')) return Response.json(await issuer.answer(request.url));
    const { status, body } = model.answer(await request.json());
    return Response.json(body, { status });
  } catch (error) {
    // The Worker sees only a failed request.
    console.error(error);
    throw error;
  }
}
const dev = { outboundService: { type: 'fetcher', handler: outside } };

const registered = { one: await register('probe-one'), two: await register('probe-two') };
const values = {
  one: settings('probe-one', registered.one.secret),
  two: settings('probe-two', registered.two.secret),
  liar: settings('probe-one', registered.two.secret),
};
const probe = manifest('../crates/worker/build');
probe.modules['same-ids.js'] = { type: 'esm', contents: sameIds };
const page = manifest('.cloudflare/output/v1/workers/default/bundle');
const copy = (name, own, database = name) => [
  { dev, config: { ...flags, name: 'api-' + name, manifest: { ...probe, mainModule: 'same-ids.js' }, env: {
    ...text({ ...own, HARNESS_URL: 'https://harness', ACCESS_TEAM: TEAM, ACCESS_WEB: name + '-web', ACCESS_API: name + '-api' }),
    DB: { type: 'd1', name: database, id: database }, HARNESS: { type: 'worker', worker: 'harness' },
  } } },
  { config: { ...flags, name: 'web-' + name, manifest: page, env: { API: { type: 'worker', worker: 'api-' + name } } } },
];
// The entry of the local runtime refuses an Origin other than its own, so a Worker behind it sets ours.
const door = `export default { fetch(request, env) {
  const headers = new Headers(request.headers), origin = headers.get('x-origin');
  if (origin) headers.set('origin', origin);
  return env[headers.get('x-to')].fetch(new Request(request, { headers, redirect: 'manual' }));
} }`;
const names = [...Object.keys(values), 'foreign'].flatMap(name => ['api-' + name, 'web-' + name]);
const storage = mkdtempSync(tmpdir() + '/probe-workers-');
const mf = new Miniflare({
  resourcePersistencePath: storage,
  workers: [
    { config: { ...flags, name: 'door', manifest: { mainModule: 'index.js', modulesRoot: '/', modules: { 'index.js': { type: 'esm', contents: door } } },
      env: Object.fromEntries(names.map(name => [name, { type: 'worker', worker: name }])) } },
    ...Object.entries(values).flatMap(([name, own]) => copy(name, own)),
    ...copy('foreign', values.two, 'one'),
    { dev, config: { ...flags, name: 'harness', manifest: manifest(process.env.HARNESS_WORKER),
      env: { ...text({ AI_GATEWAY_ID: 'intelligence', AI_GATEWAY_TOKEN: 'gateway-token', CLOUDFLARE_ACCOUNT_ID: '0'.repeat(32),
        INTELLIGENCE_ENVIRONMENT: 'test', MODEL_ROUTES: ROUTES }),
      STATE: { type: 'd1', name: 'state', id: 'state' }, ARTIFACTS: { type: 'r2', name: 'artifacts' } },
      exports: { RunDriver: { type: 'durable-object', storage: 'sqlite' }, ConversationTimer: { type: 'durable-object', storage: 'sqlite' } } } },
  ],
});
after(async () => {
  await mf.dispose();
  rmSync(storage, { recursive: true });
});

const databases = { harness: await mf.getD1Database('STATE', 'harness') };
for (const name in values) databases[name] = await mf.getD1Database('DB', 'api-' + name);
async function run(database, sql) {
  for (const statement of sql.split(/;\s*(?:\n|$)/).filter(part => part.trim())) await database.prepare(statement).run();
}
for (const file of readdirSync(process.env.HARNESS_MIGRATIONS).sort()) {
  await run(databases.harness, readFileSync(resolve(process.env.HARNESS_MIGRATIONS, file), 'utf8'));
}
for (const { sql } of Object.values(registered)) await run(databases.harness, sql.join(';\n'));
const schema = execFileSync(resolve(process.env.APP_SERVER), ['schema', 'd1'], { encoding: 'utf8' });
for (const name in values) await run(databases[name], schema);

function send(worker, origin) {
  return (path, { headers: { origin: from, ...headers } = {}, ...init } = {}) =>
    mf.dispatchFetch(origin + path, { redirect: 'manual', ...init, headers: { ...headers, 'x-to': worker, ...(from && { 'x-origin': from }) } });
}
const copies = {};
for (const [name, { ORIGIN: origin }] of Object.entries(values)) {
  copies[name] = { name, origin, web: send('web-' + name, origin), api: send('api-' + name, origin) };
}
probeTests({
  name: 'Workers', model, copies,
  from: address => ({ 'cf-connecting-ip': address }),
  assertion: (copy, subject) => issuer.access(copy.name + '-web', subject),
  token: (copy, subject) => issuer.access(copy.name + '-api', subject),
  async opensForeignDatabase() {
    const answer = await send('api-foreign', values.two.ORIGIN)('/v1/note');
    return answer.status < 500;
  },
  async dump() {
    const dump = {};
    // D1 keeps bytes as base64, so each text counts as it is and decoded.
    const readable = (_, value) => typeof value === 'string' ? value + ' ' + Buffer.from(value, 'base64') : value;
    for (const [name, database] of Object.entries(databases)) {
      const { results } = await database.prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE '\\_%' ESCAPE '\\'").all();
      const tables = await database.batch(results.map(table => database.prepare(`SELECT * FROM "${table.name}"`)));
      dump[name] = JSON.stringify(tables.map(table => table.results), readable);
    }
    return dump;
  },
});
