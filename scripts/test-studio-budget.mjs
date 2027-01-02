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
