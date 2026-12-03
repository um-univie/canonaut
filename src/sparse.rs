//! Sparse nauty 2.8.9 graph operations (nausparse.c, Brendan McKay).
//!
//! The shared search treats graph slices as opaque dispatch arguments. This
//! backend packs CSR into `n + 1` row offsets followed by `u32` neighbor IDs
//! (see `LANES`). Input rows are sorted and duplicate-free; canonical rows
//! need not be sorted until export. This keeps both input and output O(n + e), without changing the
//! dense dispatch ABI or interpreting a Rust struct through a pointer cast.

use crate::refine::GraphContext;
use crate::structs::{BitSetOpsMSB0, manager::DispatchVec};
use crate::utilities::{cleanup, mash};

// Unchecked slice access for the refinement loops, checked in debug builds.
// Every index used with these is a lab position or a vertex below n; the
// invariants each function relies on are stated where it starts.
macro_rules! at {
    ($s:expr, $i:expr) => {{
        let i = $i;
        debug_assert!(i < $s.len());
        // SAFETY: the caller's invariants keep `i` in bounds.
        unsafe { *$s.get_unchecked(i) }
    }};
}
macro_rules! put {
    ($s:expr, $i:expr, $v:expr) => {{
        let i = $i;
        let v = $v;
        debug_assert!(i < $s.len());
        // SAFETY: the caller's invariants keep `i` in bounds.
        unsafe { *$s.get_unchecked_mut(i) = v }
    }};
}

// Neighbour IDs are u32 (as nausparse's `int *e`) and row offsets usize
// (its `size_t *v`), so the edge count is not limited to 2^32. The packed
// graph is one usize slice for the dispatch ABI: n + 1 offsets, then the
// neighbours, LANES to a word. Offsets index the whole slice viewed as u32.
const LANES: usize = size_of::<usize>() / size_of::<u32>();
const _: () = assert!(LANES * size_of::<u32>() == size_of::<usize>());

/// The u32 index of the first neighbour of a packed graph with n vertices.
pub(crate) const fn neighbour_base(n: usize) -> usize {
    (n + 1) * LANES
}

/// Words a packed graph with n vertices and `edges` neighbour entries needs.
pub(crate) fn packed_len(n: usize, edges: usize) -> usize {
    (n + 1)
        .checked_add(edges.div_ceil(LANES))
        .expect("sparse storage size overflow")
}

/// `words` viewed as u32s, LANES to a word.
#[inline(always)]
pub(crate) fn as_u32(words: &[usize]) -> &[u32] {
    // SAFETY: u32 has no invalid bit patterns and its alignment divides
    // usize's; the view covers exactly the same initialised bytes.
    unsafe { std::slice::from_raw_parts(words.as_ptr().cast(), words.len() * LANES) }
}

/// `words` viewed as u32s, for writing.
#[inline(always)]
fn as_u32_mut(words: &mut [usize]) -> &mut [u32] {
    // SAFETY: as in `as_u32`; `words` is borrowed mutably and exclusively.
    unsafe { std::slice::from_raw_parts_mut(words.as_mut_ptr().cast(), words.len() * LANES) }
}

/// The offsets and the neighbour storage (indexed from 0) of a packed graph
/// with n vertices, for writing.
pub(crate) fn split_packed_mut(packed: &mut [usize], n: usize) -> (&mut [usize], &mut [u32]) {
    let (offsets, tail) = packed.split_at_mut(n + 1);
    let len = tail.len() * LANES;
    // SAFETY: as in `as_u32`; `tail` is borrowed mutably and exclusively.
    let tail = unsafe { std::slice::from_raw_parts_mut(tail.as_mut_ptr().cast(), len) };
    (offsets, tail)
}

/// Row `v` without bounds checks. `graph` must be a packed graph as built by
/// the sparse manager: `v < n`, offsets nondecreasing and within the u32
/// view. Both the input packing and `update_canonical_graph` guarantee this.
#[inline(always)]
fn row(graph: &[usize], v: usize) -> &[u32] {
    let start = at!(graph, v);
    let end = at!(graph, v + 1);
    let words = as_u32(graph);
    debug_assert!(start <= end && end <= words.len());
    // SAFETY: the packed layout keeps start <= end <= words.len().
    unsafe { words.get_unchecked(start..end) }
}

pub(crate) const DISPATCH_SPARSE: DispatchVec = DispatchVec {
    is_automorphism: Some(is_automorphism),
    test_canonical_labeling: Some(test_canonical_labeling),
    update_canonical_graph: Some(update_canonical_graph),
    refine: Some(refine),
    refine1: Some(refine),
    cheap_automorphism_check: Some(crate::refine::cheap_automorphism_check),
    target_cell: Some(target_cell),
    freedyn: None,
    init: None,
    cleanup: None,
};

// Sparse-only scratch uses the existing graph-operation workspace. Keeping
// GraphContext's layout unchanged avoids increasing dense managers' footprint.
// A generation counter, two stamp bases and fourteen n-element arrays replace
// nausparse's globals.
//
// The fields refinement reads together are interleaved, two words per
// vertex and four per cell, so that a hot loop needs few base pointers.
// With separate arrays the loops ran out of registers and reloaded their
// pointers from the stack on every iteration. Hit counts stay a dense
// array: a repeat hit touches nothing else.
const WORKSPACE_ARRAYS: usize = 14;
const VSTRIDE: usize = 2;
const STRIDE: usize = 4;
// Per vertex: its cell (stamped, see `cell_at`) and its position in lab
// (refinement only; valid for the cells whose VALID is the current cell
// base).
const CELL: usize = 0;
const POS: usize = 1;
// Per cell start (refinement only): the cell's end, the first position of
// its hit vertices (or their number), and the cell base when its vertices'
// POS was last made current. A scan that reorders a cell leaves POS stale
// until a move into the cell needs it (see `ensure_positions`). The fourth
// word is spare.
const END: usize = 0;
const FILL: usize = 1;
const VALID: usize = 2;

// Field `f` of vertex `i`.
macro_rules! vget {
    ($s:expr, $i:expr, $f:expr) => {
        at!($s, VSTRIDE * ($i) + $f)
    };
}
macro_rules! vset {
    ($s:expr, $i:expr, $f:expr, $v:expr) => {
        put!($s, VSTRIDE * ($i) + $f, $v)
    };
}
// Field `f` of cell `i`.
macro_rules! get {
    ($s:expr, $i:expr, $f:expr) => {
        at!($s, STRIDE * ($i) + $f)
    };
}
macro_rules! set {
    ($s:expr, $i:expr, $f:expr, $v:expr) => {
        put!($s, STRIDE * ($i) + $f, $v)
    };
}

// Header words: the mark epoch, the cell and count stamp bases, the cell
// base and level of the partition the last refinement produced, and the
// cell base its snapshot was taken under.
const HEADER: usize = 6;

pub(crate) fn prepare_workspace(context: &mut GraphContext, n: usize) {
    let len = n
        .checked_mul(WORKSPACE_ARRAYS)
        .and_then(|v| v.checked_add(HEADER))
        .expect("sparse workspace size overflow");
    // Array boundaries change with n, so stale entries could then read as
    // current marks or cell indices: clear once. With the same n, marks and
    // cell indices from earlier calls are below the current generation or
    // base, and the other fields are written before they are read, so
    // repeated calls skip the O(n) clear.
    if context.dense_workspace.len() != len {
        context.dense_workspace.clear();
        context.dense_workspace.resize(len, 0);
    }
}

struct WorkQueue<'a> {
    storage: &'a mut [usize],
    len: usize,
}
// Every queue holds distinct cells, cell starts or vertices, so at most n
// entries: `len` never exceeds its storage's length.
impl WorkQueue<'_> {
    fn clear(&mut self) {
        self.len = 0;
    }
    #[inline(always)]
    fn push(&mut self, value: usize) {
        put!(self.storage, self.len, value);
        self.len += 1;
    }
    fn pop(&mut self) -> Option<usize> {
        if self.len == 0 {
            None
        } else {
            self.len -= 1;
            Some(at!(self.storage, self.len))
        }
    }
    fn swap_remove(&mut self, index: usize) -> usize {
        assert!(index < self.len);
        let value = at!(self.storage, index);
        self.len -= 1;
        put!(self.storage, index, at!(self.storage, self.len));
        value
    }
}
impl std::ops::Deref for WorkQueue<'_> {
    type Target = [usize];
    #[inline(always)]
    fn deref(&self) -> &[usize] {
        debug_assert!(self.len <= self.storage.len());
        // SAFETY: len never exceeds the storage's length (see above).
        unsafe { self.storage.get_unchecked(..self.len) }
    }
}
impl std::ops::DerefMut for WorkQueue<'_> {
    #[inline(always)]
    fn deref_mut(&mut self) -> &mut [usize] {
        debug_assert!(self.len <= self.storage.len());
        // SAFETY: as in `deref`.
        unsafe { self.storage.get_unchecked_mut(..self.len) }
    }
}

/// Vertex `v`'s cell: its start in lab (for refinement) or its index among
/// the non-singleton cells (for target selection), or n for a singleton.
///
/// Entries are stored offset by a base that grows with every
/// `advance_cells`, so entries from earlier calls read as singletons. Only
/// vertices in non-singleton cells need writing, not all n.
#[inline(always)]
fn cell_at(vertices: &[usize], v: usize, base: usize, n: usize) -> usize {
    // Current entries are base + cell with cell < n; earlier ones are below
    // base, since each base exceeds the last by n + 1; singletons hold 0.
    // An earlier entry wraps to n or more when the base is subtracted.
    let cell = vget!(vertices, v, CELL).wrapping_sub(base);
    cell.min(n)
}

struct SparseWorkspace<'a> {
    // VSTRIDE words per vertex: CELL, POS.
    vertices: &'a mut [usize],
    // Hit counts from a non-singleton splitter, stored as count_base +
    // count: entries below count_base are from earlier splitters and mean 0.
    counts: &'a mut [usize],
    // STRIDE words per cell start: END, FILL, VALID.
    cell_data: &'a mut [usize],
    // Marks for automorphism and canonical-labeling tests, current when
    // equal to the epoch. Dense, since those tests sweep them per row.
    marks: &'a mut [usize],
    hits: &'a mut [usize],
    active: WorkQueue<'a>,
    hit_cells: WorkQueue<'a>,
    // The vertices a splitter cell reaches (refinement).
    touched: WorkQueue<'a>,
    // Scratch for sorting a fragment (refinement).
    buffer: &'a mut [usize],
    // The partition the last refinement produced, one `snapshot_entry` per
    // position (n u32s, in the first half): see `patch_cells`.
    snapshot: &'a mut [usize],
    epoch: &'a mut usize,
    cell_base_slot: &'a mut usize,
    cell_base: usize,
    // Hit counts from a non-singleton splitter are stored as count_base +
    // count: entries below count_base are from earlier splitters and mean 0.
    count_base: &'a mut usize,
    // The cell base (0 for none) and level of the last refinement's result:
    // while cell_base still equals it, every vertex's CELL and every
    // non-singleton cell's END describe that partition.
    refined_base: &'a mut usize,
    refined_level: &'a mut usize,
    // The refined_base that `snapshot` was taken under, or 0: refinement
    // skips the snapshot when no later call would patch from it.
    snapshot_base: &'a mut usize,
}
impl<'a> SparseWorkspace<'a> {
    fn borrow(storage: &'a mut [usize], n: usize) -> Self {
        // One check, which lets the splits below drop theirs.
        assert!(
            storage.len() >= HEADER + WORKSPACE_ARRAYS * n,
            "sparse workspace"
        );
        let (epoch, rest) = storage.split_first_mut().expect("sparse workspace");
        let (cell_base_slot, rest) = rest.split_first_mut().expect("sparse workspace");
        let (count_base, rest) = rest.split_first_mut().expect("sparse workspace");
        let (refined_base, rest) = rest.split_first_mut().expect("sparse workspace");
        let (refined_level, rest) = rest.split_first_mut().expect("sparse workspace");
        let (snapshot_base, rest) = rest.split_first_mut().expect("sparse workspace");
        let (vertices, rest) = rest.split_at_mut(VSTRIDE * n);
        let (counts, rest) = rest.split_at_mut(n);
        let (cell_data, rest) = rest.split_at_mut(STRIDE * n);
        let (marks, rest) = rest.split_at_mut(n);
        let (hits, rest) = rest.split_at_mut(n);
        let (active, rest) = rest.split_at_mut(n);
        let (hit_cells, rest) = rest.split_at_mut(n);
        let (touched, rest) = rest.split_at_mut(n);
        let (buffer, snapshot) = rest.split_at_mut(n);
        let cell_base = *cell_base_slot;
        let queue = |storage| WorkQueue { storage, len: 0 };
        Self {
            vertices,
            counts,
            cell_data,
            marks,
            hits,
            active: queue(active),
            hit_cells: queue(hit_cells),
            touched: queue(touched),
            buffer,
            snapshot,
            epoch,
            cell_base_slot,
            cell_base,
            count_base,
            refined_base,
            refined_level,
            snapshot_base,
        }
    }
    fn n(&self) -> usize {
        self.hits.len()
    }
    /// Starts a new cell index; every vertex then reads as a singleton.
    fn advance_cells(&mut self) {
        let step = self.n() + 1;
        if *self.cell_base_slot > usize::MAX - 2 * step {
            for v in 0..self.n() {
                self.vertices[VSTRIDE * v + CELL] = 0;
                self.cell_data[STRIDE * v + VALID] = 0;
            }
            *self.cell_base_slot = 0;
            *self.refined_base = 0;
            *self.snapshot_base = 0;
        }
        *self.cell_base_slot += step;
        self.cell_base = *self.cell_base_slot;
    }
    #[cfg(test)]
    fn cell(&self, v: usize) -> usize {
        cell_at(self.vertices, v, self.cell_base, self.n())
    }
    #[inline(always)]
    fn set_cell(&mut self, v: usize, cell: usize) {
        vset!(self.vertices, v, CELL, self.cell_base + cell);
    }
    #[inline(always)]
    fn single(&mut self, v: usize) {
        // Every base is at least n + 1, so 0 is never current.
        vset!(self.vertices, v, CELL, 0);
    }
    /// Starts a new splitter's counts; every count, and every cell's hit
    /// tally in FILL, then reads as 0.
    ///
    /// The step is n + 2, so every base exceeds `dense(n)` = n + 1 and any
    /// position, as well as base + k for the previous base and k <= n.
    fn advance_counts(&mut self) -> usize {
        let step = self.n() + 2;
        if *self.count_base > usize::MAX - 2 * step {
            for v in 0..self.n() {
                self.counts[v] = 0;
                self.cell_data[STRIDE * v + FILL] = 0;
            }
            *self.count_base = 0;
        }
        *self.count_base += step;
        *self.count_base
    }
    fn reset_marks(&mut self) {
        if *self.epoch == usize::MAX {
            for c in 0..self.n() {
                self.marks[c] = 0;
            }
            *self.epoch = 1;
        } else {
            *self.epoch += 1;
        }
    }
}

/// Writes the packed canonical graph to `output` with sorted rows.
///
/// Undirected rows are symmetric, so row w lists every v whose row holds w:
/// appending v in increasing order fills each row already sorted, in
/// O(n + e). Digraph rows are sorted one by one. `canonical` comes from
/// `update_canonical_graph`, so it is a well-formed packed graph.
#[inline(never)]
pub(crate) fn export_canonical(
    canonical: &[usize],
    n: usize,
    directed: bool,
    output: &mut crate::structs::SparseGraph,
    fill: &mut Vec<usize>,
) {
    let base = neighbour_base(n);
    // The search writes no offsets for the empty graph.
    let edges = if n == 0 { 0 } else { canonical[n] - base };
    output.number_of_vertices = n as u32;
    output.number_of_directed_edges = edges;
    output.edge_indices.clear();
    output
        .edge_indices
        .extend(canonical[..n].iter().map(|&o| o - base));
    output.vertex_out_degrees.clear();
    output
        .vertex_out_degrees
        .extend(canonical[..=n].windows(2).map(|w| (w[1] - w[0]) as u32));
    output.adjacency_list.resize(edges, 0);
    output.weights = None;
    let adjacency = &mut output.adjacency_list[..];
    if directed {
        adjacency.copy_from_slice(&as_u32(canonical)[base..base + edges]);
        for v in 0..n {
            let start = output.edge_indices[v];
            let degree = output.vertex_out_degrees[v] as usize;
            adjacency[start..start + degree].sort_unstable();
        }
    } else {
        fill.clear();
        fill.extend_from_slice(&output.edge_indices);
        // Row w receives exactly its degree entries, so fill[w] stays
        // within adjacency, and every w is a vertex below n.
        for v in 0..n {
            for &w in row(canonical, v) {
                let w = w as usize;
                let slot = at!(fill, w);
                put!(adjacency, slot, v as u32);
                put!(fill, w, slot + 1);
            }
        }
    }
}

// nauty's isautom_sg: mark the images of i's neighbours, then check that
// p(i)'s row is exactly the marked set. Rows hold no repeated neighbour, so
// equal lengths make that a bijection. O(n + e), as in C.
fn is_automorphism(
    graph: &[usize],
    p: &[u32],
    digraph: bool,
    _m: u32,
    n: u32,
    context: &mut GraphContext,
) -> bool {
    let n = n as usize;
    let p = &p[..n];
    // One vectorised check covers every image used below; neighbours are
    // below n by the packed-graph invariant.
    assert!(all_below(p, n), "permutation image out of range");
    let work = SparseWorkspace::borrow(&mut context.dense_workspace, n);
    // Marks equal to the epoch are current. It stays in a register here,
    // as reset_marks would reload it for every row.
    let marks = &mut *work.marks;
    let mut epoch = *work.epoch;
    let mut automorphism = true;
    for i in 0..n {
        let pi = at!(p, i) as usize;
        if pi == i && !digraph {
            continue;
        }
        let row_i = row(graph, i);
        let image = row(graph, pi);
        if row_i.len() != image.len() {
            automorphism = false;
            break;
        }
        if epoch == usize::MAX {
            marks.fill(0);
            epoch = 0;
        }
        epoch += 1;
        for &v in row_i {
            put!(marks, at!(p, v as usize) as usize, epoch);
        }
        if image.iter().any(|&w| at!(marks, w as usize) != epoch) {
            automorphism = false;
            break;
        }
    }
    *work.epoch = epoch;
    automorphism
}

fn test_canonical_labeling(
    graph: &[usize],
    canonical: &[usize],
    lab: &mut [u32],
    same_rows: &mut u32,
    _m: u32,
    n: u32,
    context: &mut GraphContext,
) -> i32 {
    let n = n as usize;
    let lab = &lab[..n];
    let mut work = SparseWorkspace::borrow(&mut context.dense_workspace, n);
    // lab's inverse, in the dense scratch array. Checked writes: they also
    // confirm every label is below n.
    for (i, &v) in lab.iter().enumerate() {
        work.hits[v as usize] = i;
    }
    for (i, &v) in lab.iter().enumerate() {
        *same_rows = i as u32;
        let graph_row = row(graph, v as usize);
        let canon_row = row(canonical, i);
        if graph_row.len() != canon_row.len() {
            return if canon_row.len() < graph_row.len() {
                -1
            } else {
                1
            };
        }
        work.reset_marks();
        let epoch = *work.epoch;
        let marks = &mut *work.marks;
        let position = &*work.hits;
        for &v in canon_row {
            put!(marks, v as usize, epoch);
        }
        let mut minimum = n;
        for &v in graph_row {
            let k = at!(position, v as usize);
            if at!(marks, k) == epoch {
                put!(marks, k, 0);
            } else {
                minimum = minimum.min(k);
            }
        }
        if minimum != n {
            return if canon_row
                .iter()
                .any(|&k| at!(marks, k as usize) == epoch && (k as usize) < minimum)
            {
                -1
            } else {
                1
            };
        }
    }
    *same_rows = n as u32;
    0
}

fn update_canonical_graph(
    graph: &[usize],
    canonical: &mut [usize],
    lab: &[u32],
    same_rows: u32,
    _m: u32,
    n: u32,
    context: &mut GraphContext,
) {
    let n = n as usize;
    let lab = &lab[..n];
    let work = SparseWorkspace::borrow(&mut context.dense_workspace, n);
    // lab's inverse, in the dense scratch array. Checked writes: they also
    // confirm every label is below n.
    let inverse = work.hits;
    for (i, &v) in lab.iter().enumerate() {
        inverse[v as usize] = i;
    }
    let start = same_rows as usize;
    let base = neighbour_base(n);
    let (offsets, neighbours) = split_packed_mut(canonical, n);
    let mut next = if start == 0 { base } else { offsets[start] };
    // `next` stays in bounds only while lab has no repeats, which this
    // function does not check, so its writes stay checked.
    for (offset, &u) in offsets[start..n].iter_mut().zip(&lab[start..]) {
        *offset = next;
        for &v in row(graph, u as usize) {
            neighbours[next - base] = at!(inverse, v as usize) as u32;
            next += 1;
        }
    }
    offsets[n] = next;
}

fn distances(graph: &[usize], root: usize, hits: &mut [usize], queue: &mut WorkQueue<'_>) {
    let n = hits.len();
    hits.fill(n);
    hits[root] = 0;
    // Each vertex enters the queue once, when first reached, so the queue
    // never holds more than n entries.
    let order = &mut *queue.storage;
    order[0] = root;
    let (mut head, mut tail) = (0, 1);
    while tail < n && head < tail {
        let v = at!(order, head);
        head += 1;
        let next = at!(hits, v) + 1;
        for &w in row(graph, v) {
            let w = w as usize;
            if at!(hits, w) == n {
                put!(hits, w, next);
                put!(order, tail, w);
                tail += 1;
            }
        }
    }
}

// Split one cell by HITS, retaining nausparse's fragment order, active queue
// policy, and hash operations. The distance prepass has slightly different
// hash operations from ordinary refinement.
//
// Invariants (from `refine`): lab and ptn have length n, every lab entry is a
// vertex below n, and ptn[n - 1] <= level, so walking a cell from `start`
// while ptn > level stays below n.
#[allow(clippy::too_many_arguments)]
fn split_by_counts<const DISTANCE_PASS: bool>(
    lab: &mut [u32],
    ptn: &mut [u32],
    level: u32,
    cells: &mut u32,
    active: &mut [usize],
    code: &mut i64,
    start: usize,
    work: &mut SparseWorkspace<'_>,
) -> usize {
    let distance_pass = DISTANCE_PASS;
    // The distance prepass splits by distance (in hits); refinement by hit
    // counts, stored as count_base + count, where anything below count_base
    // means 0. max(stored, count_base) orders them as the counts do.
    let count_base = *work.count_base;
    macro_rules! weight {
        ($v:expr) => {{
            let v = $v as usize;
            if distance_pass {
                at!(work.hits, v)
            } else {
                at!(work.counts, v).max(count_base)
            }
        }};
    }
    // END is kept for every non-singleton cell, so the scans below are
    // counted loops rather than walks along ptn.
    let end = get!(work.cell_data, start, END);
    debug_assert!(end <= lab.len() && at!(ptn, end - 1) <= level);
    *code = mash(*code, start as i64);
    let cell = &mut lab[start..end];
    let mut w1 = weight!(at!(cell, 0));
    let mut v2 = 1;
    while v2 < cell.len() && weight!(at!(cell, v2)) == w1 {
        v2 += 1;
    }
    if v2 == cell.len() {
        return end;
    }
    let mut w2 = usize::MAX;
    let mut v3 = v2;
    let scan_from = v2;
    for j in scan_from..cell.len() {
        let vertex = at!(cell, j);
        let w3 = weight!(vertex);
        if w3 == w1 {
            put!(cell, j, at!(cell, v3));
            put!(cell, v3, at!(cell, v2));
            put!(cell, v2, vertex);
            v2 += 1;
            v3 += 1;
        } else if w3 == w2 {
            put!(cell, j, at!(cell, v3));
            put!(cell, v3, vertex);
            v3 += 1;
        } else if w3 < w1 {
            put!(cell, j, at!(cell, v2));
            put!(cell, v2, at!(cell, 0));
            put!(cell, 0, vertex);
            v3 = v2 + 1;
            v2 = 1;
            w2 = w1;
            w1 = w3;
        } else if w3 < w2 {
            put!(cell, j, at!(cell, v2));
            put!(cell, v2, vertex);
            v3 = v2 + 1;
            w2 = w3;
        }
    }
    let (v2, v3, j) = (start + v2, start + v3, end);
    if !distance_pass {
        // Back to counts, for the codes.
        w1 -= count_base;
        if w2 != usize::MAX {
            w2 -= count_base;
        }
    }
    *code = mash(*code, if distance_pass { w2 } else { w1 } as i64);
    *code = mash(*code, v2 as i64);
    if j == v2 {
        return j;
    }
    if v2 == start + 1 {
        work.single(at!(lab, start) as usize);
    }
    if v3 == v2 + 1 {
        work.single(at!(lab, v2) as usize);
    } else {
        for p in v2..v3 {
            work.set_cell(at!(lab, p) as usize, v2);
        }
    }
    *cells += 1;
    put!(ptn, v2 - 1, level);
    // The scan reordered the cell: its fragments' POS is stale.
    set!(work.cell_data, start, END, v2);
    set!(work.cell_data, start, VALID, 0);
    set!(work.cell_data, v2, END, v3);
    set!(work.cell_data, v2, VALID, 0);
    // Fragments of a scanned cell are not moved into this round.
    set!(work.cell_data, start, FILL, dense(lab.len()));
    set!(work.cell_data, v2, FILL, dense(lab.len()));
    if j == v3 {
        activate_smaller(active, &mut work.active, start, v2, v3);
        return j;
    }
    if !distance_pass {
        *code = mash(*code, v3 as i64);
    }
    // Fragments past the second have weights above w2 >= 0, so their stored
    // values order them. In the distance pass hit_cells (the BFS queue) is
    // free by now, otherwise hits is. touched may still be needed by
    // `move_touched`, so the sort has its own buffer.
    if distance_pass {
        let hits = &*work.hits;
        sort_by_counts(
            &mut lab[v3..j],
            |v| at!(hits, v),
            work.hit_cells.storage,
            work.buffer,
        );
    } else {
        let counts = &*work.counts;
        sort_by_counts(&mut lab[v3..j], |v| at!(counts, v), work.hits, work.buffer);
    }
    work.active.push(v2);
    add_to_set(active, v2);
    let (mut bigpos, mut bigsize) = if v2 - start >= v3 - v2 {
        (None, v2 - start)
    } else {
        if !distance_pass {
            *code = mash(*code, (v3 - v2) as i64);
        }
        (Some(work.active.len() - 1), v3 - v2)
    };
    let mut k = v3 - 1;
    while k < j - 1 {
        put!(ptn, k, level);
        if distance_pass {
            *code = mash(*code, k as i64);
        }
        *cells += 1;
        let first = k + 1;
        add_to_set(active, first);
        work.active.push(first);
        let w = weight!(at!(lab, first));
        if !distance_pass {
            *code = mash(*code, (w - count_base) as i64);
        }
        k = first;
        while k < j - 1 && weight!(at!(lab, k + 1)) == w {
            k += 1;
            work.set_cell(at!(lab, k) as usize, first);
        }
        let size = k - first + 1;
        set!(work.cell_data, first, END, k + 1);
        set!(work.cell_data, first, VALID, 0);
        set!(work.cell_data, first, FILL, dense(lab.len()));
        if size == 1 {
            work.single(at!(lab, first) as usize);
        } else {
            work.set_cell(at!(lab, first) as usize, first);
            if size > bigsize {
                bigsize = size;
                bigpos = Some(work.active.len() - 1);
            }
        }
    }
    if let Some(pos) = bigpos.filter(|_| !in_set(active, start)) {
        if distance_pass {
            *code = mash(*code, pos as i64);
        }
        remove_from_set(active, work.active[pos]);
        add_to_set(active, start);
        work.active[pos] = start;
    }
    j
}

// Every count base exceeds this, as well as every position (see
// `advance_counts`).
#[inline(always)]
fn dense(n: usize) -> usize {
    n + 1
}

// Makes POS current for the cell starting at `cell`, if a scan left it stale.
#[inline(always)]
fn ensure_positions(
    lab: &[u32],
    vertices: &mut [usize],
    cell_data: &mut [usize],
    cell: usize,
    base: usize,
) {
    if get!(cell_data, cell, VALID) != base {
        for p in cell..get!(cell_data, cell, END) {
            vset!(vertices, at!(lab, p) as usize, POS, p);
        }
        set!(cell_data, cell, VALID, base);
    }
}

// A position's snapshot entry: its vertex, and in the top bit whether it
// closes its cell. Labels are below n <= 2^31.
const CLOSES: u32 = 1 << 31;
const PATCH_FACTOR: usize = 4;
const PATCH_SPREAD: usize = 4;

// Whether patching the cell index (which compares all n positions) beats
// rebuilding it (which skips runs of singletons) for a partition of `cells`
// cells: only while a good share of the vertices are in non-singleton
// cells, of which there are at least n - cells.
#[inline(always)]
fn worth_patching(n: usize, cells: usize) -> bool {
    PATCH_SPREAD * n.saturating_sub(cells) >= n
}
#[inline(always)]
fn snapshot_entry(vertex: u32, ptn: u32, level: u32) -> u32 {
    vertex | (u32::from(ptn <= level) << 31)
}

// Brings the cell index of the last refinement's partition, recorded in
// `snapshot`, up to date with (lab, ptn) at `level`, when that partition
// only differs from it by vertices swapped within cells and cells split, as
// after an individualization. The differences are found 16 positions at a
// time, so a call costs about n / 8 instructions plus the size of the split
// cells, where indexing every cell costs a few per vertex. Returns false
// otherwise, leaving an index that the caller rebuilds under a new base.
#[inline(never)]
fn patch_cells(lab: &[u32], ptn: &[u32], level: u32, work: &mut SparseWorkspace<'_>) -> bool {
    const CHUNK: usize = 16;
    let n = lab.len();
    let base = work.cell_base;
    let old = &as_u32(work.snapshot)[..n];
    let moved = &mut *work.touched.storage;
    let closed = &mut *work.hit_cells.storage;
    let (mut moves, mut splits) = (0, 0);
    let mut p = 0;
    while p < n {
        let width = CHUNK.min(n - p);
        // Bit k: position p + k holds another vertex or closes a cell
        // differently.
        let mut changed = 0u32;
        let differs =
            |q: usize| u32::from(snapshot_entry(at!(lab, q), at!(ptn, q), level) != at!(old, q));
        if width == CHUNK {
            for k in 0..CHUNK {
                changed |= differs(p + k) << k;
            }
        } else {
            for k in 0..width {
                changed |= differs(p + k) << k;
            }
        }
        while changed != 0 {
            let q = p + changed.trailing_zeros() as usize;
            changed &= changed - 1;
            let (now, then) = (snapshot_entry(at!(lab, q), at!(ptn, q), level), at!(old, q));
            if (now ^ then) & !CLOSES != 0 {
                put!(moved, moves, q);
                moves += 1;
            }
            if (now ^ then) & CLOSES != 0 {
                if then & CLOSES != 0 {
                    return false; // cells merged
                }
                put!(closed, splits, q);
                splits += 1;
            }
        }
        p += width;
    }
    let (vertices, cell_data) = (&mut *work.vertices, &mut *work.cell_data);
    // A position's vertex may only change within a non-singleton cell. As
    // both labs are permutations, every cell then keeps its vertices.
    for &q in &moved[..moves] {
        let slot = vget!(vertices, (at!(old, q) & !CLOSES) as usize, CELL);
        if slot < base || vget!(vertices, at!(lab, q) as usize, CELL) != slot {
            return false;
        }
    }
    for &q in &moved[..moves] {
        vset!(vertices, at!(lab, q) as usize, POS, q);
    }
    // Close a cell at each new boundary q, in order: [start, q] and
    // [q + 1, end), restamping the second.
    for &q in &closed[..splits] {
        let slot = vget!(vertices, at!(lab, q) as usize, CELL);
        if slot < base {
            return false;
        }
        let start = slot - base;
        let end = get!(cell_data, start, END);
        let next = q + 1;
        if next >= end {
            return false;
        }
        set!(cell_data, start, END, next);
        if next - start == 1 {
            vset!(vertices, at!(lab, start) as usize, CELL, 0);
        }
        if end - next == 1 {
            vset!(vertices, at!(lab, next) as usize, CELL, 0);
        } else {
            for r in next..end {
                vset!(vertices, at!(lab, r) as usize, CELL, base + next);
            }
            set!(cell_data, next, END, end);
            set!(cell_data, next, VALID, get!(cell_data, start, VALID));
        }
    }
    true
}

// Whether the cell index describes (lab, ptn) at `level`: every vertex's
// cell, every non-singleton cell's end, and the positions of cells whose
// VALID is current.
fn index_matches(lab: &[u32], ptn: &[u32], level: u32, work: &SparseWorkspace<'_>) -> bool {
    let n = lab.len();
    let base = work.cell_base;
    let mut start = 0;
    for p in 0..n {
        let v = lab[p] as usize;
        let single = ptn[p] <= level && (p == 0 || ptn[p - 1] <= level);
        let cell = cell_at(work.vertices, v, base, n);
        if single {
            if cell != n {
                return false;
            }
        } else {
            let end = work.cell_data[STRIDE * start + END];
            let valid = work.cell_data[STRIDE * start + VALID] == base;
            if cell != start || (ptn[p] <= level && end != p + 1) {
                return false;
            }
            if valid && work.vertices[VSTRIDE * v + POS] != p {
                return false;
            }
        }
        if ptn[p] <= level {
            start = p + 1;
        }
    }
    true
}

// Moves vertex `v` to lab position `target`, keeping POS lab's inverse.
#[inline(always)]
fn move_to(lab: &mut [u32], vertices: &mut [usize], v: usize, target: usize) {
    let from = vget!(vertices, v, POS);
    let other = at!(lab, target);
    put!(lab, from, other);
    vset!(vertices, other as usize, POS, from);
    put!(lab, target, v as u32);
    vset!(vertices, v, POS, target);
}

// Records lab's inverse and every non-singleton cell's end.
fn index_cells(lab: &[u32], ptn: &[u32], level: u32, work: &mut SparseWorkspace<'_>) {
    let n = lab.len();
    let mut i = 0;
    while i < n {
        let start = i;
        loop {
            vset!(work.vertices, at!(lab, i) as usize, POS, i);
            let more = at!(ptn, i) > level;
            i += 1;
            if !more {
                break;
            }
        }
        set!(work.cell_data, start, END, i);
        set!(work.cell_data, start, VALID, work.cell_base);
    }
}

// The active set: a bitset (MSB first, as nauty's) of at least n bits,
// which refine checks once, and every index below n.
#[inline(always)]
fn in_set(set: &[usize], i: usize) -> bool {
    at!(set, i / usize::BITS as usize) & (1 << (usize::BITS - 1) >> (i % usize::BITS as usize)) != 0
}
#[inline(always)]
fn add_to_set(set: &mut [usize], i: usize) {
    let word = i / usize::BITS as usize;
    put!(
        set,
        word,
        at!(set, word) | (1 << (usize::BITS - 1) >> (i % usize::BITS as usize))
    );
}
#[inline(always)]
fn remove_from_set(set: &mut [usize], i: usize) {
    let word = i / usize::BITS as usize;
    put!(
        set,
        word,
        at!(set, word) & !(1 << (usize::BITS - 1) >> (i % usize::BITS as usize))
    );
}

// Pushes the cell that starts at `start` or `v2`, as nausparse does after a
// split into two fragments, [start, v2) and [v2, v3).
#[inline(always)]
fn activate_smaller(
    active: &mut [usize],
    queue: &mut WorkQueue<'_>,
    start: usize,
    v2: usize,
    v3: usize,
) {
    let add = if v2 - start <= v3 - v2 && !in_set(active, start) {
        start
    } else {
        v2
    };
    add_to_set(active, add);
    queue.push(add);
}

// Splits the hit cell [start, end) by hit count, where lab[start..fill]
// were not hit (count 0) and lab[fill..end] were, with counts stored as
// `count_base + count`.
//
// nausparse walks the whole cell to do this. Only the order of cells, not
// the order of vertices inside a cell, reaches the partition, the codes or
// the search, so sorting the hit vertices by count gives the same fragments
// in the same order. The codes and active queue updates below are
// split_by_counts' (non-distance) ones, fragment by fragment.
#[allow(clippy::too_many_arguments)]
fn split_hit_cell(
    lab: &mut [u32],
    ptn: &mut [u32],
    level: u32,
    cells: &mut u32,
    active: &mut [usize],
    code: &mut i64,
    start: usize,
    work: &mut SparseWorkspace<'_>,
) {
    let end = get!(work.cell_data, start, END);
    let fill = get!(work.cell_data, start, FILL);
    *code = mash(*code, start as i64);
    let base = *work.count_base;
    {
        let hit = &mut lab[fill..end];
        if hit.len() > 1 {
            let counts = &*work.counts;
            let key = |v: usize| at!(counts, v);
            if hit.len() <= 16 {
                insertion_sort_by(hit, key);
            } else {
                sort_by_counts(hit, key, work.hits, work.buffer);
            }
            for p in fill..end {
                vset!(work.vertices, at!(lab, p) as usize, POS, p);
            }
        }
    }
    macro_rules! count {
        ($p:expr) => {
            at!(work.counts, at!(lab, $p) as usize)
        };
    }
    let weight = |work: &SparseWorkspace<'_>, lab: &[u32], p: usize| {
        if p < fill {
            0
        } else {
            at!(work.counts, at!(lab, p) as usize) - base
        }
    };
    // Fragment ends: [start, v2) holds the smallest count w1, [v2, v3) the
    // next, and anything after that is further fragments.
    let w1 = weight(work, lab, start);
    let mut v2 = if fill > start { fill } else { start + 1 };
    while v2 < end && weight(work, lab, v2) == w1 {
        v2 += 1;
    }
    if v2 == end {
        return;
    }
    *code = mash(*code, w1 as i64);
    *code = mash(*code, v2 as i64);
    let w2 = weight(work, lab, v2);
    let mut v3 = v2 + 1;
    while v3 < end && weight(work, lab, v3) == w2 {
        v3 += 1;
    }
    if v2 == start + 1 {
        work.single(at!(lab, start) as usize);
    }
    if v3 == v2 + 1 {
        work.single(at!(lab, v2) as usize);
    } else {
        for p in v2..v3 {
            work.set_cell(at!(lab, p) as usize, v2);
        }
    }
    *cells += 1;
    put!(ptn, v2 - 1, level);
    // Moves and the sort above kept POS current: so it is for each fragment.
    set!(work.cell_data, start, END, v2);
    set!(work.cell_data, v2, END, v3);
    set!(work.cell_data, v2, VALID, work.cell_base);
    if v3 == end {
        activate_smaller(active, &mut work.active, start, v2, v3);
        return;
    }
    *code = mash(*code, v3 as i64);
    work.active.push(v2);
    add_to_set(active, v2);
    let (mut bigpos, mut bigsize) = if v2 - start >= v3 - v2 {
        (None, v2 - start)
    } else {
        *code = mash(*code, (v3 - v2) as i64);
        (Some(work.active.len() - 1), v3 - v2)
    };
    let mut first = v3;
    while first < end {
        put!(ptn, first - 1, level);
        *cells += 1;
        add_to_set(active, first);
        work.active.push(first);
        let w = count!(first);
        *code = mash(*code, (w - base) as i64);
        let mut last = first + 1;
        while last < end && count!(last) == w {
            last += 1;
        }
        let size = last - first;
        if size == 1 {
            work.single(at!(lab, first) as usize);
        } else {
            for p in first..last {
                work.set_cell(at!(lab, p) as usize, first);
            }
            if size > bigsize {
                bigsize = size;
                bigpos = Some(work.active.len() - 1);
            }
        }
        set!(work.cell_data, first, END, last);
        set!(work.cell_data, first, VALID, work.cell_base);
        first = last;
    }
    if let Some(pos) = bigpos.filter(|_| !in_set(active, start)) {
        remove_from_set(active, work.active[pos]);
        add_to_set(active, start);
        work.active[pos] = start;
    }
}

/// Sorts `lab` by `key`.
/// A counting sort when the keys span a range no wider than `lab`,
/// otherwise a comparison sort. `histogram` and `buffer` are n-long scratch.
fn sort_by_counts(
    lab: &mut [u32],
    key: impl Fn(usize) -> usize,
    histogram: &mut [usize],
    buffer: &mut [usize],
) {
    let (mut low, mut high) = (usize::MAX, 0);
    for &v in lab.iter() {
        let c = key(v as usize);
        low = low.min(c);
        high = high.max(c);
    }
    let span = high - low + 1;
    if span > lab.len() {
        lab.sort_unstable_by_key(|&v| key(v as usize));
        return;
    }
    // span <= lab.len() <= n, so the histogram fits; buffer holds lab.
    let histogram = &mut histogram[..span];
    histogram.fill(0);
    for (slot, &v) in buffer.iter_mut().zip(lab.iter()) {
        *slot = v as usize;
        let k = key(v as usize) - low;
        put!(histogram, k, at!(histogram, k) + 1);
    }
    let mut next = 0;
    for h in histogram.iter_mut() {
        let size = *h;
        *h = next;
        next += size;
    }
    for &v in &buffer[..lab.len()] {
        let k = key(v) - low;
        let slot = at!(histogram, k);
        put!(lab, slot, v as u32);
        put!(histogram, k, slot + 1);
    }
}

// Hit cells, usually a handful: insertion sort, as nauty's sortints does
// below its partition threshold.
fn sort_cells(cells: &mut [usize]) {
    if cells.len() > 12 {
        cells.sort_unstable();
        return;
    }
    for i in 1..cells.len() {
        let c = at!(cells, i);
        let mut j = i;
        while j > 0 && at!(cells, j - 1) > c {
            put!(cells, j, at!(cells, j - 1));
            j -= 1;
        }
        put!(cells, j, c);
    }
}

fn insertion_sort_by(lab: &mut [u32], key: impl Fn(usize) -> usize) {
    for i in 1..lab.len() {
        let v = at!(lab, i);
        let k = key(v as usize);
        let mut j = i;
        while j > 0 && key(at!(lab, j - 1) as usize) > k {
            put!(lab, j, at!(lab, j - 1));
            j -= 1;
        }
        put!(lab, j, v);
    }
}

/// Whether every one of `values` is below `bound`, as an OR of
/// comparisons: that vectorizes on every SIMD baseline, where an unsigned
/// maximum needs SSE4.1 on x86 and is emulated on plain x86-64.
#[inline(always)]
fn all_below(values: &[u32], bound: usize) -> bool {
    let bound = u32::try_from(bound).unwrap_or(u32::MAX);
    values
        .iter()
        .fold(0u32, |any, &value| any | u32::from(value >= bound))
        == 0
}

/// The first position from `i` whose cell continues past it (ptn > level),
/// or n. Scans 16 entries at a time, so long singleton runs stay cheap.
#[inline]
fn next_open(ptn: &[u32], mut i: usize, level: u32) -> usize {
    // Runs of singletons are mostly short: step through them, and switch to
    // 16-wide vector checks only for a long one (deep in a search).
    let n = ptn.len();
    let scalar_end = n.min(i + 32);
    while i < scalar_end {
        if at!(ptn, i) > level {
            return i;
        }
        i += 1;
    }
    while let Some(chunk) = ptn.get(i..i + 16) {
        if chunk.iter().copied().fold(0, u32::max) > level {
            break;
        }
        i += 16;
    }
    while i < n && at!(ptn, i) <= level {
        i += 1;
    }
    i
}

// The splitter loops below are separate functions so that their arrays stay
// in registers: inlined into `refine`, they reload them from the stack.

// Moves each neighbour of `vertex` (a singleton splitter) to the back of its
// cell, recording the hit cells; a row holds each neighbour once. FILL holds
// base + the first position of the cell's hit vertices, where base is a new
// count base: a value below it means the cell's first hit.
#[inline(always)]
fn move_neighbours(
    graph: &[usize],
    lab: &mut [u32],
    vertex: usize,
    work: &mut SparseWorkspace<'_>,
) {
    let base = work.advance_counts();
    let cell_base = work.cell_base;
    let (vertices, cell_data) = (&mut *work.vertices, &mut *work.cell_data);
    let hit_cells = &mut *work.hit_cells.storage;
    let mut hit = work.hit_cells.len;
    for &v in row(graph, vertex) {
        let v = v as usize;
        let slot = vget!(vertices, v, CELL);
        if slot < cell_base {
            continue; // a singleton
        }
        let cell = slot - cell_base;
        let fill = get!(cell_data, cell, FILL);
        let fill = if fill < base {
            put!(hit_cells, hit, cell);
            hit += 1;
            ensure_positions(lab, vertices, cell_data, cell, cell_base);
            base + get!(cell_data, cell, END)
        } else {
            fill
        };
        set!(cell_data, cell, FILL, fill - 1);
        move_to(lab, vertices, v, fill - 1 - base);
    }
    work.hit_cells.len = hit;
}

// Counts the hits from the splitter cell starting at `splitter`, stamped in
// COUNT. FILL tallies the reached vertices of each non-singleton cell,
// stamped with the same base: a tally below it means the cell's first hit.
// A repeat hit costs one load and store.
#[inline(never)]
fn count_hits(graph: &[usize], lab: &[u32], splitter: usize, work: &mut SparseWorkspace<'_>) {
    let base = work.advance_counts();
    let cell_base = work.cell_base;
    let splitter_end = get!(work.cell_data, splitter, END);
    let (vertices, cell_data) = (&*work.vertices, &mut *work.cell_data);
    let counts = &mut *work.counts;
    let hit_cells = &mut *work.hit_cells.storage;
    let touched = &mut *work.touched.storage;
    let (mut hit, mut reached) = (work.hit_cells.len, 0);
    for p in splitter..splitter_end {
        for &v in row(graph, at!(lab, p) as usize) {
            let v = v as usize;
            let h = at!(counts, v);
            if h >= base {
                put!(counts, v, h + 1);
                continue;
            }
            put!(counts, v, base + 1);
            let slot = vget!(vertices, v, CELL);
            if slot < cell_base {
                continue; // a singleton
            }
            let cell = slot - cell_base;
            let tally = get!(cell_data, cell, FILL);
            if tally < base {
                put!(hit_cells, hit, cell);
                hit += 1;
                if get!(cell_data, cell, END) - cell <= SMALL_CELL {
                    set!(cell_data, cell, FILL, base);
                    continue;
                }
                set!(cell_data, cell, FILL, base + 1);
            } else if tally == base {
                continue; // a small cell
            } else {
                set!(cell_data, cell, FILL, tally + 1);
            }
            put!(touched, reached, v);
            reached += 1;
        }
    }
    work.hit_cells.len = hit;
    work.touched.len = reached;
}

// Cells of at most this many vertices are always split by a scan, so their
// reached vertices are neither tallied nor listed: their FILL holds the
// count base itself once hit.
const SMALL_CELL: usize = 32;

// Whether a cell of `size` vertices, `hit` of them reached, is split by one
// scan rather than by moving the reached vertices.
#[inline(always)]
fn mostly_hit(hit: usize, size: usize) -> bool {
    2 * hit >= size
}

// Moves the reached vertices (`touched`) of each hit cell that is not
// mostly hit to the back of that cell. A FILL at or above the count base is
// still a tally: it is decided here, becoming dense(n) or the cell's end,
// and then the next free slot as vertices move. Cells already split by a
// scan this round left their fragments' FILL at dense(n), or made the
// vertex a singleton.
#[inline(always)]
fn move_touched(lab: &mut [u32], work: &mut SparseWorkspace<'_>) {
    let n = lab.len();
    let cell_base = work.cell_base;
    let base = *work.count_base;
    let (vertices, cell_data) = (&mut *work.vertices, &mut *work.cell_data);
    for &v in work.touched.iter() {
        let slot = vget!(vertices, v, CELL);
        if slot < cell_base {
            continue; // made a singleton by a scan this round
        }
        let cell = slot - cell_base;
        let mut fill = get!(cell_data, cell, FILL);
        if fill >= base {
            let end = get!(cell_data, cell, END);
            fill = if mostly_hit(fill - base, end - cell) {
                dense(n)
            } else {
                end
            };
        }
        if fill == dense(n) {
            set!(cell_data, cell, FILL, fill);
            continue;
        }
        ensure_positions(lab, vertices, cell_data, cell, cell_base);
        set!(cell_data, cell, FILL, fill - 1);
        move_to(lab, vertices, v, fill - 1);
    }
}

fn refine(
    graph: &[usize],
    lab: &mut [u32],
    ptn: &mut [u32],
    level: i32,
    cells: &mut u32,
    _count: &mut [u32],
    active: &mut [usize],
    code: &mut u32,
    _m: u32,
    n: u32,
    context: &mut GraphContext,
) {
    let n = n as usize;
    let level = level as u32;
    let lab = &mut lab[..n];
    let ptn = &mut ptn[..n];
    let mut work = SparseWorkspace::borrow(&mut context.dense_workspace, n);
    let mut longcode = *cells as i64;
    work.active.clear();
    let mut cursor = 0;
    while let Some(v) = active.next_set_bit(cursor) {
        work.active.push(v);
        cursor = v + 1;
    }
    if work.active.is_empty() {
        *work.refined_base = 0;
        *code = cleanup(longcode) as u32;
        return;
    }
    // The unchecked code below relies on these: cells end by position n - 1,
    // and every label is below n. Refinement only permutes lab, so both hold
    // throughout. The label check vectorises to about n / 8 instructions.
    assert!(
        ptn[n - 1] <= level,
        "partition must end with a cell boundary"
    );
    assert!(
        active.len() * usize::BITS as usize >= n,
        "active set too short"
    );
    assert!(n > 0 && all_below(lab, n), "label out of range");
    // Only non-singleton cells are recorded: their vertices' cells and
    // positions (only they ever move) and their ends. Stale entries read as
    // singletons, so the many singletons deep in the search cost one scan.
    // Most calls refine a cell of the partition the last call produced,
    // just individualized: then that index is patched instead.
    let patched = *work.refined_base == work.cell_base
        && *work.snapshot_base == work.cell_base
        && work.cell_base != 0
        && worth_patching(n, *cells as usize)
        && level as usize > *work.refined_level
        && PATCH_FACTOR * get!(work.cell_data, work.active[0], END).saturating_sub(work.active[0])
            < n
        && n <= CLOSES as usize
        && patch_cells(lab, ptn, level, &mut work);
    if !patched {
        work.advance_cells();
        let base = work.cell_base;
        let (vertices, cell_data) = (&mut *work.vertices, &mut *work.cell_data);
        let mut i = 0;
        loop {
            i = next_open(ptn, i, level);
            if i >= n {
                break;
            }
            let start = i;
            loop {
                let v = at!(lab, i) as usize;
                vset!(vertices, v, CELL, base + start);
                vset!(vertices, v, POS, i);
                let more = at!(ptn, i) > level;
                i += 1;
                if !more {
                    break;
                }
            }
            set!(cell_data, start, END, i);
            set!(cell_data, start, VALID, base);
        }
    }
    debug_assert!(index_matches(lab, ptn, level, &work));
    if level <= 2
        && work.active.len() == 1
        && ptn[work.active[0]] <= level
        && *cells as usize <= n / 8
    {
        let splitter = work.active.pop().unwrap();
        remove_from_set(active, splitter);
        distances(
            graph,
            lab[splitter] as usize,
            work.hits,
            &mut work.hit_cells,
        );
        let mut start = 0;
        while start < n {
            if ptn[start] <= level {
                start += 1;
                continue;
            }
            start = split_by_counts::<true>(
                lab,
                ptn,
                level,
                cells,
                active,
                &mut longcode,
                start,
                &mut work,
            );
        }
        index_cells(lab, ptn, level, &mut work);
    }
    while !work.active.is_empty() && (*cells as usize) < n {
        // Active entries are cell starts, so below n.
        let queued = &work.active[..work.active.len().min(10)];
        let singleton = queued.iter().position(|&v| at!(ptn, v) <= level);
        let splitter = if let Some(pos) = singleton {
            work.active.swap_remove(pos)
        } else {
            work.active.pop().unwrap()
        };
        remove_from_set(active, splitter);
        longcode = mash(longcode, splitter as i64);
        work.hit_cells.clear();
        if at!(ptn, splitter) <= level {
            // Each neighbour of the splitter vertex moves to the back of its
            // cell; a row holds each neighbour once.
            let vertex = at!(lab, splitter) as usize;
            move_neighbours(graph, lab, vertex, &mut work);
            let base = *work.count_base;
            sort_cells(&mut work.hit_cells);
            longcode = mash(longcode, work.hit_cells.len() as i64);
            for h in 0..work.hit_cells.len() {
                let start = at!(work.hit_cells, h);
                let end = get!(work.cell_data, start, END);
                let v2 = get!(work.cell_data, start, FILL) - base;
                longcode = mash(longcode, start as i64);
                longcode = mash(longcode, (end - v2) as i64);
                if v2 != start {
                    *cells += 1;
                    if v2 == start + 1 {
                        work.single(at!(lab, start) as usize);
                    }
                    if end == v2 + 1 {
                        work.single(at!(lab, v2) as usize);
                    } else {
                        for p in v2..end {
                            work.set_cell(at!(lab, p) as usize, v2);
                        }
                    }
                    put!(ptn, v2 - 1, level);
                    set!(work.cell_data, start, END, v2);
                    set!(work.cell_data, v2, END, end);
                    set!(work.cell_data, v2, VALID, work.cell_base);
                    longcode = mash(longcode, v2 as i64);
                    activate_smaller(active, &mut work.active, start, v2, end);
                }
            }
        } else {
            // Count each reached vertex's hits, then move the reached vertices
            // to the back of their cells. Counting first keeps the splitter
            // cell's own lab range fixed while it is read. Singletons are
            // counted too, but never touched.
            count_hits(graph, lab, splitter, &mut work);
            sort_cells(&mut work.hit_cells);
            longcode = mash(longcode, work.hit_cells.len() as i64);
            // A cell mostly hit is split by one scan, as nausparse does;
            // otherwise its reached vertices move to its back first. The
            // first such cell moves them all (see `move_touched`).
            let base = *work.count_base;
            let mut moved = false;
            for h in 0..work.hit_cells.len() {
                let start = at!(work.hit_cells, h);
                let fill = get!(work.cell_data, start, FILL);
                let scan = if fill >= base {
                    let end = get!(work.cell_data, start, END);
                    fill == base || mostly_hit(fill - base, end - start)
                } else {
                    fill == dense(n)
                };
                if scan {
                    split_by_counts::<false>(
                        lab,
                        ptn,
                        level,
                        cells,
                        active,
                        &mut longcode,
                        start,
                        &mut work,
                    );
                } else {
                    if !moved {
                        move_touched(lab, &mut work);
                        moved = true;
                    }
                    split_hit_cell(
                        lab,
                        ptn,
                        level,
                        cells,
                        active,
                        &mut longcode,
                        start,
                        &mut work,
                    );
                }
            }
        }
    }
    *work.refined_base = work.cell_base;
    *work.refined_level = level as usize;
    // The next call would patch from this snapshot only if worth_patching
    // holds for its partition, this one with a cell individualized.
    if worth_patching(n, *cells as usize + 1) {
        *work.snapshot_base = work.cell_base;
        let snapshot = as_u32_mut(work.snapshot);
        for ((entry, &v), &p) in snapshot.iter_mut().zip(&*lab).zip(&*ptn) {
            *entry = snapshot_entry(v, p, level);
        }
    } else {
        *work.snapshot_base = 0;
    }
    *code = cleanup(mash(longcode, *cells as i64)) as u32;
}

fn target_cell(
    graph: &[usize],
    lab: &[u32],
    ptn: &[u32],
    level: i32,
    tc_level: i32,
    _digraph: bool,
    hint: i32,
    _m: u32,
    n: u32,
    context: &mut GraphContext,
) -> i32 {
    if hint >= 0
        && ptn[hint as usize] as i32 > level
        && (hint == 0 || ptn[hint as usize - 1] as i32 <= level)
    {
        return hint;
    }
    let n = n as usize;
    if level > tc_level {
        return (0..n).find(|&i| ptn[i] as i32 > level).unwrap_or(0) as i32;
    }
    let lab = &lab[..n];
    let ptn = &ptn[..n];
    // As in refine: with the last cell closed at n - 1, walks stay below n,
    // and every label is below n.
    assert!(
        ptn[n - 1] as i32 <= level,
        "partition must end with a cell boundary"
    );
    assert!(n > 0 && all_below(lab, n), "label out of range");
    let level = level as u32;
    let mut work = SparseWorkspace::borrow(&mut context.dense_workspace, n);
    work.active.clear(); // non-singleton cell starts
    // The search asks for a target cell right after refining the same
    // partition, whose cells refinement has already indexed (the invariant
    // step in between only reorders vertices within cells, or refines
    // again). Otherwise index them here.
    let reuse = *work.refined_base == work.cell_base
        && work.cell_base != 0
        && *work.refined_level == level as usize;
    if !reuse {
        work.advance_cells();
    }
    let base = work.cell_base;
    {
        let (vertices, cell_data) = (&mut *work.vertices, &mut *work.cell_data);
        let mut i = 0;
        loop {
            i = next_open(ptn, i, level);
            if i >= n {
                break;
            }
            let start = i;
            if reuse {
                i = get!(cell_data, start, END);
                debug_assert!(
                    (start..i).all(|p| cell_at(vertices, at!(lab, p) as usize, base, n) == start)
                );
            } else {
                loop {
                    vset!(vertices, at!(lab, i) as usize, CELL, base + start);
                    let more = at!(ptn, i) > level;
                    i += 1;
                    if !more {
                        break;
                    }
                }
                set!(cell_data, start, END, i);
            }
            work.active.push(start);
        }
    }
    if work.active.is_empty() {
        return n as i32;
    }
    let (mut best, mut max_count) = (work.active[0], 0);
    let (vertices, cell_data) = (&*work.vertices, &*work.cell_data);
    // Hit counts per cell start.
    let hits = &mut *work.hits;
    for &start in work.active.iter() {
        put!(hits, start, 0);
    }
    // Per row: count the hits on each non-singleton cell, then count the
    // cells hit but not filled (as nausparse), clearing the hits. A short
    // row is walked twice, as nausparse does; a long one lists the distinct
    // cells it reaches on their first hit and then visits those.
    const SHORT_ROW: usize = 8;
    let reached = &mut *work.touched.storage;
    for &start in work.active.iter() {
        let row = row(graph, at!(lab, start) as usize);
        let mut count = 0;
        if row.len() <= SHORT_ROW {
            for &v in row {
                // Entries below the base wrap to n or more (see `cell_at`).
                let cell = vget!(vertices, v as usize, CELL).wrapping_sub(base);
                if cell < n {
                    put!(hits, cell, at!(hits, cell) + 1);
                }
            }
            for &v in row {
                let cell = vget!(vertices, v as usize, CELL).wrapping_sub(base);
                if cell < n {
                    let h = at!(hits, cell);
                    count += usize::from(h != 0 && h < get!(cell_data, cell, END) - cell);
                    put!(hits, cell, 0);
                }
            }
        } else {
            let mut listed = 0;
            for &v in row {
                let cell = vget!(vertices, v as usize, CELL).wrapping_sub(base);
                if cell < n {
                    let h = at!(hits, cell);
                    if h == 0 {
                        put!(reached, listed, cell);
                        listed += 1;
                    }
                    put!(hits, cell, h + 1);
                }
            }
            for &cell in &reached[..listed] {
                count += usize::from(at!(hits, cell) < get!(cell_data, cell, END) - cell);
                put!(hits, cell, 0);
            }
        }
        if count > max_count {
            max_count = count;
            best = start;
        }
    }
    best as i32
}

pub(crate) fn adjacencies(
    graph: &[usize],
    lab: &mut [u32],
    ptn: &mut [u32],
    level: i32,
    _cells: u32,
    _tv: u32,
    invariant: &mut [u32],
    _arg: u32,
    _digraph: bool,
    _m: u32,
    n: u32,
    context: &mut GraphContext,
) {
    const FUZZ1: [u32; 4] = [0o37541, 0o61532, 0o05257, 0o26416];
    const FUZZ2: [u32; 4] = [0o06532, 0o70236, 0o35523, 0o62437];
    let weights = SparseWorkspace::borrow(&mut context.dense_workspace, n as usize).hits;
    let mut weight = 1;
    for i in 0..n as usize {
        weights[lab[i] as usize] = weight;
        if ptn[i] as i32 <= level {
            weight += 1;
        }
        invariant[i] = 0;
    }
    for i in 0..n as usize {
        let vweight = weights[i] as u32 ^ FUZZ1[weights[i] & 3];
        let mut wweight = 0;
        for &v in row(graph, i) {
            let v = v as usize;
            wweight = (wweight + (weights[v] as u32 ^ FUZZ2[weights[v] & 3])) & 0o77777;
            invariant[v] = (invariant[v] + vweight) & 0o77777;
        }
        invariant[i] = (invariant[i] + wweight) & 0o77777;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stamp_bases_restart_cleanly_before_overflowing() {
        let n = 5;
        let mut storage = vec![0; n * WORKSPACE_ARRAYS + HEADER];
        let mut work = SparseWorkspace::borrow(&mut storage, n);
        work.advance_cells();
        work.set_cell(2, 3);
        assert_eq!(work.cell(2), 3);
        assert_eq!(work.cell(1), n);
        // A base this close to the top would overflow: the entries are
        // cleared and the base restarts, and old entries read as singletons.
        *work.cell_base_slot = usize::MAX - n;
        work.advance_cells();
        assert_eq!(*work.cell_base_slot, n + 1);
        assert!((0..n).all(|v| work.cell(v) == n));
        work.set_cell(4, 0);
        assert_eq!(work.cell(4), 0);

        let base = work.advance_counts();
        work.counts[1] = base + 2;
        work.cell_data[STRIDE + FILL] = base + 1;
        *work.count_base = usize::MAX - n;
        let base = work.advance_counts();
        assert_eq!(base, n + 2);
        assert!(base > dense(n));
        assert!((0..n).all(|v| work.counts[v] < base));
        assert!((0..n).all(|c| work.cell_data[STRIDE * c + FILL] < base));
        // Restarting the counts leaves the interleaved cells alone.
        assert_eq!(work.cell(4), 0);
    }

    // Refines (lab, ptn) at `level` from the active cells `starts`, returning
    // the cells (as sorted vertex sets), the cell count and the code.
    fn refine_with(
        graph: &[usize],
        context: &mut GraphContext,
        lab: &mut [u32],
        ptn: &mut [u32],
        level: u32,
        starts: &[usize],
    ) -> (Vec<Vec<u32>>, u32, u32) {
        let n = lab.len();
        let mut active = vec![0usize; n.div_ceil(usize::BITS as usize)];
        for &start in starts {
            active.set_bit(start);
        }
        let mut cells = 1 + (0..n - 1).filter(|&i| ptn[i] <= level).count() as u32;
        let (mut count, mut code) = (vec![0; n], 0);
        let m = active.len() as u32;
        prepare_workspace(context, n);
        refine(
            graph,
            lab,
            ptn,
            level as i32,
            &mut cells,
            &mut count,
            &mut active,
            &mut code,
            m,
            n as u32,
            context,
        );
        let mut parts = vec![];
        let mut start = 0;
        for i in 0..n {
            if ptn[i] <= level {
                let mut part = lab[start..=i].to_vec();
                part.sort_unstable();
                parts.push(part);
                start = i + 1;
            }
        }
        (parts, cells, code)
    }

    #[test]
    fn patched_cell_index_matches_a_fresh_one() {
        // Two disjoint 20-vertex paths: refinement leaves cells of four
        // vertices (the same distance from an end), small enough to patch.
        let n = 40;
        let mut rows = vec![vec![]; n];
        for v in 0..n {
            if v % 20 != 19 {
                rows[v].push(v as u32 + 1);
                rows[v + 1].push(v as u32);
            }
        }
        let edges: usize = rows.iter().map(Vec::len).sum();
        let mut graph = vec![0; packed_len(n, edges)];
        let (offsets, neighbours) = split_packed_mut(&mut graph, n);
        let mut next = 0;
        for (v, row) in rows.iter_mut().enumerate() {
            row.sort_unstable();
            offsets[v] = neighbour_base(n) + next;
            neighbours[next..next + row.len()].copy_from_slice(row);
            next += row.len();
        }
        offsets[n] = neighbour_base(n) + next;

        let mut shared = GraphContext::new(n);
        let check =
            |shared: &mut GraphContext, lab: &[u32], ptn: &[u32], level, starts: &[usize]| {
                let (mut lab1, mut ptn1) = (lab.to_vec(), ptn.to_vec());
                let (mut lab2, mut ptn2) = (lab.to_vec(), ptn.to_vec());
                let got = refine_with(&graph, shared, &mut lab1, &mut ptn1, level, starts);
                let want = refine_with(
                    &graph,
                    &mut GraphContext::new(n),
                    &mut lab2,
                    &mut ptn2,
                    level,
                    starts,
                );
                assert_eq!(got, want);
                (lab1, ptn1)
            };
        let lab: Vec<u32> = (0..n as u32).collect();
        let mut ptn = vec![u32::MAX; n];
        ptn[n - 1] = 0;
        let (lab, ptn) = check(&mut shared, &lab, &ptn, 1, &[0]);
        // The first non-singleton cell, and an individualization of its last
        // vertex at level 2, as nauty's breakout does (a rotation).
        let start = (0..n)
            .find(|&i| ptn[i] > 1 && (i == 0 || ptn[i - 1] <= 1))
            .unwrap();
        let mut individualized = (lab.clone(), ptn.clone());
        let end = (start..n).find(|&i| ptn[i] <= 1).unwrap();
        individualized.0[start..=end].rotate_right(1);
        individualized.1[start] = 2;
        let slot = shared.dense_workspace[1];
        let (lab2, ptn2) = check(
            &mut shared,
            &individualized.0,
            &individualized.1,
            2,
            &[start],
        );
        // Patched: the cell index kept its base.
        assert_eq!(shared.dense_workspace[1], slot);
        // Not a refinement of that result: two vertices of different cells
        // swapped, with a boundary added. The index must be rebuilt.
        let cells: Vec<usize> = (0..n)
            .filter(|&i| ptn2[i] > 2 && (i == 0 || ptn2[i - 1] <= 2))
            .collect();
        assert!(cells.len() >= 2);
        let (mut lab3, mut ptn3) = (lab2.clone(), ptn2.clone());
        lab3.swap(cells[0], cells[1]);
        ptn3[cells[0]] = 3;
        check(&mut shared, &lab3, &ptn3, 3, &[cells[0]]);
        // And a coarser partition at a deeper level: cells merged.
        let mut ptn4 = ptn2.clone();
        for p in ptn4.iter_mut().take(n - 1) {
            *p = u32::MAX;
        }
        ptn4[0] = 4;
        check(&mut shared, &lab2, &ptn4, 4, &[0]);
    }

    #[test]
    fn counting_sort_orders_by_stored_count() {
        let counts = [9, 7, 9, 8, 7, 100];
        let mut lab = [0u32, 1, 2, 3, 4];
        let (mut histogram, mut buffer) = ([0; 6], [0; 6]);
        sort_by_counts(&mut lab, |v| counts[v], &mut histogram, &mut buffer);
        let keys: Vec<_> = lab.iter().map(|&v| counts[v as usize]).collect();
        assert_eq!(keys, [7, 7, 8, 9, 9]);
        // A span wider than the slice falls back to a comparison sort.
        let mut lab = [5u32, 0, 1];
        sort_by_counts(&mut lab, |v| counts[v], &mut histogram, &mut buffer);
        assert_eq!(lab, [1, 0, 5]);
    }
}
