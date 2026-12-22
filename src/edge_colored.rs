//! Graphs with coloured edges, and multigraphs.
//!
//! nauty canonizes vertex-coloured graphs only. Edge colours are handled the
//! way nauty's User's Guide describes: number the edge colours that occur
//! `1..=m` in increasing order of value, and build a graph with one layer of
//! `n` vertices per bit of `m`. An edge whose colour has number `r` appears
//! in layer `i` whenever bit `i` of `r` is set. Each vertex is joined to its
//! copies in the neighbouring layers, and every layer gets its own vertex
//! colours, so an isomorphism must move all layers alike. The canonical
//! labeling of layer 0 is then a canonical labeling of the edge-coloured
//! graph, and the automorphisms restricted to layer 0 are its automorphisms.
//!
//! Colours are ranked rather than used as bit patterns, so large colour
//! values cost no extra layers; the canonical form keeps the actual values.
//! A multigraph is the graph whose edge colours are multiplicities
//! ([`EdgeColoredGraph::from_multigraph_edges`]).
//!
//! ```
//! use canonaut::edge_colored::{EdgeColoredCanonizer, EdgeColoredGraph};
//!
//! // Two labelings of a carbon chain with one double bond (bond order 2).
//! let mut first = EdgeColoredGraph::new(3);
//! first.add_edge(0, 1, 2);
//! first.add_edge(1, 2, 1);
//! let mut second = EdgeColoredGraph::new(3);
//! second.add_edge(2, 1, 2);
//! second.add_edge(1, 0, 1);
//! let mut canonizer = EdgeColoredCanonizer::new();
//! assert!(canonizer.is_isomorphic(&first, &second));
//! // Swapping the bond orders around the middle atom is not a symmetry.
//! assert_eq!(canonizer.automorphism_group(&first).order(), Some(1));
//! ```

use crate::group::PermutationGroup;
use crate::search::CollectGroup;
use crate::structs::{SparseCanonautManager, SparseGraph};
use std::collections::BTreeMap;

/// A graph or digraph whose edges carry `u32` colours, with optional vertex
/// colours. Loops are allowed. Adding an edge again replaces its colour.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct EdgeColoredGraph {
    number_of_vertices: usize,
    directed: bool,
    /// `(u, v) -> colour`; for undirected graphs `u <= v`.
    edges: BTreeMap<(u32, u32), u32>,
    vertex_colors: Option<Vec<u32>>,
}

impl EdgeColoredGraph {
    /// An undirected graph on `number_of_vertices` vertices with no edges.
    ///
    /// # Panics
    ///
    /// Panics if `number_of_vertices` does not fit in a `u32`.
    pub fn new(number_of_vertices: usize) -> Self {
        Self::with_directedness(number_of_vertices, false)
    }

    /// A directed graph on `number_of_vertices` vertices with no arcs.
    pub fn new_directed(number_of_vertices: usize) -> Self {
        Self::with_directedness(number_of_vertices, true)
    }

    fn with_directedness(number_of_vertices: usize, directed: bool) -> Self {
        assert!(
            u32::try_from(number_of_vertices).is_ok(),
            "graph order exceeds the supported limit"
        );
        Self {
            number_of_vertices,
            directed,
            edges: BTreeMap::new(),
            vertex_colors: None,
        }
    }

    /// A multigraph given as a list of edges, possibly repeated: each pair
    /// of vertices gets the number of times it occurs as its colour.
    ///
    /// ```
    /// use canonaut::edge_colored::EdgeColoredGraph;
    /// let graph = EdgeColoredGraph::from_multigraph_edges(2, &[(0, 1), (1, 0)]);
    /// assert_eq!(graph.edge_color(0, 1), Some(2));
    /// ```
    pub fn from_multigraph_edges(number_of_vertices: usize, edges: &[(usize, usize)]) -> Self {
        let mut graph = Self::new(number_of_vertices);
        for &(u, v) in edges {
            let key = graph.key(u, v);
            *graph.edges.entry(key).or_insert(0) += 1;
        }
        graph
    }

    fn key(&self, u: usize, v: usize) -> (u32, u32) {
        assert!(
            u < self.number_of_vertices && v < self.number_of_vertices,
            "vertex out of range"
        );
        let (u, v) = (u as u32, v as u32);
        if self.directed || u <= v {
            (u, v)
        } else {
            (v, u)
        }
    }

    /// Number of vertices.
    pub fn number_of_vertices(&self) -> usize {
        self.number_of_vertices
    }

    /// True if this graph was made with [`new_directed`](Self::new_directed).
    pub fn is_directed(&self) -> bool {
        self.directed
    }

    /// Adds the edge `{u, v}` (the arc `u -> v` if directed) with `color`,
    /// replacing its colour if it is already present. Panics if a vertex is
    /// out of range.
    pub fn add_edge(&mut self, u: usize, v: usize, color: u32) {
        let key = self.key(u, v);
        self.edges.insert(key, color);
    }

    /// Removes the edge `{u, v}` (the arc `u -> v`) and returns its colour.
    pub fn remove_edge(&mut self, u: usize, v: usize) -> Option<u32> {
        let key = self.key(u, v);
        self.edges.remove(&key)
    }

    /// The colour of the edge `{u, v}` (the arc `u -> v`), if present.
    pub fn edge_color(&self, u: usize, v: usize) -> Option<u32> {
        self.edges.get(&self.key(u, v)).copied()
    }

    /// The edges as `(u, v, colour)`, sorted, with `u <= v` if undirected.
    pub fn edges(&self) -> impl Iterator<Item = (usize, usize, u32)> + '_ {
        self.edges
            .iter()
            .map(|(&(u, v), &color)| (u as usize, v as usize, color))
    }

    /// Number of edges (arcs if directed).
    pub fn number_of_edges(&self) -> usize {
        self.edges.len()
    }

    /// Sets one colour per vertex. Panics if the length is not the order.
    pub fn set_vertex_colors(&mut self, colors: Vec<u32>) {
        assert_eq!(
            colors.len(),
            self.number_of_vertices,
            "one colour per vertex is required"
        );
        self.vertex_colors = Some(colors);
    }

    /// The vertex colours, if set.
    pub fn vertex_colors(&self) -> Option<&[u32]> {
        self.vertex_colors.as_deref()
    }

    /// The graph with vertex `v` renamed `new_index[v]`.
    fn relabeled(&self, new_index: &[u32], labeling: &[u32]) -> Self {
        let mut graph = Self::with_directedness(self.number_of_vertices, self.directed);
        for (&(u, v), &color) in &self.edges {
            graph.add_edge(
                new_index[u as usize] as usize,
                new_index[v as usize] as usize,
                color,
            );
        }
        graph.vertex_colors = self.vertex_colors.as_ref().map(|colors| {
            labeling
                .iter()
                .map(|&vertex| colors[vertex as usize])
                .collect()
        });
        graph
    }
}

/// A canonical form and the labeling that produced it.
#[derive(Clone, Debug)]
pub struct EdgeColoredCanonical {
    /// The canonical form. Two graphs are isomorphic exactly when their
    /// canonical forms are equal; it can be hashed and ordered.
    pub form: EdgeColoredGraph,
    /// `labeling[i]` is the input vertex placed at position `i`.
    pub labeling: Vec<u32>,
}

/// A canonical form with what the search finds out about the automorphism
/// group on the way; see
/// [`EdgeColoredCanonizer::canonize_with_automorphisms`].
#[derive(Clone, Debug)]
pub struct EdgeColoredAutomorphisms {
    /// The canonical form and labeling.
    pub canonical: EdgeColoredCanonical,
    /// Generators of the automorphism group; each maps vertex `v` to `g[v]`.
    pub generators: Vec<Vec<u32>>,
    /// The smallest vertex of each vertex's orbit.
    pub orbits: Vec<u32>,
    /// Factors whose product is the exact group order.
    pub group_order_factors: Vec<u32>,
}

/// The layered vertex-coloured graph of an edge-coloured graph.
struct Layered {
    graph: SparseGraph,
    colors: Vec<u32>,
}

/// Indices `0..` of each value among the sorted distinct values.
fn ranks(values: impl Iterator<Item = u32>) -> Vec<u32> {
    let mut distinct: Vec<u32> = values.collect();
    distinct.sort_unstable();
    distinct.dedup();
    distinct
}

fn rank_of(distinct: &[u32], value: u32) -> usize {
    distinct.binary_search(&value).expect("value was ranked")
}

fn layered(graph: &EdgeColoredGraph) -> Layered {
    let n = graph.number_of_vertices;
    let edge_colors = ranks(graph.edges.values().copied());
    // Colour numbers run 1..=m; layer i holds bit i.
    let layers = (usize::BITS - edge_colors.len().leading_zeros()).max(1) as usize;
    let total = n
        .checked_mul(layers)
        .filter(|&total| u32::try_from(total).is_ok())
        .expect("layered graph order exceeds the supported limit");
    let mut pairs = Vec::new();
    for (&(u, v), &color) in &graph.edges {
        let number = rank_of(&edge_colors, color) + 1;
        for layer in 0..layers {
            if number >> layer & 1 == 1 {
                pairs.push((layer * n + u as usize, layer * n + v as usize));
            }
        }
    }
    for layer in 1..layers {
        for v in 0..n {
            pairs.push(((layer - 1) * n + v, layer * n + v));
            if graph.directed {
                pairs.push((layer * n + v, (layer - 1) * n + v));
            }
        }
    }
    let layered = if graph.directed {
        SparseGraph::from_arcs(total, &pairs)
    } else {
        SparseGraph::from_edges(total, &pairs)
    };
    let (vertex_colors, cells) = match &graph.vertex_colors {
        Some(colors) => {
            let distinct = ranks(colors.iter().copied());
            let cells = distinct.len();
            (
                colors
                    .iter()
                    .map(|&color| rank_of(&distinct, color) as u32)
                    .collect(),
                cells,
            )
        }
        None => (vec![0; n], 1),
    };
    // Layer-major cells: every cell of layer 0 comes before layer 1.
    let colors = (0..layers)
        .flat_map(|layer| {
            vertex_colors
                .iter()
                .map(move |&color| (layer * cells) as u32 + color)
        })
        .collect();
    Layered {
        graph: layered,
        colors,
    }
}

/// Canonical forms, automorphism groups and isomorphism tests for
/// [`EdgeColoredGraph`]s, on the sparse backend. Reuse one canonizer for
/// many graphs.
pub struct EdgeColoredCanonizer {
    undirected: SparseCanonautManager,
    directed: SparseCanonautManager,
}

impl Default for EdgeColoredCanonizer {
    fn default() -> Self {
        Self::new()
    }
}

impl EdgeColoredCanonizer {
    /// A canonizer with empty buffers; they grow as needed.
    pub fn new() -> Self {
        Self {
            undirected: SparseCanonautManager::new(0).with_canonization(),
            directed: SparseCanonautManager::new(0)
                .with_canonization()
                .with_digraph(),
        }
    }

    fn manager(&mut self, directed: bool) -> &mut SparseCanonautManager {
        if directed {
            &mut self.directed
        } else {
            &mut self.undirected
        }
    }

    /// The canonical form of `graph` and its canonical labeling.
    pub fn canonize(&mut self, graph: &EdgeColoredGraph) -> EdgeColoredCanonical {
        let layered = layered(graph);
        self.manager(graph.directed)
            .canonize_graph_with_colors(&layered.graph, &layered.colors);
        self.canonical_of_last_search(graph)
    }

    /// The canonical form of `graph` with the generators, orbits and order
    /// of its automorphism group, all from one search. Use this rather than
    /// [`automorphism_group`](Self::automorphism_group) unless you need
    /// membership tests or the elements: no stabilizer chain is built, whose
    /// size is the order of `graph` times the sum of the basic orbit lengths.
    ///
    /// ```
    /// use canonaut::edge_colored::{EdgeColoredCanonizer, EdgeColoredGraph};
    /// let mut path = EdgeColoredGraph::new(3);
    /// path.add_edge(0, 1, 7);
    /// path.add_edge(1, 2, 7);
    /// let result = EdgeColoredCanonizer::new().canonize_with_automorphisms(&path);
    /// assert_eq!(result.orbits, [0, 1, 0]);
    /// assert_eq!(result.generators, [[2, 1, 0]]);
    /// assert_eq!(result.group_order_factors.iter().product::<u32>(), 2);
    /// ```
    pub fn canonize_with_automorphisms(
        &mut self,
        graph: &EdgeColoredGraph,
    ) -> EdgeColoredAutomorphisms {
        let n = graph.number_of_vertices;
        let layered = layered(graph);
        let mut generators = Vec::new();
        let manager = self.manager(graph.directed);
        manager.canonize_graph_with_generators(
            &layered.graph,
            Some(&layered.colors),
            |generator| generators.push(generator[..n].to_vec()),
        );
        // An automorphism of the layered graph is determined by its action
        // on layer 0, so the group orders agree. Every layer has its own
        // colours, so the orbits of layer 0's vertices stay inside it.
        let orbits = manager.orbits()[..n].to_vec();
        let group_order_factors = manager.group_order_factors().to_vec();
        EdgeColoredAutomorphisms {
            canonical: self.canonical_of_last_search(graph),
            generators,
            orbits,
            group_order_factors,
        }
    }

    /// Reads the result of the search just run on `graph`'s layered graph.
    fn canonical_of_last_search(&mut self, graph: &EdgeColoredGraph) -> EdgeColoredCanonical {
        let n = graph.number_of_vertices;
        let manager = self.manager(graph.directed);
        // Layer 0's cells come first, so its vertices fill positions 0..n.
        let labeling = manager.labeling()[..n].to_vec();
        debug_assert!(labeling.iter().all(|&vertex| (vertex as usize) < n));
        let mut new_index = vec![0u32; n];
        for (position, &vertex) in labeling.iter().enumerate() {
            new_index[vertex as usize] = position as u32;
        }
        EdgeColoredCanonical {
            form: graph.relabeled(&new_index, &labeling),
            labeling,
        }
    }

    /// The canonical form alone; see [`canonize`](Self::canonize).
    pub fn canonical_form(&mut self, graph: &EdgeColoredGraph) -> EdgeColoredGraph {
        self.canonize(graph).form
    }

    /// Whether the two graphs are isomorphic, preserving edge and vertex
    /// colours and direction.
    pub fn is_isomorphic(&mut self, first: &EdgeColoredGraph, second: &EdgeColoredGraph) -> bool {
        first.number_of_vertices == second.number_of_vertices
            && first.directed == second.directed
            && first.edges.len() == second.edges.len()
            && self.canonical_form(first) == self.canonical_form(second)
    }

    /// The automorphisms of `graph` that preserve edge and vertex colours.
    pub fn automorphism_group(&mut self, graph: &EdgeColoredGraph) -> PermutationGroup {
        let n = graph.number_of_vertices;
        let layered = layered(graph);
        let mut collect = CollectGroup::default();
        self.manager(graph.directed).run_observed(
            &layered.graph,
            Some(&layered.colors),
            &mut collect,
        );
        for generator in &mut collect.generators {
            generator.truncate(n);
        }
        // Fixing a vertex fixes its copies in all layers, so a base point in
        // layer i stands for its vertex in layer 0, with the same orbit size.
        for (point, _, _) in &mut collect.levels {
            *point %= n as u32;
        }
        PermutationGroup::from_first_path(n, collect.generators, &collect.levels)
            .unwrap_or_else(|generators| PermutationGroup::from_generators(n, &generators))
    }
}
