import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { runInNewContext } from "node:vm";

const source = readFileSync(new URL("../apps/orbit/workspace/app.js", import.meta.url), "utf8");
const update = source.slice(source.indexOf("function updateBudget()"), source.indexOf("function initEvents("));

test("Studio shares the execution budget across steps and calendar entries", () => {
  const addStep = {};
  const nodes = {
    "#include-event": { checked: false },
    "#event-list": { children: [{}] },
    "#steps": { querySelectorAll: () => [addStep] },
    "#add-event": {}, "#event-limit": {}, "#goal .primary": {}, "#budget-status": {},
  };
  const draft = { steps: ["reason", "recommend"] };
  const refresh = runInNewContext(update + "\nupdateBudget", {
    $: (id) => nodes[id], draft, state: { limits: { events: 3, budget: 2 } },
  });
  refresh();
  assert.equal(nodes["#include-event"].disabled, true);
  draft.steps.pop();
  refresh();
  assert.equal(nodes["#include-event"].disabled, false);
  assert.equal(addStep.disabled, false);
  nodes["#include-event"].checked = true;
  refresh();
  assert.equal(nodes["#add-event"].disabled, true);
  assert.equal(addStep.disabled, true);
  assert.equal(nodes["#goal .primary"].disabled, false);
  draft.steps.push("recommend");
  refresh();
  assert.equal(nodes["#goal .primary"].disabled, true);
  assert.equal(nodes["#include-event"].disabled, false);
  nodes["#include-event"].checked = false;
  refresh();
  assert.equal(nodes["#goal .primary"].disabled, false);
});

test("Studio renders the permission notice without requesting workflows on refresh", async () => {
  const view = {};
  const goals = runInNewContext(
    source.slice(source.indexOf("async function goals()"), source.indexOf("const features =")) + "\ngoals",
    { can: key => key !== "goals", $: key => key === "#view" && view, empty: text => text },
  );
  await goals();
  await goals();
  assert.match(view.innerHTML, /에이전트 목표 권한/);
});

test("Team members can manage scheduled workflows apart from personal delivery", async () => {
  const view = {};
  const policy = runInNewContext(
    source.slice(source.indexOf("async function policy()"), source.indexOf("let auditAfter")) + "\npolicy",
    {
      team: "lab", $: () => view, can: () => true, features: {}, esc: String,
      row: (label, control) => label + control,
      state: { editable: true, features: ["schedule", "analyze", "external", "notify"], locked: [], denied: [] },
    },
  );
  await policy();
  assert.match(view.innerHTML, /id="f-schedule"/);
  assert.match(view.innerHTML, /id="f-analyze"/);
  assert.doesNotMatch(view.innerHTML, /id="f-(external|notify)"/);
});

test("Pending workflows only advertise automatic retries with scheduling enabled", () => {
  const timing = runInNewContext(
    source.slice(source.indexOf("function workflowTiming("), source.indexOf("async function goals()")) + "\nworkflowTiming",
    { can: key => key !== "schedule", fmt: String },
  );
  assert.match(timing({ state: "pending", next_attempt: 10 }), /직접 실행/);
  assert.equal(timing({ state: "completed" }), "");
});

test("Studio keeps retired rows unless an explicit replacement was accepted", () => {
  const guard = source.slice(source.indexOf("const edited = previous?.writes"), source.indexOf("if (previous?.calendar_cleared"));
  const old = { name: "home" };
  const next = { name: "work" };
  for (const retargeted of [true, false]) {
    const draft = { targets: ["work"], write: next, retargeted };
    runInNewContext(guard, { team: null, previous: { write: old }, draft });
    if (retargeted) assert.equal(draft.write, next);
    else assert.equal(draft.writes[0], old);
  }
});
