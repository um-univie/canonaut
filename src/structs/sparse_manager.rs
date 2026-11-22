//! Sparse canonicalization with nauty's sparse dispatch and reusable buffers.

use crate::{
    consts::ALGORITHM_INFINITY,
    refine::GraphContext,
    search::{AutomorphismObserver, canonicalize_observed},
    sparse::{DISPATCH_SPARSE, adjacencies, neighbors},
    structs::{SparseGraph, Statistics, manager::CanonautOptions},
    utilities::words_needed,
};

/// Canonicalizes sparse graphs without allocating a dense adjacency matrix.
///
/// Input and canonical output storage are O(n + e). Working buffers retain
/// capacity across calls. Directedness is configured with [`Self::with_digraph`];
/// loops automatically enable digraph mode, as required by nauty. Sparse and
/// dense canonical representatives can differ: compare canonical forms only
/// when computed with the same backend and options.
///
/// ```
/// use canonaut::structs::{SparseGraph, SparseCanonautManager};
/// let graph = SparseGraph::from_edges(4, &[(0, 1), (1, 2), (2, 3), (3, 0)]);
/// let mut manager = SparseCanonautManager::new(4).with_canonization();
/// manager.canonize_graph(&graph);
/// assert_eq!(manager.statistics().group_size1, 8.0);
/// assert_eq!(manager.canonical_graph.number_of_directed_edges, 8);
/// ```
pub struct SparseCanonautManager {
    /// Canonical graph from the last successful call with canonicalization
    /// enabled. Rows are sorted. For colored isomorphism keys, also compare
    /// `colors[labeling[i]]`; adjacency alone does not encode vertex colors.
    pub canonical_graph: SparseGraph,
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

    /// Moves out the canonical graph. The next call recreates its buffers.
    pub fn take_canonical_graph(&mut self) -> SparseGraph {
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

    fn pack(&mut self, graph: &SparseGraph) -> bool {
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
        self.validation_order.clear();
        let mut edges = 0usize;
        for v in 0..n {
            let degree = graph.vertex_out_degrees[v] as usize;
            edges = edges
                .checked_add(degree)
                .expect("sparse edge count overflow");
            if degree == 0 {
                continue;
            } // nauty permits unused offsets here.
            let start = graph.edge_indices[v];
            let end = start
                .checked_add(degree)
                .expect("sparse row range overflow");
            assert!(
                end <= graph.adjacency_list.len(),
                "sparse row is outside adjacency storage"
            );
            self.validation_order.push(v);
        }
        assert_eq!(
            edges, graph.number_of_directed_edges,
            "sparse edge count does not match degrees"
        );
        self.validation_order
            .sort_unstable_by_key(|&v| graph.edge_indices[v]);
        let mut end = 0;
        for &v in &self.validation_order {
            assert!(
                graph.edge_indices[v] >= end,
                "sparse adjacency rows overlap"
            );
            end = graph.edge_indices[v] + graph.vertex_out_degrees[v] as usize;
        }
        let total = (n + 1)
            .checked_add(edges)
            .expect("sparse storage size overflow");
        self.input.resize(total, 0);
        let mut next = n + 1;
        let mut has_loops = false;
        self.input[0] = next;
        for v in 0..n {
            let degree = graph.vertex_out_degrees[v] as usize;
            if degree != 0 {
                let start = graph.edge_indices[v];
                for &w in &graph.adjacency_list[start..start + degree] {
                    assert!(
                        (w as usize) < n,
                        "sparse neighbor is outside the vertex range"
                    );
                    self.input[next] = w as usize;
                    has_loops |= w as usize == v;
                    next += 1;
                }
            }
            self.input[v + 1] = next;
            let row_start = self.input[v];
            let row = &mut self.input[row_start..next];
            row.sort_unstable();
            assert!(
                row.windows(2).all(|w| w[0] != w[1]),
                "duplicate sparse neighbor"
            );
        }
        if !self.directed {
            for v in 0..n {
                for &w in neighbors(&self.input, v) {
                    assert!(
                        neighbors(&self.input, w).binary_search(&v).is_ok(),
                        "undirected sparse adjacency must be symmetric; use with_digraph for arcs"
                    );
                }
            }
        }
        has_loops
    }

    fn run(&mut self, graph: &SparseGraph, colors: Option<&[u32]>) {
        self.run_observed(graph, colors, &mut ());
    }

    fn run_observed<O: AutomorphismObserver>(
        &mut self,
        graph: &SparseGraph,
        colors: Option<&[u32]>,
        observer: &mut O,
    ) {
        let n = graph.number_of_vertices as usize;
        if let Some(colors) = colors {
            assert_eq!(colors.len(), n, "colors.len() must equal the vertex count");
        }
        let loops = self.pack(graph);
        self.options.digraph = self.directed || loops;
        self.options.invariant_procedure = if self.options.digraph {
            Some(adjacencies)
        } else {
            None
        };
        self.options.max_invariant_level = if self.options.digraph { 999 } else { 1 };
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
            self.canonical.resize(self.input.len(), 0);
        }
        let canonical = if self.options.get_canonical {
            Some(self.canonical.as_mut_slice())
        } else {
            None
        };
        canonicalize_observed::<true, O>(
            &self.input,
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
        if self.options.get_canonical && self.statistics.error_status_code == 0 {
            let output = &mut self.canonical_graph;
            output.number_of_vertices = n as u32;
            output.number_of_directed_edges = graph.number_of_directed_edges;
            output.edge_indices.resize(n, 0);
            output.vertex_out_degrees.resize(n, 0);
            output
                .adjacency_list
                .resize(graph.number_of_directed_edges, 0);
            output.weights = None;
            let mut next = 0;
            for v in 0..n {
                let row = neighbors(&self.canonical, v);
                output.edge_indices[v] = next;
                output.vertex_out_degrees[v] = row.len() as u32;
                for &w in row {
                    output.adjacency_list[next] = w as u32;
                    next += 1;
                }
                output.adjacency_list[output.edge_indices[v]..next].sort_unstable();
            }
        }
    }
}
