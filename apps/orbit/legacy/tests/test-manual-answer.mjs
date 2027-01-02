import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { runInNewContext } from "node:vm";

const source = readFileSync(new URL("../apps/orbit/workspace/app.js", import.meta.url), "utf8");
const goals = source.slice(source.indexOf("function workflowTiming("), source.indexOf("const features = {"));

for (const failure of ["offline", "forbidden", "unauthorized"]) {
  test("manual answer on refresh failure: " + failure, async () => {
    let run, answer, feedback, completed = false;
    const page = runInNewContext(goals + "\ngoals", {
      $: () => ({}), esc: String, fmt: String, row: String, statusNames: {}, can: () => true,
      evidence: () => "", pretty: JSON.stringify,
      button(label, callback) {
        if (label === "지금 실행") run = callback;
        return label;
      },
      show(_, html) { answer = html; },
      closeDialog() { answer = ""; },
      announce(message) { feedback = message; },
      async api(action) {
        if (action === "run") {
          completed = true;
          return { results: { reason: { answer: "Atlas" } } };
        }
        if (completed) throw new Error(failure);
        return { items: [{ id: "1", state: "pending" }] };
      },
    });
    await page();
    if (failure === "offline") {
      await run();
      assert.match(answer, /Atlas/);
      assert.match(feedback, /목표 목록/);
    } else {
      await assert.rejects(run(), { message: failure });
      assert.equal(answer, "");
    }
  });
}
