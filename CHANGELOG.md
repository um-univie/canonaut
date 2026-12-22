# Changelog

All notable changes to this project are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and this project
adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [1.4.0] - 2026-12-23

### Added

- An npm package, `canonaut`: canonical forms, isomorphism tests, exact
  automorphism groups, edge colours, multigraphs, graph6/sparse6/digraph6
  and graph enumeration in Node.js and browsers, through WebAssembly. See
  `bindings/js/README.md`. It was first published as npm version 1.3.0; the npm
  entries below are relative to that.
- `graph6::parse_record_limited` and `parse_sparse6_limited` for untrusted
  input: a short sparse6 record that names a huge order is an error instead of
  a huge allocation. The command-line tool and the Python and npm packages use
  them with `UNTRUSTED_ORDER_LIMIT`, 2^20 vertices; a graph without isolated
  vertices is accepted at any size.
- `EdgeColoredCanonizer::canonize_with_automorphisms`: canonical form,
  generators, orbits and group order from one search.
- `PermutationGroup::element_from_digits`, for groups larger than 2^128.

### Changed

- npm: `canonicalEdges` and `canonicalEdgeColors` list both orientations of an
  undirected edge for graphs with edge colours or parallel edges too, as
  documented. `canonicalKey` is unchanged.
- Python: `edge_colors` given as a dict or sequence for a multigraph gives each
  pair the tuple of its parallel edges' colors, as a named attribute does.
  Such graphs get new `canonical_bytes`.
- `rand` is no longer a dependency.

### Fixed

- Deep searches no longer overflow the call stack. The search keeps its path in
  a vector instead of recursing, so graphs with thousands of interchangeable
  vertices no longer crash the process. Results and search trees are unchanged.
- The empty graph reported the group order of the graph before it when a
  manager was reused, also in `canonaut aut`.
- On 32-bit targets, a graph6, sparse6 or digraph6 order of 2^32 or more was
  read modulo 2^32.
- `generate_random_graph` gave different graphs on 32-bit and 64-bit targets.
  The 64-bit graphs are unchanged.
- Python: a `Graph`'s own colors followed the `nodes` argument instead of the
  graph's vertices.
- Python: parallel edges were dropped from a multigraph with `edge_colors`
  given as a dict or sequence.
- Python: a color overwritten by a later duplicate of the same edge still
  changed the canonical form.
- Python: indexing an `AutomorphismGroup` past 2^128, and `random()` on such
  groups, raised `OverflowError`.
- npm: vertex counts are checked, and a graph that does not fit in memory is an
  error instead of a trap.
- Canonizing highly symmetric edge-colored graphs in Python and npm no longer
  builds a stabilizer chain, which took 25 s for a star with 400 leaves in the
  npm package.

## [1.3.0] - 2026-12-06

### Added

- The `canonaut` command-line tool, with the commands `canon` (canonical
  forms in graph6, optionally with the labeling), `aut` (group order, orbits
  and generators), `iso` (pairwise isomorphism tests), `classes` (one graph
  per isomorphism class, with counts), `enum` (graph enumeration) and `gen`
  (the families of the `generators` module). `canon`, `aut`, `iso` and
  `classes` take vertex colors and can use the sparse backend. The canonical
  forms are byte-identical to nauty's `labelg` and `labelg -S`, except for
  directed graphs on the sparse backend, which uses nauty's digraph invariant.
- sparse6 and digraph6: `graph6::parse_sparse6` (into a `SparseGraph`, so
  large sparse graphs never need an adjacency matrix), `parse_digraph6`,
  `write_sparse6` and `write_digraph6`, which write the same bytes as nauty.
  `graph6::RecordReader` and `parse_record` read any mix of the three
  formats as `graph6::Record`s.
- `SparseGraph::from_dense` and `DenseGraph::from_sparse`.
- Edge colors and multigraphs: `edge_colored::EdgeColoredGraph` and
  `EdgeColoredCanonizer` give canonical forms, automorphism groups and
  isomorphism tests that preserve edge colors (such as bond orders), using
  the layering method from nauty's User's Guide. Checked against brute force
  over all permutations of small graphs. In Python, `canonize`,
  `automorphism_group_order` and `are_isomorphic` take `edge_colors`, and
  `networkx` multigraphs use their edge multiplicities as colors instead of
  being rejected.
- The command-line tool reads all three formats, writes each graph in the
  format it was read in unless `--output=FORMAT` is given, and has a
  `convert` command. Graphs with loops are canonized in digraph mode, as in
  nauty.

- `-jN` for `canon`, `aut`, `iso` and `classes`: N worker threads, with
  output identical to one thread. On 2,000,000 graphs on 10 vertices,
  `canon` runs 4.8 times as fast with 8 threads and 7.7 times with 16;
  `classes` gains less (3 times), as it forms the classes on one thread.
- Python `canonize_many` canonizes a list of graphs on several threads
  without holding the GIL, with per-graph vertex and edge colors.
- Python API additions:
  - `Graph`, an immutable graph on `0..n-1` that keeps isolated vertices
    and colors, and works anywhere a networkx graph does.
  - `read_graphs` and `write_graphs` read and write graph6, sparse6 and
    digraph6 files lazily; `decode` and `encode` handle single records.
  - `isomorphism` returns a node mapping between two isomorphic graphs.
    `are_isomorphic` takes vertex colors (`colors1`, `colors2`).
  - `isomorphism_classes` and `unique` group a list of graphs by
    isomorphism, on several threads.
  - `automorphism_group` returns an `AutomorphismGroup` with the exact
    order, orbits, generators, membership tests, indexing, lazy iteration
    and uniform random elements.
  - `CanonResult` gains `group_order` (exact), `canonical_graph`,
    `positions`, `automorphism_group()` and `canonical_hash()`, and results
    compare and hash equal exactly when their graphs are isomorphic.
  - `colors` and `edge_colors` accept a networkx attribute name, such as
    `colors="element", edge_colors="order"`.
  - `enumerate_graphs(..., as_graph=True)` yields `Graph`s, which keep
    isolated vertices.
- `CanonautManager::group_order` and `group_order_factors` (and the same on
  `SparseCanonautManager`): the exact automorphism group order of the last
  search, recorded as the stabilizer orbit lengths nauty multiplies into its
  floating-point group size, so it costs nothing extra.
- `group::PermutationGroup::element(index)`: random access to the elements
  in enumeration order, for sampling and lazy iteration.
- Python functions take an integer NumPy array of shape `(m, 2)` as an edge
  list and a SciPy sparse matrix as an adjacency matrix
  (`edge_colors="weight"` uses its entries), read in Rust without a Python
  object per edge (raw `index_edge_array`); colors may be NumPy arrays.
  Neither library is a dependency.
- Python `canonize_hypergraph` canonizes hypergraphs through their incidence
  graphs, with vertex and hyperedge colors and repeated hyperedges, and
  returns a `HypergraphResult` with the canonical hyperedges, vertex and
  hyperedge orbits, the exact group order on the vertices, generators and
  the automorphism group. Results compare equal exactly when the
  hypergraphs are isomorphic.
- Python `CanonResult.edge_orbits` and `num_edge_orbits`: the orbits of the
  automorphism group on the edges, computed in Rust from the generators
  carried over to the canonical form (raw `CanonResult.edge_orbits()`), so
  they also work on pickled results. Only edges at vertices a generator
  moves are visited: 0.1 s for 30,000 edges and 1,277 generators.
- Python `CanonResult` and `AutomorphismGroup` (and raw `CanonResult`,
  `PermutationGroup` and `IndexedEdges`) can be pickled, for
  `multiprocessing` and caches. Damaged result state raises `ValueError`.

### Changed

- Python `CanonResult` converts its list attributes on first access, which
  makes a loop of `canonize` calls 3.3 times as fast on small graphs.
- Python `canonize` and `canonize_many` take `backend="auto"`, the new
  default: graphs with at least 64 vertices and an average degree below
  `0.6 * sqrt(n)` go to the sparse backend, which is up to 700 times as
  fast there (a 4096-vertex cycle: 1.4 ms instead of 1 s). The choice
  depends only on the vertex and edge counts, so isomorphic graphs still
  compare equal, but `canonical_bytes` and `canonical_hash` of such graphs
  differ from 1.2.0; `backend="dense"` reproduces the 1.2.0 forms.
  `CanonResult.backend` names the backend that ran. Raw `are_isomorphic`,
  `automorphism_group` and `automorphism_group_order` use the same choice,
  and `automorphism_group_order` takes the order from the search instead
  of a stabilizer chain.
- Python functions number node labels in Rust (new raw `index_edges`, and
  `index_adjacency` for networkx graphs, which skips networkx's edge
  views); the raw functions take the resulting `IndexedEdges` without
  converting again. The Python time on top of the raw call drops from
  2.5 to 1.0 µs per 9-vertex graph and from 12.6 to 2.6 µs per 60-vertex
  graph; `canonize_many` on 60-vertex graphs is 3 times as fast, and
  `canonize` on networkx graphs 1.6 to 2.5 times.
- Python `canonize` always collects automorphism generators; the
  `generators` argument is accepted and ignored.
- Python `automorphism_group_order`, and the raw `automorphism_group_order`
  and `automorphism_group_order_edge_colored`, are exact for every group
  instead of returning `None` above `2**128 - 1`.
- The raw Python `canonize_many` takes `(n, edges, directed, colors,
  edge_colors)` tuples.
- `canonaut aut` prints the exact group order at every size (40! instead
  of `8.1591528325e47`), taken from the search instead of a stabilizer
  chain, and is 1.3 times as fast.
- `canonaut-enum` is now `canonaut enum`, with the same options. Errors exit
  with status 2.
- graph6 parsing walks the adjacency bits with a running row and column
  instead of dividing for each bit, which shortens `canon` runs on files of
  small graphs.
- The sparse backend no longer applies nauty's digraph invariant to
  undirected graphs with loops, as `labelg -S` does not. On a symmetric
  graph the invariant is constant on every cell of the refined partition,
  so canonical forms are unchanged; a random 50,000-vertex graph with three
  loops now takes 0.21 s instead of 6.3 s (C `labelg -S`: 0.54 s).

## [1.2.0] - 2026-12-03

### Added

#### Graph enumeration

- `enumerate::GraphEnumerator` and the `canonaut-enum` command-line tool, a
  port of nauty's `geng`. They stream one graph per isomorphism class of
  simple undirected graphs, with inclusive edge and degree bounds,
  connectedness, counting only, graph6 output and optional canonical labels.
  Orders are limited to one machine word. Subset tables are checked against
  a configurable memory budget; trees and the restricted classes allocate as
  they go, so they can fail with `TableMemoryLimit` during a run rather than
  at construction. Sparse6 output is not supported.
- Graphs with more than half of the possible edges are generated as
  complements of sparser ones, and trees have their own path. Timings
  against the C original are in `docs/performance.md`.
- Triangle-free, square-free and bipartite graphs:
  `EnumerateOptions::triangle_free`, `square_free` and `bipartite`, and the
  options `-t`, `-f` and `-b`. They perform the same as the C original (1.04–1.10
  times as fast on `-ut 13`, `-uf 13`, `-ub 13`, `-utf 15` and `-ucb 14`).
- `res/mod` splitting (`EnumerateOptions::res` and `modulus`, the `res/mod`
  argument, and `res=`/`modulus=` in Python) divides a request into disjoint
  parts that can run in parallel. The parts differ from the C original's. At
  order 11 with modulus 8, the largest part is about 1.3 times the smallest.
- `GraphEnumerator::generate_pruned` and the `EnumeratePrune` trait provide
  the C original's `PREPRUNE` and `PRUNE` hooks. They are called on the same graphs in
  the same order as in C, so a hook can keep state from one order to the next.
- Tests against the C original from nauty 2.8.9: complete output sets for
  every connectivity flag, degree interval and edge interval through order 7, every degree
  interval at order 8, the restricted classes through order 9, small table
  budgets and early stops, with heavier tiers behind `--include-ignored`.

#### Sparse graphs

- `SparseCanonautManager`, a port of nauty 2.8.9's sparse backend, with
  colors, digraphs, loops, automorphism callbacks and optional Schreier
  pruning. Graphs take O(n + e) space and buffers are reused across calls.
  Sparse and dense canonical forms of the same graph can differ.
- `ValidatedSparseGraph`, with `canonize_validated`,
  `canonize_validated_with_colors` and `canonize_validated_with_generators`:
  check and pack a graph once for repeated searches, as `ValidatedGraph`
  does for dense input.
- `SparseCanonautManager::canonical_graph()` builds the canonical graph only
  when it is asked for.
- Sparse refinement only touches the vertices a splitter reaches, where
  nausparse walks every cell it hits. Partitions, search trees and canonical
  graphs are the same as C's. Against C sparsenauty, with the graph
  validated once, large random graphs and digraphs are faster (random degree
  3 at 10,000 vertices: 1.77–3.26×; random digraphs at 1,000 vertices:
  1.61–1.82×) and small symmetric graphs perform the same or slightly faster
  (cycles 0.90–1.28×, CFI 0.99–1.17×, Paley 401 1.10–1.48×, Hadamard of
  order 16 0.97–1.03×). No benchmark graph is slower. These are baseline
  x86-64 builds on four CPUs; within 10% counts as the same performance and
  1.5× or more as faster. Details are in `docs/performance.md`.
- Tests against C sparsenauty, including a heavier tier of random graphs and
  digraphs with loops up to 1,000 vertices; relabeling, generator, malformed
  input and allocation tests; and a 100,000-vertex storage test.
- A `sparse` benchmark group comparing with C sparsenauty on the same input.

#### Groups and canonicalization API

- `group::PermutationGroup` builds a stabilizer chain from generators
  (deterministic Schreier–Sims) and gives the exact order, membership and
  every element without storing them, in place of nauty's `naugroup`.
  `CanonautManager::automorphism_group` and `automorphism_group_of_graph`
  return the full automorphism group, optionally color-preserving. Checked
  by brute force on every graph up to order 6.
- `canonize_graph_with_generators` and `canonize_validated_with_generators`
  on `CanonautManager`, and `canonize_graph_with_generators` on
  `SparseCanonautManager`, pass each generator to a closure, so callers can
  collect generators without global state. Calls without a closure compile
  to the same search as before.
- `CanonautManager::canonical_key` returns a hashable `CanonicalKey` of
  canonical adjacency, canonical colors and directedness, and
  `is_isomorphic` tests two graphs, rejecting early on order, edge count and
  color multiset.
- `ValidatedGraph::try_new` and `GraphError` validate raw adjacency without
  panicking. `ValidatedGraph::new` and the `canonize` entry points panic with
  the same messages as before.

#### graph6

- `graph6::write_graph6`, and `EnumeratedGraph::write_graph6`, which does not
  allocate.
- `graph6::Graph6Reader` reads graphs one at a time from any `BufRead` and
  reports invalid records with their line number (`Graph6ReadError`).

#### Python

- `canonaut.enumerate_graphs`, an iterator that runs on a background thread
  without holding the GIL, and `count_graphs`; exact
  `automorphism_group_order`; `from_graph6` and `to_graph6`; type stubs
  (`py.typed`).

### Changed

- Dense refinement is faster in builds for baseline x86-64, such as the
  Python wheels, which cannot assume the POPCNT instruction. It checks for
  POPCNT once at run time and then uses a copy compiled with it; without
  POPCNT it skips empty words before counting bits, as nauty does. Other
  builds are unchanged. On seven x86 CPUs a baseline build now refines as
  fast as an x86-64-v2 build: the speedup over C on Paley 401 goes from
  1.38–2.31× to 1.83–3.07×, and on the CFI graph over 10 vertices from
  0.96–1.17× to 1.07–1.22×.
- The search's vertex-invariant hook, used by sparse digraphs, now refines
  again after an invariant splits cells and sorts without allocating. The
  dense search does not use it.
- `rand` is used without default features, so `getrandom` and
  `rand_chacha` are no longer dependencies. Generated graphs are unchanged.
- `docs/performance.md` summarizes timings against C nauty, its sparse backend
  and its graph generator, and the checks against C. It replaces the review notes in `repro/`,
  which now holds only the paper's scripts and data and is no longer part of
  the published crate.
- The measurement binaries `memcheck` and `profile` need the new `dev-tools`
  feature, so `cargo install canonaut` installs only `canonaut-enum`.
- CI checks formatting, the wasm32 build, and the dense, sparse and
  enumeration tests against a pinned C nauty 2.8.9.

### Deprecated

- `CanonautManager::preallocate`, which does nothing, and the C stdio shims in
  `canonaut::io` (`fprintf`, `fflush`, `InputStream`, `InputSource` and the
  exported `fprintf!`/`fflush!` macros). They will be removed in 2.0.

### Fixed

- A `CanonautManager` built with `with_digraph` treated raw adjacency
  (`canonize`, `canonize_with_colors` and the validated variants) as
  undirected after any call with an undirected `DenseGraph`, and could then
  report non-automorphisms of a digraph. Each entry point now sets the mode
  itself.
- `CanonautManager`, `SparseCanonautManager` and `GraphEnumerator` are `Send`
  and `Sync`. An unused raw-pointer field inherited from nauty's
  `extra_options` had prevented moving them to another thread.
- The exported `fprintf!` and `fflush!` macros referred to a module that does
  not exist and failed to expand.

## [1.1.0] - 2026-11-03

### Input validation

- Support 32-bit targets such as wasm32: word size, bit and word indices come
  from `usize::BITS`, and the random generator keeps 64-bit state, so labelings
  match across targets (#1, by S. Joshua Swamidass).
- Reject nonzero adjacency padding before unchecked graph kernels. Add the
  allocation-free `ValidatedGraph` view and `canonize_validated` /
  `canonize_validated_with_colors` for validation once across repeated searches.
- **Breaking:** automorphism callbacks now take `&[u32]` for permutations and
  orbits, preventing safe callbacks from corrupting internal search state.
  Both slices have the current graph order as their length, including after reuse.
- Reject truncated/extra graph6 payloads, invalid order bytes, nonzero format
  padding, and unsupported orders before adjacency allocation. Validate each
  payload byte once outside the edge decoding loop. `Graph6Error` has new
  variants; exhaustive matches must handle them.
- Reject Python multigraph objects explicitly instead of silently dropping
  parallel-edge multiplicities.
- Add separate checked/validated input benchmarks; see
  [`repro/input_validation_review.md`](https://github.com/um-univie/canonaut/blob/v1.1.0/repro/input_validation_review.md) for
  before/after and C-nauty measurements.
- Reduce repeated manager setup checks using private buffer invariants and
  add a single-word input fast path. Keep the existing refinement scan after
  broader benchmarks rejected alternatives; see
  [`repro/setup_optimization.md`](https://github.com/um-univie/canonaut/blob/v1.1.0/repro/setup_optimization.md).

### Correctness and performance

- Fix stale active-cell bits and unchecked out-of-bounds reads when reusing a
  manager on smaller graphs; verify group orders and orbit partitions as well
  as canonical adjacency.
- Support empty graphs through the manager and Python APIs; fix active-bitset
  copy lengths and first-call validation of canonical output buffers.
- Enable directed search in Python, reject mixed graph kinds in isomorphism
  tests, validate edge endpoints, and handle duplicate nodes/edges consistently.
- Make Python colored keys invariant to node order and include fixed color
  labels and directedness. **Breaking:** canonical byte keys use a new versioned
  format; stored keys must be regenerated. Color labels are stable built-in
  values (including tuples/frozensets), rather than arbitrary custom objects.
- **Breaking:** search/refinement kernels, algorithm options/contexts and
  Schreier machinery are private. Use `CanonautManager` and its
  builders; raw adjacency remains supported.
- Remove colored-call sorting allocations, redundant dimension inference and
  setup, and quadratic Python result-list copying. Size canonical output
  correctly at construction.
- Complete optional Schreier stabilizer pruning, including fixed-point base
  changes, rooted transversals, generator retention and reusable storage. Expose
  it through `CanonautManager::with_schreier()`; keep it disabled by default.
- Accelerate adjacency permutation and automorphism checks by clearing the
  lowest set bit instead of recomputing a shift to clear the highest one.
- Add optional C-nauty differential tests and configurable nauty include/library
  directories. See
  [`repro/optimization_review.md`](https://github.com/um-univie/canonaut/blob/v1.1.0/repro/optimization_review.md) for measured
  performance.

### Added

- `test_data/smoke/`: a committed 1 965-graph cross-validation corpus with
  pynauty reference canonical forms, so a plain `cargo test` on a fresh clone
  verifies canonical forms against C nauty without running `./setup.sh`
  (`tools/gen_smoke_corpus.py`).
- `repro/`: scripts that regenerate every number and figure in the paper
  (`collect_criterion.py`, `make_tables.py`, `plot_figures.py`,
  `measure_memory.sh`) together with the collected measurement data.
- `src/bin/memcheck` reports heap traffic through a counting global allocator,
  separating set-up allocations from steady-state ones.
- Continuous integration (`.github/workflows/ci.yml`): tests on Linux/macOS/
  Windows, MSRV 1.85, clippy, Miri, the full pynauty cross-validation, and the
  Python bindings.
- `CITATION.cff`.
- Refinement-blind graph generators (`canonaut::generators`): Cai-Fürer-Immerman
  graphs over the 3-regular circulant (twisted and untwisted), Sylvester
  Hadamard bipartite graphs, and Paley graphs — plus a `hard` benchmark group
  and tests that use them as ground truth (twisted and untwisted CFI graphs
  must receive different canonical forms; |Aut| of the Paley graph on q
  vertices must be q(q-1)/2).
- `tests::test_word_boundary_paths`: fast canonicalizations covering
  m = 1, 2, 3, 4 words per vertex — the subset the Miri CI job runs.

### Changed

- Graph generators moved from `canonaut::tests` to `canonaut::generators`; the
  test suite and its fixtures are now `#[cfg(test)]` and no longer part of the
  published library.
- Corpus-driven tests skip with a message instead of failing when the
  (uncommitted) full corpora have not been regenerated.

### Fixed

- Short-prune condition in the automorphism-processing branches compared
  `gca_canonical_level` with itself, so `needs_short_prune` was never set. It
  now compares against `gca_first_level`, matching nauty's
  `if (gca_canon != gca_first) needshortprune = TRUE`.
- `fmperm_safe` allocated an `n`-byte visited array on every call for n > 64,
  i.e. once per automorphism found; it now uses a thread-local scratch buffer,
  making steady-state canonicalization allocation-free at every tested size.

### Removed

- Dead C-translation leftovers `itos`, `writeperm`, `fmperm` and `alloc_error`
  (all `pub unsafe fn` with no callers). No `unsafe fn` remains in the public
  API.
- Two no-op `std::mem::transmute` calls on `&[u32]` slices.

## [1.0.0]

- First release: dense canonical labeling, automorphism group generators,
  orbits via the Schreier–Sims chain, vertex-coloured canonicalization,
  digraphs, graph6 I/O, and the `canonaut` Python bindings.
