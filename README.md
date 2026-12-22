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

canonaut is a safe Rust implementation of McKay's
[nauty](https://pallini.di.uniroma1.it/) algorithm for graph isomorphism,
canonical labeling and automorphism groups. For a graph it computes

- a canonical form: two graphs are isomorphic if and only if their canonical
  forms are equal, so a hash of the form deduplicates graphs up to
  isomorphism;
- the automorphism group: generators, orbits and the exact group order.

Graphs can be dense or sparse, directed, vertex-coloured, edge-coloured or
multigraphs. canonaut also enumerates nonisomorphic graphs (a port of nauty's
`geng`), reads and writes graph6, sparse6 and digraph6, and computes full
permutation groups. It is a Rust library, a command-line tool, an npm
package for JavaScript, and a Python package (`pip install canonaut`) that
takes networkx graphs, NumPy arrays, SciPy sparse matrices and hypergraphs.
Its canonical forms match nauty's `labelg` byte for byte. In every
benchmark measured it runs as fast as C nauty or faster, up to 3 times on
large sparse graphs ([performance](docs/performance.md)).

## Installation

```sh
cargo add canonaut          # Rust library
cargo install canonaut      # the canonaut command-line tool
pip install canonaut        # Python bindings
npm install canonaut        # JavaScript (WebAssembly)
```

A plain build is pure Rust with no C dependencies. It also builds for 32-bit
targets and `wasm32-unknown-unknown`, with the same canonical labelings as on
64-bit targets.

## Command-line tool

`cargo install canonaut` installs `canonaut`. It reads graph6, sparse6 and
digraph6, one graph per line, from files or standard input, and writes each
graph in the format it was read in:

```sh
canonaut canon graphs.g6            # canonical form of each graph
canonaut canon -l graphs.g6         # ... followed by the canonical labeling
canonaut aut -go graphs.g6          # group order, generators and orbits
canonaut classes -c graphs.g6       # one graph per isomorphism class, with counts
canonaut iso first.g6 second.g6     # yes/no for each pair of graphs
canonaut enum -c 8                  # connected graphs on 8 vertices
canonaut gen paley 13 | canonaut aut
canonaut convert --output=sparse6 graphs.g6 > graphs.s6
```

`canon`, `aut`, `iso` and `classes` take `-s` for the sparse backend,
`--colors=0,0,1,...` for vertex colors and `-jN` for N worker threads (`-j0`
for one per core; the output is the same for every N); `canon`, `classes`, `convert` and `gen`
take `--output=graph6|sparse6|digraph6`. The canonical forms are the same as
nauty's `labelg` writes (`labelg -S` with `-s`), so they can be compared with
files made by nauty. The one exception is directed graphs with `-s`: the
sparse backend uses nauty's digraph invariant, which `labelg -S` does not.
The sparse and dense forms differ from each other. Graphs with loops are
handled in digraph mode, as nauty does.
`iso` exits with status 1 if some pair is not isomorphic. `gen` writes the
families of the `generators` module: empty, complete, path, cycle, star,
random, CFI, Hadamard and Paley graphs. `canonaut COMMAND --help` lists all
options.

## Building a graph

`DenseGraph` stores the adjacency matrix as bits, together with whether the
graph is directed and an optional vertex coloring.

```rust
use canonaut::structs::DenseGraph;

let mut graph = DenseGraph::new(4);
// 4-cycle: 0-1-2-3-0
graph.add_edge(0, 1);
graph.add_edge(1, 2);
graph.add_edge(2, 3);
graph.add_edge(3, 0);
```

Directedness is fixed when the graph is created: use `DenseGraph::new` and
`add_edge` for undirected graphs, `DenseGraph::new_directed` and `add_arc` for
digraphs. Calling the wrong one of `add_edge` and `add_arc` panics.

## Canonicalization

`CanonautManager` owns all working buffers and reuses them across calls. Once
the buffers and search depth have grown to fit, repeated calls, colored or
not, allocate nothing; a regression test checks this.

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

`canonize_graph` reads `graph.is_directed()` and sets digraph mode itself.

### Automorphism group

After `canonize_graph`, `statistics()` describes the group:

```rust
let stats = manager.statistics();
// Group size = stats.group_size1 * 10^stats.group_size2
println!("group size: {}e{}", stats.group_size1, stats.group_size2);
println!("orbits:     {}", stats.number_of_orbits);
println!("generators: {}", stats.number_of_generators);
```

### Many graphs

A manager can be reused for any number of graphs. Its buffers are resized
only when the order grows:

```rust
let mut manager = CanonautManager::new(max_n).with_canonization();
for g in graph_database.iter() {
    manager.canonize_graph(g); // g: &DenseGraph
    // use manager.canonical_graph, .labeling(), .orbits() ...
}
```

### Isomorphism testing

`is_isomorphic` compares two graphs by their canonical forms, taking
directedness and attached colors into account. `canonical_key` returns a
hashable key, for example to collect isomorphism classes in a set:

```rust
use std::collections::HashSet;

let mut manager = CanonautManager::new(n);
assert!(manager.is_isomorphic(&g, &h));

let mut classes = HashSet::new();
for graph in graph_database.iter() {
    classes.insert(manager.canonical_key(graph)); // adjacency + canonical colors
}
```

### Vertex colors

Colors are fixed labels that automorphisms must preserve: vertices of
different colors are never mapped onto each other, and the canonical form
respects the coloring. Attach colors to the graph with `set_colors`, which
`canonize_graph` picks up, or pass them per call with `canonize_with_colors`
or `canonize_graph_with_colors` to try several colorings of one graph.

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
// colored: 4 orbits, |Aut| = 1
```

The canonical adjacency matrix does not encode colors. `canonical_key` and
`is_isomorphic` therefore also compare the canonical color sequence
`colors[manager.labeling()[i] as usize]`.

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

### Edge colors and multigraphs

`edge_colored::EdgeColoredGraph` stores a color per edge, such as a bond
order, and optional vertex colors; loops and directed graphs are allowed.
`EdgeColoredCanonizer` gives canonical forms, automorphism groups and
isomorphism tests that preserve the colors:

```rust
use canonaut::edge_colored::{EdgeColoredCanonizer, EdgeColoredGraph};

let mut molecule = EdgeColoredGraph::new(3); // C-C=O
molecule.add_edge(0, 1, 1);
molecule.add_edge(1, 2, 2);
molecule.set_vertex_colors(vec![6, 6, 8]);
let mut canonizer = EdgeColoredCanonizer::new();
let canonical = canonizer.canonize(&molecule);
assert_eq!(canonizer.automorphism_group(&molecule).order(), Some(1));
```

The canonical form is itself an `EdgeColoredGraph` that can be hashed and
compared, and `canonical.labeling` maps positions to input vertices.
`EdgeColoredGraph::from_multigraph_edges` turns a list with repeated edges
into a multigraph whose edge colors are multiplicities. This uses the
layering method from nauty's User's Guide: the distinct edge colors are
numbered 1 to m, and the graph is copied into one layer per bit of m, with
each vertex joined to its copies. Only the order of the color values affects
the labeling, so large values cost nothing, and the canonical form keeps the
values themselves.

### Automorphism generators

A callback with the argument order of nauty's `userautomproc` receives every
generator found. Both slices have length `n`:

```rust
fn on_automorphism(generator_number: u32, perm: &[u32], orbits: &[u32], num_orbits: u32, stabvert: u32, n: u32) {
    println!("{:?}", perm);
}

let mut manager = CanonautManager::new(4)
    .with_canonization()
    .with_automorphism_callback(on_automorphism);
```

To collect generators into local state, pass a closure instead. It receives
the same permutations in the same order:

```rust
let mut generators: Vec<Vec<u32>> = Vec::new();
manager.canonize_graph_with_generators(&g, |perm| generators.push(perm.to_vec()));
```

`canonize_validated_with_generators` and
`SparseCanonautManager::canonize_graph_with_generators` also take colors.
`automorphism_group_of_graph` returns the whole group as a `PermutationGroup`,
with its exact order and its elements.

Optional stabilizer pruning (`with_schreier()`) uses nauty's randomized
Schreier method. Missing stabilizer elements only reduce pruning; results stay
correct. It is off by default because its overhead can outweigh what it saves.

## Sparse graphs

`SparseCanonautManager` is a port of nauty 2.8.9's sparse backend. Input and
canonical output take O(n + e) space, and no adjacency matrix is built. Like
the dense manager, it reuses its buffers across calls.

```rust
use canonaut::structs::{SparseGraph, SparseCanonautManager};

let graph = SparseGraph::from_edges(4, &[(0, 1), (1, 2), (2, 3), (3, 0)]);
let mut manager = SparseCanonautManager::new(4).with_canonization();
manager.canonize_graph(&graph);
assert_eq!(manager.statistics().group_size1, 8.0);

let colors = [0, 0, 1, 1];
manager.canonize_graph_with_colors(&graph, &colors);
```

For digraphs, build the graph with `SparseGraph::from_arcs(n, &arcs)` and
call `.with_digraph()` on the manager; sparse graphs store neither
directedness nor colors. Undirected loops are allowed and switch on nauty's
digraph checks. The constructors merge duplicate edges.

A `SparseGraph` with hand-filled CSR fields is checked on every call:
malformed rows, duplicate neighbors, weights and asymmetric undirected input
are rejected, while unsorted rows and gaps between rows are accepted. To
canonize the same graph many times, check and pack it once as a
`ValidatedSparseGraph` and call `canonize_validated`.

The manager has the same `labeling()`, `orbits()`, `statistics()`,
`with_automorphism_callback()`, `with_schreier()` and `take_canonical_graph()`
as the dense one. `canonical_graph()` builds the canonical graph on first
request, so callers that only need the labeling, orbits or group never pay for
it. Canonical sparse graphs have sorted neighbor lists and compare with `==`;
for colored graphs, also compare `colors[labeling[i]]` in canonical order.

Dense and sparse canonical forms of the same graph can differ, as in nauty,
so use the same backend and options for both sides of a comparison or for
stored keys. Traces, weighted graphs and sparse6 are not supported, and the
Python bindings use the dense backend.

## Enumerating graphs

`GraphEnumerator` produces one graph from each isomorphism class of simple
undirected graphs and streams them to a closure, without keeping them in
memory. It is a port of nauty's `geng` and returns the same set of graphs.

```rust
use canonaut::enumerate::{EnumerateOptions, GraphEnumerator};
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

`EnumerateOptions` has inclusive bounds on edges and degrees (`min_edges`,
`max_edges`, `min_degree`, `max_degree`), `connected`, `canonical` labeling,
and the classes `triangle_free`, `square_free` (no 4-cycles) and `bipartite`.
For other hereditary classes, `generate_pruned` takes the C original's
`PREPRUNE` and `PRUNE` hooks. `count()` only counts. Each run returns the total and the
number of graphs per edge count, and a generator can run again after it
finishes or is stopped. Bounds that no graph meets give zero graphs; a lower
bound above its upper bound is an error.

On the command line, `canonaut enum` takes the C original's options:

```sh
canonaut enum -c 8 > connected8.g6        # connected graphs on 8 vertices
canonaut enum -qu -d3 -D3 10              # count cubic graphs on 10 vertices
canonaut enum -l 7 8:12 > canonical7.g6   # 8 to 12 edges, canonically labeled
```

It supports `-c`, `-t`, `-f`, `-b`, `-d#`, `-D#`, `-u`, `-l`, `-q`, `-g`, `-h`
and `res/mod` (see `canonaut enum --help`) and writes graph6, one graph per
line. `-u` only counts and `-q` drops the summary on stderr. An edge argument
`E` means exactly `E` edges and `MIN:MAX` is inclusive; `MIN:0` with `MIN > 0`
means no upper bound, as in the C original.

Orders 1 to 64 are supported on 64-bit targets and 1 to 32 on 32-bit
targets. Graphs with more than half of all possible edges are generated as
complements of sparser ones: the set of graphs is the same, but they carry
complement labels unless `canonical` is set. Subset tables can grow
exponentially, so they are checked against a budget, 256 MiB by default,
before they are allocated. Raise it with `table_memory_limit` or
`--table-memory-mib=N`, or lower the order or maximum degree. The restricted
classes are enforced while candidate neighborhoods are enumerated, as in the
C original. Sparse6 output and the C original's other classes are not
implemented. Python has `canonaut.enumerate_graphs`.

`res` and `modulus` split a request into disjoint parts that together give
the whole output, like the C original's `res/mod` (the parts differ from C's).
`GraphEnumerator` is `Send`, so the parts can run on separate threads:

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
for r in 0 1 2 3; do canonaut enum -q 11 $r/4 > part$r.g6 & done; wait
```

The output order can differ from the C original's.
[Performance and validation](docs/performance.md) has timings and the
comparisons with the C original.

## graph6, sparse6 and digraph6 files

`graph6::Graph6Reader` reads `DenseGraph`s one at a time from any `BufRead`,
so large enumeration outputs need not fit in memory. An invalid record gives an
error with its line number, and reading continues with the next one.
`graph6::write_graph6` writes a single record.

The module also reads and writes nauty's two other formats. sparse6 stores an
edge list, so `parse_sparse6` returns a `SparseGraph` and never builds an
`n × n` matrix; loops are kept and parallel edges merged. digraph6 stores a
full matrix of arcs, and `parse_digraph6` returns a directed `DenseGraph`.
`write_sparse6` and `write_digraph6` give the same bytes as nauty's writers.
A short sparse6 record can name a huge order; `parse_record_limited` rejects
such records in untrusted input.
`RecordReader` streams files that mix the three formats, choosing by each
line's first byte, and yields `graph6::Record`s. `SparseGraph::from_dense` and
`DenseGraph::from_sparse` convert between the two representations.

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

## Raw adjacency matrices

`CanonautManager::canonize` also accepts a flat adjacency bit matrix, built
with `add_one_edge` and `add_one_arc`, when a graph comes from somewhere
other than `DenseGraph`:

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

Each call checks the matrix's dimensions and that its padding bits are zero.
To canonize the same matrix several times, wrap it once in a `ValidatedGraph`,
which borrows it without copying:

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
returns a `GraphError` instead, for data from untrusted sources. Since the
view borrows the matrix, the matrix cannot change while the view exists.
Directedness is set on the manager with `with_digraph()`, which graphs with
loops also need, and colors are passed per call.

`canonaut::generators` builds test graphs in this format, including the
families that defeat refinement and so exercise the search itself:
`generate_cfi_graph` (Cai–Fürer–Immerman, twisted or not),
`generate_hadamard_graph` (Sylvester) and `generate_paley_graph`.

## Main types

| Type | Module | Purpose |
|------|--------|---------|
| `CanonautManager` | `canonaut::structs` | Dense canonicalization and automorphism groups |
| `DenseGraph` | `canonaut::structs` | Adjacency matrix with directedness and colors |
| `SparseGraph` | `canonaut::structs` | Adjacency lists, built from edges or arcs |
| `SparseCanonautManager` | `canonaut::structs` | Sparse canonicalization and automorphism groups |
| `ValidatedGraph` | `canonaut::structs` | Raw adjacency matrix checked once for repeated searches |
| `ValidatedSparseGraph` | `canonaut::structs` | Sparse graph checked and packed once for repeated searches |
| `GraphError` | `canonaut::structs` | Why `ValidatedGraph::try_new` rejected a matrix |
| `CanonicalKey` | `canonaut::structs` | Hashable key: canonical adjacency and colors |
| `Statistics` | `canonaut::structs` | Group size, orbit count and search statistics |
| `PermutationGroup` | `canonaut::group` | Exact order, membership and elements from generators |
| `GraphEnumerator`, `EnumerateOptions` | `canonaut::enumerate` | Enumeration of nonisomorphic graphs |
| `Graph6Reader` | `canonaut::graph6` | graph6 reader with line numbers in errors |
| `RecordReader`, `Record` | `canonaut::graph6` | Reader for mixed graph6, sparse6 and digraph6 |
| `EdgeColoredGraph`, `EdgeColoredCanonizer` | `canonaut::edge_colored` | Graphs with colored edges and multigraphs |
| `add_one_edge`, `add_one_arc` | `canonaut::structs` | Add an edge or arc to a raw adjacency matrix |
| `words_needed` | `canonaut::utilities` | Words per row: `⌈n / usize::BITS⌉` |

Everything else, such as the search and refinement kernels, is internal.

## Python bindings

`bindings/python` is the `canonaut` package on PyPI, built with
[pyo3](https://pyo3.rs) and [maturin](https://www.maturin.rs). It provides
`canonize()`, `are_isomorphic()`, `enumerate_graphs()` and graph6 functions,
accepts any hashable node labels, vertex colors and edge colors, and works
with `networkx` graphs, including multigraphs. It is a
separate workspace member, so a plain `cargo build` or `cargo test` at the
root does not build it:

```sh
cd bindings/python
maturin develop --release   # or: maturin build --release
```

`bindings/python/README.md` documents the Python API.

## Testing

```sh
cargo test
```

runs the library and regression tests without anything else installed. It
includes `test_data/smoke/`: 1,965 graphs (n = 9 to 129, sampled from all
corpora below) whose canonical forms are compared byte for byte with pynauty.
It also checks relabeling invariance, generators, input validation, large
sparse graphs, allocation reuse and a regression case taken from C nauty.

The 28 ignored library tests use the full corpora. They are not committed
(about 125 MB) but regenerate deterministically: the `.g6` files are nauty and
`networkx` output, the `.ref` files come from pynauty.

```sh
./setup.sh                    # installs nauty and a Python venv, regenerates
                              # test_data/, then runs all tests
./setup.sh --skip-testdata    # only build and run cargo test
cargo test -- --include-ignored   # once test_data/ exists
```

Tests whose corpus is missing are skipped with a message. To regenerate the
committed sample, run `.venv-testdata/bin/python3 tools/gen_smoke_corpus.py`.

With C nauty 2.8.9 installed (headers and library under `/usr/local`, or set
`NAUTY_INCLUDE_DIR` and `NAUTY_LIB_DIR`), the `c-nauty-bench` feature enables
direct comparisons with C:

- `cargo test --release --features c-nauty-bench --test c_reference` compares
  68,600 dense cases, covering digraphs, colors, group orders, orbits and
  manager reuse across word boundaries.
- `--test sparse_c_reference` compares with C `sparsenauty`, covering all
  digraphs with loops on four vertices, colored graphs, symmetric families,
  the smoke corpus and reuse across word boundaries. It needs `nausparse.h`
  next to the other nauty headers.
- With `C_ENUMERATION_REFERENCE` set to nauty 2.8.9's `geng` executable, the
  `enumerate_c_reference` and `enumerate_exhaustive_c` tests compare complete
  output sets with the C original. The exhaustive
  suite runs every connectivity flag, degree interval and edge interval
  through order 7 (over 20,000 requests), every degree interval at order 8,
  minimal table budgets and early stops, and checks each request's isomorphism
  classes, edge counts and per-graph constraints. `-- --include-ignored` adds
  orders 9 and 10 and larger regular, tree, matching and dense families.

CI also runs clippy and a Miri subset:

```sh
cargo clippy --all-targets --features dev-tools -- -D warnings
MIRIFLAGS=-Zmiri-disable-isolation cargo +nightly miri test --lib -- \
  --skip g6 --skip large --skip smoke --skip fuzz \
  --skip hard_instances --skip test_graphs --skip test_random --skip test_known
```

The Miri subset reaches every unsafe path (1 to 4 words per row) through
`tests::test_word_boundary_paths`. It takes about an hour and a half in CI;
the corpus tests would take days under Miri. Tests that only check results
over many graphs run at smaller sizes under Miri (`cfg!(miri)`).

## Benchmarks

The Criterion benchmarks compare canonaut with C nauty and need the same
`c-nauty-bench` feature:

```sh
cargo bench --features c-nauty-bench
```

For local benchmarking, `RUSTFLAGS="-C target-cpu=native"` lets the compiler
use every instruction of the current CPU; binaries for other machines should
keep the default target. [Performance and validation](docs/performance.md)
has measurements on several CPUs, and `repro/` regenerates every table and
figure in the paper (see `repro/README.md`).

## Logo

The logo is the Petersen graph, colored by the vertex orbits canonaut
computes after individualizing one vertex. To regenerate the SVGs (light,
dark and square):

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
