// The web build (ES module), loaded in Node from the module's bytes.
import test from 'node:test';
import assert from 'node:assert';
import { readFileSync } from 'node:fs';
import { initSync, canonize, countGraphs, toGraph6 } from '../pkg/web/canonaut.js';

initSync({ module: readFileSync(new URL('../pkg/web/canonaut_bg.wasm', import.meta.url)) });

test('the web build canonizes, encodes and counts', () => {
  const square = [[0, 1], [1, 2], [2, 3], [3, 0]];
  assert.strictEqual(canonize(4, square).groupOrder, 8n);
  assert.strictEqual(toGraph6(3, [[0, 1], [1, 2], [2, 0]]), 'Bw');
  assert.strictEqual(countGraphs(6), 156n);
});
