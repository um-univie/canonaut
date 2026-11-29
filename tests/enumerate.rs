use canonaut::{
    enumerate::{EnumerateError, EnumerateOptions, GraphEnumerator, MAX_ORDER},
    graph6::{parse_graph6, write_graph6},
    structs::{CanonautManager, DenseGraph},
};
use std::{collections::BTreeSet, ops::ControlFlow};

#[test]
fn known_counts_and_edge_distribution() {
    for (n, expected) in [1, 2, 4, 11, 34, 156, 1044, 12346].into_iter().enumerate() {
        let stats = GraphEnumerator::new(EnumerateOptions::new(n + 1))
            .unwrap()
            .count()
            .unwrap();
        assert_eq!(stats.graphs, expected, "order {}", n + 1);
        assert!(stats.completed);
        assert_eq!(stats.by_edges.iter().sum::<u64>(), expected);
        assert_eq!(
            stats.by_edges,
            stats.by_edges.iter().rev().copied().collect::<Vec<_>>()
        );
    }
}
#[test]
fn known_connected_counts() {
    for (n, expected) in [1, 1, 2, 6, 21, 112, 853, 11117].into_iter().enumerate() {
        let mut options = EnumerateOptions::new(n + 1);
        options.connected = true;
        assert_eq!(
            GraphEnumerator::new(options)
                .unwrap()
                .count()
                .unwrap()
                .graphs,
            expected,
            "order {}",
            n + 1
        );
    }
}
fn collect(options: EnumerateOptions) -> (Vec<Vec<u8>>, canonaut::enumerate::EnumerationStats) {
    let mut output = Vec::new();
    let stats = GraphEnumerator::new(options)
        .unwrap()
        .generate(|g| {
            let mut bytes = Vec::new();
            g.write_graph6(&mut bytes).unwrap();
            let parsed = parse_graph6(&bytes).unwrap();
            assert_eq!(parsed.adjacency, g.adjacency());
            output.push(bytes);
            ControlFlow::Continue(())
        })
        .unwrap();
    (output, stats)
}
#[test]
fn canonical_outputs_are_unique_and_match_dense() {
    let mut options = EnumerateOptions::new(7);
    let (raw, _) = collect(options.clone());
    let mut manager = CanonautManager::new(7).with_canonization();
    let expected: BTreeSet<_> = raw
        .iter()
        .map(|bytes| {
            let graph = parse_graph6(bytes).unwrap();
            manager.canonize_graph(&graph);
            manager.canonical_graph.clone()
        })
        .collect();
    assert_eq!(expected.len(), raw.len());
    options.canonical = true;
    let (canonical, _) = collect(options);
    let actual: BTreeSet<_> = canonical
        .iter()
        .map(|bytes| parse_graph6(bytes).unwrap().adjacency.to_vec())
        .collect();
    assert_eq!(actual, expected);
}
#[test]
fn bounds_equal_filtering_unrestricted_output() {
    let (all, _) = collect(EnumerateOptions::new(6));
    for connected in [false, true] {
        for (min_degree, max_degree) in [(0, 0), (0, 1), (1, 3), (2, 2), (3, 5), (5, 5)] {
            for (min_edges, max_edges) in [(0, 15), (3, 8), (6, 6), (10, 15)] {
                let mut options = EnumerateOptions::new(6);
                options.min_degree = min_degree;
                options.max_degree = Some(max_degree);
                options.min_edges = min_edges;
                options.max_edges = Some(max_edges);
                options.connected = connected;
                let expected = all
                    .iter()
                    .filter(|bytes| {
                        let graph = parse_graph6(bytes).unwrap();
                        let degrees: Vec<_> = graph
                            .adjacency
                            .iter()
                            .map(|w| w.count_ones() as usize)
                            .collect();
                        let edges = degrees.iter().sum::<usize>() / 2;
                        let mut seen = 1u64;
                        loop {
                            let old = seen;
                            for u in 0..6 {
                                if seen & (1 << u) != 0 {
                                    for v in 0..6 {
                                        if graph.adjacency[u] & (1usize << (usize::BITS - 1 - v))
                                            != 0
                                        {
                                            seen |= 1 << v;
                                        }
                                    }
                                }
                            }
                            if seen == old {
                                break;
                            }
                        }
                        degrees
                            .iter()
                            .all(|&d| (min_degree..=max_degree).contains(&d))
                            && (min_edges..=max_edges).contains(&edges)
                            && (!connected || seen == 63)
                    })
                    .count();
                let stats = GraphEnumerator::new(options.clone())
                    .unwrap()
                    .count()
                    .unwrap();
                assert_eq!(stats.graphs as usize, expected, "{options:?}");
            }
        }
    }
}
#[test]
fn early_stop_and_reuse() {
    for (connected, max_edges, expected) in
        [(false, None, 156), (true, None, 112), (true, Some(5), 6)]
    {
        let mut options = EnumerateOptions::new(6);
        options.connected = connected;
        options.max_edges = max_edges;
        let mut generator = GraphEnumerator::new(options).unwrap();
        for limit in [1, 3, expected] {
            let mut calls = 0;
            let stopped = generator
                .generate(|_| {
                    calls += 1;
                    if calls == limit {
                        ControlFlow::Break(())
                    } else {
                        ControlFlow::Continue(())
                    }
                })
                .unwrap();
            assert_eq!(stopped.graphs, limit);
            assert!(!stopped.completed);
            assert_eq!(generator.count().unwrap().graphs, expected);
            assert_eq!(generator.count().unwrap().graphs, expected);
        }
    }
}
#[test]
fn inferred_degree_bounds_and_impossible_inputs() {
    // The edge/minimum-degree constraints force a perfect matching. Without
    // the inferred upper degree, this exceeds the default subset-table budget.
    let mut options = EnumerateOptions::new(MAX_ORDER);
    options.min_degree = 1;
    options.max_edges = Some(MAX_ORDER / 2);
    let mut generator = GraphEnumerator::new(options).unwrap();
    assert_eq!(generator.options().max_degree, None);
    let stats = generator
        .generate(|graph| {
            assert!(graph.adjacency().iter().all(|row| row.count_ones() == 1));
            ControlFlow::Continue(())
        })
        .unwrap();
    assert_eq!(stats.graphs, 1);

    let mut options = EnumerateOptions::new(12);
    options.min_degree = 2;
    options.max_edges = Some(12);
    options.canonical = true;
    let (implicit, stats) = collect(options.clone());
    assert_eq!(stats.graphs, 9);
    options.max_degree = Some(2);
    let (explicit, _) = collect(options);
    assert_eq!(
        implicit.into_iter().collect::<BTreeSet<_>>(),
        explicit.into_iter().collect()
    );

    for (n, min_degree, max_edges) in [
        (MAX_ORDER - 1, 1, (MAX_ORDER - 1) / 2),
        (8, usize::MAX, 28),
        (8, 7, 27),
    ] {
        let mut options = EnumerateOptions::new(n);
        options.min_degree = min_degree;
        options.max_edges = Some(max_edges);
        options.table_memory_limit = 0;
        assert_eq!(
            GraphEnumerator::new(options)
                .unwrap()
                .count()
                .unwrap()
                .graphs,
            0
        );
    }
    let mut single = EnumerateOptions::new(1);
    single.connected = true;
    single.max_degree = Some(0);
    assert_eq!(
        GraphEnumerator::new(single)
            .unwrap()
            .count()
            .unwrap()
            .graphs,
        1
    );
}
#[test]
fn word_boundary_and_memory_limits() {
    for n in [1, MAX_ORDER - 1, MAX_ORDER] {
        let mut options = EnumerateOptions::new(n);
        // An edge bound alone also limits subset cardinality before allocation.
        options.max_edges = Some(0);
        options.canonical = true;
        let (graphs, stats) = collect(options);
        assert_eq!(stats.graphs, 1);
        assert_eq!(
            parse_graph6(&graphs[0]).unwrap().number_of_vertices() as usize,
            n
        );
    }
    let mut matching = EnumerateOptions::new(MAX_ORDER);
    matching.max_degree = Some(1);
    assert_eq!(
        GraphEnumerator::new(matching)
            .unwrap()
            .count()
            .unwrap()
            .graphs,
        (MAX_ORDER / 2 + 1) as u64
    );
    let mut options = EnumerateOptions::new(MAX_ORDER);
    assert!(matches!(
        GraphEnumerator::new(options.clone()),
        Err(EnumerateError::TableMemoryLimit)
    ));
    options.min_degree = usize::MAX;
    assert_eq!(
        GraphEnumerator::new(options)
            .unwrap()
            .count()
            .unwrap()
            .graphs,
        0
    );
    let mut options = EnumerateOptions::new(8);
    options.table_memory_limit = 0;
    assert!(matches!(
        GraphEnumerator::new(options),
        Err(EnumerateError::TableMemoryLimit)
    ));
    assert!(matches!(
        GraphEnumerator::new(EnumerateOptions::new(0)),
        Err(EnumerateError::UnsupportedOrder(0))
    ));
    assert!(matches!(
        GraphEnumerator::new(EnumerateOptions::new(MAX_ORDER + 1)),
        Err(EnumerateError::UnsupportedOrder(_))
    ));
    let mut options = EnumerateOptions::new(5);
    options.min_edges = 5;
    options.max_edges = Some(4);
    assert!(matches!(
        GraphEnumerator::new(options),
        Err(EnumerateError::InvalidBounds)
    ));
}
#[test]
fn independent_generators() {
    let threads: Vec<_> = (0..4)
        .map(|_| {
            std::thread::spawn(|| {
                GraphEnumerator::new(EnumerateOptions::new(7))
                    .unwrap()
                    .count()
                    .unwrap()
                    .graphs
            })
        })
        .collect();
    for thread in threads {
        assert_eq!(thread.join().unwrap(), 1044);
    }
}
#[test]
fn graph6_writer_roundtrips_and_rejects_invalid_graphs() {
    for n in [0, 1, 62, 63, 64, 65, 100] {
        let mut graph = DenseGraph::new(n);
        for v in 1..n {
            graph.add_edge(v - 1, v);
        }
        let mut bytes = Vec::new();
        write_graph6(&graph, &mut bytes).unwrap();
        assert_eq!(parse_graph6(&bytes).unwrap().adjacency, graph.adjacency);
    }
    let mut graph = DenseGraph::new(2);
    graph.add_edge(0, 0);
    assert!(write_graph6(&graph, &mut Vec::new()).is_err());
    let mut graph = DenseGraph::new_directed(2);
    graph.add_arc(0, 1);
    assert!(write_graph6(&graph, &mut Vec::new()).is_err());
    for kind in 0..4 {
        let mut graph = DenseGraph::new(2);
        match kind {
            0 => {
                graph.adjacency.pop();
            }
            1 => graph.words_per_vertex = 0,
            2 => graph.adjacency[0] = 1, // nonzero padding
            _ => graph.adjacency[0] = 1usize << (usize::BITS - 2), // asymmetric
        }
        let mut output = Vec::new();
        assert!(write_graph6(&graph, &mut output).is_err());
        assert!(output.is_empty());
    }
    struct FailingWriter;
    impl std::io::Write for FailingWriter {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::ErrorKind::BrokenPipe.into())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    assert_eq!(
        write_graph6(&DenseGraph::new(1), &mut FailingWriter)
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::BrokenPipe
    );
}

#[test]
fn per_node_subset_lists_are_charged_as_they_grow() {
    // Trees and restricted classes build a subset list per node. Their
    // worst case (every subset, about 1 MiB here) used to be charged up
    // front, refusing requests whose lists stay far smaller: these trees
    // need about 220 KiB.
    let mut trees = EnumerateOptions::new(16);
    trees.connected = true;
    trees.max_edges = Some(15);
    trees.table_memory_limit = 320 * 1024;
    assert_eq!(
        GraphEnumerator::new(trees.clone())
            .unwrap()
            .count()
            .unwrap()
            .graphs,
        19_320 // OEIS A000055
    );
    // Too little for the lists the search reaches: the error comes from
    // generation, not from construction.
    trees.table_memory_limit = 4 * 1024;
    let mut generator = GraphEnumerator::new(trees).unwrap();
    assert!(matches!(
        generator.count(),
        Err(EnumerateError::TableMemoryLimit)
    ));

    // Triangle-free lists do reach the worst case, at the empty graph.
    let mut triangle_free = EnumerateOptions::new(10);
    triangle_free.triangle_free = true;
    triangle_free.table_memory_limit = 32 * 1024;
    assert_eq!(
        GraphEnumerator::new(triangle_free)
            .unwrap()
            .count()
            .unwrap()
            .graphs,
        12_172 // OEIS A006785
    );
}
