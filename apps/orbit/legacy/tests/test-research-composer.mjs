import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { runInNewContext } from "node:vm";

const source = readFileSync(new URL("../apps/orbit/workspace/autonomy.js", import.meta.url), "utf8");

test("delayed research creation keeps the next draft open", async () => {
  const editor = { open: true, reset: () => assert.fail("unexpected reset") };
  let submit, listed;
  let resolve;
  const pending = new Promise(done => { resolve = done; });
  runInNewContext(source.slice(source.indexOf("  let requestId;"), source.lastIndexOf("  list();")), {
    $: () => editor, form: (_, handler) => { submit = handler; },
    crypto: { randomUUID: () => "id" }, api: () => pending, announce() {}, updateList(g) { listed = g; },
  });
  const saving = submit({ query: "A", budget: 3, horizon_days: 1 });
  editor.oninput();
  resolve({ id: 1 });
  await saving;
  assert.equal(editor.open, true);
  assert.equal(listed.id, 1);
});

test("unsent feedback follows its research goal and clears after acceptance", async () => {
  const input = {};
  let revise, open;
  const goals = ["a", "b"].map(id => ({
    id, query: id, status: "ready", spent: 0, budget: 4, deadline: 2e9,
    can_revise: true, recommendations: [], steps: [], feedback: [],
  }));
  const run = runInNewContext(source + ";autonomy", {
    $: selector => selector === "#revise textarea" ? input : { focus() {} },
    statusNames: {}, state: { limits: { budget: 4 } }, can: () => true,
    api: async (_, args) => args.op === "list" ? { goals } : goals.find(g => g.id === args.id),
    form: (id, fn) => { if (id === "#revise") revise = fn; },
    button: (text, fn) => { if (text === "상세 보기") open.push(fn); return ""; },
    esc: String, row: String, announce() {},
  });
  open = [];
  await run();
  await open[0]();
  input.value = "follow up";
  input.oninput();
  await open[1]();
  assert.equal(input.value, "");
  await open[0]();
  assert.equal(input.value, "follow up");
  await revise({ text: input.value });
  assert.equal(input.value, "");
});
