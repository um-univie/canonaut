use canonaut::structs::{
    BitSetOpsMSB0, CanonautManager, SparseCanonautManager, SparseGraph, ValidatedSparseGraph,
};
use canonaut::utilities::words_needed;
use std::cell::RefCell;

fn dense(graph: &SparseGraph) -> Vec<usize> {
    let n = graph.number_of_vertices as usize;
    let m = words_needed(n);
    let mut result = vec![0; n * m];
    for v in 0..n {
        for &w in graph.neighbors(v) {
            result[v * m..(v + 1) * m].set_bit(w as usize);
        }
    }
    result
}

thread_local! {
    static GENERATORS: RefCell<Vec<Vec<u32>>> = const { RefCell::new(Vec::new()) };
}
fn capture(_i: u32, p: &[u32], orbits: &[u32], _count: u32, _stab: u32, n: u32) {
    assert_eq!(p.len(), n as usize);
    assert_eq!(orbits.len(), n as usize);
    GENERATORS.with(|g| g.borrow_mut().push(p.to_vec()));
}

#[test]
fn permutation_invariance_groups_and_generators_across_word_boundaries() {
    let mut seed = 97531u64;
    for directed in [false, true] {
        for schreier in [false, true] {
            let mut sparse = SparseCanonautManager::new(0)
                .with_canonization()
                .with_automorphism_callback(capture);
            let mut dense_manager = CanonautManager::new(0).with_canonization();
            if directed {
                sparse = sparse.with_digraph();
                dense_manager = dense_manager.with_digraph();
            }
            if schreier {
                sparse = sparse.with_schreier();
            }
            for n in [0, 1, 2, 4, 9, 33, 63, 64, 65, 127, 128, 129] {
                for kind in 0..3 {
                    let mut edges = Vec::new();
                    for v in 0..n {
                        for w in 0..n {
                            seed ^= seed << 13;
                            seed ^= seed >> 7;
                            seed ^= seed << 17;
                            let edge = match kind {
                                0 => v != w && (v + 1) % n == w,
                                1 => seed % 100 < 5,
                                _ => seed % 100 < 50,
                            };
                            if edge && (directed || v < w) {
                                edges.push((v, w));
                            }
                        }
                    }
                    let graph = if directed {
                        SparseGraph::from_arcs(n, &edges)
                    } else {
                        SparseGraph::from_edges(n, &edges)
                    };
                    for colored in [false, true] {
                        let colors: Vec<_> = (0..n as u32).map(|v| v % 3).collect();
                        GENERATORS.with(|g| g.borrow_mut().clear());
                        if colored {
                            sparse.canonize_graph_with_colors(&graph, &colors);
                            dense_manager.canonize_with_colors(&dense(&graph), &colors);
                        } else {
                            sparse.canonize_graph(&graph);
                            dense_manager.canonize(&dense(&graph));
                        }
                        assert_eq!(sparse.statistics().error_status_code, 0);
                        assert_eq!(sparse.orbits(), dense_manager.orbits());
                        assert_eq!(
                            sparse.statistics().group_size1,
                            dense_manager.statistics().group_size1
                        );
                        assert_eq!(
                            sparse.statistics().group_size2,
                            dense_manager.statistics().group_size2
                        );
                        GENERATORS.with(|g| {
                            for p in g.borrow().iter() {
                                let mut sorted = p.clone();
                                sorted.sort_unstable();
                                assert_eq!(sorted, (0..n as u32).collect::<Vec<_>>());
                                for v in 0..n {
                                    if colored {
                                        assert_eq!(colors[v], colors[p[v] as usize]);
                                    }
                                    for &w in graph.neighbors(v) {
                                        assert!(
                                            graph.neighbors(p[v] as usize).contains(&p[w as usize])
                                        );
                                    }
                                }
                            }
                        });
                        let canonical = sparse.canonical_graph().clone();
                        // Check that the reported labeling actually maps the input
                        // to the reported canonical adjacency.
                        for i in 0..n {
                            for j in 0..n {
                                assert_eq!(
                                    canonical.neighbors(i).contains(&(j as u32)),
                                    graph
                                        .neighbors(sparse.labeling()[i] as usize)
                                        .contains(&sparse.labeling()[j])
                                );
                            }
                        }
                        let canonical_colors: Vec<_> = sparse
                            .labeling()
                            .iter()
                            .map(|&v| colors[v as usize])
                            .collect();
                        let mut permutation: Vec<_> = (0..n).collect();
                        for i in (1..n).rev() {
                            seed ^= seed << 13;
                            seed ^= seed >> 7;
                            seed ^= seed << 17;
                            permutation.swap(i, seed as usize % (i + 1));
                        }
                        let permuted_edges: Vec<_> = edges
                            .iter()
                            .map(|&(v, w)| (permutation[v], permutation[w]))
                            .collect();
                        let permuted = if directed {
                            SparseGraph::from_arcs(n, &permuted_edges)
                        } else {
                            SparseGraph::from_edges(n, &permuted_edges)
                        };
                        if colored {
                            let mut permuted_colors = vec![0; n];
                            for v in 0..n {
                                permuted_colors[permutation[v]] = colors[v];
                            }
                            sparse.canonize_graph_with_colors(&permuted, &permuted_colors);
                            assert_eq!(
                                canonical_colors,
                                sparse
                                    .labeling()
                                    .iter()
                                    .map(|&v| permuted_colors[v as usize])
                                    .collect::<Vec<_>>()
                            );
                        } else {
                            sparse.canonize_graph(&permuted);
                        }
                        assert_eq!(&canonical, sparse.canonical_graph());
                    }
                }
            }
        }
    }
}

#[test]
fn sparse_digraph_invariant_matches_nauty_289_regression() {
    // A C-sparsenauty fixture that needs a second refinement after the
    // adjacencies invariant splits a colored partition (not used by dense).
    let graph = SparseGraph {
        number_of_vertices: 33,
        number_of_directed_edges: 21,
        edge_indices: vec![
            0, 0, 1, 3, 4, 4, 4, 5, 6, 6, 6, 6, 8, 8, 8, 9, 11, 11, 11, 11, 12, 12, 12, 12, 17, 17,
            17, 18, 18, 19, 19, 19, 20,
        ],
        vertex_out_degrees: vec![
            0, 1, 2, 1, 0, 0, 1, 1, 0, 0, 0, 2, 0, 0, 1, 2, 0, 0, 0, 1, 0, 0, 0, 5, 0, 0, 1, 0, 1,
            0, 0, 1, 1,
        ],
        adjacency_list: vec![
            30, 8, 20, 12, 31, 12, 0, 29, 9, 12, 20, 29, 2, 3, 12, 14, 32, 24, 7, 14, 20,
        ],
        weights: None,
    };
    let expected: [u64; 33] = [
        0,
        0,
        0,
        144115190223339520,
        0,
        0,
        0,
        0,
        0,
        4504722761318400,
        8589934592,
        2147483648,
        0,
        0,
        0,
        17592186044416,
        576461027181330432,
        288230376151711744,
        2199023255552,
        1099511627776,
        0,
        274877906944,
        0,
        549755813888,
        0,
        0,
        0,
        0,
        0,
        144115188075855872,
        2147483648,
        146366987889541120,
        0,
    ];
    let colors: Vec<_> = (0..33).map(|v| v * 7 % 5).collect();
    let mut manager = SparseCanonautManager::new(33)
        .with_canonization()
        .with_digraph();
    manager.canonize_graph_with_colors(&graph, &colors);
    assert!(manager.statistics().successful_invariant_calls > 0);
    for (v, &row) in expected.iter().enumerate() {
        let neighbors: Vec<_> = (0..33u32)
            .filter(|w| row & (1u64 << (63 - w)) != 0)
            .collect();
        assert_eq!(manager.canonical_graph().neighbors(v), neighbors);
    }
}

#[test]
fn constructors_loops_empty_and_public_output_reuse() {
    let graph = SparseGraph::from_edges(4, &[(0, 0), (0, 1), (1, 0), (0, 1), (1, 2), (2, 3)]);
    assert_eq!(graph.number_of_directed_edges, 7);
    assert_eq!(graph.neighbors(0), &[0, 1]);
    let mut manager = SparseCanonautManager::new(4).with_canonization();
    manager.canonize_graph(&graph);
    assert_eq!(manager.statistics().group_size1, 1.);
    let canon = manager.take_canonical_graph();
    manager.canonize_graph(&graph);
    assert_eq!(&canon, manager.canonical_graph());
    manager.take_canonical_graph();
    manager.canonize_graph(&graph);
    assert_eq!(&canon, manager.canonical_graph());
    let plain = SparseGraph::from_edges(4, &[(0, 1), (1, 2), (2, 3), (3, 0)]);
    manager.canonize_graph(&plain);
    assert_eq!(manager.statistics().group_size1, 8.);
    manager.canonize_graph_with_colors(&SparseGraph::new(0), &[]);
    assert_eq!(*manager.canonical_graph(), SparseGraph::default());
    assert!(manager.labeling().is_empty());
    assert!(manager.orbits().is_empty());
    assert_eq!(manager.statistics().group_size1, 1.);
    assert_eq!(manager.statistics().number_of_orbits, 0);
    manager.canonize_graph(&plain);
    assert_eq!(manager.statistics().group_size1, 8.);
    let mut group_only = SparseCanonautManager::new(4);
    group_only.canonize_graph(&plain);
    assert_eq!(group_only.statistics().group_size1, 8.);
    assert_eq!(*group_only.canonical_graph(), SparseGraph::default());
}

#[test]
fn unsorted_rows_gaps_and_unused_offsets_are_accepted() {
    let graph = SparseGraph {
        number_of_vertices: 4,
        number_of_directed_edges: 4,
        edge_indices: vec![3, 0, 6, usize::MAX],
        vertex_out_degrees: vec![2, 1, 1, 0],
        adjacency_list: vec![0, 999, 999, 2, 1, 999, 0, 999],
        weights: None,
    };
    let mut manager = SparseCanonautManager::new(4).with_canonization();
    manager.canonize_graph(&graph);
    let canon = manager.canonical_graph().clone();
    manager.canonize_graph(&SparseGraph::from_edges(4, &[(0, 1), (0, 2)]));
    assert_eq!(&canon, manager.canonical_graph());
    assert_eq!(graph.neighbors(0), &[2, 1]);
}

#[test]
fn malformed_sparse_inputs_are_rejected_before_search() {
    let valid = SparseGraph::from_edges(3, &[(0, 1), (1, 2)]);
    let mut bad = Vec::new();
    let mut g = valid.clone();
    g.number_of_directed_edges += 1;
    bad.push(g);
    let mut g = valid.clone();
    g.edge_indices.clear();
    bad.push(g);
    let mut g = valid.clone();
    g.vertex_out_degrees.clear();
    bad.push(g);
    let mut g = valid.clone();
    g.edge_indices[0] = usize::MAX;
    bad.push(g);
    let mut g = valid.clone();
    g.edge_indices[1] = 0;
    bad.push(g);
    let mut g = valid.clone();
    g.adjacency_list[0] = 3;
    bad.push(g);
    let mut g = valid.clone();
    g.adjacency_list[2] = g.adjacency_list[1];
    bad.push(g);
    let mut g = valid.clone();
    g.weights = Some(vec![1; 4]);
    bad.push(g);
    let mut g = valid.clone();
    g.adjacency_list.pop();
    bad.push(g);
    bad.push(SparseGraph::from_arcs(3, &[(0, 1)]));
    let mut manager = SparseCanonautManager::new(3).with_canonization();
    for graph in bad {
        assert!(
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(
                || manager.canonize_graph(&graph)
            ))
            .is_err()
        );
        manager.canonize_graph(&valid);
        assert_eq!(manager.statistics().group_size1, 2.);
    }
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(
            || manager.canonize_graph_with_colors(&valid, &[0])
        ))
        .is_err()
    );
    assert!(std::panic::catch_unwind(|| SparseGraph::from_edges(3, &[(0, 3)])).is_err());
    assert!(std::panic::catch_unwind(|| SparseGraph::new(usize::MAX)).is_err());
}

#[test]
fn large_sparse_graph_does_not_require_a_dense_matrix() {
    // A dense canonical matrix at this order would require 1.25 GB. Unique
    // colors keep the search small, making this a storage scalability check.
    let n = 100_000;
    let edges: Vec<_> = (1..n).map(|v| (v - 1, v)).collect();
    let graph = SparseGraph::from_edges(n, &edges);
    let colors: Vec<_> = (0..n as u32).collect();
    let mut manager = SparseCanonautManager::new(n).with_canonization();
    manager.canonize_graph_with_colors(&graph, &colors);
    assert_eq!(*manager.canonical_graph(), graph);
    assert_eq!(manager.statistics().number_of_orbits, n as u32);
}

#[test]
fn validated_graphs_give_the_same_results_as_raw_calls() {
    // Every 5-vertex graph and a sample of 4-vertex digraphs with loops,
    // uncoloured and coloured, against a manager that validates each call.
    let mut graphs = Vec::new();
    let pairs: Vec<_> = (0..5)
        .flat_map(|v| (v + 1..5).map(move |w| (v, w)))
        .collect();
    for mask in 0u32..1 << pairs.len() {
        let edges: Vec<_> = (0..pairs.len())
            .filter(|&i| mask >> i & 1 == 1)
            .map(|i| pairs[i])
            .collect();
        graphs.push((SparseGraph::from_edges(5, &edges), false));
    }
    let arcs: Vec<_> = (0..4).flat_map(|v| (0..4).map(move |w| (v, w))).collect();
    for mask in (0u32..1 << arcs.len()).step_by(97) {
        let chosen: Vec<_> = (0..arcs.len())
            .filter(|&i| mask >> i & 1 == 1)
            .map(|i| arcs[i])
            .collect();
        graphs.push((SparseGraph::from_arcs(4, &chosen), true));
    }
    for (graph, directed) in &graphs {
        let n = graph.number_of_vertices as usize;
        let colors: Vec<u32> = (0..n as u32).map(|v| v % 2).collect();
        let validated = if *directed {
            ValidatedSparseGraph::new_directed(graph)
        } else {
            ValidatedSparseGraph::new(graph)
        };
        assert_eq!(validated.number_of_vertices(), n);
        let fresh = || {
            let manager = SparseCanonautManager::new(n).with_canonization();
            if *directed {
                manager.with_digraph()
            } else {
                manager
            }
        };
        let (mut raw, mut checked) = (fresh(), fresh());
        for coloring in [None, Some(&colors[..])] {
            let mut raw_generators = Vec::new();
            let mut checked_generators = Vec::new();
            raw.canonize_graph_with_generators(graph, coloring, |p| {
                raw_generators.push(p.to_vec())
            });
            checked.canonize_validated_with_generators(&validated, coloring, |p| {
                checked_generators.push(p.to_vec())
            });
            assert_eq!(raw_generators, checked_generators);
            assert_eq!(raw.labeling(), checked.labeling());
            assert_eq!(raw.orbits(), checked.orbits());
            assert_eq!(raw.canonical_graph(), checked.canonical_graph());
        }
        raw.canonize_graph_with_colors(graph, &colors);
        checked.canonize_validated_with_colors(&validated, &colors);
        assert_eq!(raw.canonical_graph(), checked.canonical_graph());
        raw.canonize_graph(graph);
        checked.canonize_validated(&validated);
        assert_eq!(raw.canonical_graph(), checked.canonical_graph());
    }
}

#[test]
#[should_panic(expected = "validated as directed")]
fn directed_validation_needs_a_digraph_manager() {
    let arcs = SparseGraph::from_arcs(2, &[(0, 1)]);
    SparseCanonautManager::new(2).canonize_validated(&ValidatedSparseGraph::new_directed(&arcs));
}

#[test]
#[should_panic(expected = "must be symmetric")]
fn undirected_validation_rejects_arcs() {
    ValidatedSparseGraph::new(&SparseGraph::from_arcs(2, &[(0, 1)]));
}

/// Small enough for Miri, which checks the refinement's unchecked indexing:
/// the distance prepass, position-tracking and scanning splits, the counting
/// sort, colours, and digraphs with loops. Relabelling must not change the
/// canonical graph or the group order.
#[test]
fn refinement_paths_are_relabelling_invariant() {
    let mut seed = 2468u64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    // (order, edges or arcs, directed)
    type Case = (usize, Vec<(usize, usize)>, bool);
    let mut graphs: Vec<Case> = Vec::new();
    // A cycle and a 6 × 6 grid reach the distance prepass.
    graphs.push((40, (0..40).map(|v| (v, (v + 1) % 40)).collect(), false));
    let mut grid = Vec::new();
    for v in 0..36 {
        if v % 6 < 5 {
            grid.push((v, v + 1));
        }
        if v < 30 {
            grid.push((v, v + 6));
        }
    }
    graphs.push((36, grid, false));
    // Random graphs: root cells above the counting sort's threshold, and
    // splitters hitting few or most of a cell.
    for (n, edges) in [(48, 90), (60, 240)] {
        let mut pairs = std::collections::BTreeSet::new();
        while pairs.len() < edges {
            let (v, w) = ((next() % n) as usize, (next() % n) as usize);
            if v != w {
                pairs.insert((v.min(w), v.max(w)));
            }
        }
        graphs.push((n as usize, pairs.into_iter().collect(), false));
    }
    let mut arcs = std::collections::BTreeSet::new();
    while arcs.len() < 80 {
        let v = (next() % 30) as usize;
        let w = if next() % 10 == 0 {
            v
        } else {
            (next() % 30) as usize
        };
        arcs.insert((v, w));
    }
    graphs.push((30, arcs.into_iter().collect(), true));
    for (n, pairs, directed) in graphs {
        let build = |relabel: &[usize]| {
            let mapped: Vec<_> = pairs
                .iter()
                .map(|&(v, w)| (relabel[v], relabel[w]))
                .collect();
            if directed {
                SparseGraph::from_arcs(n, &mapped)
            } else {
                SparseGraph::from_edges(n, &mapped)
            }
        };
        let identity: Vec<_> = (0..n).collect();
        let mut shuffled = identity.clone();
        for i in (1..n).rev() {
            shuffled.swap(i, (next() % (i as u64 + 1)) as usize);
        }
        let mut manager = SparseCanonautManager::new(n).with_canonization();
        if directed {
            manager = manager.with_digraph();
        }
        let colors: Vec<u32> = (0..n as u32).map(|v| u32::from(v % 7 == 0)).collect();
        let mut shuffled_colors = vec![0; n];
        for v in 0..n {
            shuffled_colors[shuffled[v]] = colors[v];
        }
        for colored in [false, true] {
            let mut run = |graph: &SparseGraph, colors: &[u32]| {
                if colored {
                    manager.canonize_graph_with_colors(graph, colors);
                } else {
                    manager.canonize_graph(graph);
                }
                (
                    manager.canonical_graph().clone(),
                    manager.statistics().group_size1,
                    manager.statistics().group_size2,
                )
            };
            let (first, size1, size2) = run(&build(&identity), &colors);
            let (second, other1, other2) = run(&build(&shuffled), &shuffled_colors);
            assert_eq!(first.adjacency_list, second.adjacency_list, "n={n}");
            assert_eq!(first.vertex_out_degrees, second.vertex_out_degrees);
            assert_eq!((size1, size2), (other1, other2));
        }
    }
}
