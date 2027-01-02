import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { runInNewContext } from "node:vm";

const source = readFileSync(new URL("../apps/orbit/workspace/app.js", import.meta.url), "utf8");
const pending = source.slice(source.indexOf("const fmt ="), source.indexOf("const statusNames =")) +
  source.slice(source.indexOf("function eventSummary("), source.indexOf("function studio("));

for (const zone of ["America/New_York", undefined]) {
  test("approval times and label agree in " + (zone ?? "account zone"), async () => {
    const state = { zone: "Asia/Seoul" };
    const event = { title: "Meeting", start: 1825565412, end: 1825569048, zone };
    const view = {};
    let review, dialog;
    const render = runInNewContext(pending + "\npending", {
      state, esc: String, row: String, pretty: JSON.stringify, $: () => view,
      api: async () => ({ local: { meeting: { Create: event } } }),
      button(name, callback) {
        if (name === "검토") review = callback;
        return name;
      },
      show(_, html) { dialog = html; },
    });
    await render();
    review();
    const timeZone = zone ?? state.zone;
    const local = (seconds) => new Date(seconds * 1000).toLocaleString("ko-KR", {
      timeZone, dateStyle: "medium", timeStyle: "medium",
    });
    for (const html of [view.innerHTML, dialog]) {
      assert.ok(html.includes(local(event.start) + (zone ? " GMT-04:00" : " GMT+09:00") + " – " + local(event.end) + (zone ? " GMT-05:00" : " GMT+09:00") + " · " + timeZone));
    }
  });
}

test("external event updates show both reviewed instants", async () => {
  const view = {};
  const action = {kind: "event", verb: "update", title: "Meeting", start: 1825565400, end: 1825569000};
  const render = runInNewContext(pending + "\npending", {
    state: {zone: "America/New_York"}, esc: String, row: String, $: () => view,
    api: async () => ({external: {meeting: {name: "home", action}}}),
    button: String,
  });
  await render();
  assert.match(view.innerHTML, /변경할 일정.*GMT-04:00.*GMT-05:00/s);
});
