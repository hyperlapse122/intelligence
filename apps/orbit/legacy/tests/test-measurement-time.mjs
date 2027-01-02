import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { runInNewContext } from "node:vm";

test("same-day measurements keep the selected timestamp through deletion review", async () => {
  const source = readFileSync(new URL("../apps/orbit/workspace/personal_insights.js", import.meta.url), "utf8");
  const items = ["08:00", "21:00"].map((time, i) => ({
    id: String(i), kind: "health", metric: "weight", value: 60, unit: "kg",
    date: "2027-01-02", measured_at: "2027-01-02T" + time + ":00+09:00",
  }));
  const nodes = {}, buttons = [], dialogs = [], labels = [];
  const $ = id => nodes[id] ??= {};
  const run = runInNewContext(source + ";personal_insights", {
    $, api: async () => ({ items }), team: null, can: () => true,
    esc: String, empty: String, form() {}, row: text => text,
    button(label, action, cls, icon, name) {
      if (name) labels.push(name);
      if (label === "삭제") buttons.push(action);
      return label;
    },
    show(title, body) { dialogs.push(body); },
  });
  await run();
  $("#recordKind").onchange({target: {value: "health"}});
  assert.equal(new Set(labels).size, 4);
  assert.ok(labels.some(label => label.includes("삭제") && label.includes("21:00")));
  for (const [index, item] of items.entries()) {
    assert.ok($("#entries").innerHTML.includes(item.measured_at));
    buttons[index]();
    assert.ok(dialogs[index].includes(item.measured_at));
  }
});

test("record save pauses edits and restores the editor on failure", async () => {
  const source = readFileSync(new URL("../apps/orbit/workspace/personal_insights.js", import.meta.url), "utf8");
  const editor = {};
  let submit, reject;
  const pending = new Promise((_, fail) => { reject = fail; });
  runInNewContext(source.slice(source.indexOf('form("#recordEdit"'), source.indexOf("  async function refresh")).trim().slice(0, -1), {
    form: (_, save) => { submit = save; }, $: () => editor,
    id: "habit", generation: 0, kind: "habit", item: {}, request: () => pending,
  });
  const saving = submit({ name: "walk" });
  assert.equal(editor.inert, true);
  reject(new Error("offline"));
  await assert.rejects(saving, /offline/);
  assert.equal(editor.inert, false);
});

test("saving a habit preserves a pending plan and its retry identity", async () => {
  const source = readFileSync(new URL("../apps/orbit/workspace/personal_insights.js", import.meta.url), "utf8");
  const items = [{kind:"habit", id:"h"}, ...["g1","g2"].map(id => ({kind:"goal", id}))];
  const draft = {goal_id:"g2", date:"2028-03-15", time:"14:00", minutes:"45"};
  const nodes = {}, forms = {}, attempts = [];
  const $ = id => nodes[id] ??= {focus() {}};
  let edit, counter = 0;
  Object.defineProperty($("#view"), "innerHTML", {set() {
    $("#planGoal").elements = Object.fromEntries(Object.keys(draft).map(k => [k, {value:""}]));
  }});
  const run = runInNewContext(source + ";personal_insights", {
    $, team:null, can:()=>true, esc:String, empty:String, row:String,
    crypto:{randomUUID:()=>String(++counter)}, show(){}, closeDialog(){}, announce(){},
    FormData: class { constructor(form) {
      return Object.entries(form.elements).map(([k, input]) => [k, input.value]);
    }},
    button(label, fn) { if (label === "수정") edit = fn; return label; },
    form(id, fn) { forms[id] = fn; },
    async api(_, args) {
      if (args.op === "plan") { attempts.push(args.operation); throw Error("offline"); }
      return {items};
    },
  });
  await run();
  for (const [k,v] of Object.entries(draft)) $("#planGoal").elements[k].value = v;
  await assert.rejects(forms["#planGoal"](draft), /offline/);
  edit();
  await forms["#recordEdit"]({name:"Walk"});
  for (const [k,v] of Object.entries(draft)) assert.equal($("#planGoal").elements[k].value, v);
  await assert.rejects(forms["#planGoal"](draft), /offline/);
  assert.deepEqual(attempts, ["1","1"]);
});

test("editing an international contact keeps native email text editable", () => {
  const source = readFileSync(new URL("../apps/orbit/workspace/personal_insights.js", import.meta.url), "utf8");
  const field = runInNewContext(
    source.slice(source.indexOf("  function field("), source.indexOf("  function edit(")) + "field",
    { labels: {email: "이메일"}, esc: String },
  );
  const email = field("email", "민지@example.org");
  assert.match(email, /type="text"/);
  assert.match(email, /inputmode="email"/);
  assert.match(email, /value="민지@example.org"/);
});
