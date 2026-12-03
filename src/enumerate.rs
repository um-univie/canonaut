//! Streaming enumeration of nonisomorphic simple undirected graphs.
//!
//! Ports the canonical augmentation and subset-orbit machinery of nauty 2.8.9
//! `geng` (Brendan McKay). Graphs are built by adjoining a vertex of maximum
//! degree. Automorphisms remove equivalent extensions; a canonical deletion
//! test selects one construction path per isomorphism class.
//!
//! ```
//! use canonaut::enumerate::{GraphEnumerator, EnumerateOptions};
//! use std::ops::ControlFlow;
//! let mut generator = GraphEnumerator::new(EnumerateOptions::new(5)).unwrap();
//! let stats = generator.generate(|graph| {
//!     assert_eq!(graph.order(), 5);
//!     ControlFlow::Continue(())
//! }).unwrap();
//! assert_eq!(stats.graphs, 34);
//! ```
//!
//! Orders are limited to one machine word (32 or 64 vertices). Subset tables
//! can grow exponentially; construction checks a configurable memory budget
//! before allocating them. Output order is not an API guarantee. Triangle-free,
//! 4-cycle-free and bipartite graphs (the C original's `-t`, `-f`, `-b`) are
//! built in; [`GraphEnumerator::generate_pruned`] provides the C original's
//! `PRUNE` and `PREPRUNE` hooks for other hereditary restrictions.
//! [`EnumerateOptions::res`] and [`EnumerateOptions::modulus`] split a request
//! into disjoint parts that can run in parallel, as the C original's `res/mod`
//! does. Sparse6 output is not supported.

use crate::{
    refine::GraphContext,
    search::{AutomorphismObserver, canonicalize_observed},
    structs::{Statistics, manager::CanonautOptions},
};
use std::{
    fmt, io,
    ops::{ControlFlow, RangeInclusive},
};

/// Largest supported order on this platform.
pub const MAX_ORDER: usize = usize::BITS as usize;
type Graph = [usize; MAX_ORDER];
type Labels = [u32; MAX_ORDER];

// Optional direct subset lookup is useful at small orders. Cap its total
// storage independently of the caller's table budget; larger levels rank
// subsets instead. Even a single table at this cap has indices that fit u32.
const INVERSE_TABLE_BUDGET: usize = 128 * 1024;

// C(n, k), indexed by [k][n]. Parent orders are strictly below MAX_ORDER,
// so every coefficient fits usize on both 32-bit and 64-bit targets.
static SUBSET_BINOMIAL: [[usize; MAX_ORDER]; MAX_ORDER] = {
    let mut table = [[0; MAX_ORDER]; MAX_ORDER];
    let mut n = 0;
    while n < MAX_ORDER {
        table[0][n] = 1;
        let mut k = 1;
        while k <= n {
            table[k][n] = table[k][n - 1] + table[k - 1][n - 1];
            k += 1;
        }
        n += 1;
    }
    table
};

/// Rank a subset within its cardinality, in the numeric order used by Gosper's
/// successor. For set bits v_1 < ... < v_k, rank = sum_i C(v_i, i).
/// Counting subsets by their highest bit gives the same recurrence as this
/// sum. No inverse table proportional to 2^n is needed.
#[inline]
fn subset_rank(mut mask: usize) -> (usize, usize) {
    let mut cardinality = 0;
    let mut rank = 0;
    while mask != 0 {
        cardinality += 1;
        let vertex = mask.trailing_zeros() as usize;
        mask &= mask - 1;
        rank += SUBSET_BINOMIAL[cardinality][vertex];
    }
    (cardinality, rank)
}

// Without hardware POPCNT (e.g. portable x86-64 builds), `count_ones` is a
// dozen-instruction bit-twiddling sequence. Words derived from adjacency rows
// only have bits for vertices below the order, i.e. in the top `order` bit
// positions, so at small orders one table load counts them exactly.
const ROW_TABLE_BITS: usize = 12;
static ROW_POPCOUNT: [u8; 1 << ROW_TABLE_BITS] = {
    let mut table = [0; 1 << ROW_TABLE_BITS];
    let mut i = 1;
    while i < table.len() {
        table[i] = table[i >> 1] + (i & 1) as u8;
        i += 1;
    }
    table
};
/// Set bits of `x`, which must have bits only for vertices below `n`.
#[inline(always)]
fn row_popcount(x: usize, n: usize) -> usize {
    debug_assert!(n == MAX_ORDER || x & (usize::MAX >> n) == 0);
    const MASK: usize = (1 << ROW_TABLE_BITS) - 1;
    if !cfg!(target_feature = "popcnt") && n <= ROW_TABLE_BITS {
        ROW_POPCOUNT[x >> (MAX_ORDER - ROW_TABLE_BITS)] as usize
    } else if !cfg!(target_feature = "popcnt") && n <= 2 * ROW_TABLE_BITS {
        ROW_POPCOUNT[x >> (MAX_ORDER - ROW_TABLE_BITS)] as usize
            + ROW_POPCOUNT[(x >> (MAX_ORDER - 2 * ROW_TABLE_BITS)) & MASK] as usize
    } else {
        x.count_ones() as usize
    }
}

/// Position masks (cell ends, active cells) are internal to the candidate
/// tests and use least-significant-bit-first order, so the lowest position is
/// found and cleared cheaply. Vertex masks use `bit`, matching the rows.
#[inline]
fn pos(i: usize) -> usize {
    1usize << i
}

#[inline]
fn bit(v: usize) -> usize {
    1usize << (MAX_ORDER - 1 - v)
}

/// Rejection hooks matching the C original's compile-time `PREPRUNE` and `PRUNE`
/// services, for [`GraphEnumerator::generate_pruned`]. Each receives a graph of `n`
/// vertices, in construction labelling, and the target order; returning `true`
/// rejects that graph and everything that would be built from it.
///
/// Vertices are added in order 0, 1, 2, ..., so every graph passed is an
/// induced subgraph of all its descendants, and vertex `n - 1` is the one just
/// added. Rejecting by a hereditary property (one closed under deleting
/// vertices) therefore yields exactly the graphs with that property. The call
/// order matches the C original, so hooks may cache per-order state derived
/// incrementally from the parent's call:
///
/// * `preprune` is called on each candidate child of orders 2..=target before
///   its canonicity test. An intermediate candidate that passes is extended
///   before any other candidate of its order is offered.
/// * `prune` is called on each accepted intermediate graph, orders
///   1..target, before its children (only if it has a feasible extension),
///   and on each accepted graph of the target order, before output.
///
/// As in the C original, a target order of 1 emits its single graph without
/// calling either hook.
pub trait EnumeratePrune {
    /// Called on each candidate child before its canonicity test; return
    /// `true` to reject it. The default accepts every graph.
    fn preprune(&mut self, graph: EnumeratedGraph<'_>, target_order: usize) -> bool {
        let _ = (graph, target_order);
        false
    }
    /// Called on each accepted graph before it is extended or output; return
    /// `true` to reject it. The default accepts every graph.
    fn prune(&mut self, graph: EnumeratedGraph<'_>, target_order: usize) -> bool {
        let _ = (graph, target_order);
        false
    }
}
/// No pruning.
impl EnumeratePrune for () {}
impl<P: EnumeratePrune + ?Sized> EnumeratePrune for &mut P {
    #[inline]
    fn preprune(&mut self, graph: EnumeratedGraph<'_>, target_order: usize) -> bool {
        (**self).preprune(graph, target_order)
    }
    #[inline]
    fn prune(&mut self, graph: EnumeratedGraph<'_>, target_order: usize) -> bool {
        (**self).prune(graph, target_order)
    }
}

/// The restricted classes in [`EnumerateOptions`]. Each class is hereditary, and
/// adjoining a vertex joined to S to a graph in the class stays in it exactly
/// when no two members of S conflict: for triangle-free graphs, when they are
/// adjacent; for 4-cycle-free graphs, when they share a neighbor; for bipartite
/// graphs, when they lie on opposite sides of one component. So `extend`
/// enumerates only the subsets without a conflicting pair, as the C original
/// restricts its candidate neighbourhoods, instead of testing each child.
#[derive(Clone, Copy, Debug)]
struct ClassFilter {
    triangle_free: bool,
    square_free: bool,
    bipartite: bool,
}
impl ClassFilter {
    fn of(options: &EnumerateOptions) -> Option<Self> {
        (options.triangle_free || options.square_free || options.bipartite).then_some(Self {
            triangle_free: options.triangle_free,
            square_free: options.square_free,
            bipartite: options.bipartite,
        })
    }
    /// conflicts[v] has bit u (least significant first) when u and v may not
    /// both be neighbors of a new vertex. `graph` is in the class.
    fn conflicts(&self, graph: &[usize], conflicts: &mut [usize; MAX_ORDER]) {
        let n = graph.len();
        for (v, (conflict, &row)) in conflicts.iter_mut().zip(graph).enumerate() {
            let mut mask = 0;
            if self.triangle_free {
                mask |= row;
            }
            if self.square_free {
                let mut rest = row;
                while rest != 0 {
                    let w = rest.leading_zeros() as usize;
                    rest &= !bit(w);
                    mask |= graph[w];
                }
                mask &= !bit(v);
            }
            *conflict = mask.reverse_bits();
        }
        if self.bipartite {
            let mut unseen = usize::MAX << (MAX_ORDER - n);
            while unseen != 0 {
                let start = bit(unseen.leading_zeros() as usize);
                unseen &= !start;
                let mut sides = [start, 0];
                let mut frontier = start;
                let mut side = 0;
                while frontier != 0 {
                    let mut reached = 0;
                    let mut rest = frontier;
                    while rest != 0 {
                        let v = rest.leading_zeros() as usize;
                        reached |= graph[v];
                        rest &= !bit(v);
                    }
                    side ^= 1;
                    frontier = reached & unseen;
                    unseen &= !frontier;
                    sides[side] |= frontier;
                }
                for side in 0..2 {
                    let other = sides[1 - side].reverse_bits();
                    let mut rest = sides[side];
                    while rest != 0 {
                        let v = rest.leading_zeros() as usize;
                        rest &= !bit(v);
                        conflicts[v] |= other;
                    }
                }
            }
        }
    }
}

/// How `extend` lists the neighbor subsets of a new vertex.
#[derive(Clone, Copy, Debug)]
enum Subsets {
    /// Every subset, from the shared tables.
    All,
    /// Subsets meeting each component at most once, in numeric order.
    Forest,
    /// Subsets without a pair conflicting under the classes, by cardinality
    /// and then numeric order, as `All` visits them.
    Classes(ClassFilter),
}
impl Subsets {
    #[inline]
    fn per_node(self) -> bool {
        !matches!(self, Self::All)
    }
    /// Sort key of the per-node subset lists.
    #[inline]
    fn key(self, set: usize) -> (u32, usize) {
        match self {
            Self::Classes(_) => (set.count_ones(), set),
            _ => (0, set),
        }
    }
}

/// What to generate: the order, inclusive edge and degree bounds, and
/// optional restrictions. Bounds that no graph meets generate no graphs.
///
/// Construct with [`EnumerateOptions::new`] and set fields; new options may be
/// added in minor releases.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct EnumerateOptions {
    /// Number of vertices, from 1 to the machine word size (64 or 32).
    pub order: usize,
    /// Fewest edges (the C original's `mine` in `mine:maxe`). Defaults to 0.
    pub min_edges: usize,
    /// Most edges, or `None` for no upper bound.
    pub max_edges: Option<usize>,
    /// Smallest vertex degree (the C original's `-d`). Defaults to 0.
    pub min_degree: usize,
    /// Largest vertex degree (the C original's `-D`), or `None` for no bound.
    pub max_degree: Option<usize>,
    /// Only connected graphs (the C original's `-c`).
    pub connected: bool,
    /// Canonically label each output using the uncoloured dense algorithm.
    pub canonical: bool,
    /// Only graphs without triangles (the C original's `-t`).
    pub triangle_free: bool,
    /// Only graphs without 4-cycles (the C original's `-f`).
    pub square_free: bool,
    /// Only bipartite graphs (the C original's `-b`).
    pub bipartite: bool,
    /// Maximum total bytes of subset, subset-orbit, and lookup table storage.
    /// Other working storage is O(order²). Defaults to 256 MiB.
    ///
    /// Unrestricted requests allocate their tables up front, so
    /// [`GraphEnumerator::new`] fails if they do not fit. Trees and the restricted
    /// classes build a subset list per node instead, which is charged as it
    /// grows: such a request fails with [`EnumerateError::TableMemoryLimit`]
    /// during generation, after earlier graphs were emitted, if its largest
    /// lists do not fit.
    pub table_memory_limit: usize,
    /// Generate only part `res` of `modulus` disjoint parts (the C original's
    /// `res/mod`). The parts for `res` in `0..modulus` together give exactly
    /// the unsplit output, so they can run in parallel. Defaults to `0` of `1`.
    pub res: u64,
    /// The number of parts; see [`res`](Self::res).
    pub modulus: u64,
}

impl EnumerateOptions {
    /// All graphs of `order` vertices: no bounds or restrictions, construction
    /// labelling, a 256 MiB table budget and no splitting.
    pub fn new(order: usize) -> Self {
        Self {
            order,
            min_edges: 0,
            max_edges: None,
            min_degree: 0,
            max_degree: None,
            connected: false,
            canonical: false,
            triangle_free: false,
            square_free: false,
            bipartite: false,
            table_memory_limit: 256 * 1024 * 1024,
            res: 0,
            modulus: 1,
        }
    }
}

/// Why a request could not be generated.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum EnumerateError {
    /// The order is zero or larger than the machine word size.
    UnsupportedOrder(usize),
    /// A lower edge or degree bound exceeds the corresponding upper bound.
    InvalidBounds,
    /// Subset storage would exceed [`EnumerateOptions::table_memory_limit`]. For
    /// trees and restricted classes this can be returned during generation.
    TableMemoryLimit,
    /// The allocator could not provide the subset tables.
    AllocationFailed,
    /// More graphs than fit in a `u64`.
    CountOverflow,
    /// Canonical labelling of an output graph failed with this nauty status
    /// code. This indicates a bug.
    Canonicalization(u32),
    /// `modulus` is zero or `res` is not below it.
    InvalidSplit,
}
impl fmt::Display for EnumerateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedOrder(n) => write!(f, "order {n} is outside 1..={MAX_ORDER}"),
            Self::InvalidBounds => write!(f, "lower bound exceeds upper bound"),
            Self::TableMemoryLimit => write!(
                f,
                "subset tables exceed the configured memory limit; reduce order or maximum degree"
            ),
            Self::AllocationFailed => write!(f, "could not allocate subset tables"),
            Self::CountOverflow => write!(f, "graph count exceeds u64"),
            Self::Canonicalization(code) => write!(f, "canonicalization failed (status {code})"),
            Self::InvalidSplit => write!(f, "res must be less than a nonzero mod"),
        }
    }
}
impl std::error::Error for EnumerateError {}

/// A graph borrowed for the duration of the visitor call.
#[derive(Debug, Clone, Copy)]
pub struct EnumeratedGraph<'a> {
    adjacency: &'a [usize],
}
impl EnumeratedGraph<'_> {
    /// Number of vertices.
    pub fn order(&self) -> usize {
        self.adjacency.len()
    }
    /// Dense adjacency, one MSB-first machine word per vertex.
    pub fn adjacency(&self) -> &[usize] {
        self.adjacency
    }
    /// Panics if either vertex is outside the graph.
    pub fn has_edge(&self, u: usize, v: usize) -> bool {
        assert!(u < self.order() && v < self.order());
        self.adjacency[u] & bit(v) != 0
    }
    /// Write one graph6 record, including its trailing newline, without allocating.
    pub fn write_graph6(&self, writer: &mut impl io::Write) -> io::Result<()> {
        crate::graph6::write_graph6_adjacency(self.adjacency, self.order(), writer)
    }
}

/// Totals from one generation run.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct EnumerationStats {
    /// Number of graphs passed to the visitor.
    pub graphs: u64,
    /// Number of graphs with each edge count: `by_edges[e]` counts those with
    /// `e` edges, for `e` in `0..=order * (order - 1) / 2`.
    pub by_edges: Vec<u64>,
    /// False when the visitor requested early termination.
    pub completed: bool,
}

/// Subset tables for one parent order. They are fixed after construction and
/// shared read-only by every worker.
#[derive(Default)]
struct SharedLevel {
    sets: Vec<usize>,
    inverse: Vec<u32>,
    starts: Vec<usize>,
}
impl SharedLevel {
    fn new(n: usize, max_degree: usize) -> Result<Self, EnumerateError> {
        let count = subset_count(n, max_degree) as usize;
        let mut sets = Vec::new();
        sets.try_reserve_exact(count)
            .map_err(|_| EnumerateError::AllocationFailed)?;
        let mut starts = vec![0; n + 2];
        // Gosper's successor visits masks in numeric order within each cardinality.
        // n is a parent order, strictly less than MAX_ORDER.
        let limit = 1usize << n;
        for (k, start) in starts.iter_mut().enumerate().take(n + 1) {
            *start = sets.len();
            if k > max_degree {
                continue;
            }
            if k == 0 {
                sets.push(0);
                continue;
            }
            let mut mask = (1usize << k) - 1;
            while mask < limit {
                sets.push(mask);
                let low = mask & mask.wrapping_neg();
                let next = mask + low;
                if next >= limit {
                    break;
                }
                mask = next | (((next ^ mask) >> 2) / low);
            }
        }
        starts[n + 1] = sets.len();
        Ok(Self {
            sets,
            inverse: Vec::new(),
            starts,
        })
    }
    fn add_inverse(&mut self, n: usize, budget: &mut usize) {
        // Compute in u128 so near-word-width parents safely fall back to rank.
        let bytes = (1u128 << n) * size_of::<u32>() as u128;
        if bytes > (*budget).min(INVERSE_TABLE_BUDGET) as u128 {
            return;
        }
        let count = 1usize << n;
        let mut inverse = Vec::new();
        // This optional optimization must not reject an otherwise feasible
        // request if allocation fails. Required tables are allocated first.
        if inverse.try_reserve_exact(count).is_err() {
            return;
        }
        inverse.resize(count, 0);
        for (i, &mask) in self.sets.iter().enumerate() {
            inverse[mask] = i as u32;
        }
        self.inverse = inverse;
        *budget -= bytes as usize;
    }
}

/// Bytes the per-node subset lists of one worker may still reserve.
///
/// Forest and class lists depend on the node, and their worst case (every
/// subset of a near-empty graph) is rarely reached, so they are charged as
/// they grow rather than up front. Capacity is charged, not length, and a
/// list keeps its capacity across nodes, so the charge is the peak.
struct ListBudget {
    remaining: usize,
}
impl ListBudget {
    /// Grows `list` to hold at least `needed` elements, doubling where the
    /// budget allows but never past `cap`, the most the list can need. So
    /// the up-front worst case of the shared tables always suffices.
    #[cold]
    #[inline(never)]
    fn grow(
        &mut self,
        list: &mut Vec<usize>,
        needed: usize,
        cap: usize,
    ) -> Result<(), EnumerateError> {
        let word = size_of::<usize>();
        let capacity = list.capacity();
        if needed <= capacity {
            return Ok(());
        }
        let affordable = capacity.saturating_add(self.remaining / word);
        if needed > affordable {
            return Err(EnumerateError::TableMemoryLimit);
        }
        let target = needed
            .max(capacity.saturating_mul(2).max(16).min(cap))
            .min(affordable);
        list.try_reserve_exact(target - list.len())
            .map_err(|_| EnumerateError::AllocationFailed)?;
        let charged = (list.capacity() - capacity).saturating_mul(word);
        self.remaining = self.remaining.saturating_sub(charged);
        Ok(())
    }
    #[inline]
    fn reserve(
        &mut self,
        list: &mut Vec<usize>,
        needed: usize,
        cap: usize,
    ) -> Result<(), EnumerateError> {
        if needed > list.capacity() {
            self.grow(list, needed, cap)
        } else {
            Ok(())
        }
    }
}

/// Mutable subset-orbit state for one parent order, owned by a single worker.
#[derive(Default)]
struct LevelState {
    /// Forest and class generation rebuild a graph-dependent subset list per
    /// node.
    node_sets: Vec<usize>,
    /// Sorting buffer for `node_sets`.
    scratch: Vec<usize>,
    parents: Vec<usize>,
    lo: usize,
    hi: usize,
    initialized: bool,
    /// Lower cardinality bound from `prepare`; refined on first use.
    lower: usize,
    /// Per-node subset filter (see `ExtensionRules`): first index to visit,
    /// required mask, maximum-degree mask, and the index range or (for
    /// forests) cardinality of subsets with the last vertex's degree.
    filter: (usize, usize, usize, usize, usize),
    bounds_cache: Option<(usize, usize, Option<(usize, usize)>)>,
}
impl LevelState {
    fn new(count: usize, per_node: bool) -> Result<Self, EnumerateError> {
        let mut parents = Vec::new();
        parents
            .try_reserve_exact(count)
            .map_err(|_| EnumerateError::AllocationFailed)?;
        parents.resize(count, 0);
        let mut node_sets = Vec::new();
        if per_node {
            node_sets
                .try_reserve_exact(count)
                .map_err(|_| EnumerateError::AllocationFailed)?;
        }
        Ok(Self {
            node_sets,
            parents,
            ..Default::default()
        })
    }
    fn prepare(&mut self, shared: &SharedLevel, bounds: (usize, usize)) {
        self.lo = shared.starts[bounds.0];
        self.hi = shared.starts[bounds.1 + 1];
        self.lower = bounds.0;
        // Rigid and refinement-rejected candidates never need subset orbits.
        self.initialized = false;
    }
    fn prepare_sets(
        &mut self,
        graph: &[usize],
        (lower, upper): (usize, usize),
        mode: Subsets,
        budget: &mut ListBudget,
    ) -> Result<(), EnumerateError> {
        // Build only the subsets without a conflicting pair of vertices.
        let mut conflicts = [0; MAX_ORDER];
        match mode {
            // Adjoining a vertex to a forest preserves acyclicity exactly when
            // its neighbors lie in distinct components.
            Subsets::Forest => {
                let mut unseen = usize::MAX << (MAX_ORDER - graph.len());
                while unseen != 0 {
                    let component = take_component(graph, &mut unseen);
                    let mask = component.reverse_bits();
                    let mut members = mask;
                    while members != 0 {
                        let v = members.trailing_zeros() as usize;
                        members &= members - 1;
                        conflicts[v] = mask;
                    }
                }
            }
            Subsets::Classes(classes) => classes.conflicts(graph, &mut conflicts),
            Subsets::All => unreachable!("shared subsets are not rebuilt"),
        }
        let cap = usize::try_from(subset_count(graph.len(), upper)).unwrap_or(usize::MAX);
        let sets = &mut self.node_sets;
        sets.clear();
        budget.reserve(sets, 1, cap)?;
        sets.push(0);
        let n = graph.len();
        for (v, &conflict) in conflicts.iter().enumerate().take(n) {
            // A set extended by v can still gain the vertices after v. One
            // that cannot reach `lower` that way is never kept, and neither
            // is anything built from it, so it is not built.
            let smallest = (lower + v).saturating_sub(n);
            let count = sets.len();
            for i in 0..count {
                let subset = sets[i];
                let size = subset.count_ones() as usize;
                if subset & conflict == 0 && size < upper && size >= smallest {
                    if sets.len() == sets.capacity() {
                        budget.grow(sets, sets.len() + 1, cap)?;
                    }
                    sets.push(subset | (1usize << v));
                }
            }
        }
        // Each pass appends sets containing v after those below 2^v, so the
        // list is in numeric order. A sorted list permits lookup without an
        // inverse table; automorphisms preserve cardinality and conflicts.
        if let Subsets::Classes(_) = mode {
            // Stable counting sort by cardinality, dropping those below lower.
            let mut starts = [0usize; MAX_ORDER + 2];
            for &set in sets.iter() {
                starts[set.count_ones() as usize + 1] += 1;
            }
            starts[..=lower].fill(0);
            for k in 1..starts.len() {
                starts[k] += starts[k - 1];
            }
            let scratch = &mut self.scratch;
            scratch.clear();
            budget.reserve(scratch, starts[MAX_ORDER + 1], cap)?;
            scratch.resize(starts[MAX_ORDER + 1], 0);
            for &set in sets.iter() {
                let k = set.count_ones() as usize;
                if k >= lower {
                    scratch[starts[k]] = set;
                    starts[k] += 1;
                }
            }
            std::mem::swap(sets, scratch);
        } else {
            sets.retain(|s| s.count_ones() as usize >= lower);
        }
        budget.reserve(&mut self.parents, sets.len(), cap)?;
        if self.parents.len() < sets.len() {
            self.parents.resize(sets.len(), 0);
        }
        self.lo = 0;
        self.hi = sets.len();
        self.lower = lower;
        self.initialized = false;
        Ok(())
    }
}
fn root(parents: &mut [usize], mut i: usize) -> usize {
    while parents[i] != i {
        parents[i] = parents[parents[i]];
        i = parents[i];
    }
    i
}

/// Automorphism observer combining one level's shared tables and orbit state.
struct Orbits<'a> {
    shared: &'a SharedLevel,
    state: &'a mut LevelState,
    mode: Subsets,
    /// Degrees of the node with (order, min_degree), used to skip subsets
    /// that `extend` will reject anyway. `None` processes every subset.
    rules: Option<(&'a [usize], usize, usize)>,
    budget: &'a mut ListBudget,
}
impl Orbits<'_> {
    fn prepare(&mut self, graph: &[usize], bounds: (usize, usize)) -> Result<(), EnumerateError> {
        if self.mode.per_node() {
            self.state
                .prepare_sets(graph, bounds, self.mode, self.budget)
        } else {
            self.state.prepare(self.shared, bounds);
            Ok(())
        }
    }
}
impl AutomorphismObserver for Orbits<'_> {
    fn automorphism(&mut self, permutation: &[u32]) {
        let shared = self.shared;
        let state = &mut *self.state;
        let (mode, tree) = (self.mode, self.mode.per_node());
        let sets: &[usize] = if tree { &state.node_sets } else { &shared.sets };
        let (lo, hi) = (state.lo, state.hi);
        let (inverse, starts) = (&shared.inverse[..], &shared.starts[..]);
        let parents = &mut state.parents[..];
        if !state.initialized {
            for (i, parent) in (lo..hi).zip(&mut parents[lo..hi]) {
                *parent = i;
            }
            state.initialized = true;
            state.filter = match self.rules {
                None => (lo, 0, 0, 0, 0),
                Some((degrees, order, min_degree)) => {
                    let rules = extension_rules(degrees, order, min_degree, state.lower);
                    if tree {
                        (lo, rules.required, rules.max_set, rules.degree, 0)
                    } else {
                        let first = starts[rules.lower.min(starts.len() - 1)].max(lo);
                        let window = (starts[rules.degree], starts[rules.degree + 1]);
                        (first, rules.required, rules.max_set, window.0, window.1)
                    }
                }
            };
        }
        let (first, required, max_set, a, b) = state.filter;
        let mut moved = 0;
        for (v, &image) in permutation.iter().enumerate() {
            if image as usize != v {
                moved |= 1usize << v;
            }
        }
        for (i, &set) in (first.min(hi)..hi).zip(&sets[first.min(hi)..hi]) {
            let mut mask = set & moved;
            if mask == 0 || required & !set != 0 {
                continue;
            }
            if set & max_set != 0
                && if tree {
                    set.count_ones() as usize == a
                } else {
                    (a..b).contains(&i)
                }
            {
                continue;
            }
            let mut image = set & !moved;
            while mask != 0 {
                let v = mask.trailing_zeros() as usize;
                mask &= mask - 1;
                image |= 1usize << permutation[v];
            }
            let j = if tree {
                sets.binary_search_by_key(&mode.key(image), |&s| mode.key(s))
                    .expect("per-node subset image")
            } else if !inverse.is_empty() {
                inverse[image] as usize
            } else {
                let (cardinality, rank) = subset_rank(image);
                starts[cardinality] + rank
            };
            let a = root(parents, i);
            let b = root(parents, j);
            parents[a.max(b)] = a.min(b);
        }
    }
}
/// Rules `extend` applies to the neighbor subset S of a new vertex, given the
/// degrees of the current graph: S may not have the current last degree and
/// meet `max_set` (the new vertex would not be the strict last of maximum
/// degree), S must contain `required` (vertices that otherwise miss the
/// minimum degree), and |S| >= the returned lower bound. All are defined by
/// degrees alone, so every automorphism maps allowed subsets to allowed ones.
struct ExtensionRules {
    degree: usize,
    max_set: usize,
    required: usize,
    lower: usize,
}
fn extension_rules(
    degrees: &[usize],
    order: usize,
    min_degree: usize,
    mut lower: usize,
) -> ExtensionRules {
    let n = degrees.len();
    let degree = degrees[n - 1];
    let mut max_set = 0usize;
    let mut required = 0usize;
    for (v, &d) in degrees.iter().enumerate() {
        if d == degree {
            max_set |= 1usize << v;
        }
        if d + order - n == min_degree {
            required |= 1usize << v;
        }
    }
    if lower == degree && max_set.count_ones() as usize + degree > n {
        lower += 1;
    }
    if n + 1 == order {
        lower = lower.max(min_degree);
    }
    ExtensionRules {
        degree,
        max_set,
        required,
        lower,
    }
}

fn subset_count(n: usize, degree: usize) -> u128 {
    let mut choose = 1u128;
    let mut sum = 1;
    for k in 1..=n.min(degree) {
        choose = choose * (n + 1 - k) as u128 / k as u128;
        sum += choose;
    }
    sum
}

struct Search {
    options: CanonautOptions,
    context: GraphContext,
    lab: Labels,
    ptn: Labels,
    orbits: Labels,
    canonical: Graph,
    values: Graph,
    refinement: RefinementScratch,
    /// The partition during candidate tests: cell_at[s] is the vertex set
    /// (bit(v) per vertex) of the cell starting at position s. Only entries
    /// at cell starts are meaningful.
    cell_at: Graph,
}
struct RefinementScratch {
    /// Bit-sliced neighbor counters: bit v of planes[p] is bit p of the
    /// count for vertex v. Counts are at most MAX_ORDER, so 7 planes suffice.
    planes: [usize; 8],
    /// Count classes of one cell, in increasing count order, and a buffer
    /// for building them.
    classes: Graph,
    spare: Graph,
}
impl Search {
    fn new(n: usize) -> Self {
        let mut options = CanonautOptions {
            get_canonical: true,
            ..Default::default()
        };
        options.algorithm_context.ensure_capacity(1, n as u32);
        Self {
            options,
            context: GraphContext::new(n),
            lab: [0; MAX_ORDER],
            ptn: [0; MAX_ORDER],
            orbits: [0; MAX_ORDER],
            canonical: [0; MAX_ORDER],
            values: [0; MAX_ORDER],
            refinement: RefinementScratch {
                planes: [0; 8],
                classes: [0; MAX_ORDER],
                spare: [0; MAX_ORDER],
            },
            cell_at: [0; MAX_ORDER],
        }
    }
    fn run(
        &mut self,
        graph: &[usize],
        prepared: bool,
        observer: &mut impl AutomorphismObserver,
    ) -> Result<bool, EnumerateError> {
        let n = graph.len();
        self.options.default_partition = !prepared;
        let mut stats = Statistics::default();
        let mut workspace = [0; 50];
        canonicalize_observed::<false, _>(
            graph,
            &mut self.lab[..n],
            &mut self.ptn[..n],
            if prepared { Some(&[0]) } else { None },
            &mut self.orbits[..n],
            &mut self.options,
            &mut stats,
            &mut workspace,
            1,
            n as u32,
            Some(&mut self.canonical[..n]),
            &mut self.context,
            observer,
        );
        if stats.error_status_code != 0 {
            return Err(EnumerateError::Canonicalization(stats.error_status_code));
        }
        Ok(stats.number_of_orbits as usize == n)
    }
    /// Expand the cell masks into nauty's `lab`/`ptn` arrays for the full
    /// search. Candidate tests use only the masks. Vertices within a cell are
    /// listed in increasing order; nauty's canonical form and orbits do not
    /// depend on the order within cells.
    fn load_partition(&mut self, n: usize, ends: usize) {
        let mut position = 0;
        while position < n {
            let mut cell = self.cell_at[position];
            while cell != 0 {
                let v = cell.leading_zeros() as usize;
                cell &= !bit(v);
                self.lab[position] = v as u32;
                self.ptn[position] = u32::from(ends & pos(position) == 0);
                position += 1;
            }
        }
    }
    /// Two cells: vertices below the last vertex's (maximum) degree, then
    /// those of maximum degree. Returns the cell count, active cells, and
    /// cell-end mask (pos(i) set when a cell ends at position i).
    fn partition(&mut self, degrees: &[usize]) -> (usize, usize, usize) {
        let n = degrees.len();
        let degree = degrees[n - 1];
        let mut top = 0;
        for (v, &d) in degrees.iter().enumerate() {
            if d == degree {
                top |= bit(v);
            }
        }
        let all = usize::MAX << (MAX_ORDER - n);
        let first = n - row_popcount(top, n);
        if first == 0 {
            self.cell_at[0] = all;
            (1, pos(0), pos(n - 1))
        } else {
            self.cell_at[0] = all & !top;
            self.cell_at[first] = top;
            (2, pos(0) | pos(first), pos(n - 1) | pos(first - 1))
        }
    }
    fn accept_intermediate(
        &mut self,
        graph: &[usize],
        degrees: &[usize],
        mut orbits: Orbits<'_>,
        bounds: (usize, usize),
    ) -> Result<Option<bool>, EnumerateError> {
        let (mut cells, active, mut ends) = self.partition(degrees);
        let n = graph.len();
        if refine(
            graph,
            &mut self.cell_at,
            &mut cells,
            active,
            &mut ends,
            false,
            &mut self.refinement,
        ) < 0
        {
            return Ok(None);
        }
        orbits.prepare(graph, bounds)?;
        if cells == n {
            return Ok(Some(true));
        }
        self.load_partition(n, ends);
        let rigid = self.run(graph, true, &mut orbits)?;
        Ok((self.orbits[self.lab[n - 1] as usize] == self.orbits[n - 1]).then_some(rigid))
    }
    fn accept_final(
        &mut self,
        graph: &[usize],
        degrees: &[usize],
        unique: bool,
    ) -> Result<bool, EnumerateError> {
        if unique {
            return Ok(true);
        }
        let n = graph.len();
        let (mut cells, mut active, mut ends) = self.partition(degrees);
        // Split the maximum-degree cell (everything, if regular) by an
        // invariant: distances when regular, otherwise neighbors within the
        // cell. A larger value than the new vertex's rejects; smaller values
        // form a cell before the equal ones.
        let regular = cells == 1;
        let start = if regular {
            if !distance_invariant(graph, &mut self.values) {
                return Ok(false);
            }
            0
        } else {
            ends.trailing_zeros() as usize + 1
        };
        let max_vertices = self.cell_at[start];
        let invariant = |v: usize| {
            if regular {
                self.values[v]
            } else {
                row_popcount(graph[v] & max_vertices, n)
            }
        };
        let target = invariant(n - 1);
        let (mut less, mut equal) = (0, 0);
        let mut rest = max_vertices;
        while rest != 0 {
            let v = rest.leading_zeros() as usize;
            rest &= !bit(v);
            match invariant(v).cmp(&target) {
                std::cmp::Ordering::Greater => return Ok(false),
                std::cmp::Ordering::Less => less |= bit(v),
                std::cmp::Ordering::Equal => equal |= bit(v),
            }
        }
        if less != 0 {
            let left = start + row_popcount(less, n);
            if left == n - 1 {
                return Ok(true);
            }
            self.cell_at[start] = less;
            self.cell_at[left] = equal;
            ends |= pos(left - 1);
            cells += 1;
            active |= pos(left);
        }
        let code = refine(
            graph,
            &mut self.cell_at,
            &mut cells,
            active,
            &mut ends,
            true,
            &mut self.refinement,
        );
        if code < 0 {
            return Ok(false);
        }
        // The C original's cheap acceptance criterion for small nontrivial
        // cells.
        let mut cheap = code > 0 || n - cells <= 4;
        if !cheap && n - cells == 5 {
            // Start of the last cell: one past the previous cell end.
            let earlier = ends & !pos(n - 1);
            let start = if earlier == 0 {
                0
            } else {
                MAX_ORDER - earlier.leading_zeros() as usize
            };
            cheap = n - start != 4;
        } else if !cheap {
            let live = usize::MAX >> (MAX_ORDER - n);
            let starts = (pos(0) | (ends << 1)) & live;
            let nontrivial = (starts & !ends).count_ones() as usize;
            cheap = n - cells <= nontrivial + 1;
        }
        if cheap {
            return Ok(true);
        }
        self.load_partition(n, ends);
        self.run(graph, true, &mut ())?;
        Ok(self.orbits[self.lab[n - 1] as usize] == self.orbits[n - 1])
    }
}

/// Construction parameters and shared tables; immutable during generation.
struct Engine {
    order: usize,
    min_edges: usize,
    max_edges: usize,
    min_degree: usize,
    max_degree: usize,
    connected: bool,
    canonical: bool,
    feasible: bool,
    tree: bool,
    subsets: Subsets,
    /// `subsets.per_node()`, tested on every node.
    per_node: bool,
    levels: Vec<SharedLevel>,
    /// Edge counts of generated graphs emitted unchanged.
    direct: RangeInclusive<usize>,
    /// Edge counts of generated graphs whose complements are emitted instead.
    complement: RangeInclusive<usize>,
    /// Emit a complement only if it is connected.
    connected_complement: bool,
    /// Bytes of required and optional tables allocated by this engine.
    table_bytes: u128,
    /// Bytes a worker's per-node subset lists may reserve (see `ListBudget`).
    list_budget: usize,
}
impl Engine {
    #[allow(clippy::too_many_arguments)]
    fn new(
        n: usize,
        min_edges: usize,
        max_edges: Option<usize>,
        min_degree: usize,
        max_degree: Option<usize>,
        connected: bool,
        canonical: bool,
        table_memory_limit: usize,
        classes: Option<ClassFilter>,
    ) -> Result<Self, EnumerateError> {
        let max_degree = max_degree.unwrap_or(n - 1).min(n - 1);
        let max_edges = max_edges.unwrap_or(n * (n - 1) / 2).min(n * max_degree / 2);
        let mut max_degree = max_degree.min(max_edges);
        let min_degree = min_degree.max(usize::from(connected && n > 1));
        let mut min_edges = min_edges;
        // Check an impossible minimum before multiplying untrusted input.
        let feasible_degree = min_degree <= max_degree;
        if feasible_degree {
            min_edges = min_edges.max((n * min_degree).div_ceil(2));
        }
        if connected {
            min_edges = min_edges.max(n - 1);
        }
        let feasible = feasible_degree && min_edges <= max_edges;
        let tree = connected && max_edges == n - 1;
        // Forests are in every class, so trees ignore the classes.
        let subsets = match classes {
            _ if tree => Subsets::Forest,
            Some(classes) => Subsets::Classes(classes),
            None => Subsets::All,
        };
        if feasible {
            // All other vertices must receive at least min_degree. Feasibility
            // above establishes n * min_degree <= 2 * max_edges, so subtraction
            // is safe even for impossible or oversized user-supplied bounds.
            max_degree = max_degree.min(2 * max_edges - min_degree * (n - 1));
        }
        let mut levels = Vec::new();
        let mut table_bytes = 0;
        let mut list_budget = 0;
        if feasible && subsets.per_node() {
            // One level state per parent order; the lists are charged as
            // they grow. Every level's fixed part is m + 2 words, as below.
            let word = size_of::<usize>() as u128;
            let fixed: u128 = (1..n).map(|m| (m + 2) as u128 * word).sum();
            if fixed > table_memory_limit as u128 {
                return Err(EnumerateError::TableMemoryLimit);
            }
            levels.resize_with(n, SharedLevel::default);
            table_bytes = fixed;
            list_budget = table_memory_limit - fixed as usize;
        } else if feasible {
            let word = size_of::<usize>() as u128;
            let bytes: u128 = (1..n)
                .map(|m| (2 * subset_count(m, max_degree) + (m + 2) as u128) * word)
                .sum();
            if bytes > table_memory_limit as u128 {
                return Err(EnumerateError::TableMemoryLimit);
            }
            // Index levels by the parent order; level zero is never searched.
            levels.push(SharedLevel::default());
            for m in 1..n {
                levels.push(SharedLevel::new(m, max_degree)?);
            }
            table_bytes = bytes;
            let mut budget =
                (table_memory_limit as u128 - bytes).min(INVERSE_TABLE_BUDGET as u128) as usize;
            let before = budget;
            for (m, level) in levels.iter_mut().enumerate().skip(1) {
                level.add_inverse(m, &mut budget);
            }
            table_bytes += (before - budget) as u128;
        }
        Ok(Self {
            order: n,
            min_edges,
            max_edges,
            min_degree,
            max_degree,
            connected,
            canonical,
            feasible,
            tree,
            subsets,
            per_node: subsets.per_node(),
            levels,
            direct: 0..=n * (n - 1) / 2,
            complement: RangeInclusive::new(1, 0),
            connected_complement: false,
            table_bytes,
            list_budget,
        })
    }
    // The C original's xbnds: every later extension must preserve the
    // maximum-degree construction rule while reaching the requested edge
    // interval.
    fn bounds(&self, n: usize, edges: usize, degree: usize) -> Option<(usize, usize)> {
        let mut lower = if n == 1 {
            0
        } else {
            degree.max((2 * edges).div_ceil(n - 1))
        };
        let mut upper = n.min(self.max_degree);
        loop {
            if upper < lower {
                return None;
            }
            let mut d = upper;
            let mut total = edges + d;
            for m in n + 1..self.order {
                d = d.max((2 * total).div_ceil(m - 1));
                total += d;
            }
            if d <= self.max_degree && total <= self.max_edges {
                break;
            }
            upper = upper.checked_sub(1)?;
        }
        if edges + lower < self.min_edges {
            let remaining: usize = (n + 1..self.order).map(|m| m.min(self.max_degree)).sum();
            lower = lower.max(self.min_edges.saturating_sub(edges + remaining));
        }
        (lower <= upper).then_some((lower, upper))
    }
}

/// Generation output.
struct Output<V, P> {
    stats: EnumerationStats,
    visitor: V,
    pruner: P,
    split: Option<Split>,
}

/// res/mod splitting: accepted graphs of order `level` are numbered in
/// generation order, and only those numbered `res` modulo `modulus` are
/// extended or emitted. Generation order is deterministic, so the parts are
/// disjoint and cover the whole output.
#[derive(Clone, Copy)]
struct Split {
    level: usize,
    res: u64,
    modulus: u64,
    count: u64,
}
impl Split {
    fn new(options: &EnumerateOptions) -> Option<Self> {
        let n = options.order;
        (options.modulus > 1).then(|| Self {
            // At n - 3 the parts of order 11 are within about 1.3x of each
            // other, while the work every part repeats above the split level
            // stays negligible (n - 2 balances better but repeats ~2% per
            // part). Order 1 is handled separately.
            level: n.saturating_sub(3).clamp(2.min(n), n),
            res: options.res,
            modulus: options.modulus,
            count: 0,
        })
    }
}
impl<V, P> Output<V, P> {
    /// Whether an accepted graph of `order` vertices belongs to this part.
    #[inline]
    fn in_part(&mut self, order: usize) -> bool {
        match &mut self.split {
            Some(split) if split.level == order => {
                let keep = split.count % split.modulus == split.res;
                split.count += 1;
                keep
            }
            _ => true,
        }
    }
}

/// Mutable search state; the `Engine` holds the fixed tables.
struct Worker {
    levels: Vec<LevelState>,
    search: Search,
    complement: Graph,
    budget: ListBudget,
}
impl Worker {
    fn new(engine: &Engine) -> Result<Self, EnumerateError> {
        let mut levels = Vec::new();
        if engine.feasible {
            levels.push(LevelState::default());
            for m in 1..engine.order {
                // Per-node lists grow as needed, within `engine.list_budget`.
                let count = if engine.per_node {
                    0
                } else {
                    engine.levels[m].sets.len()
                };
                levels.push(LevelState::new(count, engine.subsets.per_node())?);
            }
        }
        Ok(Self {
            levels,
            search: Search::new(engine.order),
            complement: [0; MAX_ORDER],
            budget: ListBudget {
                remaining: engine.list_budget,
            },
        })
    }
    fn bounds(
        &mut self,
        engine: &Engine,
        n: usize,
        edges: usize,
        degree: usize,
    ) -> Option<(usize, usize)> {
        if let Some((cached_edges, cached_degree, bounds)) = self.levels[n].bounds_cache {
            if cached_edges == edges && cached_degree == degree {
                return bounds;
            }
        }
        let bounds = engine.bounds(n, edges, degree);
        self.levels[n].bounds_cache = Some((edges, degree, bounds));
        bounds
    }
    fn root<V: FnMut(EnumeratedGraph<'_>) -> ControlFlow<()>, P: EnumeratePrune>(
        &mut self,
        engine: &Engine,
        out: &mut Output<V, P>,
    ) -> Result<(), EnumerateError> {
        let Some(bounds) = self.bounds(engine, 1, 0, 0) else {
            return Ok(());
        };
        let graph = [0; MAX_ORDER];
        if engine.per_node {
            self.levels[1].prepare_sets(&graph[..1], bounds, engine.subsets, &mut self.budget)?;
        }
        self.extend(engine, &graph, &[0; MAX_ORDER], 1, 0, true, bounds, out)
    }
    fn emit<V: FnMut(EnumeratedGraph<'_>) -> ControlFlow<()>, P: EnumeratePrune>(
        &mut self,
        engine: &Engine,
        graph: &[usize],
        degrees: &[usize],
        edges: usize,
        out: &mut Output<V, P>,
    ) -> Result<(), EnumerateError> {
        if engine.direct.contains(&edges) {
            Self::emit_one(&mut self.search, engine, graph, edges, out)?;
        }
        if out.stats.completed && engine.complement.contains(&edges) {
            let n = graph.len();
            let all = usize::MAX << (MAX_ORDER - n);
            let complement = &mut self.complement;
            for (v, (row, &original)) in complement.iter_mut().zip(graph).enumerate() {
                *row = !original & all & !bit(v);
            }
            // If the complement H were disconnected, a vertex u of maximum
            // H-degree has a component of at least that degree plus one
            // vertices, so every vertex outside it has H-degree at most
            // n - 2 - maxdeg(H). Hence mindeg(H) + maxdeg(H) >= n - 1, i.e.
            // mindeg(G) + maxdeg(G) <= n - 1, proves H connected.
            if engine.connected_complement {
                let (low, high) = degrees
                    .iter()
                    .fold((usize::MAX, 0), |(l, h), &d| (l.min(d), h.max(d)));
                if low + high > n - 1 {
                    let mut unseen = all;
                    take_component(&complement[..n], &mut unseen);
                    if unseen != 0 {
                        return Ok(());
                    }
                }
            }
            let complement = &complement[..n];
            Self::emit_one(
                &mut self.search,
                engine,
                complement,
                n * (n - 1) / 2 - edges,
                out,
            )?;
        }
        Ok(())
    }
    fn emit_one<V: FnMut(EnumeratedGraph<'_>) -> ControlFlow<()>, P: EnumeratePrune>(
        search: &mut Search,
        engine: &Engine,
        graph: &[usize],
        edges: usize,
        out: &mut Output<V, P>,
    ) -> Result<(), EnumerateError> {
        let adjacency = if engine.canonical {
            search.run(graph, false, &mut ())?;
            &search.canonical[..graph.len()]
        } else {
            graph
        };
        let stats = &mut out.stats;
        stats.graphs = stats
            .graphs
            .checked_add(1)
            .ok_or(EnumerateError::CountOverflow)?;
        stats.by_edges[edges] += 1;
        stats.completed = (out.visitor)(EnumeratedGraph { adjacency }).is_continue();
        Ok(())
    }
    #[allow(clippy::too_many_arguments)]
    fn extend<V: FnMut(EnumeratedGraph<'_>) -> ControlFlow<()>, P: EnumeratePrune>(
        &mut self,
        engine: &Engine,
        graph: &Graph,
        degrees: &Graph,
        n: usize,
        edges: usize,
        rigid: bool,
        (lower, upper): (usize, usize),
        out: &mut Output<V, P>,
    ) -> Result<(), EnumerateError> {
        let ExtensionRules {
            degree,
            max_set,
            required,
            lower,
        } = extension_rules(&degrees[..n], engine.order, engine.min_degree, lower);
        let final_level = n + 1 == engine.order;
        if lower > upper {
            return Ok(());
        }
        // The C original calls PRUNE here, on entry to every node that has a
        // feasible extension, so the parent's call always precedes its
        // children's.
        if out.pruner.prune(
            EnumeratedGraph {
                adjacency: &graph[..n],
            },
            engine.order,
        ) {
            return Ok(());
        }
        // Adjoining a vertex joined to S merges the parent components that S
        // meets into one, so the child has 1 + (components S misses). Compute
        // the parent's components once instead of searching every child.
        // Forest extensions with n-1 final edges are connected by
        // construction. For general connected graphs retain the early final
        // check, but skip C's unproductive loose-budget precheck.
        let components = (engine.connected
            && !engine.tree
            && (final_level || engine.max_edges < engine.order + 5))
            .then(|| {
                let mut masks = [0; MAX_ORDER];
                let mut count = 0;
                let mut unseen = usize::MAX << (MAX_ORDER - n);
                while unseen != 0 {
                    // Subsets index vertices from the least significant bit.
                    masks[count] = take_component(&graph[..n], &mut unseen).reverse_bits();
                    count += 1;
                }
                (masks, count)
            });
        // Each iteration overwrites every live row/degree before use. Reuse
        // the buffers across siblings rather than copying unused word slots.
        let mut child = [0; MAX_ORDER];
        let mut child_degrees = [0; MAX_ORDER];
        let node = Node {
            graph,
            degrees,
            n,
            edges,
            degree,
            max_set,
            final_level,
            components: components.as_ref(),
        };
        let buffers = (&mut child, &mut child_degrees);
        if engine.per_node {
            for i in 0..self.levels[n].hi {
                let level = &self.levels[n];
                if !rigid && level.parents[i] != i {
                    continue;
                }
                let subset = level.node_sets[i];
                let size = subset.count_ones() as usize;
                if size < lower
                    || size > upper
                    || (size == degree && subset & max_set != 0)
                    || required & !subset != 0
                {
                    continue;
                }
                let next_bounds = if final_level {
                    (0, 0)
                } else if let Some(bounds) = self.bounds(engine, n + 1, edges + size, size) {
                    bounds
                } else {
                    continue;
                };
                self.child(
                    engine,
                    &node,
                    subset,
                    size,
                    next_bounds,
                    (buffers.0, buffers.1),
                    out,
                )?;
                if !out.stats.completed {
                    break;
                }
            }
            return Ok(());
        }
        // General levels store subsets by cardinality, in increasing numeric
        // order within each. Visit sizes in increasing order, so the child
        // bounds depend only on the size. Subsets that `extension_rules` rejects
        // (missing a required vertex, or meeting `max_set` at the current
        // maximum degree) are skipped by enumerating required | T for T over
        // the remaining allowed vertices. That map preserves numeric order, so
        // candidates are visited exactly in the order of the full scan.
        let shared = &engine.levels[n];
        let required_count = required.count_ones() as usize;
        for size in lower.max(required_count)..=upper {
            let forbidden = if size == degree { max_set } else { 0 };
            if required & forbidden != 0 {
                continue;
            }
            let next_bounds = if final_level {
                (0, 0)
            } else if let Some(bounds) = self.bounds(engine, n + 1, edges + size, size) {
                bounds
            } else {
                continue;
            };
            if required | forbidden == 0 {
                for i in shared.starts[size]..shared.starts[size + 1] {
                    if !rigid && self.levels[n].parents[i] != i {
                        continue;
                    }
                    let subset = shared.sets[i];
                    self.child(
                        engine,
                        &node,
                        subset,
                        size,
                        next_bounds,
                        (buffers.0, buffers.1),
                        out,
                    )?;
                    if !out.stats.completed {
                        return Ok(());
                    }
                }
                continue;
            }
            // n is a parent order, so it is below the word size.
            let free = ((1usize << n) - 1) & !required & !forbidden;
            let mut positions = [0u8; MAX_ORDER];
            let mut count = 0;
            let mut rest = free;
            while rest != 0 {
                positions[count] = rest.trailing_zeros() as u8;
                rest &= rest - 1;
                count += 1;
            }
            let extra = size - required_count;
            if extra > count {
                continue;
            }
            // Gosper's successor over `count`-bit masks with `extra` bits.
            let limit = 1usize << count;
            let mut pick = (1usize << extra) - 1;
            loop {
                let mut subset = required;
                let mut bits = pick;
                while bits != 0 {
                    subset |= 1usize << positions[bits.trailing_zeros() as usize];
                    bits &= bits - 1;
                }
                if rigid || {
                    let i = if shared.inverse.is_empty() {
                        shared.starts[size] + subset_rank(subset).1
                    } else {
                        shared.inverse[subset] as usize
                    };
                    self.levels[n].parents[i] == i
                } {
                    self.child(
                        engine,
                        &node,
                        subset,
                        size,
                        next_bounds,
                        (buffers.0, buffers.1),
                        out,
                    )?;
                    if !out.stats.completed {
                        return Ok(());
                    }
                }
                if pick == 0 {
                    break;
                }
                let low = pick & pick.wrapping_neg();
                let next = pick + low;
                if next >= limit {
                    break;
                }
                pick = next | (((next ^ pick) >> 2) / low);
            }
        }
        Ok(())
    }
    /// Construct, test, and recursively extend one child of `node`.
    #[allow(clippy::too_many_arguments)]
    fn child<V: FnMut(EnumeratedGraph<'_>) -> ControlFlow<()>, P: EnumeratePrune>(
        &mut self,
        engine: &Engine,
        node: &Node<'_>,
        subset: usize,
        size: usize,
        next_bounds: (usize, usize),
        (child, child_degrees): (&mut Graph, &mut Graph),
        out: &mut Output<V, P>,
    ) -> Result<(), EnumerateError> {
        let Node {
            graph,
            degrees,
            n,
            edges,
            degree,
            max_set,
            final_level,
            components,
        } = *node;
        let new_edges = edges + size;
        if let Some((masks, count)) = components {
            let missed = masks[..*count].iter().filter(|&&c| subset & c == 0).count();
            if new_edges + missed + engine.order - (n + 1) > engine.max_edges
                || (final_level && missed != 0)
            {
                return Ok(());
            }
        }
        child[..n].copy_from_slice(&graph[..n]);
        child_degrees[..n].copy_from_slice(&degrees[..n]);
        child[n] = 0;
        child_degrees[n] = size;
        let mut remaining = subset;
        while remaining != 0 {
            let v = remaining.trailing_zeros() as usize;
            remaining &= remaining - 1;
            child[v] |= bit(n);
            child[n] |= bit(v);
            child_degrees[v] += 1;
        }
        // The C original calls PREPRUNE on every candidate before its
        // canonicity test; an accepted intermediate candidate is extended
        // immediately.
        if out.pruner.preprune(
            EnumeratedGraph {
                adjacency: &child[..n + 1],
            },
            engine.order,
        ) {
            return Ok(());
        }
        if final_level {
            let unique = size > degree + 1 || (size == degree + 1 && subset & max_set == 0);
            if self
                .search
                .accept_final(&child[..n + 1], &child_degrees[..n + 1], unique)?
                && !out.pruner.prune(
                    EnumeratedGraph {
                        adjacency: &child[..n + 1],
                    },
                    engine.order,
                )
                && out.in_part(n + 1)
            {
                self.emit(
                    engine,
                    &child[..n + 1],
                    &child_degrees[..n + 1],
                    new_edges,
                    out,
                )?;
            }
        } else {
            let orbits = Orbits {
                shared: &engine.levels[n + 1],
                state: &mut self.levels[n + 1],
                mode: engine.subsets,
                rules: Some((&child_degrees[..n + 1], engine.order, engine.min_degree)),
                budget: &mut self.budget,
            };
            let accepted = self.search.accept_intermediate(
                &child[..n + 1],
                &child_degrees[..n + 1],
                orbits,
                next_bounds,
            )?;
            if let Some(child_rigid) = accepted.filter(|_| out.in_part(n + 1)) {
                self.extend(
                    engine,
                    child,
                    child_degrees,
                    n + 1,
                    new_edges,
                    child_rigid,
                    next_bounds,
                    out,
                )?;
            }
        }
        Ok(())
    }
}

/// The node being extended, and data shared by all its children.
#[derive(Clone, Copy)]
struct Node<'a> {
    graph: &'a Graph,
    degrees: &'a Graph,
    n: usize,
    edges: usize,
    degree: usize,
    max_set: usize,
    final_level: bool,
    components: Option<&'a ([usize; MAX_ORDER], usize)>,
}

/// Reusable generator; each call starts a new enumeration. It retains working
/// buffers, not generated graphs. Callers may copy graphs in the visitor.
pub struct GraphEnumerator {
    options: EnumerateOptions,
    engine: Engine,
    worker: Worker,
    /// Connected requests may run a second, complement-side engine.
    second: Option<(Engine, Worker)>,
    /// True when some requested graphs are produced as complements of
    /// generated ones. Pruning hooks must see the graphs the enumeration constructs, so
    /// pruned runs then use `plain`, built on first use without complements.
    uses_complements: bool,
    plain: Option<Box<GraphEnumerator>>,
}
impl GraphEnumerator {
    /// Checks `options` and allocates the subset tables. The generator can
    /// then run any number of times.
    ///
    /// # Errors
    ///
    /// [`EnumerateError::UnsupportedOrder`], [`EnumerateError::InvalidBounds`] or
    /// [`EnumerateError::InvalidSplit`] for invalid options, and
    /// [`EnumerateError::TableMemoryLimit`] or [`EnumerateError::AllocationFailed`]
    /// when the tables do not fit.
    pub fn new(options: EnumerateOptions) -> Result<Self, EnumerateError> {
        // Complements of a restricted class are not in it, so restricted
        // requests are generated directly.
        let use_complements = ClassFilter::of(&options).is_none();
        Self::build(options, use_complements)
    }
    fn build(options: EnumerateOptions, use_complements: bool) -> Result<Self, EnumerateError> {
        let n = options.order;
        if !(1..=MAX_ORDER).contains(&n) {
            return Err(EnumerateError::UnsupportedOrder(n));
        }
        if options.res >= options.modulus {
            return Err(EnumerateError::InvalidSplit);
        }
        if options.max_edges.is_some_and(|max| options.min_edges > max)
            || options
                .max_degree
                .is_some_and(|max| options.min_degree > max)
        {
            return Err(EnumerateError::InvalidBounds);
        }
        let all_edges = n * (n - 1) / 2;
        let half = all_edges / 2;
        let lo = options.min_edges;
        let hi = options.max_edges.unwrap_or(all_edges).min(all_edges);
        let max_degree = options.max_degree.unwrap_or(n - 1).min(n - 1);
        // Complementation maps edge count e to all_edges - e and degree d to
        // n - 1 - d, and is a bijection on isomorphism classes. When the degree
        // interval is invariant under d -> n - 1 - d (always true without
        // degree bounds), every requested class with more than half the edges
        // is the complement of exactly one class with fewer than half the
        // edges that satisfies the same degree bounds. Generate only that
        // sparse side, emitting each graph and/or its complement. Connectivity
        // is not preserved by complementation; connected requests are handled
        // separately by `connected_pair`.
        let min_degree = options
            .min_degree
            .max(usize::from(options.connected && n > 1));
        if use_complements && options.connected && n > 1 && min_degree < n && lo <= hi && hi > half
        {
            match Self::connected_pair(&options, lo, hi, max_degree, min_degree) {
                Err(EnumerateError::TableMemoryLimit) => {} // Fall back to one engine.
                result => return result,
            }
        }
        let symmetric = use_complements
            && !options.connected
            && n > 1
            && options.min_degree < n
            && options.min_degree + max_degree == n - 1
            && lo <= hi
            && hi > half;
        let mut engine = if symmetric {
            // Requested edge counts at most `half` are generated directly; the
            // others, e in max(lo, half + 1)..=hi, as complements with
            // all_edges - e edges, which is at most half.
            let direct = lo..=half;
            let complement = all_edges - hi..=all_edges - lo.max(half + 1);
            let (min_edges, max_edges) = if direct.is_empty() {
                (*complement.start(), *complement.end())
            } else {
                (lo.min(*complement.start()), half)
            };
            let mut engine = Engine::new(
                n,
                min_edges,
                Some(max_edges),
                options.min_degree,
                options.max_degree,
                false,
                options.canonical,
                options.table_memory_limit,
                None,
            )?;
            engine.direct = direct;
            engine.complement = complement;
            engine
        } else {
            Engine::new(
                n,
                options.min_edges,
                options.max_edges,
                options.min_degree,
                options.max_degree,
                options.connected,
                options.canonical,
                options.table_memory_limit,
                ClassFilter::of(&options),
            )?
        };
        if !engine.feasible {
            engine.levels.clear();
        }
        let worker = Worker::new(&engine)?;
        Ok(Self {
            options,
            engine,
            worker,
            second: None,
            uses_complements: symmetric,
            plain: None,
        })
    }
    /// A connected graph with e > half edges is the complement of exactly one
    /// class with all_edges - e edges and degrees in n - 1 - max_degree ..=
    /// n - 1 - min_degree whose complement is connected. Generate the edge
    /// counts up to `half` directly (connected), and the rest as complements
    /// of graphs generated without a connectivity restriction, keeping those
    /// whose complement is connected. Both engines' tables share the budget.
    fn connected_pair(
        options: &EnumerateOptions,
        lo: usize,
        hi: usize,
        max_degree: usize,
        min_degree: usize,
    ) -> Result<Self, EnumerateError> {
        let n = options.order;
        let all_edges = n * (n - 1) / 2;
        let half = all_edges / 2;
        let limit = options.table_memory_limit;
        let finish = |mut engine: Engine| {
            if !engine.feasible {
                engine.levels.clear();
            }
            let worker = Worker::new(&engine)?;
            Ok::<_, EnumerateError>((engine, worker))
        };
        let direct = (lo <= half)
            .then(|| {
                Engine::new(
                    n,
                    lo,
                    Some(half),
                    options.min_degree,
                    options.max_degree,
                    true,
                    options.canonical,
                    limit,
                    None,
                )
            })
            .transpose()?;
        let used = direct.as_ref().map_or(0, |engine| engine.table_bytes);
        let (low, high) = (all_edges - hi, all_edges - lo.max(half + 1));
        let mut complement = Engine::new(
            n,
            low,
            Some(high),
            n - 1 - max_degree,
            Some(n - 1 - min_degree),
            false,
            options.canonical,
            (limit as u128 - used) as usize,
            None,
        )?;
        complement.direct = RangeInclusive::new(1, 0);
        complement.complement = low..=high;
        complement.connected_complement = true;
        let mut direct = direct;
        if let Some(direct) = &mut direct {
            // Per-node lists grow during generation, after both engines'
            // fixed tables exist, so they share what those leave.
            let left = (limit as u128).saturating_sub(direct.table_bytes + complement.table_bytes);
            direct.list_budget = direct.list_budget.min(left as usize);
        }
        let complement = finish(complement)?;
        let ((engine, worker), second) = match direct {
            Some(direct) => (finish(direct)?, Some(complement)),
            None => (complement, None),
        };
        Ok(Self {
            options: options.clone(),
            engine,
            worker,
            second,
            uses_complements: true,
            plain: None,
        })
    }
    /// The options the generator was built with.
    pub fn options(&self) -> &EnumerateOptions {
        &self.options
    }
    fn empty_stats(&self) -> EnumerationStats {
        let n = self.options.order;
        EnumerationStats {
            graphs: 0,
            by_edges: vec![0; n * (n - 1) / 2 + 1],
            completed: true,
        }
    }
    /// Counts include the graph on which the visitor returns `Break(())`.
    pub fn generate(
        &mut self,
        visitor: impl FnMut(EnumeratedGraph<'_>) -> ControlFlow<()>,
    ) -> Result<EnumerationStats, EnumerateError> {
        self.run(visitor, ())
    }
    /// Like [`generate`](Self::generate), with the C original's `PREPRUNE` and
    /// `PRUNE` hooks; see [`EnumeratePrune`]. Counts include only graphs that
    /// pass both.
    ///
    /// A generator that would produce some graphs as complements builds, on
    /// the first pruned call, a second set of tables without complements, so
    /// that the hooks see the graphs actually constructed. That build obeys
    /// the same table memory limit and can fail with its errors.
    pub fn generate_pruned(
        &mut self,
        pruner: impl EnumeratePrune,
        visitor: impl FnMut(EnumeratedGraph<'_>) -> ControlFlow<()>,
    ) -> Result<EnumerationStats, EnumerateError> {
        // Restricted classes never use complements: see `new`.
        if !self.uses_complements {
            return self.run(visitor, pruner);
        }
        if self.plain.is_none() {
            self.plain = Some(Box::new(Self::build(self.options.clone(), false)?));
        }
        let plain = self.plain.as_mut().expect("built above");
        plain.run(visitor, pruner)
    }
    fn run(
        &mut self,
        visitor: impl FnMut(EnumeratedGraph<'_>) -> ControlFlow<()>,
        pruner: impl EnumeratePrune,
    ) -> Result<EnumerationStats, EnumerateError> {
        let mut out = Output {
            stats: self.empty_stats(),
            visitor,
            pruner,
            split: Split::new(&self.options),
        };
        if self.options.order == 1 {
            if self.engine.feasible && self.options.res == 0 {
                self.worker.emit(&self.engine, &[0], &[0], 0, &mut out)?;
            }
            return Ok(out.stats);
        }
        let second = self.second.as_mut().map(|(e, w)| (&*e, w));
        for (engine, worker) in std::iter::once((&self.engine, &mut self.worker)).chain(second) {
            if engine.feasible && out.stats.completed {
                worker.root(engine, &mut out)?;
            }
        }
        Ok(out.stats)
    }
    /// Enumerate without retaining or encoding output graphs.
    pub fn count(&mut self) -> Result<EnumerationStats, EnumerateError> {
        self.generate(|_| ControlFlow::Continue(()))
    }
}

#[cfg(test)]
fn component_count(graph: &[usize]) -> usize {
    let mut unseen = usize::MAX << (MAX_ORDER - graph.len());
    let mut count = 0;
    while unseen != 0 {
        count += 1;
        take_component(graph, &mut unseen);
    }
    count
}
fn take_component(graph: &[usize], unseen: &mut usize) -> usize {
    let before = *unseen;
    let mut frontier = bit(unseen.leading_zeros() as usize);
    *unseen &= !frontier;
    while frontier != 0 {
        let v = frontier.leading_zeros() as usize;
        frontier &= !bit(v);
        let next = graph[v] & *unseen;
        *unseen &= !next;
        frontier |= next;
    }
    before ^ *unseen
}
fn distance_invariant(graph: &[usize], values: &mut Graph) -> bool {
    for v in (0..graph.len()).rev() {
        let mut seen = bit(v);
        let mut frontier = seen;
        let mut value = 0;
        let mut distance = 1;
        while frontier != 0 {
            value += row_popcount(frontier, graph.len()) ^ (0x57 + distance);
            let mut adjacent = 0;
            while frontier != 0 {
                let w = frontier.leading_zeros() as usize;
                frontier &= !bit(w);
                adjacent |= graph[w];
            }
            frontier = adjacent & !seen;
            seen |= frontier;
            distance += 1;
        }
        values[v] = value;
        if value > values[graph.len() - 1] {
            return false;
        }
    }
    true
}

// The C original's level-zero refinex. Besides refining the partition it
// rejects as soon as the added vertex cannot belong to the last cell of a
// canonical labeling.
//
// The partition is held as vertex masks per cell start (`cell_at`) plus the
// cell-end mask `ends`, instead of nauty's lab/ptn. This yields the same cells
// in the same order, and the same active cells, as C's refinex; only the
// order of vertices within a cell is not represented.
fn refine(
    graph: &[usize],
    cell_at: &mut Graph,
    cells: &mut usize,
    mut active: usize,
    ends_out: &mut usize,
    good_return: bool,
    scratch: &mut RefinementScratch,
) -> i32 {
    let n = graph.len();
    if n == 1 {
        return 1;
    }
    let RefinementScratch {
        planes,
        classes,
        spare,
    } = scratch;
    let live = usize::MAX >> (MAX_ORDER - n);
    let mut ends = *ends_out;
    let mut code = 0;
    while *cells < n && active != 0 {
        let split = active.trailing_zeros() as usize;
        active &= active - 1;
        let splitter = cell_at[split];
        // Cells that are nonsingleton at the start of this pass, in order.
        // Splitting a cell only adds boundaries inside it, so later cells
        // keep their extents, and new subcells are not revisited.
        let mut todo = (pos(0) | (ends << 1)) & !ends & live;
        if splitter & (splitter - 1) == 0 {
            // A single vertex: vertices adjacent to it come first.
            let row = graph[splitter.leading_zeros() as usize];
            while todo != 0 {
                let start = todo.trailing_zeros() as usize;
                todo &= todo - 1;
                let cell = cell_at[start];
                let adjacent = cell & row;
                if adjacent != 0 && adjacent != cell {
                    let left = start + row_popcount(adjacent, n);
                    cell_at[start] = adjacent;
                    cell_at[left] = cell & !row;
                    ends |= pos(left - 1);
                    *cells += 1;
                    active |= pos(left);
                }
            }
        } else {
            // Count neighbors in the splitter for every vertex of a
            // nonsingleton cell at once: add each splitter row into
            // bit-sliced counters.
            let mut union = 0;
            let mut rest = todo;
            while rest != 0 {
                let start = rest.trailing_zeros() as usize;
                rest &= rest - 1;
                union |= cell_at[start];
            }
            let depth = (usize::BITS - row_popcount(splitter, n).leading_zeros()) as usize;
            planes[..depth].fill(0);
            let mut members = splitter;
            while members != 0 {
                let w = members.leading_zeros() as usize;
                members &= !bit(w);
                let mut carry = graph[w] & union;
                for plane in planes[..depth].iter_mut() {
                    if carry == 0 {
                        break;
                    }
                    let next = *plane & carry;
                    *plane ^= carry;
                    carry = next;
                }
            }
            while todo != 0 {
                let start = todo.trailing_zeros() as usize;
                todo &= todo - 1;
                let cell = cell_at[start];
                // Partition by count, most significant plane first, so the
                // classes come out in increasing count order.
                let count = count_classes(cell, &planes[..depth], classes, spare);
                if count == 1 {
                    continue;
                }
                let mut position = start;
                for (k, &class) in classes[..count].iter().enumerate() {
                    cell_at[position] = class;
                    if k > 0 {
                        *cells += 1;
                        active |= pos(position);
                    }
                    position += row_popcount(class, n);
                    ends |= pos(position - 1);
                }
            }
        }
        if ends & pos(n - 2) != 0 {
            if cell_at[n - 1] != bit(n - 1) {
                return -1;
            }
            code = 1;
            if good_return {
                *ends_out = ends;
                return code;
            }
        } else {
            // The last cell starts one past the previous cell end.
            let earlier = ends & !pos(n - 1);
            let last = if earlier == 0 {
                0
            } else {
                MAX_ORDER - earlier.leading_zeros() as usize
            };
            if cell_at[last] & bit(n - 1) == 0 {
                return -1;
            }
        }
    }
    *ends_out = ends;
    code
}

/// Split `cell` into nonempty classes of equal count, where bit v of
/// `planes[p]` is bit p of vertex v's count. Classes are written in
/// increasing count order; returns how many there are.
#[inline]
fn count_classes(cell: usize, planes: &[usize], classes: &mut Graph, spare: &mut Graph) -> usize {
    // Planes that split the cell; if none, all counts are equal.
    let mut first = planes.len();
    while first > 0 {
        let part = cell & planes[first - 1];
        if part != 0 && part != cell {
            break;
        }
        first -= 1;
    }
    classes[0] = cell;
    if first == 0 {
        return 1;
    }
    // Refine the ordered list of classes one plane at a time, from the most
    // significant splitting plane: zeros (smaller counts) before ones.
    let mut count = 1;
    let (mut from, mut to) = (&mut *classes, &mut *spare);
    for &plane in planes[..first].iter().rev() {
        let mut next = 0;
        for &mask in &from[..count] {
            let (zero, one) = (mask & !plane, mask & plane);
            if zero != 0 {
                to[next] = zero;
                next += 1;
            }
            if one != 0 {
                to[next] = one;
                next += 1;
            }
        }
        std::mem::swap(&mut from, &mut to);
        count = next;
    }
    if first % 2 == 1 {
        // An odd number of passes leaves the result in `spare`.
        classes[..count].copy_from_slice(&spare[..count]);
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unlimited() -> ListBudget {
        ListBudget {
            remaining: usize::MAX,
        }
    }

    #[test]
    fn inverse_lookup_respects_budget_and_matches_rank_fallback() {
        for tree in [false, true] {
            let mut options = EnumerateOptions::new(5);
            options.canonical = true;
            options.connected = tree;
            options.max_edges = tree.then_some(4);
            // Disable complements so the levels cover every subset size and
            // the required-table formula below is the one checked in `new`.
            let mut fast = GraphEnumerator::build(options.clone(), false).unwrap();
            let required: usize = (1..options.order)
                .map(|m| {
                    (2 * subset_count(m, fast.engine.max_degree) as usize + m + 2)
                        * size_of::<usize>()
                })
                .sum();
            let mut expected = Vec::new();
            fast.generate(|g| {
                expected.push(g.adjacency().to_vec());
                ControlFlow::Continue(())
            })
            .unwrap();
            // The middle budget covers parents of orders one and two, so a
            // single run exercises both direct orbit lookup and rank fallback.
            for extra in [0, (2 + 4) * size_of::<u32>(), INVERSE_TABLE_BUDGET] {
                options.table_memory_limit = required + extra;
                let mut generator = GraphEnumerator::build(options.clone(), false).unwrap();
                let inverse_bytes: usize = generator
                    .engine
                    .levels
                    .iter()
                    .map(|level| level.inverse.len() * size_of::<u32>())
                    .sum();
                assert!(inverse_bytes <= extra.min(INVERSE_TABLE_BUDGET));
                if tree || extra == 0 {
                    assert_eq!(inverse_bytes, 0);
                } else {
                    assert!(inverse_bytes > 0);
                }
                for _ in 0..2 {
                    let mut actual = Vec::new();
                    generator
                        .generate(|g| {
                            actual.push(g.adjacency().to_vec());
                            ControlFlow::Continue(())
                        })
                        .unwrap();
                    assert_eq!(actual, expected);
                }
            }
        }
        // At larger parent orders the cap is exhausted and the original rank
        // path remains available, including near the machine-word boundary.
        let mut options = EnumerateOptions::new(MAX_ORDER);
        options.max_degree = Some(1);
        let generator = GraphEnumerator::new(options).unwrap();
        let bytes: usize = generator
            .engine
            .levels
            .iter()
            .map(|level| level.inverse.len() * size_of::<u32>())
            .sum();
        assert!(bytes <= INVERSE_TABLE_BUDGET);
        assert!(!generator.engine.levels[1].inverse.is_empty());
        assert!(generator.engine.levels[MAX_ORDER - 1].inverse.is_empty());
    }

    fn canonical_outputs(generator: &mut GraphEnumerator) -> (Vec<Vec<usize>>, EnumerationStats) {
        let mut graphs = Vec::new();
        let stats = generator
            .generate(|g| {
                graphs.push(g.adjacency().to_vec());
                ControlFlow::Continue(())
            })
            .unwrap();
        graphs.sort();
        (graphs, stats)
    }

    #[test]
    fn complement_generation_matches_direct_generation() {
        // Every request is generated both directly and through complements;
        // canonical outputs must agree as multisets (so no duplicates either).
        let mut transformed = 0;
        // Miri, which interprets every step, stops at order 5.
        for n in 1..=if cfg!(miri) { 5 } else { 8usize } {
            let all = n * (n - 1) / 2;
            let half = all / 2;
            let mut ranges = vec![(0, None), (half, Some(half + 1)), (half + 1, None)];
            ranges.push((half.saturating_sub(2), Some(all.saturating_sub(1))));
            ranges.push((all, Some(all)));
            // Symmetric degree intervals; connected requests also accept
            // asymmetric ones.
            let mut degrees: Vec<_> = (0..n.div_ceil(2))
                .map(|low| (false, low, (low > 0).then(|| n - 1 - low)))
                .collect();
            for low in 0..n.min(3) {
                for high in [None, Some(n.saturating_sub(2)), Some(low + 2)] {
                    degrees.push((true, low, high.map(|h| h.max(low))));
                }
            }
            for (connected, low, high) in degrees {
                for (min_edges, max_edges) in ranges.iter().copied() {
                    let mut options = EnumerateOptions::new(n);
                    options.canonical = true;
                    options.connected = connected;
                    options.min_degree = low;
                    options.max_degree = high;
                    options.min_edges = min_edges;
                    options.max_edges = max_edges;
                    let mut fast = GraphEnumerator::new(options.clone()).unwrap();
                    let mut plain = GraphEnumerator::build(options.clone(), false).unwrap();
                    transformed +=
                        usize::from(!fast.engine.complement.is_empty() || fast.second.is_some());
                    let (expected, expected_stats) = canonical_outputs(&mut plain);
                    for _ in 0..2 {
                        let (actual, stats) = canonical_outputs(&mut fast);
                        assert_eq!(actual, expected, "{options:?}");
                        assert_eq!(stats, expected_stats, "{options:?}");
                    }
                    // Construction labels differ, but counts and early stops agree.
                    options.canonical = false;
                    let mut fast = GraphEnumerator::new(options).unwrap();
                    assert_eq!(fast.count().unwrap(), expected_stats);
                    if expected_stats.graphs > 1 {
                        let mut seen = 0;
                        let stopped = fast
                            .generate(|_| {
                                seen += 1;
                                if seen == 2 {
                                    ControlFlow::Break(())
                                } else {
                                    ControlFlow::Continue(())
                                }
                            })
                            .unwrap();
                        assert_eq!((stopped.graphs, stopped.completed), (2, false));
                    }
                }
            }
        }
        assert!(transformed > 100, "{transformed}");
    }

    #[test]
    fn complement_engines_are_selected_only_when_exact() {
        let uses = |options: &EnumerateOptions| {
            let generator = GraphEnumerator::new(options.clone()).unwrap();
            !generator.engine.complement.is_empty() || generator.second.is_some()
        };
        let mut options = EnumerateOptions::new(7);
        assert!(uses(&options));
        // Asymmetric degree bounds without connectivity: not transformed.
        options.max_degree = Some(4);
        assert!(!uses(&options));
        // Connected requests use a complement-side second engine.
        options.connected = true;
        assert!(
            GraphEnumerator::new(options.clone())
                .unwrap()
                .second
                .is_some()
        );
        // All requested edge counts are at most half of 21.
        options.max_edges = Some(10);
        assert!(!uses(&options));
        options.connected = false;
        options.max_degree = None;
        assert!(!uses(&options));
    }

    #[test]
    fn forest_subsets_match_exhaustive_filter_and_reset_orbits() {
        let shared = SharedLevel::default();
        let mut level = LevelState::new(subset_count(6, 3) as usize, true).unwrap();
        // Reuse a level across different forests and cardinality bounds.
        for (edges, lower, upper) in [
            (vec![(0, 1), (2, 3)], 0, 3),
            (vec![(0, 1), (1, 2), (3, 4)], 2, 2),
            (vec![], 1, 3),
        ] {
            let mut graph = [0; 6];
            for (u, v) in edges {
                graph[u] |= bit(v);
                graph[v] |= bit(u);
            }
            level
                .prepare_sets(&graph, (lower, upper), Subsets::Forest, &mut unlimited())
                .unwrap();
            // A forest extension has no cycle iff its component count falls
            // by exactly the number of added edges minus one.
            let before = component_count(&graph);
            let expected: Vec<_> = (0usize..64)
                .filter(|&subset| {
                    let size = subset.count_ones() as usize;
                    if !(lower..=upper).contains(&size) {
                        return false;
                    }
                    let mut child = [0; 7];
                    child[..6].copy_from_slice(&graph);
                    for v in 0..6 {
                        if subset & (1 << v) != 0 {
                            child[v] |= bit(6);
                            child[6] |= bit(v);
                        }
                    }
                    component_count(&child) + size == before + 1
                })
                .collect();
            assert_eq!(level.node_sets, expected);
            // Reverse vertex labels within each component; these forests are
            // paths, so this independently supplies a valid automorphism.
            let mut permutation: Vec<_> = (0..6u32).collect();
            let mut unseen = usize::MAX << (MAX_ORDER - 6);
            while unseen != 0 {
                let component = take_component(&graph, &mut unseen);
                let vertices: Vec<_> = (0..6).filter(|&v| component & bit(v) != 0).collect();
                for (&v, &w) in vertices.iter().zip(vertices.iter().rev()) {
                    permutation[v] = w as u32;
                }
            }
            Orbits {
                shared: &shared,
                state: &mut level,
                mode: Subsets::Forest,
                rules: None,
                budget: &mut unlimited(),
            }
            .automorphism(&permutation);
            for i in 0..level.node_sets.len() {
                let subset = level.node_sets[i];
                let image = (0..6)
                    .filter(|v| subset & (1 << v) != 0)
                    .fold(0, |mask, v| mask | (1 << permutation[v]));
                let j = expected.iter().position(|&s| s == image).unwrap();
                assert_eq!(root(&mut level.parents, i), i.min(j));
            }
        }
    }

    #[test]
    fn class_subsets_match_exhaustive_filter() {
        fn has_triangle(g: &[usize]) -> bool {
            (0..g.len()).any(|v| (0..v).any(|u| g[v] & bit(u) != 0 && g[u] & g[v] != 0))
        }
        fn has_square(g: &[usize]) -> bool {
            (0..g.len())
                .any(|v| (0..v).any(|u| (g[u] & g[v] & !bit(u) & !bit(v)).count_ones() >= 2))
        }
        fn bipartite(g: &[usize]) -> bool {
            let n = g.len();
            (0usize..1 << n).any(|sides| {
                (0..n).all(|v| {
                    (0..n).all(|u| g[v] & bit(u) == 0 || (sides >> u ^ sides >> v) & 1 == 1)
                })
            })
        }
        let n = 6;
        let mut level = LevelState::new(1 << n, true).unwrap();
        // Every graph on 6 vertices: rows from the 15 edge bits. Miri, which
        // interprets every step, checks a spread-out sample instead.
        for edges in (0u32..1 << 15).step_by(if cfg!(miri) { 257 } else { 1 }) {
            let mut graph = [0; 6];
            let mut k = 0;
            for v in 0..n {
                for u in 0..v {
                    if edges >> k & 1 == 1 {
                        graph[u] |= bit(v);
                        graph[v] |= bit(u);
                    }
                    k += 1;
                }
            }
            if edges % 7 != 0 {
                continue; // a deterministic sample keeps this fast
            }
            for flags in 1..8 {
                let classes = ClassFilter {
                    triangle_free: flags & 1 != 0,
                    square_free: flags & 2 != 0,
                    bipartite: flags & 4 != 0,
                };
                let inside = |g: &[usize]| {
                    !(classes.triangle_free && has_triangle(g))
                        && !(classes.square_free && has_square(g))
                        && !(classes.bipartite && !bipartite(g))
                };
                if !inside(&graph) {
                    continue;
                }
                let (lower, upper) = (1, 4);
                level
                    .prepare_sets(
                        &graph,
                        (lower, upper),
                        Subsets::Classes(classes),
                        &mut unlimited(),
                    )
                    .unwrap();
                let mut expected: Vec<_> = (0usize..1 << n)
                    .filter(|&subset| {
                        let size = subset.count_ones() as usize;
                        if !(lower..=upper).contains(&size) {
                            return false;
                        }
                        let mut child = [0; 7];
                        child[..6].copy_from_slice(&graph);
                        for v in 0..n {
                            if subset & (1 << v) != 0 {
                                child[v] |= bit(6);
                                child[6] |= bit(v);
                            }
                        }
                        inside(&child)
                    })
                    .collect();
                expected.sort_by_key(|&s| (s.count_ones(), s));
                assert_eq!(level.node_sets, expected, "{edges:#x} {classes:?}");
            }
        }
    }

    #[test]
    fn row_popcount_matches_count_ones() {
        // Every word whose bits lie in the top n positions, for n up to the
        // one-lookup limit, and a spread of words for two lookups and beyond.
        for x in 0..1usize << ROW_TABLE_BITS {
            let word = x << (MAX_ORDER - ROW_TABLE_BITS);
            assert_eq!(
                row_popcount(word, ROW_TABLE_BITS),
                word.count_ones() as usize
            );
        }
        let mut state = 0x9e37_79b9usize;
        for n in [13, 2 * ROW_TABLE_BITS, MAX_ORDER - 1, MAX_ORDER] {
            for _ in 0..10_000 {
                state = state.wrapping_mul(0x5851_f42d).wrapping_add(0x1405_7b7e);
                let word = state & !(usize::MAX.checked_shr(n as u32).unwrap_or(0));
                assert_eq!(row_popcount(word, n), word.count_ones() as usize, "{n}");
            }
        }
    }

    #[test]
    fn subset_rank_matches_enumeration() {
        // Exhaustive comparison to independently enumerated masks, including
        // all cardinalities; large sparse levels exercise the high word bits.
        for n in (1..=12).chain([MAX_ORDER - 1]) {
            let level = SharedLevel::new(n, if n == MAX_ORDER - 1 { 2 } else { n }).unwrap();
            for (index, &mask) in level.sets.iter().enumerate() {
                let (cardinality, rank) = subset_rank(mask);
                assert_eq!(cardinality, mask.count_ones() as usize);
                assert_eq!(level.starts[cardinality] + rank, index);
            }
        }
        // Dense subsets near the word boundary must not overflow, even though
        // a full level at this size would exceed the generator's memory budget.
        let n = MAX_ORDER - 1;
        let full = usize::MAX >> 1;
        assert_eq!(subset_rank(full), (n, 0));
        for (k, coefficients) in SUBSET_BINOMIAL.iter().enumerate().take(n + 1).skip(1) {
            let last = ((1usize << k) - 1) << (n - k);
            assert_eq!(subset_rank(last), (k, coefficients[n] - 1));
        }
    }

    #[test]
    fn subset_orbits_at_word_boundary() {
        let n = MAX_ORDER - 1;
        let shared = SharedLevel::new(n, 2).unwrap();
        assert_eq!(shared.sets.len(), 1 + n + n * (n - 1) / 2);
        assert!(shared.sets.contains(&(1usize << (n - 1))));
        let mut level = LevelState::new(shared.sets.len(), false).unwrap();
        level.prepare(&shared, (0, 2));
        let mut orbits = Orbits {
            shared: &shared,
            state: &mut level,
            mode: Subsets::All,
            rules: None,
            budget: &mut unlimited(),
        };
        // A cycle and a transposition generate S_n: each cardinality must
        // become exactly one subset orbit, including the high bits.
        let mut cycle: Vec<_> = (0..n as u32).map(|v| (v + 1) % n as u32).collect();
        orbits.automorphism(&cycle);
        for (v, image) in cycle.iter_mut().enumerate() {
            *image = v as u32;
        }
        cycle.swap(0, 1);
        orbits.automorphism(&cycle);
        for cardinality in 0..=2 {
            let start = shared.starts[cardinality];
            for i in start..shared.starts[cardinality + 1] {
                assert_eq!(root(&mut level.parents, i), start);
            }
        }
    }
}
