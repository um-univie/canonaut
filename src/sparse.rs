//! Sparse nauty 2.8.9 graph operations (nausparse.c, Brendan McKay).
//!
//! The shared search treats graph slices as opaque dispatch arguments. This
//! backend packs CSR into `n + 1` absolute offsets followed by neighbor IDs.
//! Input rows are sorted and duplicate-free; canonical rows need not be sorted
//! until export. This keeps both input and output O(n + e), without changing the
//! dense dispatch ABI or interpreting a Rust struct through a pointer cast.

use crate::consts::ALGORITHM_INFINITY;
use crate::refine::GraphContext;
use crate::structs::{BitSetOpsMSB0, manager::DispatchVec};
use crate::utilities::{cleanup, mash};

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
// One generation counter and six n-element arrays replace nausparse's globals.
pub(crate) fn prepare_workspace(context: &mut GraphContext, n: usize) {
    let len = n
        .checked_mul(6)
        .and_then(|v| v.checked_add(1))
        .expect("sparse workspace size overflow");
    // Array boundaries change with n, so stale entries could then read as
    // current marks: clear once. With the same n, marks from earlier calls
    // are below the current generation and the other arrays are written
    // before they are read, so repeated calls skip the O(n) clear.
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

struct SparseWorkspace<'a> {
    cell_start: &'a mut [usize],
    active: WorkQueue<'a>,
    hits: &'a mut [usize],
    hit_cells: WorkQueue<'a>,
    marks: &'a mut [usize],
    neighbor_marks: &'a mut [usize],
    epoch: &'a mut usize,
}
impl<'a> SparseWorkspace<'a> {
    fn borrow(storage: &'a mut [usize], n: usize) -> Self {
        let (epoch, rest) = storage.split_first_mut().expect("sparse workspace");
        let (cell_start, rest) = rest.split_at_mut(n);
        let (active, rest) = rest.split_at_mut(n);
        let (hits, rest) = rest.split_at_mut(n);
        let (hit_cells, rest) = rest.split_at_mut(n);
        let (marks, neighbor_marks) = rest.split_at_mut(n);
        Self {
            cell_start,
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
            neighbor_marks,
            epoch,
        }
    }
    fn reset_marks(&mut self) {
        if *self.epoch == usize::MAX {
            self.marks.fill(0);
            self.neighbor_marks.fill(0);
            *self.epoch = 1;
        } else {
            *self.epoch += 1;
        }
    }
}

#[inline]
pub(crate) fn neighbors(graph: &[usize], v: usize) -> &[usize] {
    &graph[graph[v]..graph[v + 1]]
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
    let mut work = SparseWorkspace::borrow(&mut context.dense_workspace, n);
    for i in 0..n {
        let pi = p[i] as usize;
        if pi == i && !digraph {
            continue;
        }
        let row = neighbors(graph, i);
        let image = neighbors(graph, pi);
        if row.len() != image.len() {
            return false;
        }
        work.reset_marks();
        let epoch = *work.epoch;
        for &v in row {
            work.marks[p[v] as usize] = epoch;
        }
        if image.iter().any(|&w| work.marks[w] != epoch) {
            return false;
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
    let mut work = SparseWorkspace::borrow(&mut context.dense_workspace, n as usize);
    for (i, &v) in lab.iter().take(n as usize).enumerate() {
        work.cell_start[v as usize] = i;
    }
    for (i, &v) in lab.iter().take(n as usize).enumerate() {
        *same_rows = i as u32;
        let row = neighbors(graph, v as usize);
        let canon_row = neighbors(canonical, i);
        if row.len() != canon_row.len() {
            return if canon_row.len() < row.len() { -1 } else { 1 };
        }
        work.reset_marks();
        for &v in canon_row {
            work.marks[v] = *work.epoch;
        }
        let mut minimum = n as usize;
        for &v in row {
            let k = work.cell_start[v];
            if work.marks[k] == *work.epoch {
                work.marks[k] = 0;
            } else {
                minimum = minimum.min(k);
            }
        }
        if minimum != n as usize {
            return if canon_row
                .iter()
                .any(|&k| work.marks[k] == *work.epoch && k < minimum)
            {
                -1
            } else {
                1
            };
        }
    }
    *same_rows = n;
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
    let inverse = &mut context.dense_workspace[1..n + 1];
    for i in 0..n {
        inverse[lab[i] as usize] = i;
    }
    let start = same_rows as usize;
    let mut next = if start == 0 { n + 1 } else { canonical[start] };
    for i in start..n {
        canonical[i] = next;
        for &v in neighbors(graph, lab[i] as usize) {
            canonical[next] = inverse[v];
            next += 1;
        }
        canonical[i + 1] = next;
    }
}

fn distances(graph: &[usize], root: usize, hits: &mut [usize], queue: &mut WorkQueue<'_>) {
    let n = hits.len();
    hits.fill(n);
    hits[root] = 0;
    queue.clear();
    queue.push(root);
    let mut head = 0;
    while queue.len() < n && head < queue.len() {
        let v = queue[head];
        head += 1;
        for &w in neighbors(graph, v) {
            if hits[w] == n {
                hits[w] = hits[v] + 1;
                queue.push(w);
            }
        }
    }
}

// Split one cell by HITS, retaining nausparse's fragment order, active queue
// policy, and hash operations. The distance prepass has slightly different
// hash operations from ordinary refinement.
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
    let n = lab.len();
    let mut w1 = work.hits[lab[start] as usize];
    *code = mash(*code, start as i64);
    let mut v2 = start + 1;
    while ptn[v2 - 1] > level && work.hits[lab[v2] as usize] == w1 {
        v2 += 1;
    }
    if ptn[v2 - 1] <= level {
        return v2;
    }
    let mut w2 = ALGORITHM_INFINITY as usize;
    let mut v3 = v2;
    let mut j = v2;
    loop {
        let vertex = lab[j];
        let w3 = work.hits[vertex as usize];
        if w3 == w1 {
            lab[j] = lab[v3];
            lab[v3] = lab[v2];
            lab[v2] = vertex;
            v2 += 1;
            v3 += 1;
        } else if w3 == w2 {
            lab[j] = lab[v3];
            lab[v3] = vertex;
            v3 += 1;
        } else if w3 < w1 {
            lab[j] = lab[v2];
            lab[v2] = lab[start];
            lab[start] = vertex;
            v3 = v2 + 1;
            v2 = start + 1;
            w2 = w1;
            w1 = w3;
        } else if w3 < w2 {
            lab[j] = lab[v2];
            lab[v2] = vertex;
            v3 = v2 + 1;
            w2 = w3;
        }
        let more = ptn[j] > level;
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
    if v2 == start + 1 {
        work.cell_start[lab[start] as usize] = n;
    }
    if v3 == v2 + 1 {
        work.cell_start[lab[v2] as usize] = n;
    } else {
        for &v in &lab[v2..v3] {
            work.cell_start[v as usize] = v2;
        }
    }
    *cells += 1;
    ptn[v2 - 1] = level;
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
    lab[v3..j].sort_unstable_by_key(|&v| work.hits[v as usize]);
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
        ptn[k] = level;
        if distance_pass {
            *code = mash(*code, k as i64);
        }
        *cells += 1;
        let first = k + 1;
        active.set_bit(first);
        work.active.push(first);
        let weight = work.hits[lab[first] as usize];
        if !distance_pass {
            *code = mash(*code, weight as i64);
        }
        k = first;
        while k < j - 1 && work.hits[lab[k + 1] as usize] == weight {
            k += 1;
            work.cell_start[lab[k] as usize] = first;
        }
        let size = k - first + 1;
        if size == 1 {
            work.cell_start[lab[first] as usize] = n;
        } else {
            work.cell_start[lab[first] as usize] = first;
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
    let mut i = 0;
    while i < n {
        if ptn[i] <= level {
            work.cell_start[lab[i] as usize] = n;
            i += 1;
        } else {
            let start = i;
            loop {
                work.cell_start[lab[i] as usize] = start;
                let more = ptn[i] > level;
                i += 1;
                if !more {
                    break;
                }
            }
        }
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
    }
    while !work.active.is_empty() && (*cells as usize) < n {
        let singleton = work.active.iter().take(10).position(|&v| ptn[v] <= level);
        let mut splitter = if let Some(pos) = singleton {
            work.active.swap_remove(pos)
        } else {
            work.active.pop().unwrap()
        };
        active.unset_bit(splitter);
        longcode = mash(longcode, splitter as i64);
        work.reset_marks();
        work.hit_cells.clear();
        if ptn[splitter] <= level {
            for &v in neighbors(graph, lab[splitter] as usize) {
                work.neighbor_marks[v] = *work.epoch;
                let cell = work.cell_start[v];
                if cell != n && work.marks[cell] != *work.epoch {
                    work.marks[cell] = *work.epoch;
                    work.hit_cells.push(cell);
                }
            }
            work.hit_cells.sort_unstable();
            longcode = mash(longcode, work.hit_cells.len() as i64);
            for h in 0..work.hit_cells.len() {
                let start = work.hit_cells[h];
                let mut j = start;
                let mut v2 = start;
                let mut count = 0;
                longcode = mash(longcode, start as i64);
                loop {
                    let vertex = lab[j];
                    if work.neighbor_marks[vertex as usize] == *work.epoch {
                        work.hits[count] = vertex as usize;
                        count += 1;
                    } else {
                        lab[v2] = vertex;
                        v2 += 1;
                    }
                    let more = ptn[j] > level;
                    j += 1;
                    if !more {
                        break;
                    }
                }
                longcode = mash(longcode, count as i64);
                let mut v3 = v2;
                for k in (0..count).rev() {
                    let v = work.hits[k];
                    work.cell_start[v] = v2;
                    lab[v3] = v as u32;
                    v3 += 1;
                }
                if v2 != v3 && v2 != start {
                    *cells += 1;
                    if v2 == start + 1 {
                        work.cell_start[lab[start] as usize] = n;
                    }
                    if v3 == v2 + 1 {
                        work.cell_start[lab[v2] as usize] = n;
                    }
                    ptn[v2 - 1] = level;
                    longcode = mash(longcode, v2 as i64);
                    let add = if v2 - start <= v3 - v2 && !active.is_bit_set(start) {
                        start
                    } else {
                        v2
                    };
                    active.set_bit(add);
                    work.active.push(add);
                }
            }
        } else {
            loop {
                for &v in neighbors(graph, lab[splitter] as usize) {
                    let cell = work.cell_start[v];
                    if cell == n {
                        continue;
                    }
                    if work.marks[cell] != *work.epoch {
                        work.marks[cell] = *work.epoch;
                        work.hit_cells.push(cell);
                        let mut k = cell;
                        loop {
                            work.hits[lab[k] as usize] = 0;
                            let more = ptn[k] > level;
                            k += 1;
                            if !more {
                                break;
                            }
                        }
                    }
                    work.hits[v] += 1;
                }
                let more = ptn[splitter] > level;
                splitter += 1;
                if !more {
                    break;
                }
            }
            work.hit_cells.sort_unstable();
            longcode = mash(longcode, work.hit_cells.len() as i64);
            for h in 0..work.hit_cells.len() {
                split_by_counts(
                    lab,
                    ptn,
                    level,
                    cells,
                    active,
                    &mut longcode,
                    work.hit_cells[h],
                    false,
                    &mut work,
                );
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
    let mut work = SparseWorkspace::borrow(&mut context.dense_workspace, n);
    work.active.clear(); // starts
    work.hit_cells.clear(); // sizes
    let mut i = 0;
    while i < n {
        if ptn[i] as i32 <= level {
            work.cell_start[lab[i] as usize] = n;
            i += 1;
        } else {
            let start = i;
            loop {
                work.cell_start[lab[i] as usize] = work.active.len();
                let more = ptn[i] as i32 > level;
                i += 1;
                if !more {
                    break;
                }
            }
            work.active.push(start);
            work.hit_cells.push(i - start);
        }
    }
    if work.active.is_empty() {
        return n as i32;
    }
    work.hits[..work.active.len()].fill(0);
    let (mut best, mut max_count) = (work.active[0], 0);
    for &start in work.active.iter() {
        let row = neighbors(graph, lab[start] as usize);
        for &v in row {
            let cell = work.cell_start[v];
            if cell != n {
                work.hits[cell] += 1;
            }
        }
        let mut count = 0;
        for &v in row {
            let cell = work.cell_start[v];
            if cell != n {
                if work.hits[cell] > 0 && work.hits[cell] < work.hit_cells[cell] {
                    count += 1;
                }
                work.hits[cell] = 0;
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
    let weights = &mut context.dense_workspace[1..n as usize + 1];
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
        for &v in neighbors(graph, i) {
            wweight = (wweight + (weights[v] as u32 ^ FUZZ2[weights[v] & 3])) & 0o77777;
            invariant[v] = (invariant[v] + vweight) & 0o77777;
        }
        invariant[i] = (invariant[i] + wweight) & 0o77777;
    }
}
