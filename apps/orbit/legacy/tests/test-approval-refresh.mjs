import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { runInNewContext } from "node:vm";

const source = readFileSync(new URL("../apps/orbit/workspace/app.js", import.meta.url), "utf8");
test("a busy poll does not consume a same-count review replacement", async () => {
  const snapshot = { approvals: 1, approval_revision: "new", permissions: [], revision: null };
  const events = [];
  const context = {
    api: async () => snapshot, page: "pending", busy: true, epoch: 1,
    document: {}, state: {enabled: [], directory_revision: null},
    dialog: {open: true}, closeDialog: () => events.push("close"),
    pending() { events.push("reload"); context.renderedApprovals = "new"; },
    renderedApprovals: "old", previous: {...snapshot, approval_revision: "old"},
    setTimeout() {}, timer: null,
  };
  const watch = runInNewContext(
    source.slice(source.indexOf("async function watch("), source.indexOf("async function start()")) + "watch",
    context,
  );
  await watch(1);
  assert.deepEqual(events, []);
  context.busy = false;
  await watch(1);
  await watch(1);
  assert.deepEqual(events, ["close", "reload"]);
});

test("a change to visible documents clears search results but keeps a new note", async () => {
  const cleared = [];
  const note = { value: "unsaved" };
  const context = {
    api: async () => ({permissions: [], revision: null, evidence_revision: "new"}),
    state: {enabled: [], directory_revision: null, evidence_revision: "old"},
    page: "search", epoch: 1, document: {}, previous: null,
    dialog: {open: true}, closeDialog() { note.value = ""; },
    $(id) {
      if (id === "#note") return note;
      if (["#answers", "#history"].includes(id)) return null;
      return {replaceChildren() { cleared.push(id); }};
    },
    setTimeout() {}, timer: null,
  };
  const watch = runInNewContext(
    source.slice(source.indexOf("async function watch("), source.indexOf("async function start(")) + "watch",
    context,
  );
  await watch(1);
  assert.deepEqual(cleared, ["#results", "#tips"]);
  assert.equal(note.value, "unsaved");
  assert.equal(context.state.evidence_revision, "new");
});

test("delayed goal data cannot reopen results after evidence changes", async () => {
  for (const action of ["run", "result", "goals", "chat", "chat_history"]) {
    const { promise, resolve } = Promise.withResolvers();
    const context = {
      post: () => promise, team: null, epoch: 1, DOMException,
      state: {evidence_revision: "old"},
    };
    const api = runInNewContext(
      source.slice(source.indexOf("async function api("), source.indexOf("async function task(")) + "api",
      context,
    );
    const request = api(action);
    context.state.evidence_revision = "new";
    resolve({results: {reason: {answer: "old source"}}});
    await assert.rejects(request, {name: "AbortError"});
  }
});

test("conversation refresh removes evidence without resetting the composer", async () => {
  const cleared = [];
  const context = {
    api: async () => ({permissions: [], revision: null, evidence_revision: "after"}),
    state: {enabled: [], directory_revision: null, evidence_revision: "before"},
    page: "conversation", epoch: 1, document: {}, previous: null,
    dialog: {open: false}, go() { assert.fail("navigated away from draft"); },
    $(id) {
      if (["#results", "#tips"].includes(id)) return null;
      return {replaceChildren() { cleared.push(id); }};
    },
    setTimeout() {}, timer: null,
  };
  const watch = runInNewContext(
    source.slice(source.indexOf("async function watch("), source.indexOf("async function start(")) + "watch",
    context,
  );
  await watch(1);
  assert.deepEqual(cleared, ["#answers", "#history"]);
});

test("reason search needs the graph, index and resolve grants", async () => {
  for (const missing of ["graph", "index", "resolve", "reason", null]) {
    const view = {};
    const context = {
      $: () => view, main: view, team: "lab", form() {}, icon: String, state: {sources: []},
      can: (name) => name !== missing && name !== "recommend", empty: String, esc: String,
    };
    const search = runInNewContext(
      source.slice(source.indexOf("async function search("), source.indexOf("const fmt =")) + "search",
      context,
    );
    await search();
    assert.equal(view.innerHTML.includes('value="reason"'), missing === null);
  }
});

test("an answer validated against a newly observed revision survives its first refresh", async () => {
  const { promise, resolve } = Promise.withResolvers();
  const context = { post: () => promise, team: null, epoch: 1, DOMException,
    state: {evidence_revision: "old"} };
  const api = runInNewContext(
    source.slice(source.indexOf("async function api("), source.indexOf("async function task(")) + "api",
    context,
  );
  const run = api("run");
  context.state.evidence_revision = "new";
  resolve({results: {reason: {answer: "fresh"}}, evidence_revision: "new"});
  assert.equal((await run).results.reason.answer, "fresh");
});

test("an aborted evidence read releases its busy notice", async () => {
  const notice = {textContent: ""};
  const context = {notice, epoch: 1, dialog: {open: false}, busy: false,
    announce(text) { notice.textContent = text; }};
  const task = runInNewContext(
    source.slice(source.indexOf("async function task("), source.indexOf('document.addEventListener("click"')) + "task",
    context,
  );
  await task(async () => { throw new DOMException("", "AbortError"); });
  assert.equal(context.busy, false);
  assert.equal(notice.textContent, "");
});

test("web mutation identifiers survive retries and rotate on edits and new forms", () => {
  let serial = 0;
  const formIntent = runInNewContext(
    source.slice(source.indexOf("function formIntent("), source.indexOf("function note(")) + "formIntent",
    {crypto: {randomUUID: () => String(++serial)}},
  );
  const request = formIntent();
  const first = request({title: "walk"});
  assert.equal(first.request_id, request({title: "walk"}).request_id);
  assert.notEqual(first.request_id, request({title: "run"}).request_id);
  assert.notEqual(first.request_id, formIntent()({title: "walk"}).request_id);
});

test("a second evidence change requires a current publication check", async () => {
  for (const revision of ["published", "revoked"]) {
    const {promise, resolve} = Promise.withResolvers();
    const context = {
      team: null, epoch: 1, DOMException, state: {evidence_revision: "before", enabled: []},
      post: (_, body) => body.action === "activity"
        ? {evidence_revision: revision, permissions: []} : promise,
    };
    const api = runInNewContext(
      source.slice(source.indexOf("async function api("), source.indexOf("async function task(")) + "api",
      context,
    );
    const run = api("run");
    context.state.evidence_revision = "during";
    resolve({results: {reason: {answer: "one-shot"}}, evidence_revision: "published"});
    if (revision === "published") assert.equal((await run).results.reason.answer, "one-shot");
    else await assert.rejects(run, {name: "AbortError"});
  }
});

test("completed saves only navigate away from an unchanged dialog", () => {
  const changed = runInNewContext(
    source.slice(source.indexOf("function changedSinceSubmit("), source.indexOf("function note(")) + "changedSinceSubmit",
  );
  for (const sent of [{ key: "A", value: "one" }, { title: "B", repeat: "Once" }]) {
    const values = { ...sent };
    const editor = { isConnected: true, elements: { namedItem: key => ({ value: values[key] }) } };
    assert.equal(changed(editor, sent), false);
    values[Object.keys(values)[1]] = "updated";
    assert.equal(changed(editor, sent), true);
    assert.equal(changed({ isConnected: false }, sent), true);
  }
});

test("a retired team falls back once to a fresh personal search", async () => {
  for (const personalAllowed of [true, false]) {
    const calls = [];
    const context = {
      epoch: 0, team: "retired", auditAfter: 5, pages: {search: "Search"},
      reset() { context.epoch++; }, task(fn) { calls.push(fn()); },
      $: () => ({ replaceChildren() {} }), scope: {}, main: { focus() {} },
      setTimeout() {}, shell() {}, announce() {},
      async api(action) {
        requests.push([action, context.team]);
        if (context.team || !personalAllowed) throw Error("forbidden");
        return {};
      },
    };
    const requests = [];
    for (const page of "search team_insights personal_insights autonomy conversation graph life goals pending policy audit admin".split(" "))
      context[page] = () => requests.push(page);
    const go = runInNewContext(
      source.slice(source.indexOf("async function go("), source.indexOf("function evidence(")) + "go",
      context,
    );
    await go("goals");
    await calls[0];
    if (personalAllowed) await calls[1];
    else await assert.rejects(calls[1], /forbidden/);
    assert.equal(context.auditAfter, 0);
    assert.deepEqual(requests, [["bootstrap", "retired"], ["bootstrap", null], ...(personalAllowed ? ["search"] : [])]);
  }
});

test("only personal approval changes offer a link to pending requests", async () => {
  for (const [team, before, after, expected] of [
    ["lab", null, null, false], [null, "old", "old", false], [null, "old", "new", true],
  ]) {
    const previous = {permissions: [], revision: null, notify: true, approval_revision: before};
    const live = {};
    let click;
    const context = {
      api: async () => ({...previous, evidence_revision: "after", approval_revision: after}),
      previous, team, page: "goals", epoch: 1, busy: false, document: {}, dialog: {},
      state: {enabled: [], directory_revision: null, evidence_revision: "before"},
      goals() {}, $: () => live, button(label, action) { click = action; return label; },
      go: key => key, setTimeout() {},
    };
    const watch = runInNewContext(
      source.slice(source.indexOf("async function watch("), source.indexOf("async function start()")) + "watch",
      context,
    );
    await watch(1);
    assert.equal(click?.(), expected ? "pending" : undefined);
    assert.equal(Boolean(live.innerHTML), expected);
  }
});

test("life and pending require read before exposing proposal controls", async () => {
  for (const page of ["life", "pending"]) {
    const view = {};
    const context = {
      epoch: 0, pages: {life: "Life", pending: "Pending"}, reset() {},
      task(fn) { context.rendered = fn(); }, api: async () => ({enabled: ["local"]}),
      $: id => id === "#view" ? view : {replaceChildren() {}},
      scope: {}, main: {focus() {}}, shell() {}, setTimeout() {},
      can: feature => feature === "local",
    };
    const go = runInNewContext(
      source.slice(source.indexOf("async function go("), source.indexOf("function evidence(")) + "go",
      context,
    );
    await go(page);
    await context.rendered;
    assert.match(view.textContent, /읽기 권한/);
  }
});

test("search controls unlock on failure and stale results never replace the current query", async () => {
  const controls = [{}, {}];
  const finder = {
    elements: {query: {value: "Alpha"}, mode: {value: "search"}},
    querySelectorAll: () => controls, setAttribute() {},
  };
  const results = {replaceChildren() { this.innerHTML = ""; }};
  let submit;
  const request = Promise.withResolvers();
  const context = {
    $: id => id === "#find" ? finder : results, main: {}, team: "lab", state: {sources: []},
    form(_, callback) { submit = callback; }, icon: String, empty: String, esc: String,
    can: name => name === "ask", api: () => request.promise,
  };
  const search = runInNewContext(
    source.slice(source.indexOf("async function search("), source.indexOf("const fmt =")) + "search",
    context,
  );
  await search();
  const pending = submit({mode: "search", query: "Alpha"});
  assert.ok(finder.elements.query.readOnly && controls.every(c => c.disabled));
  finder.elements.query.value = "Beta";
  request.resolve({text: "Alpha", evidence: []});
  await pending;
  assert.equal(results.innerHTML, "");
  context.api = async () => { throw Error("offline"); };
  await assert.rejects(submit({mode: "search", query: "Beta"}), /offline/);
  assert.ok(!finder.elements.query.readOnly && controls.every(c => !c.disabled));
});

test("initial page controls stay inert until load completes or fails", async () => {
  for (const key of ["goals", "team_insights", "life"]) for (const fail of [false, true]) {
    const view = {}, tools = {};
    let finish, request;
    const context = {
      reset() {}, can: () => true, epoch: 1, team: null, pages: {}, scope: {}, main: { focus() {} },
      setTimeout() {}, shell() {}, announce() {}, api: async () => ({}),
      task(fn) { request = fn(); },
      $: id => id === "#view" ? view : id === "#tools" ? tools : { replaceChildren() {} },
    };
    for (const page of "search team_insights personal_insights autonomy conversation graph life goals pending policy audit admin".split(" "))
      context[page] = () => new Promise((resolve, reject) => {
        finish = () => fail ? reject(Error("unavailable")) : resolve();
      });
    const go = runInNewContext(
      source.slice(source.indexOf("async function go("), source.indexOf("function evidence(")) + "go",
      context,
    );
    await go(key);
    await Promise.resolve();
    assert.equal(view.inert, true);
    assert.equal(tools.inert, true);
    finish();
    if (fail) await assert.rejects(request, /unavailable/);
    else await request;
    assert.equal(view.inert, false);
    assert.equal(tools.inert, false);
    assert.equal(view.ariaBusy, "false");
  }
});

test("a second submission gets retry feedback without sending a duplicate", async () => {
  const messages = [];
  const task = runInNewContext(
    source.slice(source.indexOf("async function task("), source.indexOf('document.addEventListener("click"')) + "task",
    {busy: true, announce: text => messages.push(text)},
  );
  await task(() => assert.fail("unexpected dispatch"));
  assert.match(messages[0], /완료 후 다시 시도/);
});
