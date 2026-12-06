# canonaut (Python)

Fast graph isomorphism, canonical forms and automorphism groups for Python.
canonaut is a safe Rust port of [nauty](https://pallini.di.uniroma1.it/),
shipped as prebuilt wheels for Linux, macOS and Windows with no C compiler or
nauty installation needed. The PyPI package and the
[Rust crate](https://github.com/um-univie/canonaut) share the name.

- **Isomorphism:** canonical forms, hashes and keys that are equal exactly
  when graphs are isomorphic; isomorphism tests and explicit node mappings;
  deduplication of large graph collections, in parallel.
- **Symmetry:** automorphism generators, vertex and edge orbits, and exact
  group orders.
- **Inputs:** edge lists with any hashable node labels, networkx graphs, NumPy
  edge arrays, SciPy sparse matrices, and graph6, sparse6 and digraph6 files.
- **Graph kinds:** directed graphs, vertex and edge colours (such as atom and
  bond types), multigraphs, hypergraphs, and a sparse backend for large
  graphs.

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
print(r.group_order)         # 8, exact
print(r.canonical_graph)     # the canonical form, as a Graph on 0..n-1

# Vertex colors (partition): vertices with different colors are never mapped
# onto each other by any automorphism, and the canonical form respects it.
r = canonaut.canonize(
    [(0,1), (1,2), (2,3)],
    colors={0: "red", 1: "red", 2: "blue", 3: "blue"},
)
print(r.num_orbits)          # 4 (colors broke the path's end-to-end symmetry)

# Automorphism generators, as {node: image_node} maps
r = canonaut.canonize([("a","b"),("b","c"),("c","d"),("d","a")])
print(r.generators)

# Orbits, grouped by original node label
print(r.orbits)               # [['a','b','c','d']] for the 4-cycle

# Isomorphism test; the two graphs may use different labels
canonaut.are_isomorphic(
    [("p","q"),("q","r"),("r","s"),("s","p")],
    [(1,2),(2,3),(3,4),(4,1)],
)  # True

# Results compare equal exactly when the graphs are isomorphic
canonaut.canonize([(0, 1), (1, 2)]) == canonaut.canonize([("x", "y"), ("y", "z")])  # True
key = r.canonical_bytes()     # the same comparison as a bytes key
r.canonical_hash()            # SHA-256 hex digest of it, for databases

# networkx graphs work directly (duck-typed, no hard dependency)
import networkx as nx
r = canonaut.canonize(nx.petersen_graph())
```

### Isomorphisms and classes

```python
canonaut.isomorphism([("a","b"), ("b","c")], [(1, 2), (0, 1)])
# {'a': 0, 'b': 1, 'c': 2} (or the reverse): maps edges onto edges

classes = canonaut.isomorphism_classes(graphs, threads=8)  # lists of graphs
reps = canonaut.unique(graphs)                             # first of each class
```

`isomorphism` returns `None` when the graphs are not isomorphic. Both it and
`are_isomorphic` take `colors1`/`colors2` and `edge_colors1`/`edge_colors2`.

### Automorphism groups

```python
group = canonaut.automorphism_group(nx.petersen_graph())
group.order                 # 120, exact for any size
group.orbits                # [[0, 1, ..., 9]]
group.generators            # [{node: image}, ...]
{v: (v + 1) % 5 if v < 5 else 5 + (v - 4) % 5 for v in range(10)} in group  # True
group[0]                    # the identity; indexing never lists the group
group.random()              # a uniformly random automorphism
for automorphism in group:  # lazily, one {node: image} dict at a time
    ...
```

The group is a stabilizer chain, so its order, membership tests, indexing
and random elements are cheap even for groups far too large to list (such
as the 40! automorphisms of 40 isolated vertices). `canonize(...)` results
give the same group with `.automorphism_group()`.

`result.edge_orbits` groups the edges the same way: edges that some
automorphism maps onto each other share a group.

```python
r = canonaut.canonize([(0, 1), (1, 2), (2, 3), (3, 0), (0, 2)])  # a 4-cycle with a chord
r.edge_orbits               # [[(1, 0), (1, 2), (3, 0), (3, 2)], [(0, 2)]]
```

### Hypergraphs

```python
fano = [(1, 2, 3), (1, 4, 5), (1, 6, 7), (2, 4, 6), (2, 5, 7), (3, 4, 7), (3, 5, 6)]
r = canonaut.canonize_hypergraph(fano)
r.group_order               # 168
r.canonical_hyperedges      # [(0, 1, 2), (0, 3, 4), ...], equal for isomorphic hypergraphs
r.orbits, r.edge_orbits     # vertex orbits, and hyperedge orbits as hyperedge ids
```

`canonize_hypergraph` canonizes the incidence graph, with vertices and
hyperedges colored apart, so two results are equal exactly when the
hypergraphs are isomorphic. Hyperedges may repeat and keep their
multiplicity; a mapping `{edge_id: vertices}` names them, otherwise they are
numbered. `colors` and `edge_colors` color vertices and hyperedges. The group
order counts permutations of the vertices, so swapping identical hyperedges
does not count.

### Graphs and files

```python
g = canonaut.Graph(5, [(0, 1), (1, 2)])         # keeps the isolated 3 and 4
canonaut.canonize(g)

for g in canonaut.read_graphs("graphs.g6"):     # read lazily; path, bytes or file
    ...
canonaut.write_graphs(unique, "classes.s6", format="sparse6")
canonaut.decode(":Bf")                          # Graph(3, [(0, 1)])
canonaut.encode(nx.petersen_graph())            # b'IheA@GUAo\n'
```

`read_graphs` detects graph6, sparse6 and digraph6 per line and yields
`Graph`s (directed for digraph6). `encode` and `write_graphs` default to
digraph6 for directed graphs, sparse6 for graphs with loops, and graph6
otherwise. A `Graph` can carry `colors` and `edge_colors`, which are used
unless a call passes its own; `g.to_networkx()` converts it.
`CanonResult.canonical_graph` is a `Graph`, and canonizing it gives the same
result again.

### Generating graphs, graph6 and group orders

```python
# One graph per isomorphism class (ported from nauty's geng), streamed as edge lists
for edges in canonaut.enumerate_graphs(7, connected=True, max_degree=3):
    ...
canonaut.count_graphs(10)                         # (12005168, [counts per edge count])
canonaut.count_graphs(10, triangle_free=True)[0]  # 12172; also square_free, bipartite

list(canonaut.enumerate_graphs(4, graph6=True))          # 11 records, e.g. b'C?'
list(canonaut.enumerate_graphs(4, as_graph=True))        # 11 Graphs

# Exact automorphism group order, as a Python int
canonaut.automorphism_group_order(nx.petersen_graph())  # 120
```

`enumerate_graphs` runs ahead on a background thread without holding the
GIL; breaking out of the loop stops it. Its edge lists leave out isolated
vertices; `as_graph=True` yields `Graph`s, which keep them. The package
ships type stubs (`py.typed`).

### Many graphs at once

```python
results = canonaut.canonize_many(graphs, threads=8)   # list[CanonResult]
unique = {r.canonical_bytes() for r in results}
```

`canonize_many` translates the graphs on the calling thread, then canonizes
them in Rust on several threads without holding the GIL. The results are the
same as calling `canonize` on each graph. `nodes=`, `colors=` and
`edge_colors=` take one value (or `None`) per graph; `colors` and
`edge_colors` can also be one attribute name for all graphs. On small graphs
the Python-side translation takes most of the time, so the gain grows with
the size of the graphs.

### NumPy and SciPy

An integer NumPy array of shape `(m, 2)` is an edge list, and a SciPy sparse
matrix or array is an adjacency matrix with an edge for every nonzero entry.
Both are read in Rust from their raw data, with no Python object per edge,
which makes `canonize_many` on 60-vertex graphs about 1.6 times as fast as
with lists of tuples. Neither library is a dependency.

```python
import numpy as np, scipy.sparse as sp

canonaut.canonize(np.array([[0, 1], [1, 2], [2, 0]])).group_order    # 6

bonds = sp.csr_array(np.array([[0, 2, 0], [2, 0, 1], [0, 1, 0]]))
r = canonaut.canonize(bonds, nodes=["C1", "C2", "O"], edge_colors="weight")
r.canonical_edge_colors                                              # [2, 1]
```

Array nodes keep edge-list semantics: the integers are node labels, numbered
in order of first appearance. A matrix has the vertices `0..n-1`, or the
labels given as `nodes`, one per row. For an undirected graph give a
symmetric matrix (or one triangle); `edge_colors="weight"` uses the entries
as edge colors. Vertex and edge colors may also be NumPy arrays.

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
For networkx graphs, `colors` and `edge_colors` can name an attribute
instead: `canonize(molecule, colors="element", edge_colors="order")`. On a
multigraph, a named edge attribute gives each pair the tuple of its parallel
edges' values.
Automorphisms and isomorphisms preserve edge colors, and
`canonical_edge_colors` gives the color of each canonical edge. A
`networkx.MultiGraph` or `MultiDiGraph` uses each edge's multiplicity as its
color. Edge colors use nauty's layering method on the sparse backend, so the
canonical form of an edge-colored graph differs from that of the plain graph
even when all edges have one color. Duplicate pairs in a plain edge list
still denote a single edge.

### Dense and sparse backends

canonaut has two search backends: a dense one on an adjacency bit matrix and
a sparse one on adjacency lists. `canonize` picks the sparse backend when the
graph has at least 64 vertices and an average degree below `0.6 * sqrt(n)`,
where it is faster: a 4096-vertex cycle takes 1.4 ms instead of 1 s, and a
2048-vertex graph of average degree 6 takes 1.3 ms instead of 12 ms. The two
backends give different canonical forms, both valid. The choice depends only
on the number of vertices and of distinct edges, so isomorphic graphs always
get the same backend and compare equal. `backend="dense"` or `"sparse"`
fixes the backend; `"dense"` reproduces the canonical forms of canonaut 1.2.0.
`result.backend` says which one ran.

```python
r = canonaut.canonize([(i, (i + 1) % 5000) for i in range(5000)])
r.backend, r.group_order       # ('sparse', 10000)
```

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
| `positions` | `dict` | Inverse of `labeling`: `positions[node]` is the node's canonical position |
| `canonical_graph` | `Graph` | The canonical form on `0..n-1`, with colors |
| `orbits` | `list[list]` | Automorphism-group orbits, as groups of original nodes |
| `canonical_edges` | `list[tuple[int,int]]` | Edges of the canonical form, in canonical-position (`0..n-1`) space; both orientations for plain undirected graphs |
| `canonical_edge_colors` | `list` or `None` | Color of each canonical edge, for edge-colored graphs and multigraphs |
| `group_order` | `int` | Exact order of the automorphism group |
| `backend` | `str` | `"dense"` or `"sparse"`, the backend that ran |
| `group_size1`, `group_size2` | `float`, `int` | `\|Aut(G)\| ~= group_size1 * 10**group_size2` |
| `edge_orbits` | `list[list[tuple]]` | Automorphism-group orbits on the edges |
| `num_orbits`, `num_edge_orbits`, `num_generators` | `int` | |
| `generators` | `list[dict]` | Automorphism generators as `{node: image_node}` maps |
| `.automorphism_group()` | `AutomorphismGroup` | The group, from the generators |
| `.canonical_bytes()` | `bytes` | Hashable canonical key |
| `.canonical_hash()` | `str` | SHA-256 hex digest of the key |

Results compare and hash by `canonical_bytes()`, so `==` means isomorphic.

The list attributes are converted on first access and then cached, so a
result used only for `canonical_bytes()` costs little.

Results, `Graph` and `AutomorphismGroup` can be pickled, so they work with
`multiprocessing`, `concurrent.futures` and disk caches. A pickled group
stores its generators and rebuilds its stabilizer chain when loaded.
