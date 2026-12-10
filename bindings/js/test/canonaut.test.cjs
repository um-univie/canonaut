// The Node.js build (CommonJS).
const test = require('node:test');
const assert = require('node:assert');
const canonaut = require('../pkg/node/canonaut.js');

const cycle = (n) => Array.from({ length: n }, (_, i) => [i, (i + 1) % n]);

test('isomorphic graphs share a canonical key', () => {
  const a = canonaut.canonize(4, [[0, 1], [1, 2], [2, 3], [3, 0]]);
  const b = canonaut.canonize(4, [0, 2, 2, 1, 1, 3, 3, 0]);
  assert.strictEqual(a.canonicalKey, b.canonicalKey);
  assert.notStrictEqual(a.canonicalKey, canonaut.canonize(4, [[0, 1], [1, 2], [2, 3]]).canonicalKey);
  assert.ok(canonaut.areIsomorphic(4, cycle(4), 4, new Uint32Array([0, 2, 2, 1, 1, 3, 3, 0])));
  assert.ok(!canonaut.areIsomorphic(4, cycle(4), 5, cycle(5)));
});

test('the automorphism group is exact', () => {
  const r = canonaut.canonize(6, cycle(6));
  assert.strictEqual(r.groupOrder, 12n);
  assert.strictEqual(r.numOrbits, 1);
  assert.ok(r.generators.length >= 1);
  assert.strictEqual(canonaut.automorphismGroupOrder(30, []), 265252859812191058636308480000000n);
  assert.strictEqual(canonaut.automorphismGroupOrder(6, cycle(6), { directed: true }), 6n);
});

test('labeling and positions are inverse permutations', () => {
  const r = canonaut.canonize(5, [[0, 1], [1, 2], [3, 4]]);
  const { labeling, positions } = r;
  for (let i = 0; i < 5; i++) assert.strictEqual(positions[labeling[i]], i);
  assert.strictEqual(r.canonicalEdges.length, 6 * 2);
});

test('colours restrict the group', () => {
  const path = [[0, 1], [1, 2], [2, 3]];
  assert.strictEqual(canonaut.canonize(4, path).groupOrder, 2n);
  assert.strictEqual(canonaut.canonize(4, path, { colors: [1, 0, 0, 0] }).groupOrder, 1n);
  assert.notStrictEqual(
    canonaut.canonize(4, path, { colors: [1, 0, 0, 0] }).canonicalKey,
    canonaut.canonize(4, path, { colors: [0, 1, 0, 0] }).canonicalKey,
  );
});

test('edge colours and parallel edges', () => {
  // Propene-like chains: the double bond at either end is the same graph.
  const a = canonaut.canonize(3, [[0, 1], [1, 2]], { edgeColors: [2, 1] });
  const b = canonaut.canonize(3, [[0, 1], [1, 2]], { edgeColors: [1, 2] });
  assert.strictEqual(a.canonicalKey, b.canonicalKey);
  assert.deepStrictEqual(Array.from(a.canonicalEdgeColors).sort(), [1, 2]);
  assert.strictEqual(a.groupOrder, 1n);
  assert.strictEqual(canonaut.canonize(4, cycle(4), { edgeColors: [1, 2, 1, 2] }).groupOrder, 4n);
  assert.notStrictEqual(
    canonaut.canonize(4, cycle(4), { edgeColors: [1, 2, 1, 2] }).canonicalKey,
    canonaut.canonize(4, cycle(4), { edgeColors: [1, 1, 2, 2] }).canonicalKey,
  );
  // A triangle with one doubled edge keeps only the swap of its ends.
  const doubled = [[0, 1], [1, 0], [1, 2], [2, 0]];
  assert.strictEqual(canonaut.canonize(3, doubled, { multigraph: true }).groupOrder, 2n);
  assert.strictEqual(canonaut.automorphismGroupOrder(3, doubled, { multigraph: true }), 2n);
  assert.ok(canonaut.areIsomorphic(3, doubled, 3, [[2, 1], [2, 1], [0, 1], [0, 2]], { multigraph: true }));
  assert.ok(!canonaut.areIsomorphic(3, doubled, 3, cycle(3), { multigraph: true }));
  assert.strictEqual(canonaut.canonize(3, cycle(3)).canonicalEdgeColors, undefined);
});

test('large sparse graphs use the sparse backend', () => {
  const big = canonaut.canonize(4096, cycle(4096));
  assert.strictEqual(big.backend, 'sparse');
  assert.strictEqual(big.groupOrder, 8192n);
  assert.strictEqual(canonaut.canonize(4096, cycle(4096), { backend: 'dense' }).groupOrder, 8192n);
});

test('graph6, sparse6 and digraph6 round-trip', () => {
  assert.strictEqual(canonaut.toGraph6(3, [[0, 1], [1, 2], [2, 0]]), 'Bw');
  const records = [
    canonaut.toGraph6(5, cycle(5)),
    canonaut.toSparse6(5, [...cycle(5), [2, 2]]),
    canonaut.toDigraph6(3, [[0, 1], [1, 2]]),
  ].join('\n');
  const graphs = canonaut.parseGraphs(records + '\n\n');
  assert.deepStrictEqual(graphs.map((g) => g.format), ['graph6', 'sparse6', 'digraph6']);
  assert.deepStrictEqual(graphs.map((g) => g.n), [5, 5, 3]);
  assert.strictEqual(graphs[1].edges.length, 12);
  assert.ok(graphs[2].directed);
  assert.ok(canonaut.areIsomorphic(5, graphs[0].edges, 5, cycle(5)));
});

test('enumeration matches OEIS', () => {
  assert.strictEqual(canonaut.countGraphs(7), 1044n);
  assert.strictEqual(canonaut.countGraphs(7, { connected: true }), 853n);
  assert.strictEqual(canonaut.countGraphs(8, { triangleFree: true }), 410n);
  const graphs = canonaut.enumerateGraphs(5);
  assert.strictEqual(graphs.length, 34);
  assert.strictEqual(new Set(graphs).size, 34);
  assert.strictEqual(canonaut.enumerateGraphs(9, { limit: 10 }).length, 10);
});

test('bad input raises', () => {
  assert.throws(() => canonaut.canonize(3, [[0, 3]]), /not below 3/);
  assert.throws(() => canonaut.canonize(3, [0, 1, 2]), /even number/);
  assert.throws(() => canonaut.canonize(3, [], { colors: [0, 1] }), /colors has 2 entries/);
  assert.throws(() => canonaut.canonize(3, [], { backend: 'fast' }), /backend must be/);
  assert.throws(() => canonaut.canonize(3, [[0, 1]], { edgeColors: [1, 2] }), /edgeColors has 2 entries/);
  assert.throws(() => canonaut.canonize(3, [[0, 1]], { edgeColors: [1], multigraph: true }), /cannot be combined/);
  assert.throws(() => canonaut.areIsomorphic(2, [[0, 1]], 2, [[0, 1]], { edgeColors: [1] }), /takes no colours/);
  assert.throws(() => canonaut.toGraph6(2, [[1, 1]]), /loops/);
  assert.throws(() => canonaut.parseGraphs('Bw\n!!!\n'), /line 2/);
});
