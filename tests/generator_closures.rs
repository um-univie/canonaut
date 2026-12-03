//! Closure-based generator reporting matches nauty's `userautomproc` callback.

use canonaut::generators::{generate_cfi_graph, generate_paley_graph, generate_random_graph};
use canonaut::structs::{
    CanonautManager, DenseGraph, SparseCanonautManager, SparseGraph, ValidatedGraph,
};
use std::sync::Mutex;

static CALLBACK_GENERATORS: Mutex<Vec<Vec<u32>>> = Mutex::new(Vec::new());

fn record(_number: u32, permutation: &[u32], _orbits: &[u32], _count: u32, _stab: u32, _n: u32) {
    CALLBACK_GENERATORS
        .lock()
        .unwrap()
        .push(permutation.to_vec());
}

fn take_callback_generators() -> Vec<Vec<u32>> {
    std::mem::take(&mut *CALLBACK_GENERATORS.lock().unwrap())
}

fn order_of(adjacency: &[usize]) -> usize {
    (0..=adjacency.len())
        .find(|&n| n * canonaut::utilities::words_needed(n) == adjacency.len())
        .unwrap()
}

fn edges_of(adjacency: &[usize], n: usize) -> Vec<(usize, usize)> {
    let words = canonaut::utilities::words_needed(n);
    let bits = usize::BITS as usize;
    let mut edges = Vec::new();
    for v in 0..n {
        for w in v + 1..n {
            if adjacency[v * words + w / bits] >> (bits - 1 - w % bits) & 1 == 1 {
                edges.push((v, w));
            }
        }
    }
    edges
}

fn is_automorphism(edges: &[(usize, usize)], permutation: &[u32]) -> bool {
    let set: std::collections::HashSet<_> = edges.iter().copied().collect();
    edges.iter().all(|&(v, w)| {
        let (a, b) = (permutation[v] as usize, permutation[w] as usize);
        set.contains(&(a.min(b), a.max(b)))
    })
}

// One test function: the callback recorder is a process-wide static.
#[test]
fn closures_receive_the_same_generators_as_the_callback() {
    let graphs = [
        generate_paley_graph(13),
        generate_cfi_graph(6, false),
        generate_random_graph(70, 0.1, 7),
        canonaut::generators::generate_cycle_graph(130),
    ];
    for adjacency in &graphs {
        let n = order_of(adjacency);
        let edges = edges_of(adjacency, n);
        let colors: Vec<u32> = (0..n as u32).map(|v| v % 2).collect();
        for colored in [false, true] {
            let colors = colored.then_some(&colors[..]);

            let mut dense = CanonautManager::new(n)
                .with_canonization()
                .with_automorphism_callback(record);
            let mut from_closure = Vec::new();
            dense.canonize_validated_with_generators(
                &ValidatedGraph::new(adjacency),
                colors,
                |p| {
                    assert_eq!(p.len(), n);
                    from_closure.push(p.to_vec());
                },
            );
            let callback = take_callback_generators();
            assert_eq!(from_closure, callback);
            assert_eq!(
                from_closure.len() as u32,
                dense.statistics().number_of_generators
            );
            assert!(from_closure.iter().all(|p| is_automorphism(&edges, p)));
            let dense_canonical = dense.canonical_graph.clone();
            match colors {
                Some(colors) => dense.canonize_with_colors(adjacency, colors),
                None => dense.canonize(adjacency),
            }
            assert_eq!(
                dense.canonical_graph, dense_canonical,
                "same canonical form"
            );
            take_callback_generators();

            let sparse_graph = SparseGraph::from_edges(n, &edges);
            let mut sparse = SparseCanonautManager::new(n)
                .with_canonization()
                .with_automorphism_callback(record);
            let mut from_closure = Vec::new();
            sparse.canonize_graph_with_generators(&sparse_graph, colors, |p| {
                from_closure.push(p.to_vec())
            });
            assert_eq!(from_closure, take_callback_generators());
            assert_eq!(
                from_closure.len() as u32,
                sparse.statistics().number_of_generators
            );
            assert!(from_closure.iter().all(|p| is_automorphism(&edges, p)));
        }
    }

    // DenseGraph entry point picks up attached colors and directedness.
    let mut cycle = DenseGraph::new_directed(6);
    for v in 0..6 {
        cycle.add_arc(v, (v + 1) % 6);
    }
    let mut count = 0;
    let mut manager = CanonautManager::new(6);
    manager.canonize_graph_with_generators(&cycle, |_| count += 1);
    assert_eq!(manager.statistics().group_size1, 6.0);
    assert_eq!(count, manager.statistics().number_of_generators);
    cycle.set_colors(vec![0, 1, 0, 1, 0, 1]);
    manager.canonize_graph_with_generators(&cycle, |p| assert_eq!(p[0] % 2, 0));
    assert_eq!(manager.statistics().group_size1, 3.0);
}
