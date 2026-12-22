//! Sparse canonicalization with nauty's sparse dispatch and reusable buffers.

use crate::{
    consts::ALGORITHM_INFINITY,
    refine::GraphContext,
    search::{AutomorphismObserver, canonicalize_observed},
    sparse::{DISPATCH_SPARSE, adjacencies},
    structs::{SparseGraph, Statistics, manager::CanonautOptions},
    utilities::words_needed,
};

/// A [`SparseGraph`] checked and packed once, for repeated searches.
///
/// [`SparseCanonautManager::canonize_graph`] validates and copies its input
/// on every call, in O(n + e). Canonizing the same graph again, for example
/// under several colourings, can skip that with
/// [`canonize_validated`](SparseCanonautManager::canonize_validated). This
/// owns a copy, so later changes to the source graph do not affect it.
///
/// ```
/// use canonaut::structs::{SparseCanonautManager, SparseGraph, ValidatedSparseGraph};
/// let cycle = SparseGraph::from_edges(6, &[(0, 1), (1, 2), (2, 3), (3, 4), (4, 5), (5, 0)]);
/// let validated = ValidatedSparseGraph::new(&cycle);
/// let mut manager = SparseCanonautManager::new(6);
/// manager.canonize_validated(&validated);
/// assert_eq!(manager.statistics().group_size1, 12.0);
/// manager.canonize_validated_with_colors(&validated, &[1, 0, 0, 0, 0, 0]);
/// assert_eq!(manager.statistics().group_size1, 2.0);
/// ```
#[derive(Clone, Debug)]
pub struct ValidatedSparseGraph {
    packed: Vec<usize>,
    number_of_vertices: usize,
    has_loops: bool,
    symmetric: bool,
}

impl ValidatedSparseGraph {
    /// Validates an undirected graph: as [`SparseCanonautManager::canonize_graph`]
    /// without [`with_digraph`](SparseCanonautManager::with_digraph), so the
    /// adjacency must be symmetric. Usable with either kind of manager.
    ///
    /// # Panics
    /// On the inputs `canonize_graph` rejects.
    pub fn new(graph: &SparseGraph) -> Self {
        Self::build(graph, false)
    }

    /// Validates a directed graph, for a manager built with
    /// [`with_digraph`](SparseCanonautManager::with_digraph) only.
    ///
    /// # Panics
    /// On the inputs `canonize_graph` rejects in digraph mode.
    pub fn new_directed(graph: &SparseGraph) -> Self {
        Self::build(graph, true)
    }

    fn build(graph: &SparseGraph, directed: bool) -> Self {
        let mut packed = Vec::new();
        let mut scratch = Vec::new();
        let has_loops = pack(graph, directed, &mut packed, &mut scratch);
        Self {
            packed,
            number_of_vertices: graph.number_of_vertices as usize,
            has_loops,
            symmetric: !directed,
        }
    }

    /// The number of vertices.
    pub fn number_of_vertices(&self) -> usize {
        self.number_of_vertices
    }
}

/// Canonicalizes sparse graphs without allocating a dense adjacency matrix.
///
/// Input and canonical output storage are O(n + e). Working buffers retain
/// capacity across calls. Directedness is configured with [`Self::with_digraph`];
/// loops automatically enable digraph mode, as required by nauty, without the
/// digraph invariant that [`Self::with_digraph`] adds (as in `labelg -S`). Sparse and
/// dense canonical representatives can differ: compare canonical forms only
/// when computed with the same backend and options.
///
/// ```
/// use canonaut::structs::{SparseGraph, SparseCanonautManager};
/// let graph = SparseGraph::from_edges(4, &[(0, 1), (1, 2), (2, 3), (3, 0)]);
/// let mut manager = SparseCanonautManager::new(4).with_canonization();
/// manager.canonize_graph(&graph);
/// assert_eq!(manager.statistics().group_size1, 8.0);
/// assert_eq!(manager.canonical_graph().number_of_directed_edges, 8);
/// ```
pub struct SparseCanonautManager {
    canonical_graph: SparseGraph,
    // Order of the result in `canonical` not yet written to canonical_graph.
    pending_export: Option<usize>,
    labeling: Vec<u32>,
    partition: Vec<u32>,
    orbits: Vec<u32>,
    input: Vec<usize>,
    canonical: Vec<usize>,
    validation_order: Vec<usize>,
    options: CanonautOptions,
    statistics: Statistics,
    context: GraphContext,
    directed: bool,
}

impl SparseCanonautManager {
    /// Preallocates vertex buffers. Edge and search-depth buffers grow on demand.
    pub fn new(number_of_vertices: usize) -> Self {
        assert!(
            number_of_vertices <= (ALGORITHM_INFINITY - 2) as usize,
            "graph order exceeds the supported limit"
        );
        let mut options = CanonautOptions {
            dispatch: DISPATCH_SPARSE,
            ..Default::default()
        };
        options.algorithm_context.ensure_capacity(
            words_needed(number_of_vertices) as u32,
            number_of_vertices as u32,
        );
        let mut context = GraphContext::new(number_of_vertices);
        crate::sparse::prepare_workspace(&mut context, number_of_vertices);
        Self {
            canonical_graph: SparseGraph::default(),
            pending_export: None,
            labeling: vec![0; number_of_vertices],
            partition: vec![0; number_of_vertices],
            orbits: vec![0; number_of_vertices],
            input: Vec::new(),
            canonical: Vec::new(),
            validation_order: Vec::with_capacity(number_of_vertices),
            options,
            statistics: Statistics::new(),
            context,
            directed: false,
        }
    }

    /// Enables canonical labeling and sparse canonical graph output.
    pub fn with_canonization(mut self) -> Self {
        self.options.get_canonical = true;
        self
    }

    /// Enables directed input and nauty's default sparse digraph invariant.
    /// Use this when constructing input with [`SparseGraph::from_arcs`].
    pub fn with_digraph(mut self) -> Self {
        self.directed = true;
        self
    }

    /// Enables optional randomized stabilizer pruning (results remain exact).
    pub fn with_schreier(mut self) -> Self {
        self.options.schreier = true;
        self
    }

    /// Receives each automorphism generator in nauty's `userautomproc` order.
    pub fn with_automorphism_callback(
        mut self,
        callback: fn(u32, &[u32], &[u32], u32, u32, u32),
    ) -> Self {
        self.options.user_automorphism_procedure = Some(callback);
        self
    }

    /// Exact order of the automorphism group found by the last call, or
    /// `None` if it exceeds `u128::MAX`. Unlike `statistics().group_size1`
    /// it is exact for every size; it is the product of
    /// [`group_order_factors`](Self::group_order_factors).
    pub fn group_order(&self) -> Option<u128> {
        self.group_order_factors()
            .iter()
            .try_fold(1u128, |order, &factor| {
                order.checked_mul(u128::from(factor))
            })
    }

    /// Integers whose product is the exact automorphism group order of the
    /// last call: the orbit lengths of the successive point stabilizers
    /// along nauty's first search path. Use them for orders beyond
    /// `u128` (for example with a big-integer type).
    pub fn group_order_factors(&self) -> &[u32] {
        &self.options.algorithm_context.group_order_factors
    }

    /// Group size, orbit count and search statistics of the last call.
    pub fn statistics(&self) -> &Statistics {
        &self.statistics
    }

    /// `labeling[i]` is the original vertex at canonical position i when
    /// canonicalization is enabled.
    pub fn labeling(&self) -> &[u32] {
        &self.labeling
    }

    /// Minimum original vertex in each vertex's automorphism orbit.
    pub fn orbits(&self) -> &[u32] {
        &self.orbits
    }

    /// Canonical graph from the last call with canonicalization enabled, or
    /// an empty graph if there was none or it failed. Rows are sorted. For
    /// colored isomorphism keys, also compare `colors[labeling[i]]`;
    /// adjacency alone does not encode vertex colors.
    ///
    /// The search keeps the canonical graph in its own packed form; it is
    /// written out here, on first request, in O(n + e), so calls that need
    /// only the labeling, orbits or group skip that work.
    pub fn canonical_graph(&mut self) -> &SparseGraph {
        if let Some(n) = self.pending_export.take() {
            crate::sparse::export_canonical(
                &self.canonical,
                n,
                self.directed,
                &mut self.canonical_graph,
                &mut self.validation_order,
            );
        }
        &self.canonical_graph
    }

    /// Moves out the canonical graph (see [`Self::canonical_graph`]). The next
    /// call recreates its buffers.
    pub fn take_canonical_graph(&mut self) -> SparseGraph {
        self.canonical_graph();
        std::mem::take(&mut self.canonical_graph)
    }

    /// Canonicalizes an uncolored sparse graph.
    ///
    /// # Panics
    /// Rejects invalid CSR dimensions, overlapping rows, out-of-range neighbors,
    /// repeated neighbors, inconsistent edge counts, and edge weights. Unless
    /// digraph mode was requested, adjacency must be symmetric. Unsorted rows
    /// and gaps between rows are accepted; input is not modified.
    pub fn canonize_graph(&mut self, graph: &SparseGraph) {
        self.run(graph, None);
    }

    /// Canonicalizes with fixed vertex colors. Colors need not be contiguous.
    /// Panics on invalid input (as in [`Self::canonize_graph`]) or a color slice
    /// whose length differs from the graph order.
    pub fn canonize_graph_with_colors(&mut self, graph: &SparseGraph, colors: &[u32]) {
        self.run(graph, Some(colors));
    }

    /// Like [`canonize_graph`](Self::canonize_graph) or, with `colors`,
    /// [`canonize_graph_with_colors`](Self::canonize_graph_with_colors), and
    /// passes every automorphism generator to `on_generator` as it is found.
    ///
    /// The closure may capture and mutate state, unlike the function pointer
    /// given to [`with_automorphism_callback`](Self::with_automorphism_callback),
    /// which is also still called. The slice has the graph order as its length,
    /// maps vertex `v` to `permutation[v]`, and is only valid during the call.
    ///
    /// ```
    /// use canonaut::structs::{SparseCanonautManager, SparseGraph};
    /// let cycle = SparseGraph::from_edges(5, &[(0, 1), (1, 2), (2, 3), (3, 4), (4, 0)]);
    /// let mut generators = Vec::new();
    /// SparseCanonautManager::new(5)
    ///     .canonize_graph_with_generators(&cycle, None, |p| generators.push(p.to_vec()));
    /// assert!(!generators.is_empty());
    /// ```
    pub fn canonize_graph_with_generators(
        &mut self,
        graph: &SparseGraph,
        colors: Option<&[u32]>,
        mut on_generator: impl FnMut(&[u32]),
    ) {
        self.run_observed(graph, colors, &mut on_generator);
    }

    /// Like [`canonize_graph`](Self::canonize_graph) for a graph validated
    /// once with [`ValidatedSparseGraph`]: no input scan or copy is repeated.
    ///
    /// # Panics
    /// If the graph was validated with [`ValidatedSparseGraph::new_directed`]
    /// and this manager is not in digraph mode.
    pub fn canonize_validated(&mut self, graph: &ValidatedSparseGraph) {
        self.run_validated(graph, None, &mut ());
    }

    /// Like [`canonize_graph_with_colors`](Self::canonize_graph_with_colors)
    /// for a [`ValidatedSparseGraph`]. `colors.len()` must equal the order.
    pub fn canonize_validated_with_colors(&mut self, graph: &ValidatedSparseGraph, colors: &[u32]) {
        self.run_validated(graph, Some(colors), &mut ());
    }

    /// Like [`canonize_graph_with_generators`](Self::canonize_graph_with_generators)
    /// for a [`ValidatedSparseGraph`].
    pub fn canonize_validated_with_generators(
        &mut self,
        graph: &ValidatedSparseGraph,
        colors: Option<&[u32]>,
        mut on_generator: impl FnMut(&[u32]),
    ) {
        self.run_validated(graph, colors, &mut on_generator);
    }

    fn run(&mut self, graph: &SparseGraph, colors: Option<&[u32]>) {
        self.run_observed(graph, colors, &mut ());
    }

    pub(crate) fn run_observed<O: AutomorphismObserver>(
        &mut self,
        graph: &SparseGraph,
        colors: Option<&[u32]>,
        observer: &mut O,
    ) {
        let n = graph.number_of_vertices as usize;
        if let Some(colors) = colors {
            assert_eq!(colors.len(), n, "colors.len() must equal the vertex count");
        }
        let loops = pack(
            graph,
            self.directed,
            &mut self.input,
            &mut self.validation_order,
        );
        self.search(None, n, loops, colors, observer);
    }

    fn run_validated<O: AutomorphismObserver>(
        &mut self,
        graph: &ValidatedSparseGraph,
        colors: Option<&[u32]>,
        observer: &mut O,
    ) {
        assert!(
            graph.symmetric || self.directed,
            "graph was validated as directed; use with_digraph"
        );
        let n = graph.number_of_vertices;
        if let Some(colors) = colors {
            assert_eq!(colors.len(), n, "colors.len() must equal the vertex count");
        }
        self.search(Some(graph), n, graph.has_loops, colors, observer);
    }

    /// Searches `graph`'s packed form, or `self.input` when `None`.
    fn search<O: AutomorphismObserver>(
        &mut self,
        graph: Option<&ValidatedSparseGraph>,
        n: usize,
        loops: bool,
        colors: Option<&[u32]>,
        observer: &mut O,
    ) {
        let input: &[usize] = match graph {
            Some(graph) => &graph.packed,
            None => &self.input,
        };
        // Loops need digraph mode for the automorphism test, but only real
        // digraphs get nauty's digraph invariant, as in labelg -S. On a
        // symmetric graph refinement leaves an equitable partition, on which
        // the invariant is constant within every cell, so it never splits a
        // cell there; it only cost O(n + e) at every search node.
        self.options.digraph = self.directed || loops;
        self.options.invariant_procedure = if self.directed {
            Some(adjacencies)
        } else {
            None
        };
        self.options.max_invariant_level = if self.directed { 999 } else { 1 };
        self.options.default_partition = colors.is_none();
        crate::sparse::prepare_workspace(&mut self.context, n);
        self.labeling.resize(n, 0);
        self.partition.resize(n, 0);
        self.orbits.resize(n, 0);
        if let Some(colors) = colors {
            for (v, label) in self.labeling.iter_mut().enumerate() {
                *label = v as u32;
            }
            self.labeling
                .sort_unstable_by_key(|&v| (colors[v as usize], v));
            for i in 0..n {
                self.partition[i] = if i + 1 == n
                    || colors[self.labeling[i] as usize] != colors[self.labeling[i + 1] as usize]
                {
                    0
                } else {
                    ALGORITHM_INFINITY
                };
            }
        }
        if self.options.get_canonical {
            self.canonical.resize(input.len(), 0);
        }
        let canonical = if self.options.get_canonical {
            Some(self.canonical.as_mut_slice())
        } else {
            None
        };
        canonicalize_observed::<true, O>(
            input,
            &mut self.labeling,
            &mut self.partition,
            None,
            &mut self.orbits,
            &mut self.options,
            &mut self.statistics,
            &mut [],
            words_needed(n) as u32,
            n as u32,
            canonical,
            &mut self.context,
            observer,
        );
        if self.options.get_canonical {
            if self.statistics.error_status_code == 0 {
                self.pending_export = Some(n);
            } else {
                self.pending_export = None;
                self.canonical_graph = SparseGraph::default();
            }
        }
    }
}

/// Checks `graph` and writes its packed form (n + 1 row offsets, then u32
/// neighbours, rows sorted; see `crate::sparse::split_packed_mut`) to `packed`; `scratch` is a reusable buffer.
/// Returns whether the graph has a loop. Panics on invalid input, as
/// documented on [`SparseCanonautManager::canonize_graph`].
fn pack(
    graph: &SparseGraph,
    directed: bool,
    packed: &mut Vec<usize>,
    scratch: &mut Vec<usize>,
) -> bool {
    let n = graph.number_of_vertices as usize;
    assert!(
        n <= (ALGORITHM_INFINITY - 2) as usize,
        "graph order exceeds the supported limit"
    );
    assert!(
        graph.weights.is_none(),
        "weighted sparse graphs are not supported"
    );
    assert!(
        graph.edge_indices.len() >= n && graph.vertex_out_degrees.len() >= n,
        "sparse vertex arrays are shorter than the vertex count"
    );
    // Validate metadata before allocating according to untrusted edge counts.
    // Rows laid out in vertex order (the usual case) are checked for overlap
    // in that order; only otherwise are the non-empty rows sorted by start.
    scratch.clear();
    let mut edges = 0usize;
    let mut in_order = true;
    let mut end = 0;
    for v in 0..n {
        let degree = graph.vertex_out_degrees[v] as usize;
        edges = edges
            .checked_add(degree)
            .expect("sparse edge count overflow");
        if degree == 0 {
            continue;
        } // nauty permits unused offsets here.
        let start = graph.edge_indices[v];
        let row_end = start
            .checked_add(degree)
            .expect("sparse row range overflow");
        assert!(
            row_end <= graph.adjacency_list.len(),
            "sparse row is outside adjacency storage"
        );
        in_order &= start >= end;
        end = row_end;
        scratch.push(v);
    }
    assert_eq!(
        edges, graph.number_of_directed_edges,
        "sparse edge count does not match degrees"
    );
    if !in_order {
        scratch.sort_unstable_by_key(|&v| graph.edge_indices[v]);
        let mut end = 0;
        for &v in scratch.iter() {
            assert!(
                graph.edge_indices[v] >= end,
                "sparse adjacency rows overlap"
            );
            end = graph.edge_indices[v] + graph.vertex_out_degrees[v] as usize;
        }
    }
    packed.resize(crate::sparse::packed_len(n, edges), 0);
    let base = crate::sparse::neighbour_base(n);
    let (offsets, neighbours) = crate::sparse::split_packed_mut(packed, n);
    let mut next = 0;
    let mut has_loops = false;
    offsets[0] = base;
    let limit = n as u32;
    for v in 0..n {
        let degree = graph.vertex_out_degrees[v] as usize;
        if degree != 0 {
            let start = graph.edge_indices[v];
            let source = &graph.adjacency_list[start..start + degree];
            let target = &mut neighbours[next..next + degree];
            // One branch-free pass: every neighbour in range, the row
            // strictly increasing (sorted, no repeats), and whether it holds
            // v itself. `least` is the smallest value the next entry may take.
            let (mut outside, mut unsorted, mut has_loop) = (false, false, false);
            let mut least = 0u32;
            for (slot, &w) in target.iter_mut().zip(source) {
                *slot = w;
                outside |= w >= limit;
                has_loop |= w as usize == v;
                unsorted |= w < least;
                least = w.wrapping_add(1);
            }
            // A wrapped `least` only follows w = u32::MAX, already outside.
            assert!(!outside, "sparse neighbor is outside the vertex range");
            has_loops |= has_loop;
            if unsorted {
                target.sort_unstable();
                assert!(
                    target.windows(2).all(|w| w[0] != w[1]),
                    "duplicate sparse neighbor"
                );
            }
            next += degree;
        }
        offsets[v + 1] = base + next;
    }
    if !directed {
        // Visiting v in increasing order, v must be the next unread entry
        // of each sorted neighbour row; every row must then be used up.
        // O(n + e), with the rows' cursors (indices into `neighbours`) in
        // the validation buffer.
        let cursor = &mut *scratch;
        cursor.clear();
        cursor.extend(offsets[..n].iter().map(|&o| o - base));
        let (offsets, neighbours) = (&*offsets, &*neighbours);
        for v in 0..n {
            for index in offsets[v] - base..offsets[v + 1] - base {
                // SAFETY: the offsets above are nondecreasing from base to
                // base + edges <= base + neighbours.len(), so `index` is in
                // bounds; every entry w < n was checked above, so cursor[w]
                // and offsets[w + 1] are too; and position < offsets[w + 1]
                // - base is checked before neighbours[position] is read.
                let symmetric = unsafe {
                    let w = *neighbours.get_unchecked(index) as usize;
                    let position = *cursor.get_unchecked(w);
                    let ok = position < *offsets.get_unchecked(w + 1) - base
                        && *neighbours.get_unchecked(position) as usize == v;
                    *cursor.get_unchecked_mut(w) = position + 1;
                    ok
                };
                assert!(
                    symmetric,
                    "undirected sparse adjacency must be symmetric; use with_digraph for arcs"
                );
            }
        }
    }
    has_loops
}
