// The probe and the harness as native servers, with PostgreSQL and Entra ID.
//   HARNESS_NATIVE      the built harness server
//   APP_SERVER          the built example `same_ids` of the probe server
//   POSTGRES_CONTAINER  the name of the PostgreSQL container
import { execFileSync, spawn } from 'node:child_process';
import { once } from 'node:events';
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { createServer } from 'node:http';
import { createServer as createSecureServer } from 'node:https';
import { connect } from 'node:net';
import { tmpdir } from 'node:os';
import { resolve } from 'node:path';
import { after } from 'node:test';
import { setTimeout as delay } from 'node:timers/promises';
import { probeTests } from './flow.mjs';
import { createIssuer, createModel, register, ROUTES, SCOPE, settings, TENANT } from './world.mjs';

const container = process.env.POSTGRES_CONTAINER ?? 'probe-test-' + process.pid;
const docker = (...command) => execFileSync('docker', command, { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] });
const tls = mkdtempSync(tmpdir() + '/probe-native-');
const children = [], servers = [];
function clean() {
  for (const server of servers) server.close();
  for (const child of children) child.kill();
  docker('rm', '-f', container);
  rmSync(tls, { recursive: true, force: true });
}
after(clean);
// A failure before the first test ends the process without `after`.
process.on('uncaughtExceptionMonitor', clean);

/** Listens on a port that the system picks. */
async function listen(server) {
  await once(server.listen(0, '127.0.0.1'), 'listening');
  return server.address().port;
}
/** A free port for a server that must know its own. */
async function free() {
  const server = createServer();
  const port = await listen(server);
  await once(server.close(), 'close');
  return port;
}

async function until(what, ready) {
  const deadline = Date.now() + 30_000;
  while (!await ready()) {
    if (Date.now() > deadline) throw new Error(what + ' is not ready');
    await delay(50);
  }
}
docker('run', '-d', '--name', container, '-e', 'POSTGRES_HOST_AUTH_METHOD=trust', '--tmpfs', '/var/lib/postgresql', '-p', '127.0.0.1::5432', 'pgvector/pgvector:0.8.1-pg18');
const database = docker('port', container, '5432').trim().split(':').at(-1);
// The servers talk to the issuer and to models over HTTPS only, so this run has an authority of its own.
docker('exec', container, 'bash', '-ceu', `
  mkdir /tmp/tls
  cd /tmp/tls
  new="openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -days 2"
  $new -subj "/CN=test authority" -keyout ca.key -out ca.pem -addext keyUsage=critical,keyCertSign
  $new -subj "/CN=test server" -keyout server.key -out server.pem -CA ca.pem -CAkey ca.key \
    -addext subjectAltName=IP:127.0.0.1,DNS:login.microsoftonline.com -addext basicConstraints=critical,CA:FALSE
  chmod a+r server.key`);
docker('cp', '-q', container + ':/tmp/tls/.', tls);
// Over TCP, because the first server of a new container listens on its socket only.
await until('PostgreSQL', () => {
  try {
    return docker('exec', container, 'pg_isready', '-h', '127.0.0.1', '-U', 'postgres');
  } catch {
    return false;
  }
});
const psql = (name, sql) => docker('exec', container, 'psql', '-h', '127.0.0.1', '-U', 'postgres', '-v', 'ON_ERROR_STOP=1', '-qc', sql, name);

const issuer = await createIssuer(), model = createModel();
const world = createSecureServer({ key: readFileSync(tls + '/server.key'), cert: readFileSync(tls + '/server.pem') }, async (request, response) => {
  let body = '';
  for await (const chunk of request) body += chunk;
  const fromModel = request.url === '/openrouter/chat/completions';
  try {
    const { status, body: answer } = fromModel ? model.answer(JSON.parse(body))
      : { status: 200, body: await issuer.answer('https://' + request.headers.host + request.url, body) };
    response.writeHead(status, { 'content-type': 'application/json' }).end(JSON.stringify(answer));
  } catch (error) {
    console.error(error);
    response.destroy();
  }
});
// Stands between the probe and the internet, and knows one address.
const internet = createServer().on('connect', (request, socket, head) => {
  if (request.url !== 'login.microsoftonline.com:443') return socket.end('HTTP/1.1 403 Forbidden\r\n\r\n');
  const there = connect(outside, '127.0.0.1', () => {
    socket.write('HTTP/1.1 200 OK\r\n\r\n');
    there.write(head);
    there.pipe(socket).pipe(there);
  });
  for (const side of [there, socket]) side.on('error', () => { there.destroy(); socket.destroy(); });
});
servers.push(world, internet);
const [outside, proxy, harness] = [await listen(world), await listen(internet), await free()];

function start(program, command, env) {
  const child = spawn(program, command, { stdio: ['ignore', 'inherit', 'inherit'], env: { PATH: process.env.PATH, ...env } });
  children.push(child);
  return child;
}
const answers = port => fetch(`http://127.0.0.1:${port}/readyz`).then(() => true, () => false);
const url = name => `postgres://postgres@127.0.0.1:${database}/${name}`;
const trust = { SSL_CERT_FILE: tls + '/ca.pem' };

psql('postgres', 'CREATE DATABASE harness');
psql('harness', 'CREATE EXTENSION vector');
start(resolve(process.env.HARNESS_NATIVE), [], {
  ...trust, DATABASE_URL: url('harness'), INTELLIGENCE_BIND: '127.0.0.1:' + harness, INTELLIGENCE_ENVIRONMENT: 'test',
  MODEL_ROUTES: ROUTES, OPENROUTER_BASE_URL: `https://127.0.0.1:${outside}/openrouter`, OPENROUTER_API_KEY: 'mock-key',
});
await until('the harness', () => fetch(`http://127.0.0.1:${harness}/readyz`).then(answer => answer.ok, () => false));
const registered = { one: await register('probe-one'), two: await register('probe-two') };
for (const { sql } of Object.values(registered)) psql('harness', sql.join(';'));

const server = resolve(process.env.APP_SERVER);
const schema = execFileSync(server, ['schema', 'postgres'], { encoding: 'utf8' });
const values = {
  one: settings('probe-one', registered.one.secret),
  two: settings('probe-two', registered.two.secret),
  liar: settings('probe-one', registered.two.secret),
};
const environment = (name, own, port) => ({
  ...trust, ...own, DATABASE_URL: url(name), BIND: '127.0.0.1:' + port, HARNESS_URL: 'http://127.0.0.1:' + harness,
  HTTPS_PROXY: 'http://127.0.0.1:' + proxy, ENTRA_TENANT: TENANT, ENTRA_SCOPE: SCOPE,
  ENTRA_API: own.ORIGIN + '/api', ENTRA_WEB: own.ORIGIN + '/web', ENTRA_SECRET: 'mock-secret',
});
const copies = {};
for (const [name, own] of Object.entries(values)) {
  const [api, web] = [await free(), await free()];
  psql('postgres', 'CREATE DATABASE ' + name);
  psql(name, schema);
  start(server, [], environment(name, own, api));
  start(process.execPath, ['server.mjs'], { API_URL: 'http://127.0.0.1:' + api, HOST: '127.0.0.1', PORT: web });
  const send = port => (path, init) => fetch(`http://127.0.0.1:${port}${path}`, { redirect: 'manual', ...init });
  copies[name] = { name, origin: own.ORIGIN, web: send(web), api: send(api) };
  await until(name, async () => await answers(api) && await answers(web));
}

probeTests({
  name: 'native', model, issuer, copies,
  // A visitor can claim any address, and the ingress adds the real one.
  from: address => ({ 'x-forwarded-for': `203.0.113.${crypto.getRandomValues(new Uint8Array(1))}, ${address}` }),
  token: (copy, subject) => issuer.entraApi(copy.origin + '/api', subject),
  async opensForeignDatabase() {
    // The key of `two` on the database of `one`.
    const port = await free(), child = start(server, [], environment('one', values.two, port));
    await until('the port', async () => child.exitCode !== null || await answers(port));
    return child.exitCode === null;
  },
  dump: () => Object.fromEntries(['harness', ...Object.keys(values)].map(name => {
    const text = docker('exec', container, 'pg_dump', '-h', '127.0.0.1', '-U', 'postgres', '--data-only', name);
    return [name, text.replace(/\\x([0-9a-f]+)/g, (_, bytes) => Buffer.from(bytes, 'hex'))];
  })),
});
