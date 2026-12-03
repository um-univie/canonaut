//! res/mod splitting partitions the enumeration's output.

use canonaut::enumerate::{
    EnumerateError, EnumerateOptions, EnumeratePrune, EnumeratedGraph, GraphEnumerator,
};
use std::collections::BTreeSet;
use std::ops::ControlFlow;

fn outputs(options: &EnumerateOptions) -> (Vec<Vec<usize>>, Vec<u64>) {
    let mut options = options.clone();
    options.canonical = true;
    let mut graphs = Vec::new();
    let stats = GraphEnumerator::new(options)
        .unwrap()
        .generate(|g| {
            graphs.push(g.adjacency().to_vec());
            ControlFlow::Continue(())
        })
        .unwrap();
    assert_eq!(stats.graphs as usize, graphs.len());
    (graphs, stats.by_edges)
}

fn requests() -> Vec<EnumerateOptions> {
    let mut requests = Vec::new();
    for n in [1, 2, 3, 5, 6, 8, 9] {
        let mut options = EnumerateOptions::new(n);
        requests.push(options.clone()); // symmetric complements
        options.connected = true;
        requests.push(options.clone()); // connected pair
        options.max_edges = Some(n.saturating_sub(1));
        requests.push(options.clone()); // trees
        let mut options = EnumerateOptions::new(n);
        options.min_degree = 1;
        options.max_degree = Some(3);
        requests.push(options.clone()); // plain engine
        options.triangle_free = true;
        requests.push(options);
    }
    requests
}

#[test]
fn parts_are_disjoint_and_cover_the_output() {
    for options in requests() {
        let (all, all_by_edges) = outputs(&options);
        let all: BTreeSet<_> = all.into_iter().collect();
        for modulus in [1, 2, 3, 7, 1000] {
            let mut union = BTreeSet::new();
            let mut by_edges = vec![0; all_by_edges.len()];
            for res in 0..modulus.min(40) {
                let mut part = options.clone();
                part.res = res;
                part.modulus = modulus;
                let (graphs, counts) = outputs(&part);
                for graph in graphs {
                    assert!(union.insert(graph), "{options:?} {res}/{modulus}: overlap");
                }
                for (total, count) in by_edges.iter_mut().zip(counts) {
                    *total += count;
                }
            }
            if modulus <= 40 {
                assert_eq!(union, all, "{options:?} mod {modulus}");
                assert_eq!(by_edges, all_by_edges);
            } else {
                assert!(union.is_subset(&all));
            }
        }
    }
}

#[test]
fn parts_are_balanced_enough_to_parallelize() {
    let mut options = EnumerateOptions::new(10);
    let total = GraphEnumerator::new(options.clone())
        .unwrap()
        .count()
        .unwrap()
        .graphs;
    options.modulus = 8;
    let largest = (0..8)
        .map(|res| {
            options.res = res;
            GraphEnumerator::new(options.clone())
                .unwrap()
                .count()
                .unwrap()
                .graphs
        })
        .max()
        .unwrap();
    assert!(largest * 8 < total * 3, "largest part {largest} of {total}");
}

#[test]
fn pruned_and_parallel_parts() {
    struct NoTriangles;
    impl EnumeratePrune for NoTriangles {
        fn prune(&mut self, g: EnumeratedGraph<'_>, _: usize) -> bool {
            let a = g.adjacency();
            (0..a.len()).any(|u| (u + 1..a.len()).any(|v| g.has_edge(u, v) && a[u] & a[v] != 0))
        }
    }
    let mut options = EnumerateOptions::new(9);
    options.modulus = 4;
    let counts: Vec<u64> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..4)
            .map(|res| {
                let mut part = options.clone();
                part.res = res;
                scope.spawn(move || {
                    GraphEnumerator::new(part)
                        .unwrap()
                        .generate_pruned(NoTriangles, |_| ControlFlow::Continue(()))
                        .unwrap()
                        .graphs
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    assert_eq!(counts.iter().sum::<u64>(), 1897);
}

#[test]
fn invalid_splits_are_rejected() {
    let mut options = EnumerateOptions::new(5);
    options.modulus = 0;
    assert!(matches!(
        GraphEnumerator::new(options.clone()),
        Err(EnumerateError::InvalidSplit)
    ));
    options.modulus = 3;
    options.res = 3;
    assert!(matches!(
        GraphEnumerator::new(options),
        Err(EnumerateError::InvalidSplit)
    ));
}
