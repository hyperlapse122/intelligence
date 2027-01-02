// What both hosts must do with a stored run. Each host runs the whole list.
import assert from 'node:assert/strict';
import { before, test } from 'node:test';
import { setTimeout as delay } from 'node:timers/promises';
import { HELD, until } from './model.mjs';
import { authorization, createKey, registration, runKey } from './sign.mjs';

/**
 * `host.send(path, init)` performs one HTTP request, `host.sql(text)` runs statements and
 * `host.value(sql)` reads one value in the database of the host. `host.dump()` returns everything
 * that the host stored, `host.logs()` what it printed and `host.model` is the model it calls.
 * `host.restart()` kills the process without a warning and starts it on the same data.
 * `host.expire()` does the periodic removal of abandoned runs.
 */
export function sealedRunTests(host) {
  // A call to the held model that should not happen must fail the test, not stop it.
  const check = (title, run) => test(title + ' (' + host.name + ')', { timeout: 60000 }, run);
  const { model } = host;
  let writer, reader;

  async function app(id, space = 'desk') {
    const { secret, publicKey, seal } = await createKey();
    const routes = ['default'];
    await host.sql(registration(id, 'k1', publicKey, routes));
    return { app: id, environment: host.environment, space, routes, keyId: 'k1', secret, seal };
  }
  async function send(who, id, { method = 'GET', action, version, body, key, signal } = {}) {
    const path = '/runs/' + id + (action ? '/' + action : '');
    const headers = { Authorization: await authorization(who, { method, path, version, body }) };
    const seal = key === undefined ? await runKey(who, id) : key;
    if (seal !== null) headers['X-Intelligence-Seal'] = seal;
    if (version !== undefined) headers['If-Match'] = '"' + version + '"';
    if (body) headers['Content-Type'] = 'application/json';
    const response = await host.send(path, { method, headers, body, signal });
    const text = await response.text();
    return { status: response.status, value: text && response.ok ? JSON.parse(text) : null };
  }
  const create = (who, id, goal = HELD + id, more) =>
    send(who, id, { method: 'POST', body: JSON.stringify({ goal, route: 'default' }), ...more });
  const act = (who, id, action, version, more) => send(who, id, { method: 'POST', action, version, ...more });
  const remove = (who, id, version, more) => send(who, id, { method: 'DELETE', version, ...more });
  async function start(who, id, goal) {
    const created = await create(who, id, goal);
    assert.equal(created.status, 201);
    return created.value;
  }
  async function view(who, id) {
    const read = await send(who, id);
    assert.equal(read.status, 200);
    return read.value;
  }
  const only = id => `tenant='writer_desk' AND id='${id}'`;
  const inbox = id => `run_inbox WHERE tenant='writer_desk' AND run_id='${id}'`;
  async function queue(who, id, message, more) {
    const body = JSON.stringify({ message_id: message, content: 'message ' + message });
    assert.equal((await act(who, id, 'enqueue', undefined, { body, ...more })).status, 202);
  }
  // As if the time that a step may take had passed.
  const lapse = id => host.sql(`UPDATE runs SET lease_until=1 WHERE ${only(id)}`);

  before(async () => {
    writer = await app('writer');
    reader = await app('reader');
  });

  check('a model call whose host was killed shows as unknown and only a retry repeats it', async () => {
    const goal = HELD + 'killed';
    await start(writer, 'killed');
    const step = act(writer, 'killed', 'step', 0).catch(() => null);
    await model.arrived(goal);
    await host.restart();
    await step;
    const running = await view(writer, 'killed');
    assert.equal(running.run.status, 'Running');
    for (const action of ['step', 'retry', 'cancel']) {
      assert.equal((await act(writer, 'killed', action, running.version)).status, 409);
    }
    await lapse('killed');
    const unknown = await view(writer, 'killed');
    assert.equal(unknown.run.status, 'Unknown');
    assert.equal(unknown.run.unmetered_requests, 1);
    assert.equal((await act(writer, 'killed', 'step', unknown.version)).status, 409);
    assert.equal(model.count(goal), 1);
    model.answer(goal, 'second answer');
    const retried = await act(writer, 'killed', 'retry', unknown.version);
    const done = await act(writer, 'killed', 'step', retried.value.version);
    assert.equal(done.value.run.status.Completed, 'second answer');
    assert.equal(model.count(goal), 2);
  });

  check('an answer that the app did not save survives a killed host without a second call', async () => {
    const goal = HELD + 'unsaved';
    await start(writer, 'unsaved');
    model.answer(goal, 'kept');
    const done = await act(writer, 'unsaved', 'step', 0);
    await host.restart();
    assert.deepEqual(await view(writer, 'unsaved'), done.value);
    assert.equal(done.value.run.status.Completed, 'kept');
    assert.equal((await act(writer, 'unsaved', 'step', 0)).status, 412);
    assert.equal(model.count(goal), 1);
  });

  check('a run can be deleted after its host was killed and its ID stays used', async () => {
    await start(writer, 'removed');
    model.answer(HELD + 'removed', 'saved by the app');
    const { version } = (await act(writer, 'removed', 'step', 0)).value;
    await host.restart();
    assert.equal((await remove(writer, 'removed', version - 1)).status, 412);
    assert.equal((await remove(writer, 'removed')).status, 428);
    assert.equal((await remove(writer, 'removed', version)).status, 204);
    assert.equal((await send(writer, 'removed')).status, 404);
    assert.equal((await remove(writer, 'removed', version)).status, 404);
    assert.equal((await create(writer, 'removed')).status, 410);
  });

  check('fourteen steps wait for the model at once while the host serves other requests', async () => {
    const ids = Array.from({ length: 14 }, (_, index) => 'parallel' + index);
    await Promise.all(ids.map(id => start(writer, id)));
    const steps = ids.map(id => act(writer, id, 'step', 0));
    await Promise.all(ids.map(id => model.arrived(HELD + id)));
    await start(writer, 'meanwhile');
    for (const id of ids) assert.equal((await view(writer, id)).run.status, 'Running');
    assert.equal((await act(writer, ids[0], 'step', 0)).status, 409);
    for (const id of ids) model.answer(HELD + id, 'answer ' + id);
    for (const [index, step] of (await Promise.all(steps)).entries()) {
      assert.equal(step.value.run.status.Completed, 'answer ' + ids[index]);
      assert.equal(model.count(HELD + ids[index]), 1);
    }
  });

  check('one of several concurrent steps calls the model and the others are refused at once', async () => {
    const goal = HELD + 'contended';
    await start(writer, 'contended');
    const steps = Array.from({ length: 6 }, () => act(writer, 'contended', 'step', 0));
    const refused = [];
    for (const step of steps) step.then(({ status }) => { if (status !== 200) refused.push(status); });
    await until(() => refused.length === 5, 'five refusals');
    assert.deepEqual(refused, [409, 409, 409, 409, 409]);
    await model.arrived(goal);
    model.answer(goal, 'once');
    const answers = (await Promise.all(steps)).filter(({ status }) => status === 200);
    assert.equal(answers.length, 1);
    assert.equal(model.count(goal), 1);
  });

  check('an answer is saved when the caller is gone', async () => {
    const goal = HELD + 'disconnected';
    await start(writer, 'disconnected');
    const caller = new AbortController();
    const step = act(writer, 'disconnected', 'step', 0, { signal: caller.signal });
    await model.arrived(goal);
    caller.abort();
    await assert.rejects(step);
    // Nothing tells when the host noticed it, so give it the time to drop the work.
    await delay(1000);
    model.answer(goal, 'not lost');
    const done = await until(async () => {
      const { run } = await view(writer, 'disconnected');
      return run.status !== 'Running' && run;
    }, 'the answer');
    assert.equal(done.status.Completed, 'not lost');
    assert.equal(model.count(goal), 1);
  });

  check('a model reply that got lost on the way is unknown and not repeated', async () => {
    const goal = HELD + 'broken';
    await start(writer, 'broken');
    const step = act(writer, 'broken', 'step', 0);
    await model.arrived(goal);
    model.lose(goal);
    const lost = (await step).value;
    assert.equal(lost.run.status, 'Unknown');
    assert.equal(lost.run.unmetered_requests, 1);
    assert.deepEqual(await view(writer, 'broken'), lost);
    assert.equal(model.count(goal), 1);
    assert.equal((await act(writer, 'broken', 'cancel', lost.version)).value.run.status, 'Cancelled');
  });

  check('a late answer is saved unless somebody gave the step up', async () => {
    for (const [id, abandoned] of [['late', false], ['givenup', true]]) {
      await start(writer, id);
      const step = act(writer, id, 'step', 0);
      await model.arrived(HELD + id);
      await lapse(id);
      const unknown = await view(writer, id);
      assert.equal(unknown.run.status, 'Unknown');
      if (abandoned) assert.equal((await act(writer, id, 'cancel', unknown.version)).status, 200);
      model.answer(HELD + id, 'late answer');
      assert.equal((await step).status, abandoned ? 409 : 200);
      const { status } = (await view(writer, id)).run;
      assert.deepEqual(status, abandoned ? 'Cancelled' : { Completed: 'late answer' });
    }
  });

  check('a run opens with its own key only', async () => {
    await start(writer, 'locked');
    const wrong = await runKey(writer, 'another');
    const body = JSON.stringify({ message_id: 'm1', content: 'added' });
    for (const [key, status] of [[wrong, 403], [null, 403], ['c2hvcnQ', 400], [wrong + '=', 400]]) {
      assert.equal((await send(writer, 'locked', { key })).status, status);
      assert.equal((await act(writer, 'locked', 'cancel', 0, { key })).status, status);
      assert.equal((await act(writer, 'locked', 'enqueue', undefined, { key, body })).status, status);
      assert.equal((await remove(writer, 'locked', 0, { key })).status, status);
    }
    assert.equal((await create(writer, 'keyless', 'goal', { key: null })).status, 400);
    const key = await runKey(writer, 'locked');
    assert.equal((await send(reader, 'locked', { key })).status, 404);
    assert.equal((await send({ ...writer, space: 'other' }, 'locked', { key })).status, 404);
    assert.equal((await view(writer, 'locked')).run.status, 'Ready');
  });

  check('stored content does not open in another app, space, run or version', async () => {
    const key = await runKey(writer, 'origin');
    await start(writer, 'origin');
    await queue(writer, 'origin', 'm1', { key });
    const places = [[reader, 'origin'], [{ ...writer, space: 'other' }, 'origin'], [writer, 'elsewhere']];
    for (const [who, id] of places) {
      const goal = HELD + who.app + who.space + id;
      await create(who, id, goal, { key });
      await queue(who, id, 'm1', { key });
      model.answer(goal, 'opened');
      await host.sql(`UPDATE run_inbox SET content=(SELECT content FROM ${inbox('origin')})
        WHERE tenant='${who.app}_${who.space}' AND run_id='${id}'`);
      assert.ok((await act(who, id, 'step', 0, { key })).status >= 500);
      assert.equal(model.count(goal), 0);
      assert.equal((await send(who, id, { key })).status, 200);
      await host.sql(`UPDATE runs SET state=(SELECT state FROM runs WHERE ${only('origin')})
        WHERE tenant='${who.app}_${who.space}' AND id='${id}'`);
      assert.equal((await send(who, id, { key })).status, 403);
    }
    await host.sql(`UPDATE runs SET version=1 WHERE ${only('origin')}`);
    assert.equal((await send(writer, 'origin')).status, 403);
  });

  check('a stored message opens only at its position and under its message ID', async () => {
    for (const [id, change] of [
      ['moved', `DELETE FROM ${inbox('moved')} AND position=0;
        UPDATE run_inbox SET position=0 WHERE tenant='writer_desk' AND run_id='moved'`],
      ['renamed', `UPDATE run_inbox SET message_id='m3' WHERE tenant='writer_desk' AND run_id='renamed' AND position=0`],
    ]) {
      await start(writer, id);
      for (const message of ['m1', 'm2']) await queue(writer, id, message);
      await host.sql(change);
      model.answer(HELD + id, 'opened');
      assert.ok((await act(writer, id, 'step', 0)).status >= 500);
      assert.equal(model.count(HELD + id), 0);
      assert.equal((await view(writer, id)).run.status, 'Ready');
    }
  });

  check('storage and logs never show content and a delete during a step leaves none', async () => {
    const goal = HELD + 'private-goal-7f3a';
    const secrets = ['private-goal-7f3a', 'private-message-7f3a', 'private-answer-7f3a'];
    const key = await runKey(writer, 'secret');
    const clean = async () => {
      const seen = await host.dump() + host.logs();
      for (const secret of [...secrets, key, writer.seal]) assert.ok(!seen.includes(secret), secret);
    };
    await start(writer, 'secret', goal);
    const step = act(writer, 'secret', 'step', 0);
    await model.arrived(goal);
    const body = JSON.stringify({ message_id: 'm1', content: secrets[1] });
    assert.equal((await act(writer, 'secret', 'enqueue', undefined, { body })).status, 202);
    await clean();
    assert.equal((await remove(writer, 'secret', 1)).status, 204);
    const left = async table => Number(await host.value(`SELECT count(*) FROM ${table}`));
    assert.equal(await left(`runs WHERE ${only('secret')} AND state IS NOT NULL`), 0);
    assert.equal(await left("run_inbox WHERE tenant='writer_desk' AND run_id='secret'"), 0);
    model.answer(goal, secrets[2]);
    assert.equal((await step).status, 409);
    assert.equal((await send(writer, 'secret')).status, 404);
    assert.equal(await left(`runs WHERE ${only('secret')} AND state IS NOT NULL`), 0);
    await clean();
    // The same checks do find the content of a background run, which the host must be able to read.
    const open = JSON.stringify({ goal: 'public-goal-7f3a', background: true });
    assert.equal((await send(writer, 'open', { method: 'POST', body: open, key: null })).status, 201);
    assert.match(await host.dump(), /public-goal-7f3a/);
    assert.match(host.logs(), /effect\.completed/);
  });

  check('an accepted message keeps its run for another day', async () => {
    await start(writer, 'followed');
    const expires = async () => Number(await host.value(`SELECT expires FROM runs WHERE ${only('followed')}`));
    const soon = Math.floor(Date.now() / 1000) + 600;
    // The app repeats a message when the reply got lost.
    for (const message of ['m1', 'm1', 'm2']) {
      await host.sql(`UPDATE runs SET expires=${soon} WHERE ${only('followed')}`);
      await queue(writer, 'followed', message);
      assert.ok(await expires() > soon + 82800);
    }
    assert.equal((await view(writer, 'followed')).version, 0);
  });

  check('an abandoned run is gone at its end and then removed with its messages', async () => {
    const body = JSON.stringify({ message_id: 'm1', content: 'message' });
    for (const id of ['abandoned', 'active']) {
      await start(writer, id);
      assert.equal((await act(writer, id, 'enqueue', undefined, { body })).status, 202);
    }
    const kept = await host.value(`SELECT expires FROM runs WHERE ${only('abandoned')}`);
    const hours = (Number(kept) - Date.now() / 1000) / 3600;
    assert.ok(hours > 23.9 && hours < 24.1, kept);
    await host.sql(`UPDATE runs SET expires=1 WHERE ${only('abandoned')}`);
    assert.equal((await send(writer, 'abandoned')).status, 404);
    assert.equal((await act(writer, 'abandoned', 'step', 0)).status, 404);
    assert.equal((await create(writer, 'abandoned')).status, 410);
    await host.expire();
    const rows = id => host.value(`SELECT (SELECT count(state) FROM runs WHERE ${only(id)}) +
      (SELECT count(*) FROM run_inbox WHERE tenant='writer_desk' AND run_id='${id}')`);
    await until(async () => Number(await rows('abandoned')) === 0, 'the removal');
    assert.equal(Number(await rows('active')), 2);
    assert.equal((await create(writer, 'abandoned')).status, 410);
  });
}
