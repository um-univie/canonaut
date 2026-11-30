//! Sparse nauty 2.8.9 graph operations (nausparse.c, Brendan McKay).
//!
//! The shared search treats graph slices as opaque dispatch arguments. This
//! backend packs CSR into `n + 1` row offsets followed by `u32` neighbor IDs
//! (see `LANES`). Input rows are sorted and duplicate-free; canonical rows
//! need not be sorted until export. This keeps both input and output O(n + e), without changing the
//! dense dispatch ABI or interpreting a Rust struct through a pointer cast.

use crate::consts::ALGORITHM_INFINITY;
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
// A generation counter, two stamp bases and ten n-element arrays replace
// nausparse's globals.
const WORKSPACE_ARRAYS: usize = 10;
pub(crate) fn prepare_workspace(context: &mut GraphContext, n: usize) {
    let len = n
        .checked_mul(WORKSPACE_ARRAYS)
        .and_then(|v| v.checked_add(3))
        .expect("sparse workspace size overflow");
    // Array boundaries change with n, so stale entries could then read as
    // current marks or cell indices: clear once. With the same n, marks and
    // cell indices from earlier calls are below the current generation or
    // base, and the other arrays are written before they are read, so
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
impl WorkQueue<'_> {
    fn clear(&mut self) {
        self.len = 0;
    }
    fn push(&mut self, value: usize) {
        self.storage[self.len] = value;
        self.len += 1;
    }
    fn pop(&mut self) -> Option<usize> {
        if self.len == 0 {
            None
        } else {
            self.len -= 1;
            Some(self.storage[self.len])
        }
    }
    fn swap_remove(&mut self, index: usize) -> usize {
        assert!(index < self.len);
        let value = self.storage[index];
        self.len -= 1;
        self.storage[index] = self.storage[self.len];
        value
    }
}
impl std::ops::Deref for WorkQueue<'_> {
    type Target = [usize];
    fn deref(&self) -> &[usize] {
        &self.storage[..self.len]
    }
}
impl std::ops::DerefMut for WorkQueue<'_> {
    fn deref_mut(&mut self) -> &mut [usize] {
        &mut self.storage[..self.len]
    }
}

/// Each vertex's cell: its start in lab (for refinement) or its index among
/// the non-singleton cells (for target selection), or n for a singleton.
///
/// Entries are stored offset by a base that grows with every `advance`, so
/// entries from earlier calls read as singletons. Only vertices in
/// non-singleton cells need writing, not all n.
struct CellIndex<'a> {
    slots: &'a mut [usize],
    base_slot: &'a mut usize,
    base: usize,
}
impl CellIndex<'_> {
    fn advance(&mut self) {
        let n = self.slots.len();
        let step = n + 1;
        if *self.base_slot > usize::MAX - 2 * step {
            self.slots.fill(0);
            *self.base_slot = 0;
        }
        *self.base_slot += step;
        self.base = *self.base_slot;
    }
    #[inline(always)]
    fn get(&self, v: usize) -> usize {
        let n = self.slots.len();
        let cell = at!(self.slots, v).wrapping_sub(self.base);
        if cell < n { cell } else { n }
    }
    #[inline(always)]
    fn set(&mut self, v: usize, cell: usize) {
        put!(self.slots, v, self.base + cell);
    }
    #[inline(always)]
    fn single(&mut self, v: usize) {
        // Every base is at least n + 1, so 0 is never current.
        put!(self.slots, v, 0);
    }
}

struct SparseWorkspace<'a> {
    cell_of: CellIndex<'a>,
    active: WorkQueue<'a>,
    hits: &'a mut [usize],
    hit_cells: WorkQueue<'a>,
    marks: &'a mut [usize],
    // Hit counts from a non-singleton splitter, stored as count_base + count:
    // entries below count_base are from earlier splitters and mean 0.
    counts: &'a mut [usize],
    count_base: &'a mut usize,
    // Refinement only: pos is lab's inverse, cell_end[c] the end of the cell
    // starting at c, cell_fill[c] the first position of its hit vertices,
    // and touched the vertices a splitter cell reaches.
    pos: &'a mut [usize],
    cell_end: &'a mut [usize],
    cell_fill: &'a mut [usize],
    touched: WorkQueue<'a>,
    epoch: &'a mut usize,
}
impl<'a> SparseWorkspace<'a> {
    fn borrow(storage: &'a mut [usize], n: usize) -> Self {
        let (epoch, rest) = storage.split_first_mut().expect("sparse workspace");
        let (base_slot, rest) = rest.split_first_mut().expect("sparse workspace");
        let (count_base, rest) = rest.split_first_mut().expect("sparse workspace");
        let (cell_start, rest) = rest.split_at_mut(n);
        let (active, rest) = rest.split_at_mut(n);
        let (hits, rest) = rest.split_at_mut(n);
        let (hit_cells, rest) = rest.split_at_mut(n);
        let (marks, rest) = rest.split_at_mut(n);
        let (counts, rest) = rest.split_at_mut(n);
        let (pos, rest) = rest.split_at_mut(n);
        let (cell_end, rest) = rest.split_at_mut(n);
        let (cell_fill, touched) = rest.split_at_mut(n);
        let base = *base_slot;
        Self {
            cell_of: CellIndex {
                slots: cell_start,
                base_slot,
                base,
            },
            active: WorkQueue {
                storage: active,
                len: 0,
            },
            hits,
            hit_cells: WorkQueue {
                storage: hit_cells,
                len: 0,
            },
            marks,
            counts,
            count_base,
            pos,
            cell_end,
            cell_fill,
            touched: WorkQueue {
                storage: touched,
                len: 0,
            },
            epoch,
        }
    }
    /// Starts a new splitter's counts; every count then reads as 0.
    fn advance_counts(&mut self) -> usize {
        let step = self.counts.len() + 1;
        if *self.count_base > usize::MAX - 2 * step {
            self.counts.fill(0);
            *self.count_base = 0;
        }
        *self.count_base += step;
        *self.count_base
    }
    fn reset_marks(&mut self) {
        if *self.epoch == usize::MAX {
            self.marks.fill(0);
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
    assert!(
        p.iter().copied().fold(0, u32::max) < n as u32 || n == 0,
        "permutation image out of range"
    );
    let mut work = SparseWorkspace::borrow(&mut context.dense_workspace, n);
    for i in 0..n {
        let pi = at!(p, i) as usize;
        if pi == i && !digraph {
            continue;
        }
        let row_i = row(graph, i);
        let image = row(graph, pi);
        if row_i.len() != image.len() {
            return false;
        }
        work.reset_marks();
        let epoch = *work.epoch;
        let marks = &mut *work.marks;
        for &v in row_i {
            put!(marks, at!(p, v as usize) as usize, epoch);
        }
        for &w in image {
            if at!(marks, w as usize) != epoch {
                return false;
            }
        }
    }
    true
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
    // Checked writes: they also confirm every label is below n.
    for (i, &v) in lab.iter().enumerate() {
        work.pos[v as usize] = i;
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
        let position = &*work.pos;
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
    let inverse = work.pos;
    // Checked writes: they also confirm every label is below n.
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
fn split_by_counts(
    lab: &mut [u32],
    ptn: &mut [u32],
    level: u32,
    cells: &mut u32,
    active: &mut [usize],
    code: &mut i64,
    start: usize,
    distance_pass: bool,
    work: &mut SparseWorkspace<'_>,
) -> usize {
    // The distance prepass splits by distance; refinement by hit counts,
    // stored offset by count_base (stale entries mean 0). The other array is
    // free for the sort's histogram: small values written to counts read as
    // stale, since every count base exceeds n.
    let (hits, histogram, base) = if distance_pass {
        (&*work.hits, &mut *work.counts, 0)
    } else {
        (&*work.counts, &mut *work.hits, *work.count_base)
    };
    let weight = |v: u32| at!(hits, v as usize).saturating_sub(base);
    let mut w1 = weight(at!(lab, start));
    *code = mash(*code, start as i64);
    let mut v2 = start + 1;
    while at!(ptn, v2 - 1) > level && weight(at!(lab, v2)) == w1 {
        v2 += 1;
    }
    if at!(ptn, v2 - 1) <= level {
        return v2;
    }
    let mut w2 = ALGORITHM_INFINITY as usize;
    let mut v3 = v2;
    let mut j = v2;
    loop {
        let vertex = at!(lab, j);
        let w3 = weight(vertex);
        if w3 == w1 {
            put!(lab, j, at!(lab, v3));
            put!(lab, v3, at!(lab, v2));
            put!(lab, v2, vertex);
            v2 += 1;
            v3 += 1;
        } else if w3 == w2 {
            put!(lab, j, at!(lab, v3));
            put!(lab, v3, vertex);
            v3 += 1;
        } else if w3 < w1 {
            put!(lab, j, at!(lab, v2));
            put!(lab, v2, at!(lab, start));
            put!(lab, start, vertex);
            v3 = v2 + 1;
            v2 = start + 1;
            w2 = w1;
            w1 = w3;
        } else if w3 < w2 {
            put!(lab, j, at!(lab, v2));
            put!(lab, v2, vertex);
            v3 = v2 + 1;
            w2 = w3;
        }
        let more = at!(ptn, j) > level;
        j += 1;
        if !more {
            break;
        }
    }
    *code = mash(*code, if distance_pass { w2 } else { w1 } as i64);
    *code = mash(*code, v2 as i64);
    if j == v2 {
        return j;
    }
    let cell_of = &mut work.cell_of;
    if v2 == start + 1 {
        cell_of.single(at!(lab, start) as usize);
    }
    if v3 == v2 + 1 {
        cell_of.single(at!(lab, v2) as usize);
    } else {
        for &v in &lab[v2..v3] {
            cell_of.set(v as usize, v2);
        }
    }
    *cells += 1;
    put!(ptn, v2 - 1, level);
    put!(work.cell_end, start, v2);
    put!(work.cell_end, v2, v3);
    if j == v3 {
        let add = if v2 - start <= v3 - v2 && !active.is_bit_set(start) {
            start
        } else {
            v2
        };
        active.set_bit(add);
        work.active.push(add);
        return j;
    }
    if !distance_pass {
        *code = mash(*code, v3 as i64);
    }
    // Fragments past the second have weights above w2 >= 0, so their stored
    // values order them. touched is consumed by now, so free as a buffer.
    sort_by_counts(&mut lab[v3..j], hits, histogram, work.touched.storage);
    work.active.push(v2);
    active.set_bit(v2);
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
        active.set_bit(first);
        work.active.push(first);
        let w = weight(at!(lab, first));
        if !distance_pass {
            *code = mash(*code, w as i64);
        }
        k = first;
        while k < j - 1 && weight(at!(lab, k + 1)) == w {
            k += 1;
            cell_of.set(at!(lab, k) as usize, first);
        }
        let size = k - first + 1;
        put!(work.cell_end, first, k + 1);
        if size == 1 {
            cell_of.single(at!(lab, first) as usize);
        } else {
            cell_of.set(at!(lab, first) as usize, first);
            if size > bigsize {
                bigsize = size;
                bigpos = Some(work.active.len() - 1);
            }
        }
    }
    if let Some(pos) = bigpos.filter(|_| !active.is_bit_set(start)) {
        if distance_pass {
            *code = mash(*code, pos as i64);
        }
        active.unset_bit(work.active[pos]);
        active.set_bit(start);
        work.active[pos] = start;
    }
    j
}

// cell_fill marker for a hit cell split by scanning rather than moves.
const DENSE: usize = usize::MAX;

// Moves vertex `v` to lab position `target`, keeping `pos` lab's inverse.
#[inline(always)]
fn move_to(lab: &mut [u32], pos: &mut [usize], v: usize, target: usize) {
    let from = at!(pos, v);
    let other = at!(lab, target);
    put!(lab, from, other);
    put!(pos, other as usize, from);
    put!(lab, target, v as u32);
    put!(pos, v, target);
}

// Records lab's inverse and every non-singleton cell's end.
fn index_cells(lab: &[u32], ptn: &[u32], level: u32, work: &mut SparseWorkspace<'_>) {
    let n = lab.len();
    let mut i = 0;
    while i < n {
        let start = i;
        loop {
            // Checked: singletons' labels have not been checked yet.
            work.pos[lab[i] as usize] = i;
            let more = at!(ptn, i) > level;
            i += 1;
            if !more {
                break;
            }
        }
        put!(work.cell_end, start, i);
    }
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
    let add = if v2 - start <= v3 - v2 && !active.is_bit_set(start) {
        start
    } else {
        v2
    };
    active.set_bit(add);
    queue.push(add);
}

// Splits the hit cell [start, end) by hit count, where lab[start..fill]
// were not hit (count 0) and lab[fill..end] were, with counts stored as
// `base + count` in `work.counts`.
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
    let end = at!(work.cell_end, start);
    let fill = at!(work.cell_fill, start);
    *code = mash(*code, start as i64);
    let hits = &*work.counts;
    let base = *work.count_base;
    let hit = &mut lab[fill..end];
    if hit.len() > 1 {
        if hit.len() <= 16 {
            insertion_sort_by_hits(hit, hits);
        } else {
            sort_by_counts(hit, hits, work.hits, work.touched.storage);
        }
        for p in fill..end {
            put!(work.pos, at!(lab, p) as usize, p);
        }
    }
    let weight = |lab: &[u32], p: usize| {
        if p < fill {
            0
        } else {
            at!(hits, at!(lab, p) as usize) - base
        }
    };
    // Fragment ends: [start, v2) holds the smallest count w1, [v2, v3) the
    // next, and anything after that is further fragments.
    let w1 = weight(lab, start);
    let mut v2 = if fill > start { fill } else { start + 1 };
    while v2 < end && weight(lab, v2) == w1 {
        v2 += 1;
    }
    if v2 == end {
        return;
    }
    *code = mash(*code, w1 as i64);
    *code = mash(*code, v2 as i64);
    let w2 = weight(lab, v2);
    let mut v3 = v2 + 1;
    while v3 < end && weight(lab, v3) == w2 {
        v3 += 1;
    }
    let cell_of = &mut work.cell_of;
    if v2 == start + 1 {
        cell_of.single(at!(lab, start) as usize);
    }
    if v3 == v2 + 1 {
        cell_of.single(at!(lab, v2) as usize);
    } else {
        for p in v2..v3 {
            cell_of.set(at!(lab, p) as usize, v2);
        }
    }
    *cells += 1;
    put!(ptn, v2 - 1, level);
    put!(work.cell_end, start, v2);
    put!(work.cell_end, v2, v3);
    if v3 == end {
        activate_smaller(active, &mut work.active, start, v2, v3);
        return;
    }
    *code = mash(*code, v3 as i64);
    work.active.push(v2);
    active.set_bit(v2);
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
        active.set_bit(first);
        work.active.push(first);
        let w = at!(hits, at!(lab, first) as usize);
        *code = mash(*code, (w - base) as i64);
        let mut last = first + 1;
        while last < end && at!(hits, at!(lab, last) as usize) == w {
            last += 1;
        }
        let size = last - first;
        if size == 1 {
            cell_of.single(at!(lab, first) as usize);
        } else {
            for p in first..last {
                cell_of.set(at!(lab, p) as usize, first);
            }
            if size > bigsize {
                bigsize = size;
                bigpos = Some(work.active.len() - 1);
            }
        }
        put!(work.cell_end, first, last);
        first = last;
    }
    if let Some(pos) = bigpos.filter(|_| !active.is_bit_set(start)) {
        active.unset_bit(work.active[pos]);
        active.set_bit(start);
        work.active[pos] = start;
    }
}

/// Sorts `lab` by `counts`.
/// A counting sort when the counts span a range no wider than `lab`,
/// otherwise a comparison sort. `histogram` and `buffer` are n-long scratch.
fn sort_by_counts(
    lab: &mut [u32],
    counts: &[usize],
    histogram: &mut [usize],
    buffer: &mut [usize],
) {
    let (mut low, mut high) = (usize::MAX, 0);
    for &v in lab.iter() {
        let c = at!(counts, v as usize);
        low = low.min(c);
        high = high.max(c);
    }
    let span = high - low + 1;
    if span > lab.len() {
        lab.sort_unstable_by_key(|&v| at!(counts, v as usize));
        return;
    }
    // span <= lab.len() <= n, so the histogram fits; buffer holds lab.
    let histogram = &mut histogram[..span];
    histogram.fill(0);
    for (slot, &v) in buffer.iter_mut().zip(lab.iter()) {
        *slot = v as usize;
        let k = at!(counts, v as usize) - low;
        put!(histogram, k, at!(histogram, k) + 1);
    }
    let mut next = 0;
    for h in histogram.iter_mut() {
        let size = *h;
        *h = next;
        next += size;
    }
    for &v in &buffer[..lab.len()] {
        let k = at!(counts, v) - low;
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

fn insertion_sort_by_hits(lab: &mut [u32], hits: &[usize]) {
    for i in 1..lab.len() {
        let v = at!(lab, i);
        let key = at!(hits, v as usize);
        let mut j = i;
        while j > 0 && at!(hits, at!(lab, j - 1) as usize) > key {
            put!(lab, j, at!(lab, j - 1));
            j -= 1;
        }
        put!(lab, j, v);
    }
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
        lab.iter().copied().fold(0, u32::max) < n as u32,
        "label out of range"
    );
    // Only non-singleton cells are recorded: their vertices' cells and
    // positions (only they ever move) and their ends. Stale entries read as
    // singletons, so the many singletons deep in the search cost one scan.
    work.cell_of.advance();
    let mut i = 0;
    loop {
        i = next_open(ptn, i, level);
        if i >= n {
            break;
        }
        let start = i;
        loop {
            let v = at!(lab, i) as usize;
            work.cell_of.set(v, start);
            put!(work.pos, v, i);
            let more = at!(ptn, i) > level;
            i += 1;
            if !more {
                break;
            }
        }
        put!(work.cell_end, start, i);
    }
    if level <= 2
        && work.active.len() == 1
        && ptn[work.active[0]] <= level
        && *cells as usize <= n / 8
    {
        let splitter = work.active.pop().unwrap();
        active.unset_bit(splitter);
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
            start = split_by_counts(
                lab,
                ptn,
                level,
                cells,
                active,
                &mut longcode,
                start,
                true,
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
        active.unset_bit(splitter);
        longcode = mash(longcode, splitter as i64);
        work.reset_marks();
        let epoch = *work.epoch;
        work.hit_cells.clear();
        if at!(ptn, splitter) <= level {
            // Each neighbour of the splitter vertex moves to the back of its
            // cell; a row holds each neighbour once.
            let vertex = at!(lab, splitter) as usize;
            for &v in row(graph, vertex) {
                let v = v as usize;
                let cell = work.cell_of.get(v);
                if cell == n {
                    continue;
                }
                if at!(work.marks, cell) != epoch {
                    put!(work.marks, cell, epoch);
                    put!(work.cell_fill, cell, at!(work.cell_end, cell));
                    work.hit_cells.push(cell);
                }
                let target = at!(work.cell_fill, cell) - 1;
                put!(work.cell_fill, cell, target);
                move_to(lab, work.pos, v, target);
            }
            sort_cells(&mut work.hit_cells);
            longcode = mash(longcode, work.hit_cells.len() as i64);
            for h in 0..work.hit_cells.len() {
                let start = work.hit_cells[h];
                let end = at!(work.cell_end, start);
                let v2 = at!(work.cell_fill, start);
                longcode = mash(longcode, start as i64);
                longcode = mash(longcode, (end - v2) as i64);
                if v2 != start {
                    *cells += 1;
                    if v2 == start + 1 {
                        work.cell_of.single(at!(lab, start) as usize);
                    }
                    if end == v2 + 1 {
                        work.cell_of.single(at!(lab, v2) as usize);
                    } else {
                        for p in v2..end {
                            work.cell_of.set(at!(lab, p) as usize, v2);
                        }
                    }
                    put!(ptn, v2 - 1, level);
                    put!(work.cell_end, start, v2);
                    put!(work.cell_end, v2, end);
                    longcode = mash(longcode, v2 as i64);
                    activate_smaller(active, &mut work.active, start, v2, end);
                }
            }
        } else {
            // Count each reached vertex's hits, then move the reached vertices
            // to the back of their cells. Counting first keeps the splitter
            // cell's own lab range fixed while it is read.
            // A repeat hit costs one load and store; the cell is looked up
            // only on a vertex's first hit. Singletons are counted too, but
            // never touched.
            work.touched.clear();
            let base = work.advance_counts();
            let splitter_end = at!(work.cell_end, splitter);
            for p in splitter..splitter_end {
                for &v in row(graph, at!(lab, p) as usize) {
                    let v = v as usize;
                    let h = at!(work.counts, v);
                    if h >= base {
                        put!(work.counts, v, h + 1);
                        continue;
                    }
                    put!(work.counts, v, base + 1);
                    let cell = work.cell_of.get(v);
                    if cell == n {
                        continue;
                    }
                    if at!(work.marks, cell) != epoch {
                        put!(work.marks, cell, epoch);
                        put!(work.cell_fill, cell, 0);
                        work.hit_cells.push(cell);
                    }
                    put!(work.cell_fill, cell, at!(work.cell_fill, cell) + 1);
                    work.touched.push(v);
                }
            }
            // A cell mostly hit is split by one scan, as nausparse does;
            // otherwise its hit vertices move to its back. cell_fill holds
            // the hit count until here, then DENSE or the moves' next slot.
            let mut moving = false;
            for h in 0..work.hit_cells.len() {
                let cell = work.hit_cells[h];
                let end = at!(work.cell_end, cell);
                let hit = at!(work.cell_fill, cell);
                let fill = if 2 * hit >= end - cell { DENSE } else { end };
                moving |= fill != DENSE;
                put!(work.cell_fill, cell, fill);
            }
            if moving {
                for t in 0..work.touched.len() {
                    let v = work.touched[t];
                    let cell = work.cell_of.get(v);
                    let fill = at!(work.cell_fill, cell);
                    if fill != DENSE {
                        put!(work.cell_fill, cell, fill - 1);
                        move_to(lab, work.pos, v, fill - 1);
                    }
                }
            }
            sort_cells(&mut work.hit_cells);
            longcode = mash(longcode, work.hit_cells.len() as i64);
            for h in 0..work.hit_cells.len() {
                let start = work.hit_cells[h];
                if at!(work.cell_fill, start) == DENSE {
                    let end = split_by_counts(
                        lab,
                        ptn,
                        level,
                        cells,
                        active,
                        &mut longcode,
                        start,
                        false,
                        &mut work,
                    );
                    for p in start..end {
                        put!(work.pos, at!(lab, p) as usize, p);
                    }
                } else {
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
    assert!(
        lab.iter().copied().fold(0, u32::max) < n as u32,
        "label out of range"
    );
    let level = level as u32;
    let mut work = SparseWorkspace::borrow(&mut context.dense_workspace, n);
    work.active.clear(); // starts
    work.hit_cells.clear(); // sizes
    work.cell_of.advance();
    let mut i = 0;
    loop {
        i = next_open(ptn, i, level);
        if i >= n {
            break;
        }
        let start = i;
        let index = work.active.len();
        loop {
            work.cell_of.set(at!(lab, i) as usize, index);
            let more = at!(ptn, i) > level;
            i += 1;
            if !more {
                break;
            }
        }
        work.active.push(start);
        work.hit_cells.push(i - start);
    }
    if work.active.is_empty() {
        return n as i32;
    }
    let cells = work.active.len();
    work.hits[..cells].fill(0);
    let (mut best, mut max_count) = (work.active[0], 0);
    let cell_of = &work.cell_of;
    let hits = &mut *work.hits;
    let sizes = &*work.hit_cells;
    // The distinct cells a row reaches, each listed on its first hit; at
    // most `cells` of them.
    let reached = &mut *work.touched.storage;
    for &start in work.active.iter() {
        let mut listed = 0;
        for &v in row(graph, at!(lab, start) as usize) {
            let cell = cell_of.get(v as usize);
            if cell != n {
                let h = at!(hits, cell);
                if h == 0 {
                    put!(reached, listed, cell);
                    listed += 1;
                }
                put!(hits, cell, h + 1);
            }
        }
        // nausparse counts the cells hit but not filled, as here.
        let mut count = 0;
        for &cell in &reached[..listed] {
            count += usize::from(at!(hits, cell) < at!(sizes, cell));
            put!(hits, cell, 0);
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
        let mut storage = vec![0; n * WORKSPACE_ARRAYS + 3];
        let mut work = SparseWorkspace::borrow(&mut storage, n);
        work.cell_of.advance();
        work.cell_of.set(2, 3);
        assert_eq!(work.cell_of.get(2), 3);
        assert_eq!(work.cell_of.get(1), n);
        // A base this close to the top would overflow: the entries are
        // cleared and the base restarts, and old entries read as singletons.
        *work.cell_of.base_slot = usize::MAX - n;
        work.cell_of.advance();
        assert_eq!(*work.cell_of.base_slot, n + 1);
        assert!((0..n).all(|v| work.cell_of.get(v) == n));
        work.cell_of.set(4, 0);
        assert_eq!(work.cell_of.get(4), 0);

        let base = work.advance_counts();
        work.counts[1] = base + 2;
        *work.count_base = usize::MAX - n;
        let base = work.advance_counts();
        assert_eq!(base, n + 1);
        assert!(work.counts.iter().all(|&c| c < base));
    }

    #[test]
    fn counting_sort_orders_by_stored_count() {
        let counts = [9, 7, 9, 8, 7, 100];
        let mut lab = [0u32, 1, 2, 3, 4];
        let (mut histogram, mut buffer) = ([0; 6], [0; 6]);
        sort_by_counts(&mut lab, &counts, &mut histogram, &mut buffer);
        let keys: Vec<_> = lab.iter().map(|&v| counts[v as usize]).collect();
        assert_eq!(keys, [7, 7, 8, 9, 9]);
        // A span wider than the slice falls back to a comparison sort.
        let mut lab = [5u32, 0, 1];
        sort_by_counts(&mut lab, &counts, &mut histogram, &mut buffer);
        assert_eq!(lab, [1, 0, 5]);
    }
}
