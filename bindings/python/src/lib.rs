use std::cell::RefCell;

use std::ops::ControlFlow;
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};

use canonaut::{
    edge_colored::{EdgeColoredCanonizer, EdgeColoredGraph},
    enumerate::{EnumerateOptions, GraphEnumerator},
    graph6::{parse_graph6, write_graph6},
    group::PermutationGroup,
    structs::{BitSetOpsMSB0, CanonautManager, DenseGraph},
    utilities::words_needed,
};
use pyo3::exceptions::{PyRuntimeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::PyBytes;

// ---------------------------------------------------------------------------
// Thread-local generator accumulator
// ---------------------------------------------------------------------------

thread_local! {
    static GENERATORS: RefCell<Vec<Vec<u32>>> = const { RefCell::new(Vec::new()) };
}

fn capture_generator(
    _gen_num: u32,
    perm: &[u32],
    _orbits: &[u32],
    _num_orbits: u32,
    _orbit_rep: u32,
    n: u32,
) {
    GENERATORS.with(|g| g.borrow_mut().push(perm[..n as usize].to_vec()));
}

// ---------------------------------------------------------------------------
// Internal helpers
// ---------------------------------------------------------------------------

fn build_adjacency(n: usize, edges: &[(usize, usize)], directed: bool) -> PyResult<Vec<usize>> {
    if let Some(&(u, v)) = edges.iter().find(|&&(u, v)| u >= n || v >= n) {
        return Err(PyValueError::new_err(format!(
            "edge ({u}, {v}) has a vertex outside 0..{n}"
        )));
    }
    let m = words_needed(n);
    let mut adj = vec![0usize; n * m];
    for &(u, v) in edges {
        adj[u * m..(u + 1) * m].set_bit(v);
        if !directed {
            adj[v * m..(v + 1) * m].set_bit(u);
        }
    }
    Ok(adj)
}

fn edges_from_bitmatrix(adj: &[usize], n: usize, m: usize) -> Vec<(usize, usize)> {
    let mut edges = Vec::new();
    for v in 0..n {
        let row = &adj[v * m..(v + 1) * m];
        let mut w = 0;
        while let Some(next) = row.next_set_bit(w) {
            edges.push((v, next));
            w = next + 1;
        }
    }
    edges
}

// ---------------------------------------------------------------------------
// Python-facing result type
// ---------------------------------------------------------------------------

#[pyclass]
struct CanonResult {
    #[pyo3(get)]
    /// Canonical labeling: labeling[i] = original vertex at canonical position i.
    labeling: Vec<u32>,
    #[pyo3(get)]
    /// Orbit representative for each vertex: orbits[i] = orbit id of vertex i.
    orbits: Vec<u32>,
    #[pyo3(get)]
    /// Edges of the canonical graph as sorted (u, v) pairs.
    canonical_edges: Vec<(usize, usize)>,
    #[pyo3(get)]
    /// |Aut(G)| ≈ group_size1 × 10^group_size2.
    group_size1: f64,
    #[pyo3(get)]
    group_size2: u32,
    #[pyo3(get)]
    num_generators: u32,
    #[pyo3(get)]
    num_orbits: u32,
    #[pyo3(get)]
    /// Automorphism generator permutations (non-empty only when generators=True).
    generators: Vec<Vec<u32>>,
    // Private: raw canonical bitmatrix words for canonical_bytes().
    canonical_words: Vec<usize>,
    n: usize,
    m: usize,
    directed: bool,
    canonical_colors: Option<Vec<u32>>,
    #[pyo3(get)]
    /// Colour of each canonical edge, aligned with canonical_edges (only for
    /// edge-coloured graphs).
    canonical_edge_colors: Option<Vec<u32>>,
}

#[pymethods]
impl CanonResult {
    fn __repr__(&self) -> String {
        format!(
            "CanonResult(n={}, num_orbits={}, |Aut|≈{:.4}e{}, generators={})",
            self.n,
            self.num_orbits,
            self.group_size1,
            self.group_size2,
            self.generators.len(),
        )
    }

    /// Return a versioned key containing graph order, directedness, adjacency,
    /// and fixed vertex-color labels in canonical order (big-endian integers).
    ///
    /// Suitable as a hashable canonical key:
    /// ``canon_a.canonical_bytes() == canon_b.canonical_bytes()``
    /// iff the two graphs are isomorphic.
    fn canonical_bytes<'py>(&self, py: Python<'py>) -> Bound<'py, PyBytes> {
        if let Some(edge_colors) = &self.canonical_edge_colors {
            // Edge-coloured keys have their own prefix, so they never equal
            // keys of plain graphs and plain keys stay as they were.
            let mut buf = Vec::with_capacity(22 + edge_colors.len() * 20 + self.n * 4);
            buf.extend_from_slice(b"CNE\x01");
            buf.extend_from_slice(&(self.n as u64).to_be_bytes());
            buf.push(u8::from(self.directed));
            buf.push(u8::from(self.canonical_colors.is_some()));
            buf.extend_from_slice(&(edge_colors.len() as u64).to_be_bytes());
            for (&(u, v), color) in self.canonical_edges.iter().zip(edge_colors) {
                buf.extend_from_slice(&(u as u64).to_be_bytes());
                buf.extend_from_slice(&(v as u64).to_be_bytes());
                buf.extend_from_slice(&color.to_be_bytes());
            }
            for color in self.canonical_colors.iter().flatten() {
                buf.extend_from_slice(&color.to_be_bytes());
            }
            return PyBytes::new(py, &buf);
        }
        let color_bytes = self.canonical_colors.as_ref().map_or(0, |c| c.len() * 4);
        let mut buf: Vec<u8> = Vec::with_capacity(14 + self.n * self.m * 8 + color_bytes);
        buf.extend_from_slice(b"CNA\x01");
        buf.extend_from_slice(&(self.n as u64).to_be_bytes());
        buf.push(u8::from(self.directed));
        buf.push(u8::from(self.canonical_colors.is_some()));
        for &w in &self.canonical_words[..self.n * self.m] {
            buf.extend_from_slice(&(w as u64).to_be_bytes());
        }
        if let Some(colors) = &self.canonical_colors {
            for color in colors {
                buf.extend_from_slice(&color.to_be_bytes());
            }
        }
        PyBytes::new(py, &buf)
    }
}

// ---------------------------------------------------------------------------
// Exported functions
// ---------------------------------------------------------------------------

/// Compute the canonical form of a graph.
///
/// Parameters
/// ----------
/// n : int
///     Number of vertices (vertices are 0-indexed).
/// edges : list[tuple[int, int]]
///     Edge list.  For undirected graphs each edge should appear once.
/// directed : bool, optional
///     Treat the graph as directed.  Default ``False``.
/// generators : bool, optional
///     Collect automorphism generator permutations.  Slightly slower.
///     Default ``False``.
/// colors : list[int], optional
///     One color per vertex (length must equal ``n``). Vertices with different
///     colors are never mapped onto each other by any automorphism, and the
///     canonical form respects the coloring. Colors need not be contiguous or
///     sorted. Values are fixed labels across graphs. Default: uncolored.
///
/// Returns
/// -------
/// CanonResult
///
/// Examples
/// --------
/// >>> import canonaut
/// >>> r = canonaut.raw.canonize(6, [(0,1),(1,2),(2,3),(3,4),(4,5),(5,0)])
/// >>> r.num_orbits
/// 1
#[pyfunction]
#[pyo3(signature = (n, edges, *, directed=false, generators=false, colors=None))]
fn canonize(
    n: usize,
    edges: Vec<(usize, usize)>,
    directed: bool,
    generators: bool,
    colors: Option<Vec<u32>>,
) -> PyResult<CanonResult> {
    canonize_one(n, &edges, directed, generators, colors)
}

/// The body of `canonize`; needs no GIL, so `canonize_many` can run it on
/// worker threads.
fn canonize_one(
    n: usize,
    edges: &[(usize, usize)],
    directed: bool,
    generators: bool,
    colors: Option<Vec<u32>>,
) -> PyResult<CanonResult> {
    if let Some(colors) = colors.as_ref().filter(|colors| colors.len() != n) {
        return Err(PyValueError::new_err(format!(
            "colors has length {} but n={n}",
            colors.len()
        )));
    }
    let adj = build_adjacency(n, edges, directed)?;

    let mut mgr = CanonautManager::new(n).with_canonization();
    // Loops require the full automorphism check even on symmetric adjacency.
    if directed || edges.iter().any(|&(u, v)| u == v) {
        mgr = mgr.with_digraph();
    }
    if generators {
        GENERATORS.with(|g| g.borrow_mut().clear());
        mgr = mgr.with_automorphism_callback(capture_generator);
    }
    match &colors {
        Some(colors) => mgr.canonize_with_colors(&adj, colors),
        None => mgr.canonize(&adj),
    }

    let m = words_needed(n);
    let stats = mgr.statistics();
    let labeling = mgr.labeling()[..n].to_vec();
    let canonical_colors = colors
        .filter(|c| !c.is_empty())
        .map(|c| labeling.iter().map(|&v| c[v as usize]).collect());
    let orbits_vec = mgr.orbits()[..n].to_vec();
    let canonical_words = mgr.canonical_graph[..n * m].to_vec();
    let canonical_edges = edges_from_bitmatrix(&canonical_words, n, m);
    let gens = if generators {
        GENERATORS.with(|g| g.borrow().clone())
    } else {
        Vec::new()
    };

    Ok(CanonResult {
        labeling,
        orbits: orbits_vec,
        canonical_edges,
        group_size1: stats.group_size1,
        group_size2: stats.group_size2,
        num_generators: stats.number_of_generators,
        num_orbits: stats.number_of_orbits,
        generators: gens,
        canonical_words,
        n,
        m,
        directed,
        canonical_colors,
        canonical_edge_colors: None,
    })
}

fn edge_colored_graph(
    n: usize,
    edges: &[(usize, usize, u32)],
    directed: bool,
    colors: Option<Vec<u32>>,
) -> PyResult<EdgeColoredGraph> {
    if u32::try_from(n).is_err() {
        return Err(PyValueError::new_err("too many vertices"));
    }
    let mut graph = if directed {
        EdgeColoredGraph::new_directed(n)
    } else {
        EdgeColoredGraph::new(n)
    };
    for &(u, v, color) in edges {
        if u >= n || v >= n {
            return Err(PyValueError::new_err(format!(
                "edge ({u}, {v}) has a vertex outside 0..{n}"
            )));
        }
        graph.add_edge(u, v, color);
    }
    if let Some(colors) = colors {
        if colors.len() != n {
            return Err(PyValueError::new_err(format!(
                "colors has length {} but n={n}",
                colors.len()
            )));
        }
        graph.set_vertex_colors(colors);
    }
    Ok(graph)
}

/// The smallest vertex of each vertex's orbit under `group`.
fn orbit_representatives(n: usize, group: &PermutationGroup) -> Vec<u32> {
    let mut parent: Vec<u32> = (0..n as u32).collect();
    fn find(parent: &mut [u32], mut v: u32) -> u32 {
        while parent[v as usize] != v {
            parent[v as usize] = parent[parent[v as usize] as usize];
            v = parent[v as usize];
        }
        v
    }
    for generator in group.generators() {
        for (v, &image) in generator.iter().enumerate() {
            let (a, b) = (find(&mut parent, v as u32), find(&mut parent, image));
            parent[a.max(b) as usize] = a.min(b);
        }
    }
    (0..n as u32).map(|v| find(&mut parent, v)).collect()
}

/// Canonical form of a graph whose edges carry colours.
///
/// Uses nauty's layering method: one layer per bit of the number of
/// distinct edge colours, so only the order of colour values matters for
/// the labeling and the values themselves are part of the key.
///
/// Parameters
/// ----------
/// n : int
/// edges : list[tuple[int, int, int]]
///     ``(u, v, colour)`` triples. A pair listed twice keeps the last colour;
///     for undirected graphs ``(u, v)`` and ``(v, u)`` are the same pair.
/// directed, generators, colors
///     As for `canonize`.
///
/// Returns
/// -------
/// CanonResult
///     ``canonical_edge_colors`` holds the colour of each canonical edge.
#[pyfunction]
#[pyo3(signature = (n, edges, *, directed=false, generators=false, colors=None))]
fn canonize_edge_colored(
    n: usize,
    edges: Vec<(usize, usize, u32)>,
    directed: bool,
    generators: bool,
    colors: Option<Vec<u32>>,
) -> PyResult<CanonResult> {
    let graph = edge_colored_graph(n, &edges, directed, colors)?;
    let mut canonizer = EdgeColoredCanonizer::new();
    let canonical = canonizer.canonize(&graph);
    let group = canonizer.automorphism_group(&graph);
    let orbits = orbit_representatives(n, &group);
    let mut num_orbits = 0;
    for (v, &representative) in orbits.iter().enumerate() {
        num_orbits += u32::from(representative as usize == v);
    }
    // |Aut| as mantissa * 10^exponent from the stabilizer chain.
    let log10: f64 = group
        .orbit_lengths()
        .iter()
        .map(|&length| (length as f64).log10())
        .sum();
    let exponent = log10.floor().max(0.0);
    let (canonical_edges, canonical_edge_colors): (Vec<_>, Vec<_>) = canonical
        .form
        .edges()
        .map(|(u, v, color)| ((u, v), color))
        .unzip();
    Ok(CanonResult {
        labeling: canonical.labeling,
        orbits,
        canonical_edges,
        group_size1: 10f64.powf(log10 - exponent),
        group_size2: exponent as u32,
        num_generators: group.generators().len() as u32,
        num_orbits,
        generators: if generators {
            group.generators().to_vec()
        } else {
            Vec::new()
        },
        canonical_words: Vec::new(),
        n,
        m: words_needed(n),
        directed,
        canonical_colors: canonical.form.vertex_colors().map(<[u32]>::to_vec),
        canonical_edge_colors: Some(canonical_edge_colors),
    })
}

/// Exact order of the automorphism group of an edge-coloured graph, or
/// ``None`` above ``2**128 - 1``. Arguments as for `canonize_edge_colored`.
#[pyfunction]
#[pyo3(signature = (n, edges, *, directed=false, colors=None))]
fn automorphism_group_order_edge_colored(
    n: usize,
    edges: Vec<(usize, usize, u32)>,
    directed: bool,
    colors: Option<Vec<u32>>,
) -> PyResult<Option<u128>> {
    let graph = edge_colored_graph(n, &edges, directed, colors)?;
    Ok(EdgeColoredCanonizer::new()
        .automorphism_group(&graph)
        .order())
}

/// Canonize many graphs on several threads, without holding the GIL.
///
/// Parameters
/// ----------
/// graphs : list[tuple[int, list[tuple[int, int]]]]
///     ``(n, edges)`` for each graph.
/// directed, generators : bool, optional
///     As for `canonize`, applied to every graph.
/// threads : int, optional
///     Worker threads; ``None`` or ``0`` uses one per core.
///
/// Returns
/// -------
/// list[CanonResult]
///     In the order of `graphs`, the same as calling `canonize` on each.
#[pyfunction]
#[pyo3(signature = (graphs, *, directed=false, generators=false, threads=None))]
fn canonize_many(
    py: Python<'_>,
    graphs: Vec<(usize, Vec<(usize, usize)>)>,
    directed: bool,
    generators: bool,
    threads: Option<usize>,
) -> PyResult<Vec<CanonResult>> {
    let threads = match threads {
        None | Some(0) => std::thread::available_parallelism().map_or(1, usize::from),
        Some(threads) => threads,
    }
    .min(graphs.len().max(1));
    py.allow_threads(|| {
        let chunk = graphs.len().div_ceil(threads).max(1);
        let results: Vec<Vec<PyResult<CanonResult>>> = std::thread::scope(|scope| {
            let workers: Vec<_> = graphs
                .chunks(chunk)
                .map(|graphs| {
                    scope.spawn(move || {
                        graphs
                            .iter()
                            .map(|(n, edges)| canonize_one(*n, edges, directed, generators, None))
                            .collect()
                    })
                })
                .collect();
            workers
                .into_iter()
                .map(|worker| worker.join().expect("worker thread panicked"))
                .collect()
        });
        results.into_iter().flatten().collect()
    })
}

/// Test whether two graphs are isomorphic.
///
/// Parameters
/// ----------
/// n1, n2 : int
///     Vertex counts of the two graphs.
/// edges1, edges2 : list[tuple[int, int]]
///     Edge lists.
/// directed : bool, optional
///     Treat both graphs as directed.
///
/// Returns
/// -------
/// bool
#[pyfunction]
#[pyo3(signature = (n1, edges1, n2, edges2, *, directed=false))]
fn are_isomorphic(
    n1: usize,
    edges1: Vec<(usize, usize)>,
    n2: usize,
    edges2: Vec<(usize, usize)>,
    directed: bool,
) -> PyResult<bool> {
    if n1 != n2 {
        return Ok(false);
    }
    let n = n1;
    let m = words_needed(n);
    let adj1 = build_adjacency(n, &edges1, directed)?;
    let adj2 = build_adjacency(n, &edges2, directed)?;
    let mut mgr = CanonautManager::new(n).with_canonization();
    if directed || edges1.iter().chain(&edges2).any(|&(u, v)| u == v) {
        mgr = mgr.with_digraph();
    }
    mgr.canonize(&adj1);
    let canon1 = mgr.canonical_graph[..n * m].to_vec();
    mgr.canonize(&adj2);
    Ok(canon1 == mgr.canonical_graph[..n * m])
}

// ---------------------------------------------------------------------------
// Exact automorphism group order
// ---------------------------------------------------------------------------

/// Exact order of the automorphism group.
///
/// Parameters
/// ----------
/// n : int
/// edges : list[tuple[int, int]]
/// directed : bool, optional
/// colors : list[int], optional
///     Only colour-preserving automorphisms are counted.
///
/// Returns
/// -------
/// int or None
///     ``None`` if the order exceeds ``2**128 - 1``; use the estimate
///     ``group_size1 * 10**group_size2`` from `canonize` instead.
#[pyfunction]
#[pyo3(signature = (n, edges, *, directed=false, colors=None))]
fn automorphism_group_order(
    n: usize,
    edges: Vec<(usize, usize)>,
    directed: bool,
    colors: Option<Vec<u32>>,
) -> PyResult<Option<u128>> {
    if let Some(colors) = colors.as_ref().filter(|colors| colors.len() != n) {
        return Err(PyValueError::new_err(format!(
            "colors has length {} but n={n}",
            colors.len()
        )));
    }
    let adj = build_adjacency(n, &edges, directed)?;
    let mut mgr = CanonautManager::new(n);
    if directed || edges.iter().any(|&(u, v)| u == v) {
        mgr = mgr.with_digraph();
    }
    Ok(mgr.automorphism_group(&adj, colors.as_deref()).order())
}

// ---------------------------------------------------------------------------
// graph6
// ---------------------------------------------------------------------------

type OrderAndEdges = (usize, Vec<(usize, usize)>);

fn dense_edges(graph: &DenseGraph) -> Vec<(usize, usize)> {
    let n = graph.number_of_vertices();
    let mut edges = Vec::new();
    for v in 0..n {
        for w in v + 1..n {
            if graph.has_edge(v, w) {
                edges.push((v, w));
            }
        }
    }
    edges
}

/// Parse graph6 records, one per line; blank lines are skipped.
///
/// Returns
/// -------
/// list[tuple[int, list[tuple[int, int]]]]
///     ``(n, edges)`` for each graph, with ``u < v`` in each edge.
#[pyfunction]
fn parse_graph6_lines(data: &[u8]) -> PyResult<Vec<OrderAndEdges>> {
    data.split(|&byte| byte == b'\n')
        .enumerate()
        .filter(|(_, line)| !line.is_empty() && *line != b"\r")
        .map(|(index, line)| {
            let graph = parse_graph6(line).map_err(|error| {
                PyValueError::new_err(format!("graph6 line {}: {error}", index + 1))
            })?;
            Ok((graph.number_of_vertices(), dense_edges(&graph)))
        })
        .collect()
}

/// Encode a simple undirected graph as one graph6 record (with newline).
#[pyfunction]
fn to_graph6<'py>(
    py: Python<'py>,
    n: usize,
    edges: Vec<(usize, usize)>,
) -> PyResult<Bound<'py, PyBytes>> {
    if let Some(&(u, v)) = edges.iter().find(|&&(u, v)| u >= n || v >= n) {
        return Err(PyValueError::new_err(format!(
            "edge ({u}, {v}) has a vertex outside 0..{n}"
        )));
    }
    if edges.iter().any(|&(u, v)| u == v) {
        return Err(PyValueError::new_err("graph6 cannot encode loops"));
    }
    let mut graph = DenseGraph::new(n);
    for &(u, v) in &edges {
        graph.add_edge(u, v);
    }
    let mut out = Vec::new();
    write_graph6(&graph, &mut out).map_err(|error| PyValueError::new_err(error.to_string()))?;
    Ok(PyBytes::new(py, &out))
}

// ---------------------------------------------------------------------------
// Graph enumeration
// ---------------------------------------------------------------------------

enum Item {
    Graph(Vec<usize>),
    Failed(String),
}

/// Iterator over generated graphs. Generation runs on a background thread a
/// bounded number of graphs ahead; dropping the iterator stops it.
#[pyclass]
struct GraphIter {
    // pyclass requires Sync. Threads sharing the iterator take turns on the
    // lock, which is waited for with the GIL released; `None` once finished.
    receiver: Mutex<Option<Receiver<Item>>>,
    graph6: bool,
}

#[pymethods]
impl GraphIter {
    fn __iter__(slf: PyRef<'_, Self>) -> PyRef<'_, Self> {
        slf
    }

    // `&self`: a `&mut self` borrow would be held while the GIL is released,
    // so a second thread's call would fail with "Already borrowed".
    fn __next__(&self, py: Python<'_>) -> PyResult<Option<PyObject>> {
        let received = py.allow_threads(|| {
            let mut guard = self
                .receiver
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let item = guard.as_ref().and_then(|receiver| receiver.recv().ok());
            if !matches!(item, Some(Item::Graph(_))) {
                *guard = None;
            }
            item
        });
        match received {
            Some(Item::Graph(rows)) => {
                let n = rows.len();
                if self.graph6 {
                    let mut graph = DenseGraph::new(n);
                    for (v, &row) in rows.iter().enumerate() {
                        let mut rest = row;
                        while rest != 0 {
                            let w = rest.leading_zeros() as usize;
                            if v < w {
                                graph.add_edge(v, w);
                            }
                            rest &= !(1usize << (usize::BITS as usize - 1 - w));
                        }
                    }
                    let mut out = Vec::new();
                    write_graph6(&graph, &mut out)
                        .map_err(|error| PyRuntimeError::new_err(error.to_string()))?;
                    out.pop(); // newline
                    Ok(Some(PyBytes::new(py, &out).into_any().unbind()))
                } else {
                    let mut edges = Vec::new();
                    for (v, &row) in rows.iter().enumerate() {
                        let mut rest = row;
                        while rest != 0 {
                            let w = rest.leading_zeros() as usize;
                            if v < w {
                                edges.push((v, w));
                            }
                            rest &= !(1usize << (usize::BITS as usize - 1 - w));
                        }
                    }
                    Ok(Some(edges.into_pyobject(py)?.into_any().unbind()))
                }
            }
            Some(Item::Failed(message)) => Err(PyRuntimeError::new_err(message)),
            None => Ok(None),
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn enumerate_options(
    n: usize,
    connected: bool,
    min_edges: usize,
    max_edges: Option<usize>,
    min_degree: usize,
    max_degree: Option<usize>,
    triangle_free: bool,
    square_free: bool,
    bipartite: bool,
    canonical: bool,
    (res, modulus): (u64, u64),
) -> PyResult<GraphEnumerator> {
    let mut options = EnumerateOptions::new(n);
    options.connected = connected;
    options.min_edges = min_edges;
    options.max_edges = max_edges;
    options.min_degree = min_degree;
    options.max_degree = max_degree;
    options.triangle_free = triangle_free;
    options.square_free = square_free;
    options.bipartite = bipartite;
    options.canonical = canonical;
    options.res = res;
    options.modulus = modulus;
    GraphEnumerator::new(options).map_err(|error| PyValueError::new_err(error.to_string()))
}

/// One representative of each isomorphism class of simple undirected graphs
/// on `n` vertices (ported from nauty's geng). Bounds are inclusive.
///
/// Yields each graph as a list of edges ``(u, v)`` with ``u < v``, or as
/// graph6 bytes without a newline when ``graph6=True``. Generation runs ahead
/// on a background thread, releasing the GIL; stop early by dropping the
/// iterator.
///
/// >>> import canonaut
/// >>> sum(1 for _ in canonaut.raw.enumerate_graphs(5, connected=True))
/// 21
#[pyfunction]
#[pyo3(signature = (n, *, connected=false, min_edges=0, max_edges=None, min_degree=0,
    max_degree=None, triangle_free=false, square_free=false, bipartite=false,
    canonical=false, graph6=false, res=0, modulus=1))]
#[allow(clippy::too_many_arguments)]
fn enumerate_graphs(
    n: usize,
    connected: bool,
    min_edges: usize,
    max_edges: Option<usize>,
    min_degree: usize,
    max_degree: Option<usize>,
    triangle_free: bool,
    square_free: bool,
    bipartite: bool,
    canonical: bool,
    graph6: bool,
    res: u64,
    modulus: u64,
) -> PyResult<GraphIter> {
    let mut generator = enumerate_options(
        n,
        connected,
        min_edges,
        max_edges,
        min_degree,
        max_degree,
        triangle_free,
        square_free,
        bipartite,
        canonical,
        (res, modulus),
    )?;
    let (sender, receiver): (SyncSender<Item>, _) = sync_channel(1024);
    std::thread::spawn(move || {
        // A panic would otherwise drop the sender, which the iterator cannot
        // tell apart from the end of the output.
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            generator.generate(
                |graph| match sender.send(Item::Graph(graph.adjacency().to_vec())) {
                    Ok(()) => ControlFlow::Continue(()),
                    Err(_) => ControlFlow::Break(()),
                },
            )
        }));
        let failure = match result {
            Ok(Ok(_)) => return,
            Ok(Err(error)) => error.to_string(),
            Err(panic) => {
                let detail = panic
                    .downcast_ref::<&str>()
                    .map(|message| message.to_string())
                    .or_else(|| panic.downcast_ref::<String>().cloned())
                    .unwrap_or_default();
                format!("graph enumeration panicked: {detail}")
            }
        };
        let _ = sender.send(Item::Failed(failure));
    });
    Ok(GraphIter {
        receiver: Mutex::new(Some(receiver)),
        graph6,
    })
}

/// Count the enumerated graphs without building them in Python.
///
/// Returns
/// -------
/// tuple[int, list[int]]
///     The total and the number of graphs with each edge count.
#[pyfunction]
#[pyo3(signature = (n, *, connected=false, min_edges=0, max_edges=None, min_degree=0,
    max_degree=None, triangle_free=false, square_free=false, bipartite=false, res=0, modulus=1))]
#[allow(clippy::too_many_arguments)]
fn count_graphs(
    py: Python<'_>,
    n: usize,
    connected: bool,
    min_edges: usize,
    max_edges: Option<usize>,
    min_degree: usize,
    max_degree: Option<usize>,
    triangle_free: bool,
    square_free: bool,
    bipartite: bool,
    res: u64,
    modulus: u64,
) -> PyResult<(u64, Vec<u64>)> {
    let mut generator = enumerate_options(
        n,
        connected,
        min_edges,
        max_edges,
        min_degree,
        max_degree,
        triangle_free,
        square_free,
        bipartite,
        false,
        (res, modulus),
    )?;
    let stats = py
        .allow_threads(|| generator.count())
        .map_err(|error| PyRuntimeError::new_err(error.to_string()))?;
    Ok((stats.graphs, stats.by_edges))
}

// ---------------------------------------------------------------------------
// Module
// ---------------------------------------------------------------------------

#[pymodule]
fn _canonaut(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<CanonResult>()?;
    m.add_function(wrap_pyfunction!(canonize, m)?)?;
    m.add_function(wrap_pyfunction!(canonize_many, m)?)?;
    m.add_function(wrap_pyfunction!(are_isomorphic, m)?)?;
    m.add_class::<GraphIter>()?;
    m.add_function(wrap_pyfunction!(enumerate_graphs, m)?)?;
    m.add_function(wrap_pyfunction!(count_graphs, m)?)?;
    m.add_function(wrap_pyfunction!(automorphism_group_order, m)?)?;
    m.add_function(wrap_pyfunction!(canonize_edge_colored, m)?)?;
    m.add_function(wrap_pyfunction!(automorphism_group_order_edge_colored, m)?)?;
    m.add_function(wrap_pyfunction!(parse_graph6_lines, m)?)?;
    m.add_function(wrap_pyfunction!(to_graph6, m)?)?;
    Ok(())
}
