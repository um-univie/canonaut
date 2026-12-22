use std::cell::RefCell;

use std::ops::ControlFlow;
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};

use canonaut::{
    edge_colored::{EdgeColoredAutomorphisms, EdgeColoredCanonizer, EdgeColoredGraph},
    enumerate::{EnumerateOptions, GraphEnumerator},
    graph6::{self, Record, parse_graph6, write_graph6},
    group::PermutationGroup,
    structs::{BitSetOpsMSB0, CanonautManager, DenseGraph, SparseCanonautManager, SparseGraph},
    utilities::words_needed,
};
use pyo3::exceptions::{PyRuntimeError, PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyBytes, PyDict, PyInt, PyIterator, PyList, PyTuple, PyType};

// ---------------------------------------------------------------------------
// Thread-local generator accumulator
// ---------------------------------------------------------------------------

thread_local! {
    /// Generators of the current search, flattened (n entries each).
    static GENERATORS: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) };
}

fn capture_generator(
    _gen_num: u32,
    perm: &[u32],
    _orbits: &[u32],
    _num_orbits: u32,
    _orbit_rep: u32,
    n: u32,
) {
    GENERATORS.with(|g| g.borrow_mut().extend_from_slice(&perm[..n as usize]));
}

// ---------------------------------------------------------------------------
// Node labels to vertex numbers
// ---------------------------------------------------------------------------

/// Edges already translated to vertex numbers, as `index_edges` returns
/// them; every raw function that takes an edge list also takes this,
/// without converting it from Python objects again.
#[pyclass(frozen, module = "canonaut._canonaut")]
struct IndexedEdges {
    edges: Vec<(usize, usize)>,
}

#[pymethods]
impl IndexedEdges {
    #[new]
    fn new(edges: Vec<(usize, usize)>) -> Self {
        IndexedEdges { edges }
    }

    fn __reduce__<'py>(slf: &Bound<'py, Self>) -> (Bound<'py, PyType>, (Vec<(usize, usize)>,)) {
        (slf.get_type(), (slf.get().edges.clone(),))
    }

    fn __len__(&self) -> usize {
        self.edges.len()
    }

    /// The edges as a list of ``(u, v)`` pairs.
    fn tolist(&self) -> Vec<(usize, usize)> {
        self.edges.clone()
    }

    fn __iter__<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyIterator>> {
        PyList::new(py, &self.edges)?.as_any().try_iter()
    }

    fn __repr__(&self) -> String {
        format!("IndexedEdges(<{} edges>)", self.edges.len())
    }
}

/// An edge-list argument: ``IndexedEdges`` or any sequence of int pairs.
struct Edges(Vec<(usize, usize)>);

impl<'py> FromPyObject<'py> for Edges {
    fn extract_bound(ob: &Bound<'py, PyAny>) -> PyResult<Self> {
        match ob.downcast::<IndexedEdges>() {
            Ok(indexed) => Ok(Edges(indexed.get().edges.clone())),
            Err(_) => Ok(Edges(ob.extract()?)),
        }
    }
}

impl std::ops::Deref for Edges {
    type Target = Vec<(usize, usize)>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<'a> IntoIterator for &'a Edges {
    type Item = &'a (usize, usize);
    type IntoIter = std::slice::Iter<'a, (usize, usize)>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

/// Non-negative int labels below a limit are looked up in a table; anything
/// else switches to a dict, which also gives Python's key equality (``1 ==
/// 1.0 == True``). The limit grows with the input, so the table stays within
/// a small multiple of the input's own size.
const INT_TABLE_MIN_LIMIT: usize = 1 << 16;

struct NodeIndexer<'py> {
    nodes: Bound<'py, PyList>,
    table: Vec<u32>,
    limit: i64,
    dict: Option<Bound<'py, PyDict>>,
}

impl<'py> NodeIndexer<'py> {
    /// An indexer for about `labels` node labels.
    fn new(py: Python<'py>, labels: usize) -> Self {
        let limit = labels
            .saturating_mul(4)
            .max(INT_TABLE_MIN_LIMIT)
            .min(u32::MAX as usize);
        NodeIndexer {
            nodes: PyList::empty(py),
            table: Vec::new(),
            limit: limit as i64,
            dict: None,
        }
    }
}

impl<'py> NodeIndexer<'py> {
    fn index(&mut self, node: &Bound<'py, PyAny>) -> PyResult<usize> {
        if self.dict.is_none() {
            if let Some(value) = node
                .is_exact_instance_of::<PyInt>()
                .then(|| node.extract::<i64>().ok())
                .flatten()
                .filter(|value| (0..self.limit).contains(value))
            {
                let value = value as usize;
                if value >= self.table.len() {
                    self.table
                        .resize((value + 1).max(2 * self.table.len()), u32::MAX);
                }
                if self.table[value] != u32::MAX {
                    return Ok(self.table[value] as usize);
                }
                let index = self.nodes.len();
                self.table[value] = index as u32;
                self.nodes.append(node)?;
                return Ok(index);
            }
            let dict = PyDict::new(self.nodes.py());
            for (index, node) in self.nodes.iter().enumerate() {
                dict.set_item(node, index)?;
            }
            self.dict = Some(dict);
        }
        let dict = self.dict.as_ref().expect("dict mode");
        if let Some(index) = dict.get_item(node)? {
            return index.extract();
        }
        let index = self.nodes.len();
        dict.set_item(node, index)?;
        self.nodes.append(node)?;
        Ok(index)
    }
}

impl<'py> NodeIndexer<'py> {
    /// `index` for an int known without a Python object, which is made
    /// only for a new node.
    fn index_int(&mut self, value: i64) -> PyResult<usize> {
        if self.dict.is_none() && (0..self.limit).contains(&value) {
            let slot = value as usize;
            if slot >= self.table.len() {
                self.table
                    .resize((slot + 1).max(2 * self.table.len()), u32::MAX);
            }
            if self.table[slot] != u32::MAX {
                return Ok(self.table[slot] as usize);
            }
            let index = self.nodes.len();
            self.table[slot] = index as u32;
            self.nodes.append(value)?;
            return Ok(index);
        }
        let node = value.into_pyobject(self.nodes.py())?;
        self.index(node.as_any())
    }
}

/// Translate an edge array to vertex numbers, as `index_edges` does for the
/// same pairs of ints.
///
/// Parameters
/// ----------
/// data : bytes
///     The edges as native-endian int64 pairs, as
///     ``numpy.ascontiguousarray(edges, dtype=numpy.int64).tobytes()``
///     gives for an ``(m, 2)`` array.
/// nodes : iterable, optional
///     Nodes to number first, in this order.
///
/// Returns
/// -------
/// tuple[list, IndexedEdges]
#[pyfunction]
#[pyo3(signature = (data, nodes=None))]
fn index_edge_array<'py>(
    py: Python<'py>,
    data: &[u8],
    nodes: Option<&Bound<'py, PyAny>>,
) -> PyResult<(Bound<'py, PyList>, IndexedEdges)> {
    if data.len() % 16 != 0 {
        return Err(PyValueError::new_err(
            "edge data must hold pairs of 8-byte integers",
        ));
    }
    let node_count = nodes.and_then(|nodes| nodes.len().ok()).unwrap_or(0);
    let mut indexer = NodeIndexer::new(py, data.len() / 8 + node_count);
    if let Some(nodes) = nodes {
        for node in nodes.try_iter()? {
            indexer.index(&node?)?;
        }
    }
    let value = |bytes: &[u8]| i64::from_ne_bytes(bytes.try_into().expect("8 bytes"));
    let mut indexed = Vec::with_capacity(data.len() / 16);
    for pair in data.chunks_exact(16) {
        let u = indexer.index_int(value(&pair[..8]))?;
        let v = indexer.index_int(value(&pair[8..]))?;
        indexed.push((u, v));
    }
    Ok((indexer.nodes, IndexedEdges { edges: indexed }))
}

fn unpack_pair<'py>(item: &Bound<'py, PyAny>) -> PyResult<(Bound<'py, PyAny>, Bound<'py, PyAny>)> {
    match item.downcast::<PyTuple>() {
        Ok(pair) if pair.len() == 2 => return Ok((pair.get_item(0)?, pair.get_item(1)?)),
        _ => {}
    }
    let mut parts = item.try_iter().map_err(|_| {
        PyTypeError::new_err(format!(
            "cannot unpack non-iterable {} object",
            item.get_type()
                .name()
                .map_or_else(|_| "?".to_owned(), |name| name.to_string())
        ))
    })?;
    let mut next = || parts.next().transpose();
    match (next()?, next()?) {
        (Some(u), Some(v)) => {
            if next()?.is_some() {
                return Err(PyValueError::new_err(
                    "too many values to unpack (expected 2)",
                ));
            }
            Ok((u, v))
        }
        (u, _) => Err(PyValueError::new_err(format!(
            "not enough values to unpack (expected 2, got {})",
            usize::from(u.is_some())
        ))),
    }
}

/// Translate an edge list on arbitrary hashable nodes to vertex numbers.
///
/// Parameters
/// ----------
/// edges : iterable of (node, node) pairs
/// nodes : iterable, optional
///     Nodes to number first, in this order.
///
/// Returns
/// -------
/// tuple[list, IndexedEdges]
///     The nodes in vertex order (`nodes` first, then the further nodes of
///     `edges` in order of first appearance) and the edges on vertices
///     ``0..n-1``.
#[pyfunction]
#[pyo3(signature = (edges, nodes=None))]
fn index_edges<'py>(
    py: Python<'py>,
    edges: &Bound<'py, PyAny>,
    nodes: Option<&Bound<'py, PyAny>>,
) -> PyResult<(Bound<'py, PyList>, IndexedEdges)> {
    let edge_count = edges.len().unwrap_or(0);
    let node_count = nodes.and_then(|nodes| nodes.len().ok()).unwrap_or(0);
    let mut indexer = NodeIndexer::new(py, 2 * edge_count + node_count);
    if let Some(nodes) = nodes {
        for node in nodes.try_iter()? {
            indexer.index(&node?)?;
        }
    }
    let mut indexed = Vec::with_capacity(edge_count);
    for item in edges.try_iter()? {
        let (u, v) = unpack_pair(&item?)?;
        indexed.push((indexer.index(&u)?, indexer.index(&v)?));
    }
    Ok((indexer.nodes, IndexedEdges { edges: indexed }))
}

/// Translate a networkx adjacency dict (``G._adj``) to vertex numbers: the
/// nodes in the dict's order, and the edges in the order ``G.edges()``
/// lists them, each undirected edge once and each parallel edge of a
/// multigraph separately.
///
/// Parameters
/// ----------
/// adjacency : dict
///     ``{node: {neighbour: data}}``; for a multigraph ``data`` is the
///     dict of parallel edges.
/// directed, multigraph : bool
///
/// Returns
/// -------
/// tuple[list, IndexedEdges]
#[pyfunction]
fn index_adjacency<'py>(
    py: Python<'py>,
    adjacency: &Bound<'py, PyDict>,
    directed: bool,
    multigraph: bool,
) -> PyResult<(Bound<'py, PyList>, IndexedEdges)> {
    let mut indexer = NodeIndexer::new(py, adjacency.len());
    // Iterating a dict itself yields its keys without the (key, value)
    // tuples that dict iteration builds under the stable ABI.
    for node in adjacency.try_iter()? {
        indexer.index(&node?)?;
    }
    let mut indexed = Vec::new();
    for (u, neighbours) in adjacency.values().iter().enumerate() {
        let neighbours = neighbours.downcast::<PyDict>()?;
        for neighbour in neighbours.try_iter()? {
            let neighbour = neighbour?;
            let v = indexer.index(&neighbour)?;
            if directed || u <= v {
                let copies = match multigraph {
                    true => neighbours
                        .get_item(&neighbour)?
                        .map_or(Ok(1), |keys| keys.len())?,
                    false => 1,
                };
                indexed.extend(std::iter::repeat_n((u, v), copies));
            }
        }
    }
    Ok((indexer.nodes, IndexedEdges { edges: indexed }))
}

// ---------------------------------------------------------------------------
// Internal helpers
// ---------------------------------------------------------------------------

fn check_edges(n: usize, edges: &[(usize, usize)]) -> PyResult<()> {
    match edges.iter().find(|&&(u, v)| u >= n || v >= n) {
        Some(&(u, v)) => Err(PyValueError::new_err(format!(
            "edge ({u}, {v}) has a vertex outside 0..{n}"
        ))),
        None => Ok(()),
    }
}

/// Which search backend canonizes a plain graph. The two give different
/// (each valid) canonical forms, so `Auto` decides from isomorphism
/// invariants only: the order and the number of distinct edges.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Backend {
    Auto,
    Dense,
    Sparse,
}

impl<'py> FromPyObject<'py> for Backend {
    fn extract_bound(ob: &Bound<'py, PyAny>) -> PyResult<Self> {
        match ob.extract::<String>()?.as_str() {
            "auto" => Ok(Backend::Auto),
            "dense" => Ok(Backend::Dense),
            "sparse" => Ok(Backend::Sparse),
            other => Err(PyValueError::new_err(format!(
                "backend must be 'auto', 'dense' or 'sparse', not {other:?}"
            ))),
        }
    }
}

/// Smallest order for which `Auto` considers the sparse backend.
const AUTO_SPARSE_MIN_ORDER: usize = 64;

/// `Auto`'s rule: the sparse backend when the average degree is below
/// 0.6 * sqrt(n), where it measured faster than the dense one. `slots` is
/// the sparse graph's adjacency entry count; arcs of a digraph count at
/// both ends.
fn prefers_sparse(n: usize, slots: usize, directed: bool) -> bool {
    let degree_sum = (slots as u128) * if directed { 2 } else { 1 };
    let n = n as u128;
    n >= AUTO_SPARSE_MIN_ORDER as u128 && 25 * degree_sum * degree_sum < 9 * n * n * n
}

fn build_adjacency(n: usize, edges: &[(usize, usize)], directed: bool) -> PyResult<Vec<usize>> {
    check_edges(n, edges)?;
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

#[pyclass(module = "canonaut._canonaut")]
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
    /// Automorphism generators, flattened: n entries each.
    generators_flat: Vec<u32>,
    #[pyo3(get)]
    /// Integers whose product is the exact order of the automorphism group.
    group_order_factors: Vec<u64>,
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
    /// The backend that produced the canonical form.
    backend: &'static str,
}

/// Everything a `CanonResult` holds, as pickled.
type CanonState = (
    (
        Vec<u32>,
        Vec<u32>,
        Vec<(usize, usize)>,
        Vec<u32>,
        Vec<u64>,
        Vec<u64>,
        Option<Vec<u32>>,
        Option<Vec<u32>>,
    ),
    (f64, u32, u32, u32, usize, bool, String),
);

#[pymethods]
impl CanonResult {
    fn __reduce__<'py>(slf: &Bound<'py, Self>) -> PyResult<(Bound<'py, PyAny>, (CanonState,))> {
        let this = slf.borrow();
        let state = (
            (
                this.labeling.clone(),
                this.orbits.clone(),
                this.canonical_edges.clone(),
                this.generators_flat.clone(),
                this.group_order_factors.clone(),
                this.canonical_words.iter().map(|&w| w as u64).collect(),
                this.canonical_colors.clone(),
                this.canonical_edge_colors.clone(),
            ),
            (
                this.group_size1,
                this.group_size2,
                this.num_generators,
                this.num_orbits,
                this.n,
                this.directed,
                this.backend.to_owned(),
            ),
        );
        Ok((slf.get_type().getattr("_from_state")?, (state,)))
    }

    /// Rebuild a result from `__reduce__`'s state, checking it so that a
    /// damaged pickle raises instead of reading out of bounds later.
    #[staticmethod]
    fn _from_state(state: CanonState) -> PyResult<Self> {
        let (
            (
                labeling,
                orbits,
                canonical_edges,
                generators_flat,
                group_order_factors,
                words,
                canonical_colors,
                canonical_edge_colors,
            ),
            (group_size1, group_size2, num_generators, num_orbits, n, directed, backend),
        ) = state;
        let backend = match backend.as_str() {
            "dense" => "dense",
            "sparse" => "sparse",
            _ => return Err(PyValueError::new_err("invalid CanonResult state")),
        };
        let m = words_needed(n);
        let canonical_words: Vec<usize> = words
            .into_iter()
            .map(usize::try_from)
            .collect::<Result<_, _>>()
            .map_err(|_| PyValueError::new_err("invalid CanonResult state"))?;
        let plain_dense = backend == "dense" && canonical_edge_colors.is_none();
        let valid = labeling.len() == n
            && orbits.len() == n
            && labeling.iter().chain(&orbits).all(|&v| (v as usize) < n)
            && canonical_edges.iter().all(|&(u, v)| u < n && v < n)
            && generators_flat.len() % n.max(1) == 0
            && generators_flat.iter().all(|&v| (v as usize) < n)
            && canonical_colors.as_ref().is_none_or(|c| c.len() == n)
            && canonical_edge_colors
                .as_ref()
                .is_none_or(|c| c.len() == canonical_edges.len())
            && (!plain_dense || canonical_words.len() == n * m);
        if !valid {
            return Err(PyValueError::new_err("invalid CanonResult state"));
        }
        Ok(CanonResult {
            labeling,
            orbits,
            canonical_edges,
            group_size1,
            group_size2,
            num_generators,
            num_orbits,
            generators_flat,
            group_order_factors,
            canonical_words,
            n,
            m,
            directed,
            canonical_colors,
            canonical_edge_colors,
            backend,
        })
    }

    fn __repr__(&self) -> String {
        format!(
            "CanonResult(n={}, num_orbits={}, |Aut|≈{:.4}e{}, generators={})",
            self.n, self.num_orbits, self.group_size1, self.group_size2, self.num_generators,
        )
    }

    /// Orbits of the automorphism group on the edges of the canonical form.
    ///
    /// Returns
    /// -------
    /// tuple[list[tuple[int, int]], list[int]]
    ///     The distinct edges of the canonical form on positions ``0..n-1``
    ///     (``u <= v`` unless directed, sorted), and for each the index of
    ///     the first edge of its orbit. Generators are carried over to the
    ///     canonical positions, so no input edges are needed.
    fn edge_orbits(&self) -> (Vec<(usize, usize)>, Vec<u32>) {
        let n = self.n;
        let directed = self.directed;
        let normal = |u: usize, v: usize| if directed || u <= v { (u, v) } else { (v, u) };
        let mut edges: Vec<(usize, usize)> = self
            .canonical_edges
            .iter()
            .map(|&(u, v)| normal(u, v))
            .collect();
        edges.sort_unstable();
        edges.dedup();
        let mut position = vec![0usize; n];
        for (i, &v) in self.labeling.iter().enumerate() {
            position[v as usize] = i;
        }
        fn find(parent: &mut [u32], mut e: u32) -> u32 {
            while parent[e as usize] != e {
                let next = parent[parent[e as usize] as usize];
                parent[e as usize] = next;
                e = next;
            }
            e
        }
        // Generators often move few vertices, and an edge between fixed
        // vertices is its own image, so only edges at moved vertices are
        // looked up.
        let mut incident: Vec<Vec<u32>> = vec![Vec::new(); n];
        for (k, &(u, v)) in edges.iter().enumerate() {
            incident[u].push(k as u32);
            if v != u {
                incident[v].push(k as u32);
            }
        }
        let mut parent: Vec<u32> = (0..edges.len() as u32).collect();
        if n > 0 {
            for generator in self.generators_flat.chunks(n) {
                // Canonical position i holds input vertex labeling[i].
                let image = |i: usize| position[generator[self.labeling[i] as usize] as usize];
                let moved = (0..n).filter(|&i| image(i) != i);
                for k in moved.flat_map(|i| incident[i].iter().copied()) {
                    let (u, v) = edges[k as usize];
                    let target = normal(image(u), image(v));
                    let j = edges
                        .binary_search(&target)
                        .expect("automorphisms map edges to edges")
                        as u32;
                    let (a, b) = (find(&mut parent, k), find(&mut parent, j));
                    // The smaller index stays the root, so roots are the
                    // first edges of their orbits.
                    parent[a.max(b) as usize] = a.min(b);
                }
            }
        }
        let orbits = (0..edges.len() as u32)
            .map(|k| find(&mut parent, k))
            .collect();
        (edges, orbits)
    }

    /// The backend that produced the canonical form: ``"dense"`` or
    /// ``"sparse"`` (edge-coloured graphs always use the sparse one).
    #[getter]
    fn backend(&self) -> &'static str {
        self.backend
    }

    /// Automorphism generator permutations: ``generators[k][v]`` is the
    /// image of vertex ``v`` under generator ``k``.
    #[getter]
    fn generators(&self) -> Vec<Vec<u32>> {
        if self.n == 0 {
            return Vec::new();
        }
        self.generators_flat
            .chunks(self.n)
            .map(<[u32]>::to_vec)
            .collect()
    }

    /// Return a versioned key containing graph order, directedness, adjacency,
    /// and fixed vertex-color labels in canonical order (big-endian integers).
    ///
    /// Suitable as a hashable canonical key:
    /// ``canon_a.canonical_bytes() == canon_b.canonical_bytes()``
    /// iff the two graphs are isomorphic.
    fn canonical_bytes<'py>(&self, py: Python<'py>) -> Bound<'py, PyBytes> {
        PyBytes::new(py, &self.key())
    }
}

impl CanonResult {
    /// The bytes of `canonical_bytes`.
    fn key(&self) -> Vec<u8> {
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
            return buf;
        }
        if self.backend == "sparse" {
            // The sparse backend's canonical form, as its sorted edge list;
            // its own prefix keeps it apart from dense keys.
            let colors = self.canonical_colors.as_deref().unwrap_or(&[]);
            let mut buf =
                Vec::with_capacity(22 + self.canonical_edges.len() * 8 + colors.len() * 4);
            buf.extend_from_slice(b"CNS\x01");
            buf.extend_from_slice(&(self.n as u64).to_be_bytes());
            buf.push(u8::from(self.directed));
            buf.push(u8::from(self.canonical_colors.is_some()));
            buf.extend_from_slice(&(self.canonical_edges.len() as u64).to_be_bytes());
            for &(u, v) in &self.canonical_edges {
                buf.extend_from_slice(&(u as u32).to_be_bytes());
                buf.extend_from_slice(&(v as u32).to_be_bytes());
            }
            for color in colors {
                buf.extend_from_slice(&color.to_be_bytes());
            }
            return buf;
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
        buf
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
///     Accepted for compatibility; generators are always collected.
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
#[pyo3(signature = (n, edges, *, directed=false, generators=false, colors=None, backend=Backend::Auto))]
fn canonize(
    n: usize,
    edges: Edges,
    directed: bool,
    generators: bool,
    colors: Option<Vec<u32>>,
    backend: Backend,
) -> PyResult<CanonResult> {
    let _ = generators;
    canonize_one(n, &edges.0, directed, colors, backend)
}

/// The body of `canonize`; needs no GIL, so `canonize_many` can run it on
/// worker threads.
fn canonize_one(
    n: usize,
    edges: &[(usize, usize)],
    directed: bool,
    colors: Option<Vec<u32>>,
    backend: Backend,
) -> PyResult<CanonResult> {
    if let Some(colors) = colors.as_ref().filter(|colors| colors.len() != n) {
        return Err(PyValueError::new_err(format!(
            "colors has length {} but n={n}",
            colors.len()
        )));
    }
    check_edges(n, edges)?;
    let consider_sparse = match backend {
        Backend::Dense => false,
        Backend::Sparse => true,
        Backend::Auto => n >= AUTO_SPARSE_MIN_ORDER,
    };
    if consider_sparse {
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
    canonize_dense(n, edges, directed, colors)
}

fn canonize_sparse(graph: &SparseGraph, directed: bool, colors: Option<Vec<u32>>) -> CanonResult {
    let n = graph.number_of_vertices as usize;
    let mut mgr = SparseCanonautManager::new(n).with_canonization();
    if directed {
        mgr = mgr.with_digraph();
    }
    GENERATORS.with(|g| g.borrow_mut().clear());
    mgr = mgr.with_automorphism_callback(capture_generator);
    match &colors {
        Some(colors) => mgr.canonize_graph_with_colors(graph, colors),
        None => mgr.canonize_graph(graph),
    }
    let stats = mgr.statistics();
    let (group_size1, group_size2) = (stats.group_size1, stats.group_size2);
    let (num_generators, num_orbits) = (stats.number_of_generators, stats.number_of_orbits);
    let labeling = mgr.labeling()[..n].to_vec();
    let canonical_colors = colors
        .filter(|c| !c.is_empty())
        .map(|c| labeling.iter().map(|&v| c[v as usize]).collect());
    let orbits = mgr.orbits()[..n].to_vec();
    let group_order_factors = mgr
        .group_order_factors()
        .iter()
        .map(|&factor| u64::from(factor))
        .collect();
    // Rows of the canonical graph are sorted, so this lists the edges in
    // the same order as the dense backend: both orientations of an
    // undirected edge, and a loop once.
    let canonical = mgr.canonical_graph();
    let canonical_edges = (0..n)
        .flat_map(|u| canonical.neighbors(u).iter().map(move |&v| (u, v as usize)))
        .collect();
    CanonResult {
        labeling,
        orbits,
        canonical_edges,
        group_size1,
        group_size2,
        num_generators,
        num_orbits,
        generators_flat: GENERATORS.with(|g| g.borrow().clone()),
        group_order_factors,
        canonical_words: Vec::new(),
        n,
        m: words_needed(n),
        directed,
        canonical_colors,
        canonical_edge_colors: None,
        backend: "sparse",
    }
}

fn canonize_dense(
    n: usize,
    edges: &[(usize, usize)],
    directed: bool,
    colors: Option<Vec<u32>>,
) -> PyResult<CanonResult> {
    let adj = build_adjacency(n, edges, directed)?;

    let mut mgr = CanonautManager::new(n).with_canonization();
    // Loops require the full automorphism check even on symmetric adjacency.
    if directed || edges.iter().any(|&(u, v)| u == v) {
        mgr = mgr.with_digraph();
    }
    GENERATORS.with(|g| g.borrow_mut().clear());
    mgr = mgr.with_automorphism_callback(capture_generator);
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
    let generators_flat = GENERATORS.with(|g| g.borrow().clone());
    // The search reports the exact order as a product of stabilizer orbit
    // lengths, so no stabilizer chain is needed.
    let group_order_factors = mgr
        .group_order_factors()
        .iter()
        .map(|&factor| u64::from(factor))
        .collect();

    Ok(CanonResult {
        labeling,
        orbits: orbits_vec,
        canonical_edges,
        group_size1: stats.group_size1,
        group_size2: stats.group_size2,
        num_generators: stats.number_of_generators,
        num_orbits: stats.number_of_orbits,
        generators_flat,
        group_order_factors,
        canonical_words,
        n,
        m,
        directed,
        canonical_colors,
        canonical_edge_colors: None,
        backend: "dense",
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
    let _ = generators;
    canonize_edge_colored_one(n, &edges, directed, colors)
}

fn canonize_edge_colored_one(
    n: usize,
    edges: &[(usize, usize, u32)],
    directed: bool,
    colors: Option<Vec<u32>>,
) -> PyResult<CanonResult> {
    let graph = edge_colored_graph(n, edges, directed, colors)?;
    let mut canonizer = EdgeColoredCanonizer::new();
    let EdgeColoredAutomorphisms {
        canonical,
        generators,
        orbits,
        group_order_factors,
    } = canonizer.canonize_with_automorphisms(&graph);
    let mut num_orbits = 0;
    for (v, &representative) in orbits.iter().enumerate() {
        num_orbits += u32::from(representative as usize == v);
    }
    // |Aut| as mantissa * 10^exponent.
    let log10: f64 = group_order_factors
        .iter()
        .map(|&factor| f64::from(factor).log10())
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
        num_generators: generators.len() as u32,
        num_orbits,
        generators_flat: generators.concat(),
        group_order_factors: group_order_factors.into_iter().map(u64::from).collect(),
        canonical_words: Vec::new(),
        n,
        m: words_needed(n),
        directed,
        canonical_colors: canonical.form.vertex_colors().map(<[u32]>::to_vec),
        canonical_edge_colors: Some(canonical_edge_colors),
        backend: "sparse",
    })
}

/// The product of `factors` as a Python int, exact at any size.
fn exact_product<'py>(
    py: Python<'py>,
    factors: impl IntoIterator<Item = u64>,
) -> PyResult<Bound<'py, PyAny>> {
    let mut product = 1u64.into_pyobject(py)?.into_any();
    for factor in factors {
        product = product.mul(factor)?;
    }
    Ok(product)
}

/// Exact order of the automorphism group of an edge-coloured graph.
/// Arguments as for `canonize_edge_colored`.
#[pyfunction]
#[pyo3(signature = (n, edges, *, directed=false, colors=None))]
fn automorphism_group_order_edge_colored<'py>(
    py: Python<'py>,
    n: usize,
    edges: Vec<(usize, usize, u32)>,
    directed: bool,
    colors: Option<Vec<u32>>,
) -> PyResult<Bound<'py, PyAny>> {
    let graph = edge_colored_graph(n, &edges, directed, colors)?;
    let result = EdgeColoredCanonizer::new().canonize_with_automorphisms(&graph);
    exact_product(py, result.group_order_factors.into_iter().map(u64::from))
}

/// One graph for `canonize_many`: order, edges, directedness, optional
/// vertex colours, and optional edge colours aligned with the edges.
type ManyItem = (usize, Edges, bool, Option<Vec<u32>>, Option<Vec<u32>>);

fn canonize_item(
    (n, edges, directed, colors, edge_colors): &ManyItem,
    backend: Backend,
) -> PyResult<CanonResult> {
    match edge_colors {
        None => canonize_one(*n, &edges.0, *directed, colors.clone(), backend),
        Some(edge_colors) => {
            if edge_colors.len() != edges.0.len() {
                return Err(PyValueError::new_err(format!(
                    "{} edge colors for {} edges",
                    edge_colors.len(),
                    edges.0.len()
                )));
            }
            let triples: Vec<(usize, usize, u32)> = edges
                .0
                .iter()
                .zip(edge_colors)
                .map(|(&(u, v), &color)| (u, v, color))
                .collect();
            canonize_edge_colored_one(*n, &triples, *directed, colors.clone())
        }
    }
}

/// Canonize many graphs on several threads, without holding the GIL.
///
/// Parameters
/// ----------
/// graphs : list[tuple[int, list[tuple[int, int]], bool, list[int] | None, list[int] | None]]
///     ``(n, edges, directed, colors, edge_colors)`` for each graph: vertex
///     colours as for `canonize`, and edge colours aligned with ``edges``
///     (the graph is then canonized as by `canonize_edge_colored`).
/// threads : int, optional
///     Worker threads; ``None`` or ``0`` uses one per core.
///
/// Returns
/// -------
/// list[CanonResult]
///     In the order of `graphs`, the same as canonizing each one alone.
#[pyfunction]
#[pyo3(signature = (graphs, *, threads=None, backend=Backend::Auto))]
fn canonize_many(
    py: Python<'_>,
    graphs: Vec<ManyItem>,
    threads: Option<usize>,
    backend: Backend,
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
                            .map(|graph| canonize_item(graph, backend))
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
    edges1: Edges,
    n2: usize,
    edges2: Edges,
    directed: bool,
) -> PyResult<bool> {
    check_edges(n1, &edges1)?;
    check_edges(n2, &edges2)?;
    if n1 != n2 {
        return Ok(false);
    }
    // `Auto` picks the backend from isomorphism invariants, so isomorphic
    // graphs get the same backend and equal keys.
    let first = canonize_one(n1, &edges1, directed, None, Backend::Auto)?;
    let second = canonize_one(n2, &edges2, directed, None, Backend::Auto)?;
    Ok(first.key() == second.key())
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
/// int
///     Exact at any size.
#[pyfunction]
#[pyo3(signature = (n, edges, *, directed=false, colors=None))]
fn automorphism_group_order<'py>(
    py: Python<'py>,
    n: usize,
    edges: Edges,
    directed: bool,
    colors: Option<Vec<u32>>,
) -> PyResult<Bound<'py, PyAny>> {
    if let Some(colors) = colors.as_ref().filter(|colors| colors.len() != n) {
        return Err(PyValueError::new_err(format!(
            "colors has length {} but n={n}",
            colors.len()
        )));
    }
    // The search reports the order as factors; no stabilizer chain needed.
    let result = canonize_one(n, &edges, directed, colors, Backend::Auto)?;
    exact_product(py, result.group_order_factors)
}

// ---------------------------------------------------------------------------
// Permutation groups
// ---------------------------------------------------------------------------

/// A permutation group on ``0..degree``, held as a stabilizer chain.
///
/// Permutations are lists ``p`` with ``p[x]`` the image of ``x``.
#[pyclass(name = "PermutationGroup", frozen, module = "canonaut._canonaut")]
struct PyPermutationGroup {
    group: PermutationGroup,
}

fn check_permutation(degree: usize, permutation: &[u32]) -> PyResult<()> {
    if permutation.len() != degree {
        return Err(PyValueError::new_err(format!(
            "permutation has length {} but the degree is {degree}",
            permutation.len()
        )));
    }
    let mut seen = vec![false; degree];
    for &image in permutation {
        match seen.get_mut(image as usize) {
            Some(slot) if !*slot => *slot = true,
            _ => {
                return Err(PyValueError::new_err("not a permutation of 0..degree"));
            }
        }
    }
    Ok(())
}

#[pymethods]
impl PyPermutationGroup {
    /// The group generated by ``generators`` on ``0..degree``.
    #[new]
    fn new(degree: usize, generators: Vec<Vec<u32>>) -> PyResult<Self> {
        if u32::try_from(degree).map_or(true, |degree| degree == u32::MAX) {
            return Err(PyValueError::new_err("degree too large"));
        }
        for generator in &generators {
            check_permutation(degree, generator)?;
        }
        Ok(Self {
            group: PermutationGroup::from_generators(degree, &generators),
        })
    }

    /// Pickled as its generators; loading rebuilds the stabilizer chain.
    fn __reduce__<'py>(slf: &Bound<'py, Self>) -> (Bound<'py, PyType>, (usize, Vec<Vec<u32>>)) {
        let this = slf.get();
        (slf.get_type(), (this.degree(), this.generators()))
    }

    /// Number of points acted on.
    #[getter]
    fn degree(&self) -> usize {
        self.group.degree()
    }

    /// The non-identity generators.
    #[getter]
    fn generators(&self) -> Vec<Vec<u32>> {
        self.group.generators().to_vec()
    }

    /// Base points of the stabilizer chain.
    #[getter]
    fn base(&self) -> Vec<u32> {
        self.group.base()
    }

    /// Basic orbit lengths; their product is the group order.
    #[getter]
    fn orbit_lengths(&self) -> Vec<usize> {
        self.group.orbit_lengths()
    }

    /// The smallest point of each point's orbit.
    fn orbits(&self) -> Vec<u32> {
        orbit_representatives(self.group.degree(), &self.group)
    }

    /// Whether ``permutation`` belongs to the group.
    fn contains(&self, permutation: Vec<u32>) -> PyResult<bool> {
        check_permutation(self.group.degree(), &permutation)?;
        Ok(self.group.contains(&permutation))
    }

    /// The element at ``index`` (below the order) in a fixed enumeration
    /// order, the identity first; ``None`` past the end. The index can be
    /// arbitrarily large.
    fn element(&self, index: &Bound<'_, PyInt>) -> PyResult<Option<Vec<u32>>> {
        if index.lt(0)? {
            return Err(PyValueError::new_err("index must not be negative"));
        }
        if let Ok(index) = index.extract::<u128>() {
            return Ok(self.group.element(index));
        }
        // Beyond 128 bits: split off one digit per chain level.
        let mut rest = index.as_any().clone();
        let mut digits = Vec::new();
        for length in self.group.orbit_lengths() {
            let (quotient, digit) = rest
                .divmod(length)?
                .extract::<(Bound<'_, PyAny>, usize)>()?;
            digits.push(digit);
            rest = quotient;
        }
        if !rest.eq(0)? {
            return Ok(None);
        }
        Ok(self.group.element_from_digits(&digits))
    }
}

/// Automorphism group of a graph, as a `PermutationGroup`. Arguments as
/// for `automorphism_group_order`.
#[pyfunction(name = "automorphism_group")]
#[pyo3(signature = (n, edges, *, directed=false, colors=None))]
fn automorphism_group_py(
    n: usize,
    edges: Edges,
    directed: bool,
    colors: Option<Vec<u32>>,
) -> PyResult<PyPermutationGroup> {
    let result = canonize_one(n, &edges, directed, colors, Backend::Auto)?;
    Ok(PyPermutationGroup {
        group: PermutationGroup::from_generators(n, &result.generators()),
    })
}

/// Automorphism group of an edge-coloured graph. Arguments as for
/// `automorphism_group_order_edge_colored`.
#[pyfunction]
#[pyo3(signature = (n, edges, *, directed=false, colors=None))]
fn automorphism_group_edge_colored(
    n: usize,
    edges: Vec<(usize, usize, u32)>,
    directed: bool,
    colors: Option<Vec<u32>>,
) -> PyResult<PyPermutationGroup> {
    let graph = edge_colored_graph(n, &edges, directed, colors)?;
    Ok(PyPermutationGroup {
        group: EdgeColoredCanonizer::new().automorphism_group(&graph),
    })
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
fn to_graph6<'py>(py: Python<'py>, n: usize, edges: Edges) -> PyResult<Bound<'py, PyBytes>> {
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

/// Order, edges, directedness and format name of a parsed record.
type ParsedRecord = (usize, Vec<(usize, usize)>, bool, &'static str);

/// Parse one graph6, sparse6 or digraph6 record, chosen by its first byte.
///
/// Returns
/// -------
/// tuple[int, list[tuple[int, int]], bool, str]
///     ``(n, edges, directed, format)``. Undirected edges have ``u <= v``;
///     loops can appear in sparse6 and digraph6 records.
///
/// Raises
/// ------
/// ValueError
///     If the record is invalid, or is sparse6 and names more than 2**20
///     vertices without an edge list of at least that many bits.
#[pyfunction]
fn parse_record(record: &[u8]) -> PyResult<ParsedRecord> {
    let record = record.trim_ascii_end();
    let parsed = graph6::parse_record_limited(record, graph6::UNTRUSTED_ORDER_LIMIT)
        .map_err(|error| PyValueError::new_err(error.to_string()))?;
    Ok(match parsed {
        Record::Graph6(graph) => (
            graph.number_of_vertices(),
            dense_edges(&graph),
            false,
            "graph6",
        ),
        Record::Digraph6(graph) => {
            let n = graph.number_of_vertices();
            let mut arcs = Vec::new();
            for v in 0..n {
                for w in 0..n {
                    if graph.has_edge(v, w) {
                        arcs.push((v, w));
                    }
                }
            }
            (n, arcs, true, "digraph6")
        }
        Record::Sparse6(graph) => {
            let n = graph.number_of_vertices as usize;
            let mut edges = Vec::new();
            for v in 0..n {
                for &w in graph.neighbors(v) {
                    if v <= w as usize {
                        edges.push((v, w as usize));
                    }
                }
            }
            (n, edges, false, "sparse6")
        }
        _ => return Err(PyValueError::new_err("unsupported record")),
    })
}

/// Encode a graph as one record with a newline. ``format`` is ``"graph6"``
/// (undirected, no loops), ``"sparse6"`` (undirected, loops allowed) or
/// ``"digraph6"`` (any graph; an undirected one is written with both arcs).
#[pyfunction]
#[pyo3(signature = (n, edges, format, *, directed=false))]
fn encode<'py>(
    py: Python<'py>,
    n: usize,
    edges: Edges,
    format: &str,
    directed: bool,
) -> PyResult<Bound<'py, PyBytes>> {
    if let Some(&(u, v)) = edges.iter().find(|&&(u, v)| u >= n || v >= n) {
        return Err(PyValueError::new_err(format!(
            "edge ({u}, {v}) has a vertex outside 0..{n}"
        )));
    }
    let mut out = Vec::new();
    let written = match format {
        "graph6" | "sparse6" if directed => {
            return Err(PyValueError::new_err(format!(
                "{format} encodes undirected graphs only; use digraph6"
            )));
        }
        "graph6" => {
            if edges.iter().any(|&(u, v)| u == v) {
                return Err(PyValueError::new_err(
                    "graph6 cannot encode loops; use sparse6",
                ));
            }
            let mut graph = DenseGraph::new(n);
            for &(u, v) in &edges {
                graph.add_edge(u, v);
            }
            write_graph6(&graph, &mut out)
        }
        "sparse6" => graph6::write_sparse6(&SparseGraph::from_edges(n, &edges), &mut out),
        "digraph6" => {
            let mut graph = DenseGraph::new_directed(n);
            for &(u, v) in &edges {
                graph.add_arc(u, v);
                if !directed {
                    graph.add_arc(v, u);
                }
            }
            graph6::write_digraph6(&graph, &mut out)
        }
        _ => {
            return Err(PyValueError::new_err(format!(
                "unknown format {format:?}; expected graph6, sparse6 or digraph6"
            )));
        }
    };
    written.map_err(|error| PyValueError::new_err(error.to_string()))?;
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
    m.add_class::<IndexedEdges>()?;
    m.add_function(wrap_pyfunction!(index_edges, m)?)?;
    m.add_function(wrap_pyfunction!(index_adjacency, m)?)?;
    m.add_function(wrap_pyfunction!(index_edge_array, m)?)?;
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
    m.add_function(wrap_pyfunction!(parse_record, m)?)?;
    m.add_function(wrap_pyfunction!(encode, m)?)?;
    m.add_class::<PyPermutationGroup>()?;
    m.add_function(wrap_pyfunction!(automorphism_group_py, m)?)?;
    m.add_function(wrap_pyfunction!(automorphism_group_edge_colored, m)?)?;
    Ok(())
}
