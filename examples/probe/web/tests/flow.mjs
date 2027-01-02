import assert from 'node:assert/strict';
import { test } from 'node:test';
import { kept } from './world.mjs';

const TEXT = '봄 여행 준비\n부산 <숙소> & 기차표 예약';

/**
 * What the probe promises on every host. Each copy is one app with its own settings, database and
 * keys: `one` and `two` are registered with the harness, and `liar` calls itself `one` there but
 * has only the key of `two`. `web` and `api` send a request to the page and to the API.
 */
export function probeTests(host) {
  const { one, two, liar } = host.copies;
  const check = (title, run) => test(`${title} (${host.name})`, run);
  let visitors = 0;

  /** A whole sign-in in a browser. Returns the last answer and the headers of its next requests. */
  async function signIn(copy, subject, address = '192.0.2.' + ++visitors) {
    const from = host.from(address);
    const assertion = await host.assertion?.(copy, subject);
    const always = { ...from, origin: copy.origin, ...(assertion && { 'cf-access-jwt-assertion': assertion }) };
    let answer = await copy.web('/v1/sign-in', { method: 'POST', headers: always });
    if (host.issuer && kept(answer)) {
      const back = host.issuer.authorize(answer.headers.get('location'), subject);
      answer = await copy.web('/v1/sign-in/done?' + back, { headers: { ...from, cookie: kept(answer) } });
    }
    return { answer, headers: { ...always, cookie: kept(answer) } };
  }
  async function open(copy) {
    const { answer, headers } = await signIn(copy, 'ann');
    assert.equal(answer.status, 200, await answer.text());
    return headers;
  }
  const json = async answer => ({ status: answer.status, ...await answer.json() });
  const read = async (copy, headers, door = 'web') => json(await copy[door]('/v1/note', { headers }));
  const send = (method, path) => async (copy, headers, content, door = 'web') =>
    json(await copy[door](path, { method, headers: { ...headers, 'content-type': 'application/json' }, body: JSON.stringify(content) }));
  const save = send('PUT', '/v1/note'), summarize = send('POST', '/v1/summary');
  async function page(copy, headers) {
    const answer = await copy.web('/', { headers });
    assert.deepEqual([answer.status, answer.headers.get('cache-control')], [200, 'no-store']);
    // Without the scripts, which carry the same data for the browser.
    return (await answer.text()).replace(/<script\b.*?<\/script>/gs, '');
  }
  const device = async (copy, subject = 'ann') => {
    const authorization = 'Bearer ' + await host.token(copy, subject);
    const headers = { ...host.from('192.0.2.' + ++visitors), authorization };
    const made = await send('POST', '/v1/devices')(copy, headers, { name: '전화' }, 'api');
    return { made, headers: { ...headers, 'x-device': made.credential } };
  };

  let ann;
  check('the first HTML holds the note', async () => {
    assert.match(await page(one, {}), /로그인하면 내 메모를 볼 수 있어요\./);
    ann = await open(one);
    assert.deepEqual(await read(one, ann), { status: 200, text: '', version: 0, summary: null });
    assert.equal((await save(one, ann, { request: 'first', text: TEXT, version: 0 })).version, 1);
    const html = await page(one, ann);
    const [, shown] = html.match(/<textarea[^>]*>([^]*?)<\/textarea>/);
    assert.equal(shown.trim(), TEXT.replace('&', '&amp;').replace('<', '&lt;').replace('>', '&gt;'));
    assert.doesNotMatch(await page(one, {}), /부산/);
  });

  check('a save takes effect once and never over a newer note', async () => {
    const again = { request: 'first', text: TEXT, version: 0 };
    assert.equal((await save(one, ann, again)).version, 1);
    assert.deepEqual(await save(one, ann, { ...again, text: '다른 글' }), { status: 409, error: 'request-reused' });
    assert.deepEqual(await save(one, ann, { ...again, request: 'late' }), { status: 409, error: 'changed' });
    assert.deepEqual(await save(one, { ...ann, origin: 'https://other.example.com' }, { ...again, request: 'other' }), { status: 403, error: 'forbidden' });
    assert.equal((await read(one, ann)).version, 1);
  });

  check('a summary is paid for once and stays with its text', async () => {
    const calls = host.model.calls.length, ask = { request: 'sum-1', version: 1 };
    const made = await summarize(one, ann, ask);
    assert.deepEqual(made, { status: 200, text: TEXT, version: 2, summary: '요약: 부산 <숙소> & 기차표 예약' });
    assert.deepEqual(await summarize(one, ann, ask), made);
    // A page that shows an older text cannot ask for a summary of the new one.
    assert.deepEqual(await summarize(one, ann, { request: 'late', version: 1 }), { status: 409, error: 'changed' });
    assert.equal(host.model.calls.length, calls + 1);
    assert.match(host.model.calls.at(-1), /봄 여행 준비/);
    assert.match(await page(one, ann), /요약: 부산 &lt;숙소&gt; &amp; 기차표 예약/);

    host.model.fail = 400;
    assert.deepEqual(await summarize(one, ann, { request: 'sum-2', version: 2 }), { status: 502, error: 'no-summary' });
    assert.deepEqual(await read(one, ann), made);
    assert.equal((await summarize(one, ann, { request: 'sum-3', version: 2 })).version, 3);
    assert.equal((await save(one, ann, { request: 'second', text: TEXT, version: 3 })).summary, null);
  });

  check('nobody gets in without an administrator', async () => {
    const { answer } = await signIn(one, 'bob');
    assert.deepEqual([answer.status, answer.headers.get('location'), kept(answer)], [303, '/?error=forbidden', '']);
    assert.match(await (await one.web('/?error=forbidden')).text(), /이 계정으로는 들어갈 수 없어요\./);
  });

  check('one address cannot try without end', async () => {
    const places = [];
    for (let n = 0; n < 11; n++) places.push((await signIn(one, 'bob', '192.0.2.200')).answer.headers.get('location'));
    assert.deepEqual(places, [...Array(10).fill('/?error=forbidden'), '/?error=limited']);
  });

  let phone;
  check('a device reads and writes the same note', async () => {
    phone = (await device(one)).headers;
    assert.equal((await read(one, phone, 'api')).text, TEXT);
    const saved = await save(one, phone, { request: 'phone', text: TEXT + '!', version: 4 }, 'api');
    assert.deepEqual([saved.status, saved.version], [200, 5]);
    assert.equal((await read(one, ann)).text, TEXT + '!');
    assert.deepEqual(await read(one, { ...phone, 'x-device': 'x' + phone['x-device'] }, 'api'), { status: 403, error: 'forbidden' });
    // The page serves browsers only.
    assert.deepEqual(await read(one, phone), { status: 401, error: 'sign-in' });
  });

  check('two copies with the same person and run refuse each other', async () => {
    const there = await open(two);
    const person = headers => headers.cookie.match(/__Host-session=([^.]+)\./)[1];
    assert.equal(person(there), person(ann), 'the test needs one id in both copies');
    assert.deepEqual(await read(two, there), { status: 200, text: '', version: 0, summary: null });

    // The same id of a request and run, with another text, gives each copy its own answer.
    await save(two, there, { request: 'first', text: '두 번째 앱의 글', version: 0 });
    await save(two, there, { request: 'even', text: '두 번째 앱의 새 글', version: 1 });
    await save(one, ann, { request: 'even', text: '첫 번째 앱의 글', version: 5 });
    const runs = await Promise.all([
      summarize(one, ann, { request: 'same', version: 6 }), summarize(two, there, { request: 'same', version: 2 })]);
    assert.deepEqual(runs.map(run => run.summary), ['요약: 첫 번째 앱의 글', '요약: 두 번째 앱의 새 글']);

    // Everything that the other copy handed out, first alone and then with a valid proof of here.
    const tablet = (await device(two)).headers;
    for (const [copy, own, other, ownDevice, otherDevice] of [[two, there, ann, tablet, phone], [one, ann, there, phone, tablet]]) {
      const proof = 'cf-access-jwt-assertion';
      const mixed = { ...other, origin: own.origin, ...(own[proof] && { [proof]: own[proof] }) };
      assert.deepEqual(await read(copy, other), { status: 401, error: 'sign-in' });
      assert.deepEqual(await read(copy, mixed), { status: 401, error: 'sign-in' });
      assert.deepEqual(await read(copy, otherDevice, 'api'), { status: 401, error: 'sign-in' });
      assert.deepEqual(await read(copy, { ...ownDevice, 'x-device': otherDevice['x-device'] }, 'api'), { status: 403, error: 'forbidden' });
    }
    assert.equal((await read(one, ann)).text, '첫 번째 앱의 글');
    assert.equal((await read(two, there)).text, '두 번째 앱의 새 글');
  });

  check('the harness and the database refuse the key of another copy', async () => {
    const there = await open(liar), calls = host.model.calls.length;
    await save(liar, there, { request: 'first', text: '거짓 이름', version: 0 });
    assert.deepEqual(await summarize(liar, there, { request: 'same', version: 1 }), { status: 503, error: 'unavailable' });
    assert.equal(host.model.calls.length, calls);
    assert.equal(await host.opensForeignDatabase(), false);
  });

  check('the databases hold no readable text', async () => {
    const { harness, ...apps } = await host.dump();
    // Each dump has the rows, and what is sealed starts with its format.
    assert.match(harness, /probe-one/);
    for (const dump of [apps.one, apps.two]) assert.match(dump, /PV01/);
    for (const dump of [harness, ...Object.values(apps)]) assert.doesNotMatch(dump, /여행|기차표|앱의|요약|전화/);
  });
}
