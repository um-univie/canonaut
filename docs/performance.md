# Performance and validation

This page compares canonaut with C nauty 2.8.9 and lists how its output is
checked against C. The measurements in the paper, taken on an Apple M1 Max,
are reproduced by the scripts in [`repro/`](../repro/README.md).

## Method

Rust and C process the same graph buffer in one process, and every
comparison checks that both find the same group order and the same number of
search nodes. C is compiled for the same target as Rust: baseline x86-64
against baseline, `-march=x86-64-v3` against `-C target-cpu=x86-64-v3`, and
so on.

Figures are speedups, C's time divided by Rust's, so values above 1 mean
Rust is faster. The cross-CPU figures are hardware cycle counts, the best of
three runs of alternating rounds on each CPU, and vary by about 3% between
runs. A range covers the CPUs measured. Small differences do not matter in
practice, so the figures are read in bands:

| Speedup | Verdict |
|---|---|
| below 0.90× | slower |
| 0.90–1.10× | same performance |
| 1.10–1.50× | slightly faster |
| 1.50× and above | faster |

A range that crosses two bands gets both, as in "same to slightly faster".

Baseline x86-64 builds matter most, because plain `cargo build` and the
Python wheels produce them. Baseline x86-64 has neither POPCNT nor SSE4.1.
canonaut does not tune code to particular CPUs. The one exception to
compiling for the baseline is that dense refinement checks once at run time
whether the CPU has POPCNT and, if it does, runs a copy compiled with it.

## Dense graphs

On seven x86 CPUs (Sandy Bridge, Ivy Bridge, Haswell, Broadwell, Skylake-SP,
Cascade Lake and Zen 2), a baseline build of `CanonautManager` refines as
fast as an `x86-64-v2` build. Two examples, before and after the run-time
POPCNT check was added:

| Graph | n | Before | Now | Verdict now |
|---|---:|---:|---:|---|
| Paley | 401 | 1.38–2.31× | 1.83–3.07× | faster |
| CFI over 10 vertices | 100 | 0.96–1.17× | 1.07–1.22× | same to slightly faster |

A warm manager allocates nothing per call. `src/bin/memcheck`, built with
the `dev-tools` feature, measures this.

## Sparse graphs

`SparseCanonautManager` against C `sparsenauty` on the same CSR input, with
the graph validated once (`ValidatedSparseGraph`), on Sandy Bridge,
Broadwell, Cascade Lake and Zen 2. Sandy Bridge has no AVX2, so the
`x86-64-v3` columns cover three CPUs.

| Graph | n | Baseline x86-64 | Verdict | `x86-64-v3` | Verdict |
|---|---:|---:|---|---:|---|
| random, degree 3 | 100 | 1.06–1.42× | same to slightly faster | 1.11–1.29× | slightly faster |
| random, degree 3 | 1,000 | 1.16–1.80× | slightly faster to faster | 2.16–2.98× | faster |
| random, degree 3 | 10,000 | 1.77–3.26× | faster | 3.08–3.47× | faster |
| random, degree 8 | 1,000 | 1.46–1.71× | slightly faster to faster | 1.61–1.67× | faster |
| cycle | 100 | 0.90–1.12× | same to slightly faster | 0.94–1.14× | same to slightly faster |
| cycle | 1,000 | 0.98–1.28× | same to slightly faster | 1.11–1.31× | slightly faster |
| grid 10 × 10 | 100 | 1.08–1.45× | same to slightly faster | 1.09–1.68× | same to faster |
| CFI over 10 vertices | 100 | 1.07–1.17× | same to slightly faster | 1.11–1.19× | slightly faster |
| CFI over 20 vertices | 200 | 0.99–1.14× | same to slightly faster | 1.15–1.18× | slightly faster |
| Paley | 101 | 1.07–1.22× | same to slightly faster | 1.25–1.34× | slightly faster |
| Paley | 401 | 1.10–1.48× | same to slightly faster | 1.24–1.36× | slightly faster |
| Hadamard, order 16 | 32 | 0.97–1.03× | same | 0.97–1.05× | same |
| Hadamard, order 32 | 64 | 1.19–1.32× | slightly faster | 1.24–1.28× | slightly faster |
| random digraph, out-degree 3 | 1,000 | 1.61–1.82× | faster | 1.67–1.74× | faster |

With a baseline build, large random graphs (degree 3 at 10,000 vertices)
and random digraphs are faster than C on every CPU. At 1,000 vertices,
random graphs of degree 8 are faster on three of the four CPUs and those of
degree 3 only on Cascade Lake; with `x86-64-v3`, both are faster everywhere.
The small, highly symmetric graphs (cycles, grids, CFI, Paley, Hadamard)
perform the same as C or slightly faster. None is slower.

The small symmetric graphs are not faster for different reasons. The
Hadamard graph of order 16 executes 4–6% more instructions than C, spread
over refinement, target-cell selection and the automorphism test, and runs
within 3% of C's speed. Cycles execute the same number of instructions as
C, but run at 0.90–1.05× C's speed on Sandy Bridge and Broadwell against
1.10–1.28× on the newer CPUs; closing that gap would mean tuning code layout
to particular CPUs. The CFI graph over 20 vertices is at 0.99× on Sandy
Bridge only.

`canonize_graph` without a `ValidatedSparseGraph` checks the input on every
call, which C does not do. On graphs of about 100 vertices that adds a few
percent to about 60% to Rust's time.

The main differences from nausparse:

- Refinement touches only the vertices a splitter reaches, keeping each
  vertex's position and each cell's end. Cells, codes and search trees are
  still nausparse's.
- Per-call indices and counts are stamped with a base that grows on every
  call, so nothing needs clearing.
- After an individualization, the cell index is patched from the previous
  partition while many vertices share cells, and rebuilt otherwise.
- Neighbors are stored as `u32`, and the canonical graph is built only when
  `canonical_graph()` asks for it.

## Graph enumeration

`GraphEnumerator` is a port of nauty's `geng`. It was compared with the C
original from nauty 2.8.9 (its 64-bit build), counting only, single-threaded,
median of five rounds on an Intel i7-13700 performance core (2026-11-20). "Portable" means a baseline x86-64 build on both sides,
"native" means `-march=native` against `-C target-cpu=native`.

| Request | Portable | Native |
|---|---:|---:|
| all graphs, order 10 | 2.51× | 2.26× |
| connected, order 10 (`-c 10`) | 1.29× | 1.20× |
| cubic, order 16 (`-d3 -D3 16`) | 2.01× | 1.83× |
| max degree 4, order 11 (`-D4 11`) | 1.41× | 1.31× |
| connected, degree 3–5, order 11 (`-c -d3 -D5 11`) | 1.52× | 1.41× |
| degree 2–4, order 11 (`-d2 -D4 11`) | 1.52× | 1.41× |

Enumerating all graphs or cubic graphs is faster than C. Connected graphs
and graphs of maximum degree 4 are slightly faster. The two degree-interval
requests are just inside "faster" in portable builds and slightly faster in
native ones. Most of the difference comes from doing less work for the same
output:

- Requests with more than half of the possible edges are generated as
  complements of sparser ones.
- Neighbor subsets that the degree bounds rule out are never visited.
- Connectivity is derived from the parent's components.

The triangle-free, square-free and bipartite classes (`-ut 13`, `-uf 13`,
`-ub 13`, `-utf 15`, `-ucb 14`) run 1.04–1.10 times as fast as C, which is
the same performance.

## Validation against C

Most of these tests need C nauty 2.8.9; the README's
[Testing](../README.md#testing) section has the commands.

Dense: 68,600 cases against C nauty, covering digraphs, colors, group
orders, orbits and manager reuse across word boundaries.

Sparse: 269,895 cases against C `sparsenauty`, covering

- every undirected graph on five vertices and every digraph with loops on
  four;
- colored and uncolored calls, with Schreier pruning on and off;
- random graphs across word boundaries;
- the 1,965 graphs of the smoke corpus;
- cycles, paths, stars, complete graphs, and the Paley, Hadamard and CFI
  families.

A heavier tier adds random graphs and digraphs with loops up to 1,000
vertices.

Enumeration: complete output sets compared with the C original for

- every connectivity flag, degree interval and edge interval through order 7
  (over 20,000 requests);
- every degree interval at order 8;
- small table budgets and early stops;
- all graphs through order 9 and connected graphs through order 8;
- the restricted classes through order 9.

Counts at order 10 match C: 12,005,168 graphs, 11,716,571 of them connected.

Without C, a plain `cargo test` compares the committed smoke corpus with
pynauty's canonical forms. It also checks relabeling invariance, that
reported generators are automorphisms, group orders against brute force up
to order 6, malformed input, and that warm managers do not allocate.

The sparse kernels' input, output and invalid-input paths pass Miri on
x86_64 and i686, as do the enumeration's subset-orbit and reuse tests.
