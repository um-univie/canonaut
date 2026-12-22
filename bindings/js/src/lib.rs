//! canonaut for JavaScript: canonical forms, isomorphism tests, automorphism
//! groups, graph6/sparse6/digraph6 and graph enumeration, through
//! WebAssembly.

use std::cell::RefCell;
use std::ops::ControlFlow;

use canonaut::{
    edge_colored::{EdgeColoredAutomorphisms, EdgeColoredCanonizer, EdgeColoredGraph},
    enumerate::{EnumerateOptions, GraphEnumerator},
    graph6::{self, Record},
    structs::{BitSetOpsMSB0, CanonautManager, DenseGraph, SparseCanonautManager, SparseGraph},
    utilities::words_needed,
};
use js_sys::{Array, BigInt, Object, Reflect, Uint32Array};
use wasm_bindgen::prelude::*;

#[wasm_bindgen(typescript_custom_section)]
const TYPES: &str = r#"
/** Edges as `[u, v]` pairs, or flat as `[u0, v0, u1, v1, ...]`. */
export type Edges = [number, number][] | number[] | Uint32Array;

export interface CanonizeOptions {
  /** Read each edge as an arc from `u` to `v`. */
  directed?: boolean;
  /** One colour per vertex, a non-negative integer. Vertices of different
   * colours are never mapped onto each other. */
  colors?: number[] | Uint32Array;
  /** `"auto"` (the default) picks the sparse backend for large sparse graphs. */
  backend?: "auto" | "dense" | "sparse";
  /** One colour per edge, a non-negative integer, in the order of `edges`,
   * such as a bond order. A pair listed twice keeps its last colour. */
  edgeColors?: number[] | Uint32Array;
  /** Count repeated pairs as parallel edges: each pair's multiplicity
   * becomes its edge colour. Not combined with `edgeColors`. */
  multigraph?: boolean;
}

export interface EnumerateOptions {
  connected?: boolean;
  minEdges?: number;
  maxEdges?: number;
  minDegree?: number;
  maxDegree?: number;
  triangleFree?: boolean;
  squareFree?: boolean;
  bipartite?: boolean;
  /** Stop after this many graphs (enumerateGraphs only). */
  limit?: number;
}

export interface ParsedGraph {
  n: number;
  edges: Uint32Array;
  directed: boolean;
  format: "graph6" | "sparse6" | "digraph6";
}
"#;

thread_local! {
    /// Generators of the current search, flattened (n entries each).
    static GENERATORS: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) };
}

fn capture_generator(_: u32, perm: &[u32], _: &[u32], _: u32, _: u32, n: u32) {
    GENERATORS.with(|g| g.borrow_mut().extend_from_slice(&perm[..n as usize]));
}

fn error(message: impl std::fmt::Display) -> JsError {
    JsError::new(&message.to_string())
}

/// A non-negative integer below `bound`.
fn index(value: &JsValue, bound: usize, what: &str) -> Result<usize, JsError> {
    let number = value
        .as_f64()
        .filter(|x| x.fract() == 0.0 && *x >= 0.0)
        .ok_or_else(|| error(format!("{what} must be a non-negative integer")))?;
    if number >= bound as f64 {
        return Err(error(format!("{what} {number} is not below {bound}")));
    }
    Ok(number as usize)
}

/// A number of vertices. Vertices are `u32`s, so more cannot be numbered.
fn order(value: &JsValue) -> Result<usize, JsError> {
    index(value, u32::MAX as usize, "the number of vertices")
}

/// Adjacency matrices of one graph alive at a time when it is canonized
/// densely: the input, the manager's working copy and the canonical graph.
const DENSE_MATRICES: u64 = 3;

/// Bytes per vertex that canonizing on the sparse backend allocates besides
/// the edges, estimated from the memory growth of the wasm module on random
/// graphs with 200,000 vertices (about 190). The edges are not counted, so a
/// graph with tens of millions of them can still run out of memory.
const SPARSE_BYTES_PER_VERTEX: u64 = 192;

/// Fails if `bytes` cannot be allocated for a graph on `n` vertices. A failed
/// allocation inside the crate would trap and leave the module unusable.
fn check_memory(n: usize, bytes: Option<u64>) -> Result<(), JsError> {
    let mut probe = Vec::<u8>::new();
    let fits = bytes
        .and_then(|bytes| usize::try_from(bytes).ok())
        .is_some_and(|bytes| probe.try_reserve_exact(bytes).is_ok());
    // Keeps the compiler from removing the unused allocation.
    std::hint::black_box(&probe);
    if fits {
        Ok(())
    } else {
        Err(error(format!(
            "a graph on {n} vertices does not fit in WebAssembly memory"
        )))
    }
}

fn check_dense_memory(n: usize) -> Result<(), JsError> {
    let row = (words_needed(n) * size_of::<usize>()) as u64;
    check_memory(n, (n as u64 * DENSE_MATRICES).checked_mul(row))
}

/// `layers` is the number of copies of the vertices that are searched.
fn check_sparse_memory(n: usize, layers: u32) -> Result<(), JsError> {
    check_memory(
        n,
        (n as u64 * SPARSE_BYTES_PER_VERTEX).checked_mul(u64::from(layers)),
    )
}

/// Numbers from an array or a `Uint32Array`.
fn numbers(value: &JsValue, what: &str) -> Result<Vec<JsValue>, JsError> {
    if let Some(typed) = value.dyn_ref::<Uint32Array>() {
        return Ok(typed.to_vec().into_iter().map(JsValue::from).collect());
    }
    if !Array::is_array(value) {
        return Err(error(format!("{what} must be an array or a Uint32Array")));
    }
    let mut out = Vec::new();
    for item in Array::from(value).iter() {
        if Array::is_array(&item) {
            let pair = Array::from(&item);
            if pair.length() != 2 {
                return Err(error(format!("each pair in {what} must have two entries")));
            }
            out.push(pair.get(0));
            out.push(pair.get(1));
        } else {
            out.push(item);
        }
    }
    Ok(out)
}

fn read_edges(n: usize, edges: &JsValue) -> Result<Vec<(usize, usize)>, JsError> {
    let flat = numbers(edges, "edges")?;
    if flat.len() % 2 != 0 {
        return Err(error("a flat edge list needs an even number of entries"));
    }
    flat.chunks(2)
        .map(|pair| Ok((index(&pair[0], n, "vertex")?, index(&pair[1], n, "vertex")?)))
        .collect()
}

fn flatten(edges: &[(usize, usize)]) -> Vec<u32> {
    edges
        .iter()
        .flat_map(|&(u, v)| [u as u32, v as u32])
        .collect()
}

fn option(options: &JsValue, key: &str) -> Result<JsValue, JsError> {
    if options.is_undefined() || options.is_null() {
        return Ok(JsValue::UNDEFINED);
    }
    if !options.is_object() {
        return Err(error("options must be an object"));
    }
    Reflect::get(options, &JsValue::from_str(key)).map_err(|_| error("cannot read options"))
}

fn flag(options: &JsValue, key: &str) -> Result<bool, JsError> {
    let value = option(options, key)?;
    if value.is_undefined() {
        return Ok(false);
    }
    value
        .as_bool()
        .ok_or_else(|| error(format!("{key} must be true or false")))
}

fn count(options: &JsValue, key: &str) -> Result<Option<usize>, JsError> {
    let value = option(options, key)?;
    if value.is_undefined() {
        return Ok(None);
    }
    index(&value, usize::MAX, key).map(Some)
}

#[derive(Clone, Copy, PartialEq)]
enum Backend {
    Auto,
    Dense,
    Sparse,
}

struct Options {
    directed: bool,
    colors: Option<Vec<u32>>,
    backend: Backend,
    edge_colors: Option<Vec<u32>>,
    multigraph: bool,
}

/// Non-negative integers from an array or a `Uint32Array`.
fn integers(value: &JsValue, what: &str) -> Result<Vec<u32>, JsError> {
    numbers(value, what)?
        .iter()
        .map(|c| index(c, u32::MAX as usize, what).map(|c| c as u32))
        .collect()
}

fn canonize_options(n: usize, options: &JsValue) -> Result<Options, JsError> {
    let colors = option(options, "colors")?;
    let colors = if colors.is_undefined() || colors.is_null() {
        None
    } else {
        let colors = numbers(&colors, "colors")?
            .iter()
            .map(|c| index(c, u32::MAX as usize, "colour").map(|c| c as u32))
            .collect::<Result<Vec<_>, _>>()?;
        if colors.len() != n {
            return Err(error(format!(
                "colors has {} entries for {n} vertices",
                colors.len()
            )));
        }
        Some(colors)
    };
    let backend = match option(options, "backend")?.as_string().as_deref() {
        None | Some("auto") => Backend::Auto,
        Some("dense") => Backend::Dense,
        Some("sparse") => Backend::Sparse,
        Some(other) => {
            return Err(error(format!(
                "backend must be \"auto\", \"dense\" or \"sparse\", not {other:?}"
            )));
        }
    };
    let edge_colors = option(options, "edgeColors")?;
    let edge_colors = if edge_colors.is_undefined() || edge_colors.is_null() {
        None
    } else {
        Some(integers(&edge_colors, "edge colour")?)
    };
    let multigraph = flag(options, "multigraph")?;
    if multigraph && edge_colors.is_some() {
        return Err(error("multigraph and edgeColors cannot be combined"));
    }
    Ok(Options {
        directed: flag(options, "directed")?,
        colors,
        backend,
        edge_colors,
        multigraph,
    })
}

/// Smallest order for which `"auto"` considers the sparse backend.
const AUTO_SPARSE_MIN_ORDER: usize = 64;

/// `"auto"`: the sparse backend when the average degree is below 0.6 √n, the
/// rule the Python package uses.
fn prefers_sparse(n: usize, slots: usize, directed: bool) -> bool {
    let degree_sum = (slots as u128) * if directed { 2 } else { 1 };
    let n = n as u128;
    n >= AUTO_SPARSE_MIN_ORDER as u128 && 25 * degree_sum * degree_sum < 9 * n * n * n
}

/// The canonical form of a graph, with its automorphism group.
#[wasm_bindgen]
pub struct CanonResult {
    labeling: Vec<u32>,
    orbits: Vec<u32>,
    canonical_edges: Vec<u32>,
    canonical_colors: Option<Vec<u32>>,
    canonical_edge_colors: Option<Vec<u32>>,
    generators: Vec<u32>,
    order_factors: Vec<u64>,
    n: usize,
    directed: bool,
    backend: &'static str,
}

#[wasm_bindgen]
impl CanonResult {
    /// Vertices in canonical order: `labeling[i]` is the vertex at position `i`.
    #[wasm_bindgen(getter)]
    pub fn labeling(&self) -> Vec<u32> {
        self.labeling.clone()
    }

    /// `positions[v]` is the canonical position of vertex `v`.
    #[wasm_bindgen(getter)]
    pub fn positions(&self) -> Vec<u32> {
        let mut positions = vec![0; self.n];
        for (position, &vertex) in self.labeling.iter().enumerate() {
            positions[vertex as usize] = position as u32;
        }
        positions
    }

    /// For each vertex, the smallest vertex of its orbit.
    #[wasm_bindgen(getter)]
    pub fn orbits(&self) -> Vec<u32> {
        self.orbits.clone()
    }

    #[wasm_bindgen(getter, js_name = numOrbits)]
    pub fn num_orbits(&self) -> usize {
        let mut representatives = self.orbits.clone();
        representatives.sort_unstable();
        representatives.dedup();
        representatives.len()
    }

    /// Edges of the canonical graph, flat as `[u0, v0, u1, v1, ...]`. An
    /// undirected edge appears in both orientations, a loop once.
    #[wasm_bindgen(getter, js_name = canonicalEdges)]
    pub fn canonical_edges(&self) -> Vec<u32> {
        self.canonical_edges.clone()
    }

    /// The colour of each edge of `canonicalEdges`, for a graph with edge
    /// colours or parallel edges; `undefined` otherwise.
    #[wasm_bindgen(getter, js_name = canonicalEdgeColors)]
    pub fn canonical_edge_colors(&self) -> Option<Vec<u32>> {
        self.canonical_edge_colors.clone()
    }

    /// Generators of the automorphism group, each mapping vertex `v` to `g[v]`.
    #[wasm_bindgen(getter)]
    pub fn generators(&self) -> Array {
        self.generators
            .chunks(self.n.max(1))
            .filter(|_| self.n > 0)
            .map(|g| JsValue::from(Uint32Array::from(g)))
            .collect()
    }

    /// Exact order of the automorphism group.
    #[wasm_bindgen(getter, js_name = groupOrder)]
    pub fn group_order(&self) -> Result<BigInt, JsError> {
        BigInt::new(&JsValue::from_str(&decimal_product(&self.order_factors)))
            .map_err(|_| error("cannot build the group order"))
    }

    /// `"dense"` or `"sparse"`. Graphs with edge colours or parallel edges
    /// report `"sparse"`.
    #[wasm_bindgen(getter)]
    pub fn backend(&self) -> String {
        self.backend.to_string()
    }

    /// A string that is equal for two graphs exactly when they are isomorphic,
    /// colours included, given the same options.
    #[wasm_bindgen(getter, js_name = canonicalKey)]
    pub fn canonical_key(&self) -> String {
        let join = |values: &[u32]| {
            values
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(",")
        };
        let kind = match (&self.canonical_edge_colors, self.backend) {
            (Some(_), _) => 'c',
            (None, "sparse") => 's',
            (None, _) => 'd',
        };
        // With edge colours, the key holds each undirected edge once.
        let once = self.canonical_edge_colors.is_some() && !self.directed;
        let kept = |edge: &[u32]| !once || edge[0] <= edge[1];
        let edges: Vec<u32> = self
            .canonical_edges
            .chunks_exact(2)
            .filter(|edge| kept(edge))
            .flatten()
            .copied()
            .collect();
        let edge_colors: Option<Vec<u32>> = self.canonical_edge_colors.as_ref().map(|colors| {
            self.canonical_edges
                .chunks_exact(2)
                .zip(colors)
                .filter(|(edge, _)| kept(edge))
                .map(|(_, &color)| color)
                .collect()
        });
        format!(
            "{kind}{}:{}:{}:{}:{}",
            if self.directed { 'a' } else { 'e' },
            self.n,
            join(&edges),
            self.canonical_colors
                .as_deref()
                .map(join)
                .unwrap_or_default(),
            edge_colors.as_deref().map(join).unwrap_or_default()
        )
    }
}

/// A product of factors, written in decimal.
fn decimal_product(factors: &[u64]) -> String {
    const BASE: u128 = 1_000_000_000;
    let mut limbs: Vec<u128> = vec![1];
    for &factor in factors {
        let mut carry = 0u128;
        for limb in &mut limbs {
            let value = *limb * factor as u128 + carry;
            *limb = value % BASE;
            carry = value / BASE;
        }
        while carry > 0 {
            limbs.push(carry % BASE);
            carry /= BASE;
        }
    }
    let mut out = limbs.last().map(u128::to_string).unwrap_or_default();
    for limb in limbs.iter().rev().skip(1) {
        out.push_str(&format!("{limb:09}"));
    }
    out
}

fn canonize_graph(
    n: usize,
    edges: &[(usize, usize)],
    options: Options,
) -> Result<CanonResult, JsError> {
    let Options {
        directed,
        colors,
        backend,
        edge_colors,
        multigraph,
    } = options;
    // Edge colours take one layer per bit of their number, at most the
    // number of edges.
    let layers = if multigraph || edge_colors.is_some() {
        (usize::BITS - edges.len().leading_zeros()).max(1)
    } else {
        1
    };
    check_sparse_memory(n, layers)?;
    if multigraph {
        // Each pair once, coloured by how often it is listed.
        let mut pairs: Vec<(usize, usize)> = edges
            .iter()
            .map(|&(u, v)| if directed || u <= v { (u, v) } else { (v, u) })
            .collect();
        pairs.sort_unstable();
        let mut counts: Vec<(usize, usize, u32)> = Vec::new();
        for (u, v) in pairs {
            match counts.last_mut() {
                Some((a, b, count)) if (*a, *b) == (u, v) => *count += 1,
                _ => counts.push((u, v, 1)),
            }
        }
        return Ok(canonize_edge_colored(n, &counts, directed, colors));
    }
    if let Some(edge_colors) = edge_colors {
        if edge_colors.len() != edges.len() {
            return Err(error(format!(
                "edgeColors has {} entries for {} edges",
                edge_colors.len(),
                edges.len()
            )));
        }
        let triples: Vec<_> = edges
            .iter()
            .zip(edge_colors)
            .map(|(&(u, v), c)| (u, v, c))
            .collect();
        return Ok(canonize_edge_colored(n, &triples, directed, colors));
    }
    if backend != Backend::Dense && (backend == Backend::Sparse || n >= AUTO_SPARSE_MIN_ORDER) {
        let graph = if directed {
            SparseGraph::from_arcs(n, edges)
        } else {
            SparseGraph::from_edges(n, edges)
        };
        if backend == Backend::Sparse || prefers_sparse(n, graph.number_of_directed_edges, directed)
        {
            return Ok(canonize_sparse(&graph, directed, colors));
        }
    }
    check_dense_memory(n)?;
    Ok(canonize_dense(n, edges, directed, colors))
}

/// A graph with coloured edges, by nauty's layering method.
fn canonize_edge_colored(
    n: usize,
    edges: &[(usize, usize, u32)],
    directed: bool,
    colors: Option<Vec<u32>>,
) -> CanonResult {
    let mut graph = if directed {
        EdgeColoredGraph::new_directed(n)
    } else {
        EdgeColoredGraph::new(n)
    };
    for &(u, v, color) in edges {
        graph.add_edge(u, v, color);
    }
    if let Some(colors) = colors {
        graph.set_vertex_colors(colors);
    }
    let EdgeColoredAutomorphisms {
        canonical,
        generators,
        orbits,
        group_order_factors,
    } = EdgeColoredCanonizer::new().canonize_with_automorphisms(&graph);
    let mut colored_edges: Vec<([u32; 2], u32)> = Vec::new();
    for (u, v, color) in canonical.form.edges() {
        let (u, v) = (u as u32, v as u32);
        colored_edges.push(([u, v], color));
        // The form lists an undirected edge once.
        if !directed && u != v {
            colored_edges.push(([v, u], color));
        }
    }
    colored_edges.sort_unstable();
    let (canonical_edges, canonical_edge_colors): (Vec<_>, Vec<_>) =
        colored_edges.into_iter().unzip();
    CanonResult {
        orbits,
        canonical_colors: canonical.form.vertex_colors().map(<[u32]>::to_vec),
        canonical_edges: canonical_edges.concat(),
        canonical_edge_colors: Some(canonical_edge_colors),
        labeling: canonical.labeling,
        generators: generators.concat(),
        order_factors: group_order_factors.into_iter().map(u64::from).collect(),
        n,
        directed,
        backend: "sparse",
    }
}

fn canonize_sparse(graph: &SparseGraph, directed: bool, colors: Option<Vec<u32>>) -> CanonResult {
    let n = graph.number_of_vertices as usize;
    let mut manager = SparseCanonautManager::new(n).with_canonization();
    if directed {
        manager = manager.with_digraph();
    }
    GENERATORS.with(|g| g.borrow_mut().clear());
    manager = manager.with_automorphism_callback(capture_generator);
    match &colors {
        Some(colors) => manager.canonize_graph_with_colors(graph, colors),
        None => manager.canonize_graph(graph),
    }
    let labeling = manager.labeling()[..n].to_vec();
    let canonical = manager.canonical_graph();
    let canonical_edges = (0..n)
        .flat_map(|u| {
            canonical
                .neighbors(u)
                .iter()
                .flat_map(move |&v| [u as u32, v])
        })
        .collect();
    CanonResult {
        canonical_colors: colors.map(|c| labeling.iter().map(|&v| c[v as usize]).collect()),
        labeling,
        orbits: manager.orbits()[..n].to_vec(),
        canonical_edges,
        canonical_edge_colors: None,
        generators: GENERATORS.with(|g| g.take()),
        order_factors: manager
            .group_order_factors()
            .iter()
            .map(|&f| u64::from(f))
            .collect(),
        n,
        directed,
        backend: "sparse",
    }
}

fn canonize_dense(
    n: usize,
    edges: &[(usize, usize)],
    directed: bool,
    colors: Option<Vec<u32>>,
) -> CanonResult {
    let m = words_needed(n);
    let mut adjacency = vec![0usize; n * m];
    for &(u, v) in edges {
        adjacency[u * m..(u + 1) * m].set_bit(v);
        if !directed {
            adjacency[v * m..(v + 1) * m].set_bit(u);
        }
    }
    let mut manager = CanonautManager::new(n).with_canonization();
    // A loop needs the full automorphism check even on a symmetric matrix.
    if directed || edges.iter().any(|&(u, v)| u == v) {
        manager = manager.with_digraph();
    }
    GENERATORS.with(|g| g.borrow_mut().clear());
    manager = manager.with_automorphism_callback(capture_generator);
    match &colors {
        Some(colors) => manager.canonize_with_colors(&adjacency, colors),
        None => manager.canonize(&adjacency),
    }
    let labeling = manager.labeling()[..n].to_vec();
    let mut canonical_edges = Vec::new();
    for v in 0..n {
        let row = &manager.canonical_graph[v * m..(v + 1) * m];
        let mut w = 0;
        while let Some(next) = row.next_set_bit(w) {
            canonical_edges.extend([v as u32, next as u32]);
            w = next + 1;
        }
    }
    CanonResult {
        canonical_colors: colors.map(|c| labeling.iter().map(|&v| c[v as usize]).collect()),
        labeling,
        orbits: manager.orbits()[..n].to_vec(),
        canonical_edges,
        canonical_edge_colors: None,
        generators: GENERATORS.with(|g| g.take()),
        order_factors: manager
            .group_order_factors()
            .iter()
            .map(|&f| u64::from(f))
            .collect(),
        n,
        directed,
        backend: "dense",
    }
}

/// The canonical form and automorphism group of a graph on vertices
/// `0..n`.
#[wasm_bindgen]
pub fn canonize(
    #[wasm_bindgen(unchecked_param_type = "number")] n: JsValue,
    #[wasm_bindgen(unchecked_param_type = "Edges")] edges: JsValue,
    #[wasm_bindgen(unchecked_optional_param_type = "CanonizeOptions")] options: Option<Object>,
) -> Result<CanonResult, JsError> {
    let options = JsValue::from(options);
    let n = order(&n)?;
    let edges = read_edges(n, &edges)?;
    let options = canonize_options(n, &options)?;
    canonize_graph(n, &edges, options)
}

/// Whether two graphs are isomorphic. `options` applies to both, except
/// vertex and edge colours, which belong to one graph: compare
/// `canonicalKey`s instead.
#[wasm_bindgen(js_name = areIsomorphic)]
pub fn are_isomorphic(
    #[wasm_bindgen(unchecked_param_type = "number")] n1: JsValue,
    #[wasm_bindgen(unchecked_param_type = "Edges")] edges1: JsValue,
    #[wasm_bindgen(unchecked_param_type = "number")] n2: JsValue,
    #[wasm_bindgen(unchecked_param_type = "Edges")] edges2: JsValue,
    #[wasm_bindgen(unchecked_optional_param_type = "CanonizeOptions")] options: Option<Object>,
) -> Result<bool, JsError> {
    let options = JsValue::from(options);
    if !option(&options, "colors")?.is_undefined()
        || !option(&options, "edgeColors")?.is_undefined()
    {
        return Err(error(
            "areIsomorphic takes no colours; compare canonicalKey instead",
        ));
    }
    let (n1, n2) = (order(&n1)?, order(&n2)?);
    let edges1 = read_edges(n1, &edges1)?;
    let edges2 = read_edges(n2, &edges2)?;
    if n1 != n2 {
        return Ok(false);
    }
    let a = canonize_graph(n1, &edges1, canonize_options(n1, &options)?)?;
    let b = canonize_graph(n2, &edges2, canonize_options(n2, &options)?)?;
    Ok(a.canonical_key() == b.canonical_key())
}

/// Exact order of the automorphism group of a graph.
#[wasm_bindgen(js_name = automorphismGroupOrder)]
pub fn automorphism_group_order(
    #[wasm_bindgen(unchecked_param_type = "number")] n: JsValue,
    #[wasm_bindgen(unchecked_param_type = "Edges")] edges: JsValue,
    #[wasm_bindgen(unchecked_optional_param_type = "CanonizeOptions")] options: Option<Object>,
) -> Result<BigInt, JsError> {
    canonize(n, edges, options)?.group_order()
}

/// Graphs from graph6, sparse6 or digraph6 text, one record per line; blank
/// lines are skipped. A sparse6 record on more than 2^20 vertices is an error
/// unless its edge list has at least that many bits, so that a short record
/// cannot exhaust the memory.
#[wasm_bindgen(js_name = parseGraphs, unchecked_return_type = "ParsedGraph[]")]
pub fn parse_graphs(text: &str) -> Result<Array, JsError> {
    let out = Array::new();
    for (line_index, line) in text.lines().enumerate() {
        let line = line.trim_end();
        if line.is_empty() {
            continue;
        }
        let record = graph6::parse_record_limited(line.as_bytes(), graph6::UNTRUSTED_ORDER_LIMIT)
            .map_err(|e| error(format!("line {}: {e}", line_index + 1)))?;
        let (n, edges, directed, format) = match record {
            Record::Graph6(graph) => {
                let n = graph.number_of_vertices();
                let edges = (0..n)
                    .flat_map(|v| (v + 1..n).map(move |w| (v, w)))
                    .filter(|&(v, w)| graph.has_edge(v, w))
                    .collect::<Vec<_>>();
                (n, edges, false, "graph6")
            }
            Record::Digraph6(graph) => {
                let n = graph.number_of_vertices();
                let arcs = (0..n)
                    .flat_map(|v| (0..n).map(move |w| (v, w)))
                    .filter(|&(v, w)| graph.has_edge(v, w))
                    .collect::<Vec<_>>();
                (n, arcs, true, "digraph6")
            }
            Record::Sparse6(graph) => {
                let n = graph.number_of_vertices as usize;
                let edges = (0..n)
                    .flat_map(|v| graph.neighbors(v).iter().map(move |&w| (v, w as usize)))
                    .filter(|&(v, w)| v <= w)
                    .collect::<Vec<_>>();
                (n, edges, false, "sparse6")
            }
            _ => {
                return Err(error(format!(
                    "line {}: unsupported record",
                    line_index + 1
                )));
            }
        };
        let graph = Object::new();
        let set = |key: &str, value: JsValue| Reflect::set(&graph, &JsValue::from_str(key), &value);
        set("n", JsValue::from(n as u32)).map_err(|_| error("cannot build a graph"))?;
        set(
            "edges",
            Uint32Array::from(flatten(&edges).as_slice()).into(),
        )
        .map_err(|_| error("cannot build a graph"))?;
        set("directed", JsValue::from(directed)).map_err(|_| error("cannot build a graph"))?;
        set("format", JsValue::from_str(format)).map_err(|_| error("cannot build a graph"))?;
        out.push(&graph);
    }
    Ok(out)
}

fn record_text(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes)
        .expect("graph6 records are ASCII")
        .trim_end()
        .to_string()
}

/// One graph6 record (no newline) for a simple undirected graph.
#[wasm_bindgen(js_name = toGraph6)]
pub fn to_graph6(
    #[wasm_bindgen(unchecked_param_type = "number")] n: JsValue,
    #[wasm_bindgen(unchecked_param_type = "Edges")] edges: JsValue,
) -> Result<String, JsError> {
    let n = order(&n)?;
    let edges = read_edges(n, &edges)?;
    check_dense_memory(n)?;
    if edges.iter().any(|&(u, v)| u == v) {
        return Err(error("graph6 cannot encode loops; use toSparse6"));
    }
    let mut graph = DenseGraph::new(n);
    for &(u, v) in &edges {
        graph.add_edge(u, v);
    }
    let mut out = Vec::new();
    graph6::write_graph6(&graph, &mut out).map_err(error)?;
    Ok(record_text(out))
}

/// One sparse6 record (no newline) for an undirected graph, loops allowed.
#[wasm_bindgen(js_name = toSparse6)]
pub fn to_sparse6(
    #[wasm_bindgen(unchecked_param_type = "number")] n: JsValue,
    #[wasm_bindgen(unchecked_param_type = "Edges")] edges: JsValue,
) -> Result<String, JsError> {
    let n = order(&n)?;
    let edges = read_edges(n, &edges)?;
    check_sparse_memory(n, 1)?;
    let mut out = Vec::new();
    graph6::write_sparse6(&SparseGraph::from_edges(n, &edges), &mut out).map_err(error)?;
    Ok(record_text(out))
}

/// One digraph6 record (no newline); each edge is an arc from `u` to `v`.
#[wasm_bindgen(js_name = toDigraph6)]
pub fn to_digraph6(
    #[wasm_bindgen(unchecked_param_type = "number")] n: JsValue,
    #[wasm_bindgen(unchecked_param_type = "Edges")] arcs: JsValue,
) -> Result<String, JsError> {
    let n = order(&n)?;
    let arcs = read_edges(n, &arcs)?;
    check_dense_memory(n)?;
    let mut graph = DenseGraph::new_directed(n);
    for &(u, v) in &arcs {
        graph.add_arc(u, v);
    }
    let mut out = Vec::new();
    graph6::write_digraph6(&graph, &mut out).map_err(error)?;
    Ok(record_text(out))
}

fn enumerator(n: usize, options: &JsValue) -> Result<GraphEnumerator, JsError> {
    let mut settings = EnumerateOptions::new(n);
    settings.connected = flag(options, "connected")?;
    settings.min_edges = count(options, "minEdges")?.unwrap_or(0);
    settings.max_edges = count(options, "maxEdges")?;
    settings.min_degree = count(options, "minDegree")?.unwrap_or(0);
    settings.max_degree = count(options, "maxDegree")?;
    settings.triangle_free = flag(options, "triangleFree")?;
    settings.square_free = flag(options, "squareFree")?;
    settings.bipartite = flag(options, "bipartite")?;
    GraphEnumerator::new(settings).map_err(error)
}

/// How many graphs on `n` vertices there are, up to isomorphism, within the
/// bounds of `options`.
#[wasm_bindgen(js_name = countGraphs)]
pub fn count_graphs(
    #[wasm_bindgen(unchecked_param_type = "number")] n: JsValue,
    #[wasm_bindgen(unchecked_optional_param_type = "EnumerateOptions")] options: Option<Object>,
) -> Result<BigInt, JsError> {
    let options = JsValue::from(options);
    let stats = enumerator(order(&n)?, &options)?.count().map_err(error)?;
    Ok(BigInt::from(stats.graphs))
}

/// One graph6 record for each graph on `n` vertices up to isomorphism, within
/// the bounds of `options`, at most `options.limit` of them.
#[wasm_bindgen(js_name = enumerateGraphs, unchecked_return_type = "string[]")]
pub fn enumerate_graphs(
    #[wasm_bindgen(unchecked_param_type = "number")] n: JsValue,
    #[wasm_bindgen(unchecked_optional_param_type = "EnumerateOptions")] options: Option<Object>,
) -> Result<Array, JsError> {
    let options = JsValue::from(options);
    let limit = count(&options, "limit")?.unwrap_or(usize::MAX);
    let out = Array::new();
    if limit == 0 {
        return Ok(out);
    }
    let mut failed = None;
    enumerator(order(&n)?, &options)?
        .generate(|graph| {
            let mut record = Vec::new();
            if let Err(e) = graph.write_graph6(&mut record) {
                failed = Some(e);
                return ControlFlow::Break(());
            }
            out.push(&JsValue::from_str(&record_text(record)));
            if out.length() as usize >= limit {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        })
        .map_err(error)?;
    if let Some(e) = failed {
        return Err(error(e));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::decimal_product;

    #[test]
    fn decimal_products() {
        assert_eq!(decimal_product(&[]), "1");
        assert_eq!(decimal_product(&[12]), "12");
        let factorial_30: Vec<u64> = (1..=30).collect();
        assert_eq!(
            decimal_product(&factorial_30),
            "265252859812191058636308480000000"
        );
    }
}
