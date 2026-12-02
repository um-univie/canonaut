<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)"
            srcset="https://raw.githubusercontent.com/um-univie/canonaut/v1.0.0/assets/logo-dark.png">
    <img src="https://raw.githubusercontent.com/um-univie/canonaut/v1.0.0/assets/logo.png"
         alt="canonaut" width="380">
  </picture>
</p>

<p align="center">
  <a href="https://crates.io/crates/canonaut"><img alt="crates.io" src="https://img.shields.io/crates/v/canonaut.svg"></a>
  <a href="https://docs.rs/canonaut"><img alt="docs.rs" src="https://img.shields.io/docsrs/canonaut"></a>
  <a href="https://pypi.org/project/canonaut/"><img alt="PyPI" src="https://img.shields.io/pypi/v/canonaut"></a>
  <a href="https://github.com/um-univie/canonaut/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/um-univie/canonaut/actions/workflows/ci.yml/badge.svg"></a>
  <img alt="License" src="https://img.shields.io/badge/license-Apache--2.0-blue.svg">
</p>

A safe, native Rust implementation of [nauty](https://pallini.di.uniroma1.it/) — McKay's algorithm for computing graph automorphism groups and canonical labelings.

Given a graph, `canonaut` finds:
- **Canonical form** — a unique representative of the isomorphism class; two graphs are isomorphic iff their canonical forms are identical
- **Automorphism group** — generators of the symmetry group, plus orbit information and group size

## `geng` — generating nonisomorphic graphs

The native generator streams one representative of each simple undirected
graph isomorphism class, without retaining the output set.

```rust
use canonaut::enumerate::{GraphEnumerator, EnumerateOptions};
use std::ops::ControlFlow;

let mut options = EnumerateOptions::new(6);
options.connected = true;
let mut generator = GraphEnumerator::new(options).unwrap();
let stats = generator.generate(|graph| {
    // Borrowed adjacency: one MSB-first machine word per vertex.
    // Copy it here to retain a graph, or call graph.write_graph6(&mut writer).
    assert_eq!(graph.order(), 6);
    ControlFlow::Continue(()) // Break(()) stops early
}).unwrap();
assert_eq!(stats.graphs, 112);
```

`EnumerateOptions` supports inclusive `min_edges`, `max_edges`, `min_degree`, and
`max_degree` bounds, `connected`, `canonical` output, and the restricted
classes `triangle_free`, `square_free` (no 4-cycles) and `bipartite`.
`generate_pruned` accepts C geng's `PREPRUNE`/`PRUNE` hooks for other
hereditary classes. `count()` enumerates
without encoding output. Each run returns a total and edge-count histogram;
the generator can be reused after completion or early termination. Impossible
constraints produce zero graphs; reversed explicit intervals return an error.

```sh
cargo run --release --bin canonaut-enum -- -c 8 > connected8.g6
cargo run --release --bin canonaut-enum -- -qu -d3 -D3 10
cargo run --release --bin canonaut-enum -- -l 7 8:12 > canonical7.g6
```

The CLI supports `-c`, `-t`, `-f`, `-b`, `-d#`, `-D#`, `-u`, `-l`, `-q`, `-g`, `-h`, and
`res/mod`; see
`canonaut-enum --help`. Graph6 is the default output, one graph per line. `-u` counts
only and `-q` suppresses the stderr summary. An edge argument `E` means exactly
`E` edges; `MIN:MAX` is inclusive, with `MIN:0` meaning no upper bound when
`MIN > 0`, as in C geng. The library also provides `graph6::write_graph6` for
existing `DenseGraph` values.

Dense requests are generated through complements. Complementation is a
bijection on isomorphism classes that maps `e` edges to `n(n-1)/2 - e` and
degree `d` to `n - 1 - d`. Requests whose degree bounds are symmetric
(`min_degree + max_degree = n - 1`, including no degree bounds) generate only
graphs with at most half of the possible edges and also emit their
complements. Connected requests generate edge counts above half as
complements of graphs whose complement is connected. The output set is
unchanged; graphs from the dense side carry complement labels.

This first implementation supports orders 1–64 on 64-bit targets and 1–32 on
32-bit targets. Subset tables can grow exponentially; the default 256 MiB
table budget is checked before allocation. Use `table_memory_limit` or
`--table-memory-mib=N` to change it, or reduce the order/maximum degree.
Degree bounds are tightened automatically before sizing tables. Connected
requests with `n - 1` edges use a specialized tree-generation path.
Restricted classes are enforced while enumerating candidate neighbourhoods,
as in C geng: only neighbour sets without a triangle, a common neighbour or an
odd cycle through the new vertex are built. Sparse6 and other built-in classes
are not implemented. Python exposes generation as `canonaut.enumerate_graphs`.

`res` and `modulus` split a request into disjoint parts that together give
the whole output, as C geng's `res/mod` argument does (the parts themselves
differ from C's). `GraphEnumerator` is `Send`, so parts can run on separate threads:

```rust
let parts: u64 = 8;
let total: u64 = std::thread::scope(|scope| {
    let handles: Vec<_> = (0..parts)
        .map(|res| {
            let mut options = EnumerateOptions::new(10);
            options.res = res;
            options.modulus = parts;
            scope.spawn(move || GraphEnumerator::new(options).unwrap().count().unwrap().graphs)
        })
        .collect();
    handles.into_iter().map(|h| h.join().unwrap()).sum()
});
assert_eq!(total, 12_005_168);
```

```sh
for r in 0 1 2 3; do canonaut-enum -q 11 $r/4 > part$r.g6 & done; wait
```
Output order is not guaranteed to match C.
See [performance and validation](docs/performance.md) for timings and the
comparisons with C geng.

## `DenseGraph` — building a graph

`DenseGraph` stores adjacency as a flat bit-matrix and tracks its own directedness and (optional) vertex coloring.

```rust
use canonaut::structs::DenseGraph;

let mut graph = DenseGraph::new(4);
// 4-cycle: 0-1-2-3-0
graph.add_edge(0, 1);
graph.add_edge(1, 2);
graph.add_edge(2, 3);
graph.add_edge(3, 0);
```

A graph's directedness is fixed at construction: `DenseGraph::new` / `add_edge` for
undirected graphs, `DenseGraph::new_directed` / `add_arc` for digraphs. Calling the
wrong one of `add_edge`/`add_arc` panics rather than silently producing a malformed
adjacency matrix.

## `CanonautManager` — high-level API

`CanonautManager` owns all working buffers and reuses them across calls. Repeated calls, including colored calls, allocate nothing once buffer capacities and search depth have been warmed up. Allocation counts are checked by `src/bin/memcheck` and the allocation regression test; see `repro/`.

### Canonicalization

```rust
use canonaut::structs::{CanonautManager, DenseGraph};

fn main() {
    let n = 4;
    let mut g = DenseGraph::new(n);
    g.add_edge(0, 1);
    g.add_edge(1, 2);
    g.add_edge(2, 3);
    g.add_edge(3, 0);

    let mut manager = CanonautManager::new(n).with_canonization();
    manager.canonize_graph(&g);

    println!("Orbits: {}", manager.statistics().number_of_orbits);
    println!("Canon:  {:?}", manager.canonical_graph);
}
```

`canonize_graph` reads `graph.is_directed()` and configures digraph mode automatically —
no separate builder call needed for digraphs.

### Automorphism group info

After `canonize_graph`, `statistics()` reports the group:

```rust
let stats = manager.statistics();
// Group size = stats.group_size1 * 10^stats.group_size2
println!("group size: {}e{}", stats.group_size1, stats.group_size2);
println!("orbits:     {}", stats.number_of_orbits);
println!("generators: {}", stats.number_of_generators);
```

### Batch canonicalization (reuse manager)

Buffers are only resized when the graph order increases:

```rust
let mut manager = CanonautManager::new(max_n).with_canonization();
for g in graph_database.iter() {
    manager.canonize_graph(g); // g: &DenseGraph
    // use manager.canonical_graph, .labeling(), .orbits() ...
}
```

### Isomorphism testing

Two graphs are isomorphic iff their canonical forms coincide. `is_isomorphic`
compares them, respecting directedness and attached colors, and
`canonical_key` returns a hashable key for indexing isomorphism classes:

```rust
use std::collections::HashSet;

let mut manager = CanonautManager::new(n);
assert!(manager.is_isomorphic(&g, &h));

let mut classes = HashSet::new();
for graph in graph_database.iter() {
    classes.insert(manager.canonical_key(graph)); // adjacency + canonical colors
}
```

### Vertex-colored (partitioned) canonicalization

Color values are fixed labels across graphs. Coloring constrains the search: vertices of different colors are never identified by
an automorphism, and the canonical form respects the coloring. Attach a coloring to
the graph itself with `set_colors` (picked up automatically by `canonize_graph`), or
pass colors explicitly per call with `canonize_with_colors` / `canonize_graph_with_colors`
to canonicalize the same graph under several different colorings.

```rust
let mut path_p4 = DenseGraph::new(4); // 0-1-2-3
path_p4.add_edge(0, 1);
path_p4.add_edge(1, 2);
path_p4.add_edge(2, 3);

let mut manager = CanonautManager::new(4).with_canonization();
manager.canonize_graph(&path_p4);
// uncolored: 2 orbits, |Aut| = 2

path_p4.set_colors(vec![0, 0, 1, 1]);
manager.canonize_graph(&path_p4);
// colored: 4 orbits, |Aut| = 1 (picked up automatically)
```

For colored isomorphism testing, `canonical_key` and `is_isomorphic` compare
both canonical adjacency and the canonical color sequence
`colors[manager.labeling()[i] as usize]`. Adjacency alone does not encode
coloring.

### Directed graphs

```rust
let mut g = DenseGraph::new_directed(4);
g.add_arc(0, 1);
g.add_arc(1, 2);
g.add_arc(2, 3);
g.add_arc(3, 0);

let mut manager = CanonautManager::new(4).with_canonization();
manager.canonize_graph(&g); // digraph mode set automatically
println!("|Aut| = {}", manager.statistics().group_size1); // 4.0
```

### Automorphism generators

Register a read-only callback with nauty's `userautomproc` argument order to receive
every generator permutation found. Both slices have length `n`:

```rust
fn on_automorphism(generator_number: u32, perm: &[u32], orbits: &[u32], num_orbits: u32, stabvert: u32, n: u32) {
    println!("{:?}", perm);
}

let mut manager = CanonautManager::new(4)
    .with_canonization()
    .with_automorphism_callback(on_automorphism);
```

To collect generators into local state, pass a closure instead. It receives
the same permutations, in the same order:

```rust
let mut generators: Vec<Vec<u32>> = Vec::new();
manager.canonize_graph_with_generators(&g, |perm| generators.push(perm.to_vec()));
```

`canonize_validated_with_generators` and
`SparseCanonautManager::canonize_graph_with_generators` take optional colors.
For the whole group, `automorphism_group_of_graph` returns a
`PermutationGroup` with its exact order and elements.

## Sparse graphs

`SparseCanonautManager` uses the native Rust port of nauty 2.8.9's sparse
backend. Input and canonical output take O(n + e) storage; no dense adjacency
matrix is built. It reuses its buffers across calls, including colored and
directed searches.

```rust
use canonaut::structs::{SparseGraph, SparseCanonautManager};

let graph = SparseGraph::from_edges(4, &[(0, 1), (1, 2), (2, 3), (3, 0)]);
let mut manager = SparseCanonautManager::new(4).with_canonization();
manager.canonize_graph(&graph);
assert_eq!(manager.statistics().group_size1, 8.0);

let colors = [0, 0, 1, 1];
manager.canonize_graph_with_colors(&graph, &colors);
```

For digraphs, use `SparseGraph::from_arcs(n, &arcs)` and configure the manager
with `.with_digraph()`. Sparse graphs do not store directedness or colors.
Undirected loops are supported and automatically enable nauty's digraph
checks. Constructors coalesce duplicate edges/arcs. Raw public CSR fields are
validated on every call; malformed rows, duplicate neighbors, unsupported
weights, and asymmetric undirected input are rejected. Unsorted rows and
non-overlapping gaps are accepted without modifying the input.

The manager exposes `labeling()`, `orbits()`, `statistics()`,
`with_automorphism_callback()`, `with_schreier()`, and
`take_canonical_graph()`, like the dense manager. The canonical graph is read
with `canonical_graph()`, which writes it out on first request, so searches
that need only the labeling, orbits or group skip that O(n + e) step.
Canonical sparse output has compact, sorted neighbor lists and can be compared
using `==`. For colored
graphs, also compare `colors[labeling[i]]` in canonical order.

**Dense and sparse canonical representatives can differ.** Use the same backend
and options for both graphs in an isomorphism comparison or persisted key.
The dense API and its existing canonical forms are unchanged. This addition
does not include Traces, weighted graphs, or sparse6 I/O. Python bindings
continue to use the dense backend.

## graph6 files

`graph6::Graph6Reader` streams `DenseGraph`s from any `BufRead`, so large
`geng` outputs need not fit in memory. Invalid records carry their line number
and reading continues; `graph6::write_graph6` writes one record.

```rust
use canonaut::graph6::Graph6Reader;
use std::collections::HashSet;
use std::io::BufReader;

let file = BufReader::new(std::fs::File::open("graphs.g6")?);
let mut manager = CanonautManager::new(64);
let mut classes = HashSet::new();
for graph in Graph6Reader::new(file) {
    classes.insert(manager.canonical_key(&graph?));
}
```

## Low-level API

Use `canonaut::structs::add_one_edge`/`add_one_arc` and `CanonautManager::canonize`
directly when working with raw adjacency slices instead of `DenseGraph` — e.g. when
integrating with `graph6` I/O (`canonaut::graph6`) or other external representations.

```rust
use canonaut::structs::{CanonautManager, add_one_edge};
use canonaut::utilities::words_needed;

let n = 6;
let m = words_needed(n) as u32;

// Build a cycle C6
let mut g = vec![0usize; n * m as usize];
for i in 0..n {
    add_one_edge(&mut g, i, (i + 1) % n, m);
}

let mut manager = CanonautManager::new(n).with_canonization();
manager.canonize(&g);
let canon = manager.take_canonical_graph();
println!("{:?}", canon);
```

Raw adjacency is checked for valid dimensions and zero padding before search.
For repeated canonicalizations of the same graph, borrow a `ValidatedGraph`
once to avoid repeating validation or inferring dimensions on each call:

```rust
use canonaut::structs::{CanonautManager, ValidatedGraph};

let adjacency = canonaut::generators::generate_cycle_graph(65);
let graph = ValidatedGraph::new(&adjacency); // no copy or allocation
let mut manager = CanonautManager::new(65).with_canonization();
manager.canonize_validated(&graph);
let colors: Vec<u32> = (0..65).map(|v| v % 3).collect();
manager.canonize_validated_with_colors(&graph, &colors);
```

`ValidatedGraph::new` panics on malformed input; `ValidatedGraph::try_new`
returns a `GraphError` instead, for adjacency read from untrusted sources.
The view holds an immutable borrow, so its adjacency cannot change while it is
in use. Configure directedness on the manager with `with_digraph()`, as with
raw slices; this is also required for graphs with loops. Coloring is supplied
per call. Search kernels do not perform additional validation.

## Key types

| Type | Location | Purpose |
|------|----------|---------|
| `CanonautManager` | `canonaut::structs` | High-level manager; owns all buffers |
| `DenseGraph` | `canonaut::structs` | Dense graph container (adjacency + directedness + coloring) |
| `SparseGraph` | `canonaut::structs` | Sparse adjacency lists; bulk edge/arc constructors |
| `SparseCanonautManager` | `canonaut::structs` | Sparse canonicalization and automorphism groups |
| `ValidatedGraph` | `canonaut::structs` | Immutable raw adjacency view; validates once for repeated searches |
| `GraphError` | `canonaut::structs` | Why `ValidatedGraph::try_new` rejected raw adjacency |
| `CanonicalKey` | `canonaut::structs` | Hashable isomorphism-class key: canonical adjacency and colors |
| `Statistics` | `canonaut::structs` | Output: group size, orbit count, search tree stats |
| `add_one_edge` | `canonaut::structs` | Add undirected edge to a raw flat adjacency bitmatrix |
| `add_one_arc` | `canonaut::structs` | Add directed edge (arc) to a raw flat adjacency bitmatrix |
| `words_needed` | `canonaut::utilities` | Compute `m = ⌈n/word_bits⌉` |

## Running tests

```sh
cargo test
```

runs the library and regression tests without external tooling, including the
committed `test_data/smoke/` corpus: 1 965 graphs (n = 9…129, sampled across
every corpus below) whose canonical forms are compared byte-for-byte against
pynauty reference output.

The 28 ignored library tests compare against the *full* corpora, which are not
committed (~125 MB) but regenerate deterministically — the `.g6` files are
exact `geng`/`networkx` output, the `.ref` files pynauty ground truth:

```sh
./setup.sh                    # installs nauty + a Python venv, regenerates
                              # test_data/, then runs the full test suite

./setup.sh --skip-testdata    # skip all of the above, just build + `cargo test`

cargo test -- --include-ignored   # once test_data/ exists
```

Tests that need a corpus that isn't present skip with a message instead of
failing. Regenerate the committed sample with
`.venv-testdata/bin/python3 tools/gen_smoke_corpus.py`.

Lints and undefined-behaviour checks, as run in CI:

```sh
cargo clippy --all-targets --features dev-tools -- -D warnings
MIRIFLAGS=-Zmiri-disable-isolation cargo +nightly miri test --lib -- \
  --skip g6 --skip large --skip smoke --skip fuzz \
  --skip hard_instances --skip test_graphs --skip test_random --skip test_known
```

The Miri subset still enters every unsafe path (m = 1, 2, 3, 4 words per
vertex) via `tests::test_word_boundary_paths`; it takes about seven minutes,
whereas the corpus sweeps would take days.

## Hard instances

`canonaut::generators` also builds the standard refinement-blind families used
to stress the search rather than the refinement loops — `generate_cfi_graph`
(Cai–Fürer–Immerman, twisted or not), `generate_hadamard_graph` (Sylvester),
and `generate_paley_graph` (strongly regular). They are benchmarked by the
`hard` group and used as test ground truth.

## Reproducing the published measurements

`repro/` regenerates every table and figure in the paper — Criterion timings
with confidence intervals, peak RSS versus C nauty, and the allocation counts
behind the "no allocation in the steady state" claim. See `repro/README.md`.

## Benchmarks

The Criterion benchmarks compare against the C reference implementation. They
are gated behind the `c-nauty-bench` feature, which compiles a small C helper
and links the system libnauty (headers and library expected under
`/usr/local`):

```sh
cargo bench --features c-nauty-bench
```

A plain `cargo build` / `cargo test` has no C dependencies. Set
`NAUTY_INCLUDE_DIR` and `NAUTY_LIB_DIR` for installations outside `/usr/local`.
`cargo test --release --features c-nauty-bench --test c_reference` additionally
compares 68,600 cases against C nauty, including digraphs, colors, group orders,
orbits, and manager reuse across word boundaries.

`cargo test --release --features c-nauty-bench --test sparse_c_reference`
compares against C `sparsenauty`, including all digraphs with loops on four
vertices, colored graphs, symmetric families, the smoke corpus, and reuse
across word boundaries. It requires `nausparse.h` alongside the nauty headers.

With `GENG_REFERENCE` set to the C 2.8.9 `geng` executable,
`--test enumerate_c_reference --test enumerate_exhaustive_c` compare complete `geng`
output sets with C. The exhaustive suite checks every connectivity flag,
degree interval and edge interval through order 7 (over 20,000 requests), every
degree interval at order 8, minimal table budgets and early-stop prefixes:
each request's isomorphism classes, edge histogram and per-graph constraints,
in both output modes. Add `-- --include-ignored` for orders 9 and 10 and
larger regular, tree, matching and dense families.
Ordinary `cargo test` also checks sparse relabeling invariance, generators,
input validation, large sparse storage, allocation reuse, and a committed
C-reference regression case without requiring C dependencies.

For local performance builds, `RUSTFLAGS="-C target-cpu=native"` enables the
current CPU's instructions. Keep portable settings for binaries distributed to
other CPUs. See [performance and validation](docs/performance.md) for
measurements on several CPUs.

The supported Rust API is `CanonautManager`, graph containers, graph6 I/O and
public construction utilities. Search/refinement kernels, dispatch tables and
algorithm contexts are internal. Optional stabilizer pruning is available through
`CanonautManager::with_schreier()`. It uses nauty-style randomized expansion:
undiscovered stabilizer elements reduce pruning, without changing correctness.
It remains off by default because its overhead can outweigh the saved search.
Bitsets use the target's word size, so 32-bit targets such as wasm32 work too,
with the same canonical labelings as 64-bit ones.

## Python bindings

`bindings/python` (package `canonaut` on PyPI) exposes `canonize()` and
`are_isomorphic()` via [pyo3](https://pyo3.rs)/[maturin](https://www.maturin.rs),
with arbitrary hashable node labels and `networkx` interoperability on top of
the same `CanonautManager` core. It's a separate workspace member — not built
by a plain `cargo build`/`cargo test` at the repo root:

```sh
cd bindings/python
maturin develop --release   # or: maturin build --release
```

See `bindings/python/README.md` for the Python-side API.

## Logo

The mark is the Petersen graph, coloured by the vertex orbits `canonaut`
computes for it after individualising a single vertex — the picture is output
of the library it labels. Regenerate the SVGs (light, dark, square mark) with:

```sh
cargo run --example logo
```

## License

Licensed under the [Apache License, Version 2.0](LICENSE.txt).

This crate is a Rust port of [nauty and Traces](https://pallini.di.uniroma1.it/) (version 2.6+), which is also licensed under the Apache License, Version 2.0.

Original copyright holders:
- Brendan McKay, Australian National University (1984–)
- Adolfo Piperno, University of Rome "Sapienza" (2008–)
- Gunnar Brinkmann, University of Ghent (2009–)
- Magma project, University of Sydney
- Sampo Niskanen and Patric Östergård
