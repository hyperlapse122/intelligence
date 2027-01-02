import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { runInNewContext } from "node:vm";

test("source previews preserve a manual answer and all other citations", async () => {
  const code = readFileSync(new URL("../apps/orbit/workspace/app.js", import.meta.url), "utf8");
  const actions = [], open = new Set();
  const render = runInNewContext(
    code.slice(code.indexOf("function evidence("), code.indexOf("function formIntent(")) + "evidence",
    {
      api: async (_, {citation}) => ({text: citation.id}),
      esc: String, can: () => true, row: String,
      button: (_, fn) => actions.push(fn),
      document: { createElement: () => ({
        setAttribute() {}, focus() {}, remove() { open.delete(this); },
      }) },
    },
  );
  render(["one", "two"].map(id => ({citation: {id}})));
  const toggle = actions.map(fn => {
    let source;
    const row = {
      firstElementChild: {append(node) { source = node; open.add(node); }},
      querySelector: () => source,
    };
    const currentTarget = {
      closest: () => row, isConnected: true,
      getAttribute(key) { return this[key]; },
      setAttribute(key, value) { this[key] = value; },
    };
    return () => fn({currentTarget});
  });
  await toggle[0]();
  await toggle[1]();
  assert.equal(open.size, 2);
  await toggle[0]();
  assert.equal(open.size, 1);
  assert.match([...open][0].innerHTML, /two/);
});
