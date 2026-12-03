//! Count requests on the test thread, excluding unrelated test-runner traffic.
use canonaut::{
    generators::generate_random_graph,
    structs::{CanonautManager, ValidatedGraph},
};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

thread_local! {
    static TRACK: Cell<bool> = const { Cell::new(false) };
    static REQUESTS: Cell<usize> = const { Cell::new(0) };
    static BYTES: Cell<usize> = const { Cell::new(0) };
}
struct CountingAllocator;
fn count(bytes: usize) {
    let _ = TRACK.try_with(|track| {
        if track.get() {
            let _ = REQUESTS.try_with(|n| n.set(n.get() + 1));
            let _ = BYTES.try_with(|n| n.set(n.get() + bytes));
        }
    });
}
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count(layout.size());
        unsafe { System.alloc(layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        count(layout.size());
        unsafe { System.alloc_zeroed(layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        count(size);
        unsafe { System.realloc(ptr, layout, size) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
}
#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

#[test]
fn warmed_colored_and_uncolored_size_changes_do_not_allocate() {
    let graph = generate_random_graph(193, 0.1, 42);
    let small = vec![0; 127 * 2];
    let colors: Vec<u32> = (0..127).map(|v| if v < 3 { 0 } else { v }).collect();
    let mut manager = CanonautManager::new(193).with_canonization();
    manager.canonize(&graph);
    manager.canonize_with_colors(&small, &colors);
    let validated = ValidatedGraph::new(&graph);
    let validated_small = ValidatedGraph::new(&small);
    REQUESTS.with(|n| n.set(0));
    TRACK.with(|track| track.set(true));
    for _ in 0..20 {
        manager.canonize(&graph);
        manager.canonize_with_colors(&small, &colors);
        manager.canonize_validated(&validated);
        manager.canonize_validated_with_colors(&validated_small, &colors);
    }
    TRACK.with(|track| track.set(false));
    assert_eq!(REQUESTS.with(Cell::get), 0);
    assert_eq!(manager.statistics().group_size1, 6.0);
}

#[test]
fn warmed_sparse_colored_directed_and_changing_orders_do_not_allocate() {
    use canonaut::structs::{SparseCanonautManager, SparseGraph};
    let large = SparseGraph::from_arcs(
        193,
        &(0..193).map(|v| (v, (v + 1) % 193)).collect::<Vec<_>>(),
    );
    let small = SparseGraph::from_arcs(65, &[(0, 1), (1, 2), (3, 3)]);
    let colors: Vec<_> = (0..65).map(|v| v % 5).collect();
    let empty = SparseGraph::new(0);
    let mut manager = SparseCanonautManager::new(193)
        .with_digraph()
        .with_canonization();
    for _ in 0..2 {
        manager.canonize_graph(&large);
        manager.canonical_graph();
        manager.canonize_graph_with_colors(&small, &colors);
        manager.canonical_graph();
        manager.canonize_graph(&empty);
        manager.canonical_graph();
    }
    let validated = canonaut::structs::ValidatedSparseGraph::new_directed(&large);
    manager.canonize_validated(&validated);
    manager.canonical_graph();
    REQUESTS.with(|n| n.set(0));
    TRACK.with(|track| track.set(true));
    for _ in 0..10 {
        manager.canonize_graph(&large);
        manager.canonical_graph();
        manager.canonize_graph_with_colors(&small, &colors);
        manager.canonical_graph();
        manager.canonize_graph(&empty);
        manager.canonical_graph();
        manager.canonize_validated(&validated);
        manager.canonical_graph();
    }
    TRACK.with(|track| track.set(false));
    assert_eq!(REQUESTS.with(Cell::get), 0);
}

#[test]
fn sparse_search_has_a_linear_allocation_budget() {
    use canonaut::structs::{SparseCanonautManager, SparseGraph};
    let n = 20_000;
    let graph = SparseGraph::from_edges(n, &(1..n).map(|v| (v - 1, v)).collect::<Vec<_>>());
    let colors: Vec<_> = (0..n as u32).collect();
    BYTES.with(|bytes| bytes.set(0));
    TRACK.with(|track| track.set(true));
    let mut manager = SparseCanonautManager::new(n).with_canonization();
    manager.canonize_graph_with_colors(&graph, &colors);
    manager.canonical_graph();
    TRACK.with(|track| track.set(false));
    // Includes construction, reusable workspaces, and canonical output. A
    // single n*n bit matrix would exceed this budget, even on 32-bit targets.
    assert!(BYTES.with(Cell::get) < n * 1024);
    assert_eq!(*manager.canonical_graph(), graph);
}

#[test]
fn warmed_enumeration_does_not_allocate_per_output() {
    use canonaut::enumerate::{EnumerateOptions, GraphEnumerator};
    use std::ops::ControlFlow;
    for (canonical, tree) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut options = EnumerateOptions::new(8);
        options.canonical = canonical;
        options.connected = tree;
        options.max_edges = tree.then_some(7);
        let mut generator = GraphEnumerator::new(options).unwrap();
        generator.count().unwrap();
        REQUESTS.with(|n| n.set(0));
        TRACK.with(|track| track.set(true));
        let stats = generator
            .generate(|g| {
                g.write_graph6(&mut std::io::sink()).unwrap();
                ControlFlow::Continue(())
            })
            .unwrap();
        TRACK.with(|track| track.set(false));
        assert_eq!(stats.graphs, if tree { 23 } else { 12346 });
        // One edge-count histogram per run; no allocation per graph or record.
        assert_eq!(REQUESTS.with(Cell::get), 1);
    }
}
