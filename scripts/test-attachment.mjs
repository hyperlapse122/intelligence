import { File } from "node:buffer";
import { webcrypto as crypto } from "node:crypto";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { runInNewContext } from "node:vm";

const source = readFileSync(new URL("../apps/orbit/workspace/conversation.js", import.meta.url), "utf8");

test("a blank text attachment needs a description and counts Unicode scalars", async () => {
  const field = () => ({value: "", setCustomValidity(error) { this.error = error; }});
  const file = field(), description = field();
  const upload = {elements: {file, description}, reset() { file.files = []; }};
  const saved = [];
  let submit;
  description.reportValidity = () => assert.match(description.error, /설명/);
  await runInNewContext(source + "\nconversation()", {
    epoch: 0, team: null, can: k => ["read", "memory"].includes(k),
    $: k => k === "#capture" ? upload : {}, button() {}, row() {}, empty() {},
    form(id, fn) { if (id === "#capture") submit = fn; },
    async api(op, args) { if (op === "capture") saved.push(args); return {goals: {}}; },
    announce() {}, crypto, btoa, TextDecoder,
  });
  const selected = new File([" ".repeat(2048) + "later"], "notes.txt", {type: "text/plain"});
  file.files = [selected];
  file.onchange();
  await submit({file: selected, description: ""});
  assert.equal(saved.length, 0);
  const note = "🌏".repeat(2048);
  description.value = note + "x";
  description.oninput();
  assert.match(description.error, /2,048/);
  description.value = note;
  description.oninput();
  assert.equal(description.error, "");
  await submit({file: selected, description: note});
  assert.equal(saved[0].description, note);
});

test("conversation forms wait for history and recover even if history fails", async () => {
  for (const fail of [false, true]) {
    let finish;
    const history = new Promise((resolve, reject) => {
      finish = () => fail ? reject(Error("history")) : resolve({items: []});
    });
    const chat = {elements: {query: {}}};
    const capture = {elements: {file: {}, description: {}}};
    const pending = runInNewContext(source + "\nconversation()", {
      epoch: 0, team: null, can: () => true,
      $: k => ({"#chat": chat, "#capture": capture})[k] ?? {},
      button() {}, row() {}, form() {}, empty() {},
      api: op => op === "chat_history" ? history : Promise.resolve({goals: {}}),
    });
    await Promise.resolve();
    for (const form of [chat, capture]) assert.equal(form.inert, true);
    finish();
    if (fail) await assert.rejects(pending, /history/);
    else await pending;
    for (const form of [chat, capture]) assert.equal(form.inert, false);
  }
});
