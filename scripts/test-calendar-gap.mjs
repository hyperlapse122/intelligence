import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { runInNewContext } from "node:vm";

const source = readFileSync(new URL("../apps/orbit/workspace/app.js", import.meta.url), "utf8");
test("calendar forms reject a skipped wall time without changing the field", () => {
  process.env.TZ = "America/New_York";
  let focused = false;
  const input = { value: "2027-03-14T02:30", focus() { focused = true; } };
  const form = { querySelectorAll: () => [input] };
  const check = runInNewContext(
    source.slice(source.indexOf("const localTime ="), source.indexOf("function eventSummary")) +
    source.slice(source.indexOf("function validLocalTimes"), source.indexOf("function schedule()")) +
    "validLocalTimes", { announce() {} },
  );
  assert.equal(check(form), false);
  assert.equal(focused, true);
  assert.equal(input.value, "2027-03-14T02:30");
  for (const time of ["01:59:59", "03:00"]) {
    input.value = "2027-03-14T" + time;
    assert.equal(check(form), true);
  }
});

test("Studio keeps the later repeated hour until the wall time changes", () => {
  process.env.TZ = "America/New_York";
  const seconds = runInNewContext(
    source.slice(source.indexOf("const localTime ="), source.indexOf("function eventSummary")) +
    "draftSeconds",
  );
  const later = Date.parse("2027-11-07T06:30:00Z") / 1000;
  const input = { dataset: { epoch: String(later) }, value: "2027-11-07T01:30" };
  assert.equal(seconds(input), later);
  input.value = "2027-11-07T02:30";
  assert.equal(seconds(input), later + 3600);
  input.dataset = {};
  assert.equal(seconds(input), later + 3600);
});

test("Studio keeps unfinished intervals in the editor before follow-up or review", () => {
  const plan = { writes: [{ action: { start: 1, end: 2 } }, { action: { start: 4, end: 3 } }] };
  let reported = 0;
  const end = { setCustomValidity(message) { assert.ok(message); }, reportValidity() { reported++; } };
  const validate = runInNewContext(
    source.slice(source.indexOf("function validatedPlan"), source.indexOf('form("#composer"')) + "validatedPlan",
    { validLocalTimes: () => true, $: () => ({}), readPlan: () => plan,
      document: { querySelectorAll: () => [null, end] } },
  );
  for (const value of [3, 4]) {
    plan.writes[1].action.end = value;
    assert.equal(validate(), null);
  }
  assert.equal(reported, 2);
  plan.writes[1].action.end = 5;
  assert.equal(validate(), plan);
});

test("Studio compares aliases of the same calendar before registration", () => {
  const duplicate = runInNewContext(
    source.slice(source.indexOf("function duplicateEvent("), source.indexOf("function validatedPlan(")) + "duplicateEvent",
  );
  const action = { title: "회의", start: 100, end: 200 };
  const pair = [{ name: "home", action }, { name: "other", action: { ...action } }];
  assert.equal(duplicate(pair, { home: "home", other: "home" }), 1);
  assert.equal(duplicate(pair, { home: "home", other: "other" }), -1);
  pair[1].action.start++;
  assert.equal(duplicate(pair, { home: "home", other: "home" }), -1);
});
