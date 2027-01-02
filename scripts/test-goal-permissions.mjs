import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { runInNewContext } from "node:vm";

const source = readFileSync(new URL("../apps/orbit/workspace/app.js", import.meta.url), "utf8");
for (const feature of ["read", "goals"]) {
  test("confirm local queue removal before disabling " + feature, async () => {
    const view = { focus() {} }, actions = {}, requests = [];
    const render = runInNewContext(
      source.slice(source.indexOf("async function policy()"), source.indexOf("let auditAfter")) + "policy",
      {
        state: { features: [feature], editable: true, locked: [], denied: [], revision: "R" },
        can: () => true, team: "lab", $: () => view, features: {}, esc: String,
        row: String, announce() {}, closeDialog() {}, task: fn => fn(),
        button(label, fn) { actions[label] = fn; return label; },
        show(_, body) { assert.match(body, /전송 대기 목록이 삭제/); },
        api(_, args) { requests.push(args); return {}; },
      },
    );
    await render();
    const toggle = () => view.onchange({ target: { dataset: { feature }, checked: false } });
    toggle();
    actions["취소"]();
    assert.equal(requests.length, 0);
    toggle();
    await actions["권한 끄기"]();
    assert.equal(requests.length, 1);
    assert.equal(requests[0].feature, feature);
    assert.equal(requests[0].enabled, false);
  });
}

test("administrator sees the affected scope before removing access", async () => {
  const actions = [];
  const nodes = {"#teamChoice": {value: "lab"}, "#members": {}, "#view": {}};
  const prompts = [];
  const admin = runInNewContext(
      source.slice(source.indexOf("async function admin()"), source.indexOf("let renderedApprovals")) + "admin",
      {
        api: () => ({
          users: {ada: {admin: true, active: true}, grace: {admin: false, active: true}},
          teams: {lab: {members: ["grace"], sources: [], deny: {}}},
          organization: "Org",
        }),
        state: {person: "ada"},
        $: selector => nodes[selector],
        button: (label, action) => { actions.push({label, action}); return label; },
        show: (title, content) => prompts.push({title, content}),
        form() {},
        esc: String,
        row: (label, controls) => label + controls,
      }
  );
  await admin();
  for (const label of ["사용 중지", "팀에서 제외"]) {
    actions.find(action => action.label === label).action();
  }
  assert.match(prompts[0].content, /이 계정 전체의 미전송 초안/);
  assert.match(prompts[1].content, /이 팀의 미전송 초안/);
  actions.find(action => action.label === "관리자 지정").action();
  assert.doesNotMatch(prompts[2].content, /전송 대기 목록/);
});
