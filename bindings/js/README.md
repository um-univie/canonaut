# canonaut (JavaScript)

Graph isomorphism, canonical labeling and automorphism groups in
WebAssembly. canonaut is a safe Rust port of
[nauty](https://pallini.di.uniroma1.it/); this package runs it in Node.js
and in browsers, with no native dependencies. The same library is on
[crates.io](https://crates.io/crates/canonaut) and
[PyPI](https://pypi.org/project/canonaut/).

```sh
npm install canonaut
```

## Usage

Graphs have vertices `0..n-1`. Edges are `[u, v]` pairs, or flat as
`[u0, v0, u1, v1, ...]` or a `Uint32Array`.

```js
const canonaut = require('canonaut');

const square = [[0, 1], [1, 2], [2, 3], [3, 0]];
const r = canonaut.canonize(4, square);
r.groupOrder;        // 8n, exact, as a BigInt
r.numOrbits;         // 1
r.labeling;          // vertices in canonical order
r.canonicalEdges;    // the canonical graph, flat
r.generators;        // automorphism generators

// Equal keys exactly when the graphs are isomorphic
canonaut.canonize(4, [0, 2, 2, 1, 1, 3, 3, 0]).canonicalKey === r.canonicalKey;  // true
canonaut.areIsomorphic(4, square, 4, [[0, 2], [2, 1], [1, 3], [3, 0]]);         // true

// Directed graphs, vertex colours, and the backend for large sparse graphs
canonaut.canonize(4, square, { directed: true }).groupOrder;          // 4n
canonaut.canonize(4, square, { colors: [1, 0, 0, 0] }).groupOrder;    // 2n
canonaut.canonize(4, square, { backend: 'sparse' }).backend;      // 'sparse'

// Edge colours, such as bond orders, and multigraphs
canonaut.canonize(4, square, { edgeColors: [1, 2, 1, 2] }).groupOrder;          // 4n
canonaut.canonize(3, [[0, 1], [0, 1], [1, 2], [2, 0]], { multigraph: true });  // a doubled edge

// graph6, sparse6 and digraph6
canonaut.toGraph6(3, [[0, 1], [1, 2], [2, 0]]);   // 'Bw'
canonaut.parseGraphs('Bw\nDQc\n');                // [{ n, edges, directed, format }, ...]

// All graphs on n vertices up to isomorphism
canonaut.countGraphs(8, { connected: true });     // 11117n
canonaut.enumerateGraphs(5);                      // 34 graph6 records
```

In a browser or a bundler, import the web build and initialise it first:

```js
import init, { canonize } from 'canonaut/web';
await init();
```

The package has TypeScript types. `"auto"`, the default backend, uses the
sparse algorithm for graphs with at least 64 vertices and an average degree
below 0.6 √n; the dense and sparse canonical forms differ, so compare keys
made with the same backend. Enumeration works up to 32 vertices.

## License

Apache-2.0.
