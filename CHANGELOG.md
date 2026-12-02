# Changelog

All notable changes to this project are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and this project
adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

#### Graph enumeration

- `enumerate::GraphEnumerator` and the `canonaut-enum` CLI, a port of nauty's
  `geng`: streaming nonisomorphic simple graphs, inclusive edge/degree bounds,
  connectedness, count-only mode, graph6 output, and optional canonical
  labels. Subset-table allocations have a configurable budget; orders are
  limited to one machine word. Sparse6 is not yet supported. Trees and the
  restricted classes build their subset lists per node and charge the budget
  as the lists grow, so they can fail with `TableMemoryLimit` during
  generation rather than when constructed.
- Dense requests are generated through complements: when the degree bounds
  are symmetric under d -> n - 1 - d (including no degree bounds), classes
  with more than half of the possible edges are emitted as complements of
  sparser classes, and connected requests generate their dense part as
  complements of graphs whose complement is connected. Tree requests use a
  dedicated acyclic-extension path. Timings against C geng are in
  `docs/performance.md`.
- Built-in restricted classes: `EnumerateOptions::triangle_free`,
  `square_free` and `bipartite`, and the CLI's `-t`, `-f` and `-b`. Checked
  against brute-force filtering through order 8, OEIS counts through order 10
  and C geng output sets through order 9. Each node lists only the neighbour
  sets that keep the graph in the class, so the classes perform the same as C
  geng (`-ut 13`, `-uf 13`, `-ub 13`, `-utf 15`, `-ucb 14`: 1.04–1.10 times as
  fast).
- `res/mod` splitting: `EnumerateOptions::res` and `modulus`, the CLI's
  `res/mod` argument and Python's `res=`/`modulus=`. Parts are disjoint and
  cover the output, so they can run in parallel; they are not the same parts
  as C geng's. At order 11 and modulus 8 the largest part is about 1.3 times
  the smallest.
- `GraphEnumerator::generate_pruned` and the `EnumeratePrune` trait: C geng's
  `PREPRUNE` and `PRUNE` hooks, called on the same graphs in the same order,
  so hooks may keep per-order state derived from the parent's call (as surge
  does). Requests otherwise served partly through complements are generated
  directly when pruned. Checked against C geng's `-t`, `-f`, `-tf` and `-b`
  output sets.
- Exhaustive differential suite against C geng 2.8.9: every connectivity
  flag, degree interval and edge interval through order 7, all degree
  intervals at order 8, table-budget fallbacks and early-stop prefixes, plus
  optional heavier tiers.

#### Sparse graphs

- Native sparse nauty 2.8.9 backend with `SparseCanonautManager`, sparse graph
  constructors, coloring, directed graphs and loops, automorphism callbacks,
  optional Schreier pruning, and reusable O(n + e) graph storage. The dense
  API is unchanged; sparse canonical representatives can differ from dense.
- `ValidatedSparseGraph` with `canonize_validated`,
  `canonize_validated_with_colors` and `canonize_validated_with_generators`
  on `SparseCanonautManager`: check and pack a graph once for repeated
  searches, as `ValidatedGraph` does for dense input.
- Sparse refinement handles only the vertices a splitter reaches, keeping
  each vertex's position and each cell's end, instead of walking every hit
  cell as nausparse does. Partitions, codes and search trees are still
  nausparse's, so canonical graphs and node counts match C. Cell indices,
  hit counts and per-cell tallies are stamped per call or splitter, the
  per-vertex and per-cell fields refinement reads together are interleaved,
  positions are refreshed only when a move needs them, and target-cell
  selection reuses the cell index refinement has just built. Neighbours are
  stored as `u32` (row offsets stay `usize`, so the edge count is not
  limited), and `SparseCanonautManager::canonical_graph()` writes the
  sorted canonical graph only when asked for. After an individualization
  the cell index is patched from the previous partition while many
  vertices share cells, and rebuilt otherwise.
- Sparse performance against C sparsenauty on the same input, with the graph
  validated once and both built for the same target, in hardware cycles on
  four x86-64 CPUs (Sandy Bridge, Broadwell, Cascade Lake, Zen 2). For a
  baseline x86-64 build, as in plain `cargo build` and the Python wheels,
  large random graphs and digraphs are faster than C (random degree 3 at
  10,000 vertices: 1.77–3.26×; random digraphs at 1,000 vertices:
  1.61–1.82×). Small, highly symmetric graphs perform the same as C or
  slightly faster (cycles 0.90–1.28×, CFI 0.99–1.17×, Paley 401
  1.10–1.48×, Hadamard of order 16 0.97–1.03×). No benchmark graph is
  slower. Here speedups within 10% count as the same performance and only
  1.5× or more as faster. Measurements are in `docs/performance.md`.
- Sparse C-reference comparisons, relabeling and generator checks, malformed
  CSR tests, allocation regression checks, and a 100,000-vertex storage test.
  A larger differential tier covers random graphs and digraphs with loops up
  to 1,000 vertices, cycles, grids, Paley, Hadamard and CFI graphs.
- A `sparse` benchmark group comparing against C `sparsenauty` on identical
  CSR input. Search trees match C's node for node; per-call validation is
  linear, and automorphism checks use marks as C does. Measurements are in
  `docs/performance.md`.

#### Groups and canonicalization API

- `group` module: `PermutationGroup` builds a stabilizer chain from
  generators (deterministic Schreier–Sims) and reports the exact order,
  membership, and every element without storing them; it stands in for
  nauty's `naugroup`. `CanonautManager::automorphism_group` and
  `automorphism_group_of_graph` return the full (optionally colour-preserving)
  automorphism group. Checked by brute force on every graph up to order 6.
- `canonize_graph_with_generators` and `canonize_validated_with_generators`
  on `CanonautManager`, and `canonize_graph_with_generators` on
  `SparseCanonautManager`: pass each automorphism generator to an `FnMut`
  closure, so callers can collect generators without global state. The
  closure sees the same permutations as `with_automorphism_callback`; calls
  without a closure compile to the same search as before.
- `CanonautManager::canonical_key` and `is_isomorphic`: a hashable
  `CanonicalKey` combining canonical adjacency, canonical colours and
  directedness, and an isomorphism test with early rejection on order, edge
  count and colour multiset.
- `ValidatedGraph::try_new` and `GraphError`: validate raw adjacency without
  panicking. `ValidatedGraph::new` and the `canonize` entry points panic with
  the same messages as before.

#### graph6

- `graph6::write_graph6`, and `EnumeratedGraph::write_graph6` without
  allocation.
- `graph6::Graph6Reader`: stream graphs from any `BufRead`, one reusable line
  buffer, with line numbers on invalid records (`Graph6ReadError`).

#### Python

- `canonaut.enumerate_graphs` (a streaming iterator generating on a background
  thread without the GIL), `count_graphs`, exact `automorphism_group_order`,
  `from_graph6` and `to_graph6`, plus type stubs (`py.typed`).

### Changed

- Dense refinement is faster in builds for baseline x86-64, which cannot
  assume POPCNT and so count bits in software. It checks for POPCNT once at
  run time (std's cached `is_x86_feature_detected!`) and then runs a copy
  compiled with it. Without POPCNT it skips empty intersections before
  counting, as nauty does. Builds that already enable POPCNT, and other
  architectures, compile as before. On seven x86 CPUs (Sandy Bridge to
  Cascade Lake, Zen 2), a baseline build now refines as fast as an
  x86-64-v2 one. Speedups over C: Paley 401 goes from 1.38–2.31× to
  1.83–3.07× (faster), the CFI graph over 10 vertices from 0.96–1.17× to
  1.07–1.22× (the same performance or slightly faster).
- The search's vertex-invariant hook, unused by the dense manager, is now
  complete: it refines again after an invariant splits cells, receives the
  target-cell position, and sorts without allocating. Sparse digraphs require
  it; the dense search is specialised without it.
- Depend on `rand` without default features: only the seeded `SmallRng`
  behind `generators::generate_random_graph` is used, so `getrandom` and
  `rand_chacha` are no longer pulled in. Generated graphs are unchanged.
- `docs/performance.md` summarizes timings against C nauty, sparsenauty and
  geng, and the checks against C. It replaces the review notes in `repro/`,
  which now holds only the paper's reproduction scripts and data and is no
  longer part of the published crate.
- The measurement binaries `memcheck` and `profile` require the new
  `dev-tools` feature, so `cargo install canonaut` installs only
  `canonaut-enum`.
- CI checks formatting, the wasm32 build, and the dense, sparse and
  enumeration suites against a pinned C nauty 2.8.9.

### Deprecated

- `CanonautManager::preallocate`, which does nothing, and the C stdio shims in
  `canonaut::io` (`fprintf`, `fflush`, `InputStream`, `InputSource` and the
  exported `fprintf!`/`fflush!` macros). They will be removed in 2.0.

### Fixed

- A `CanonautManager` built with `with_digraph` searched raw adjacency
  (`canonize`, `canonize_with_colors`, the validated variants) as undirected
  after any `DenseGraph` call on an undirected graph, which overwrote the
  builder's setting. It could then report non-automorphisms of a digraph.
  Each entry point now sets the mode itself.
- `CanonautManager`, `SparseCanonautManager` and `GraphEnumerator` are `Send`
  and `Sync`. An unused raw-pointer option field inherited from nauty's
  `extra_options` prevented moving them to another thread.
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
