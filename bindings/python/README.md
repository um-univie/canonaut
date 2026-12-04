# canonaut (Python)

Graph canonicalization and automorphism groups: Python bindings for
[canonaut](https://github.com/um-univie/canonaut), a safe Rust port of
[nauty](https://pallini.di.uniroma1.it/). The PyPI package and the Rust crate
share the name.

## Install

```
pip install canonaut
```

## Usage

Nodes can be any hashable value, such as ints, strings or tuples, so there is
no need to relabel a graph to `0..n-1` first.

```python
import canonaut

# Canonize a 4-cycle with arbitrary node labels
r = canonaut.canonize([("a","b"), ("b","c"), ("c","d"), ("d","a")])
print(r.num_orbits)          # 1  (vertex-transitive)
print(r.group_size1, r.group_size2)  # |Aut| ~= group_size1 * 10**group_size2
print(r.canonical_edges)     # edges of the canonical form (0..n-1 index space)

# Vertex colors (partition): vertices with different colors are never mapped
# onto each other by any automorphism, and the canonical form respects it.
r = canonaut.canonize(
    [(0,1), (1,2), (2,3)],
    colors={0: "red", 1: "red", 2: "blue", 3: "blue"},
)
print(r.num_orbits)          # 4 (colors broke the path's end-to-end symmetry)

# Automorphism generators, as {node: image_node} maps
r = canonaut.canonize([("a","b"),("b","c"),("c","d"),("d","a")], generators=True)
print(r.generators)

# Orbits, grouped by original node label
print(r.orbits)               # [['a','b','c','d']] for the 4-cycle

# Isomorphism test; the two graphs may use different labels
canonaut.are_isomorphic(
    [("p","q"),("q","r"),("r","s"),("s","p")],
    [(1,2),(2,3),(3,4),(4,1)],
)  # True

# Hashable canonical key: equal if and only if the graphs are isomorphic
key = r.canonical_bytes()

# networkx graphs work directly (duck-typed, no hard dependency)
import networkx as nx
r = canonaut.canonize(nx.petersen_graph())
```

### Generating graphs, graph6 and group orders

```python
# One graph per isomorphism class (ported from nauty's geng), streamed as edge lists
for edges in canonaut.enumerate_graphs(7, connected=True, max_degree=3):
    ...
canonaut.count_graphs(10)                         # (12005168, [counts per edge count])
canonaut.count_graphs(10, triangle_free=True)[0]  # 12172; also square_free, bipartite

# graph6 I/O
canonaut.to_graph6([("a","b"), ("b","c"), ("c","a")])   # b'Bw\n'
canonaut.from_graph6(open("graphs.g6", "rb").read())     # [(n, edges), ...]
list(canonaut.enumerate_graphs(4, graph6=True))          # 11 records, e.g. b'C?'

# Exact automorphism group order (Python int; None beyond 2**128 - 1)
canonaut.automorphism_group_order(nx.petersen_graph())  # 120
```

`enumerate_graphs` runs ahead on a background thread without holding the
GIL; breaking out of the loop stops it. The package ships type stubs (`py.typed`).

### Many graphs at once

```python
results = canonaut.canonize_many(graphs, threads=8)   # list[CanonResult]
unique = {r.canonical_bytes() for r in results}
```

`canonize_many` translates the graphs on the calling thread, then canonizes
them in Rust on several threads without holding the GIL. The results are the
same as calling `canonize` on each graph. `nodes=` takes one node list (or
`None`) per graph. Vertex colors, edge colors and multigraphs need
`canonize`. On small graphs the Python-side translation takes most of the
time, so the gain grows with the size of the graphs.

### Isolated vertices

`nodes=` includes vertices with no edges at all:

```python
canonaut.canonize([("a","b")], nodes=["a", "b", "isolated"])
```

### Directed graphs

```python
canonaut.canonize(edges, directed=True)
```

Detected automatically for graph-like objects exposing `.is_directed()` (e.g.
`networkx.DiGraph`).

### Edge colors and multigraphs

```python
# Acetaldehyde's heavy atoms: a single C-C bond and a double C=O bond.
canonaut.canonize(
    [("C1", "C2"), ("C2", "O")],
    colors={"C1": "C", "C2": "C", "O": "O"},
    edge_colors={("C1", "C2"): 1, ("C2", "O"): 2},
)
```

`edge_colors` is a dict `{(u, v): color}` or a list aligned with the edges.
Automorphisms and isomorphisms preserve edge colors, and
`canonical_edge_colors` gives the color of each canonical edge. A
`networkx.MultiGraph` or `MultiDiGraph` uses each edge's multiplicity as its
color. Edge colors use nauty's layering method on the sparse backend, so the
canonical form of an edge-colored graph differs from that of the plain graph
even when all edges have one color. Duplicate pairs in a plain edge list
still denote a single edge.

### Fixed vertex colors and canonical keys

Color values are fixed labels: an isomorphism must map each color to the same
value in the other graph. Supported labels are integers, floats (except NaN),
strings, bytes, `None`, and tuples/frozensets containing these. Python-equal
numeric values such as `1` and `1.0` denote the same color. `None` and missing
dictionary entries share the implicit uncolored label. Map custom color objects
to stable labels before calling `canonize`.

`canonical_bytes()` includes graph order, directedness, and fixed colors as well
as canonical adjacency. Its versioned format has changed; regenerate previously
stored keys. The high-level and raw APIs have separate color encodings, so compare
keys produced through the same API. `canonical_edges` alone does not encode colors.

## Low-level API

`canonaut.raw` exposes the compiled extension directly: `0..n-1` integer
vertex indices only, no node-label translation. Use it if you already have
integer-labeled graphs and want to skip that overhead:

```python
r = canonaut.raw.canonize(4, [(0,1),(1,2),(2,3)], colors=[0,0,1,1])
```

## `CanonResult`

| Attribute | Type | Meaning |
|---|---|---|
| `labeling` | `list` | Original nodes in canonical order: `labeling[i]` is the node at canonical position `i` |
| `orbits` | `list[list]` | Automorphism-group orbits, as groups of original nodes |
| `canonical_edges` | `list[tuple[int,int]]` | Edges of the canonical form, in canonical-position (`0..n-1`) space |
| `group_size1`, `group_size2` | `float`, `int` | `\|Aut(G)\| ~= group_size1 * 10**group_size2` |
| `num_orbits`, `num_generators` | `int` | |
| `generators` | `list[dict]` | Automorphism generators as `{node: image_node}` maps (only when `generators=True`) |
| `.canonical_bytes()` | `bytes` | Hashable canonical key |
| `canonical_edge_colors` | `list` or `None` | Color of each canonical edge, for edge-colored graphs and multigraphs |

The list attributes are converted on first access and then cached, so a
result used only for `canonical_bytes()` costs little.
