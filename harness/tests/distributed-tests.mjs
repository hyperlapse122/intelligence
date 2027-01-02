// Containers of the conversation worker on one database. test-distributed.sh prepares both.
import assert from 'node:assert/strict';
import { execFile } from 'node:child_process';
import { test } from 'node:test';
import { setTimeout as delay } from 'node:timers/promises';
import { promisify } from 'node:util';

const { TEST_NAME: name, TEST_IMAGE: image } = process.env;
const docker = async (...args) => (await promisify(execFile)('docker', args)).stdout.trim();
const query = sql => docker('exec', name + '-db', 'psql', '-U', 'postgres', '-tAc', sql);
const running = async worker => await docker('inspect', '-f', '{{.State.Running}}', worker) === 'true';

async function start(worker) {
  const env = {
    JOB_DATABASE_URL: 'postgres://postgres:fixture@db/postgres', JOB_ENDPOINT: 'http://127.0.0.1:8080',
    JOB_APP: 'notes', JOB_ENVIRONMENT: 'test', JOB_SPACE: 'home', JOB_KEY_ID: 'k1', JOB_KEY: 'A'.repeat(43),
    JOB_SEAL: 'A'.repeat(43),
    JOB_DAILY_MICROS: '1000', JOB_CALL_MICROS: '10', JOB_MODE: 'conversations',
  };
  await docker('run', '-d', '--name', worker, '--network', name, '--read-only', '--cap-drop', 'ALL',
    ...Object.entries(env).flatMap(([key, value]) => ['-e', key + '=' + value]), image);
}

async function ready(worker, deadline, done) {
  while (!await done()) {
    if (Date.now() > deadline || !await running(worker)) {
      assert.fail(worker + ' did not become ready\n' + await docker('logs', worker));
    }
    await delay(100);
  }
}

const owners = "SELECT string_agg(endpoint, ' ') FROM agent_jobs.conversation_owner";

test('a read-only worker without capabilities creates its own schema', async () => {
  assert.equal(await query("SELECT to_regnamespace('agent_jobs') IS NULL"), 't');
  const worker = name + '-owner';
  await start(worker);
  await ready(worker, Date.now() + 30000, async () =>
    await query("SELECT to_regclass('agent_jobs.conversation_owner') IS NOT NULL") === 't' &&
    await query(owners) === 'http://127.0.0.1:8080');
  const limits = '{{.HostConfig.ReadonlyRootfs}} {{.HostConfig.CapDrop}}';
  assert.equal(await docker('inspect', '-f', limits, worker), 'true [ALL]');
});

test('a killed worker is replaced within 30 seconds and one owner remains', async () => {
  const worker = name + '-replacement';
  const scanning = async () => await query(
    "SELECT count(*) > 0 FROM pg_stat_activity WHERE query LIKE '%FROM \"turns\"%' AND pid <> pg_backend_pid()") === 't';
  const deadline = Date.now() + 30000;
  await docker('kill', name + '-owner');
  while (await scanning()) assert.ok(Date.now() < deadline, 'the killed worker is still connected');
  await start(worker);
  await ready(worker, deadline, scanning);
  assert.equal(await query(owners), 'http://127.0.0.1:8080');
  await docker('stop', '-t', '15', worker);
});
