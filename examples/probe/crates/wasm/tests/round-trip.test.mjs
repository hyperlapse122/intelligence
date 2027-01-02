// WASM_BINDINGS is the output of `wasm-bindgen --target nodejs`.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { resolve } from 'node:path';
import { test } from 'node:test';

const { readNote, readSave, writeSave } = createRequire(import.meta.url)(resolve(process.env.WASM_BINDINGS, 'probe_wasm.js'));
const shared = JSON.parse(readFileSync(new URL('../../../tests/round-trip.json', import.meta.url), 'utf8'));

test('a note survives the round trip through WebAssembly', () => {
  const { request, text, version } = shared.save;
  const body = writeSave(request, text, version);
  assert.equal(body, shared.body);
  const save = readSave(body);
  assert.deepEqual([save.request, save.text, save.version], [request, text, version]);
  const note = readNote(shared.answer);
  assert.deepEqual([note.text, note.version, note.summary], [text, 3, shared.summary]);
  assert.throws(() => writeSave(request, shared.blank, version), /empty/);
});
