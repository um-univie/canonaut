// The Node.js build (CommonJS).
const test = require('node:test');
const assert = require('node:assert');
const { Worker } = require('node:worker_threads');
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
  assert.deepStrictEqual(Array.from(a.canonicalEdgeColors).sort(), [1, 1, 2, 2]);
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

test('canonical edges list both orientations with and without edge colours', () => {
  const pairs = (r) => {
    const flat = Array.from(r.canonicalEdges);
    return flat.filter((_, i) => i % 2 === 0).map((u, i) => [u, flat[2 * i + 1]]);
  };
  assert.deepStrictEqual(pairs(canonaut.canonize(2, [[0, 1]])), [[0, 1], [1, 0]]);
  const coloured = canonaut.canonize(3, [[0, 1], [1, 2], [2, 2]], { edgeColors: [5, 6, 7] });
  const edges = pairs(coloured);
  assert.strictEqual(edges.length, 5);
  const colourOf = new Map(edges.map((e, i) => [e.join(), coloured.canonicalEdgeColors[i]]));
  for (const [u, v] of edges) assert.strictEqual(colourOf.get(`${u},${v}`), colourOf.get(`${v},${u}`));
  const arc = canonaut.canonize(2, [[0, 1]], { directed: true, edgeColors: [1] });
  assert.strictEqual(arc.canonicalEdges.length, 2);
  // Keys stored by 1.3.0 stay valid.
  assert.strictEqual(canonaut.canonize(2, [[0, 1]], { edgeColors: [1] }).canonicalKey, 'ce:2:0,1::1');
});

test('a large edge-coloured star is canonized in one search', () => {
  const star = Array.from({ length: 400 }, (_, i) => [0, i + 1]);
  const start = performance.now();
  const r = canonaut.canonize(401, star, { edgeColors: star.map(() => 1) });
  assert.ok(performance.now() - start < 5000);
  assert.strictEqual(r.numOrbits, 2);
  assert.strictEqual(r.groupOrder, canonaut.canonize(401, star).groupOrder);
});

test('vertex counts are checked', () => {
  const calls = [
    (n) => canonaut.canonize(n, []),
    (n) => canonaut.areIsomorphic(n, [], 1, []),
    (n) => canonaut.areIsomorphic(1, [], n, []),
    (n) => canonaut.automorphismGroupOrder(n, []),
    (n) => canonaut.toGraph6(n, []),
    (n) => canonaut.toSparse6(n, []),
    (n) => canonaut.toDigraph6(n, []),
    (n) => canonaut.countGraphs(n),
    (n) => canonaut.enumerateGraphs(n),
  ];
  for (const call of calls) {
    for (const n of [2.5, NaN, -1, Infinity, '3', undefined, null]) {
      assert.throws(() => call(n), /number of vertices must be a non-negative integer/);
    }
    assert.throws(() => call(2 ** 32), /not below/);
  }
  for (const backend of ['auto', 'dense', 'sparse']) {
    assert.throws(() => canonaut.canonize(2 ** 30, [], { backend }), /does not fit/);
  }
  assert.throws(() => canonaut.toGraph6(2 ** 20, []), /does not fit/);
  assert.throws(() => canonaut.toSparse6(2 ** 30, []), /does not fit/);
  // The module still works.
  assert.strictEqual(canonaut.canonize(0, []).groupOrder, 1n);
});

test('short sparse6 records with huge orders are errors', () => {
  assert.throws(() => canonaut.parseGraphs('Bw\n:~~@?????'), /line 2.*supported limit/);
  assert.throws(() => canonaut.parseGraphs(':~~C?????'), /line 1.*supported limit/);
});

test('deep searches do not exhaust the call stack', async () => {
  // A small stack makes a search 1000 levels deep enough.
  const source = `
    const canonaut = require(${JSON.stringify(require.resolve('../pkg/node/canonaut.js'))});
    for (const backend of ['dense', 'sparse']) canonaut.canonize(1000, [], { backend });`;
  const worker = new Worker(source, { eval: true, resourceLimits: { stackSizeMb: 0.5 } });
  const code = await new Promise((resolve, reject) => {
    worker.on('error', reject);
    worker.on('exit', resolve);
  });
  assert.strictEqual(code, 0);
});
