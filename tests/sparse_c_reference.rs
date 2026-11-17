//! Differential tests against sparse nauty, gated like the dense C oracle.
#![cfg(feature = "c-nauty-bench")]
use canonaut::{
    generators::{generate_cfi_graph, generate_hadamard_graph, generate_paley_graph},
    graph6::parse_graph6_file,
    structs::{BitSetOpsMSB0, SparseCanonautManager, SparseGraph},
    utilities::words_needed,
};

static C_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
unsafe extern "C" {
    fn c_nauty_sparse_reference(
        g: *const usize,
        lab: *mut i32,
        ptn: *mut i32,
        orbits: *mut i32,
        canon: *mut usize,
        m: i32,
        n: i32,
        directed: i32,
        colored: i32,
        size: *mut f64,
        exponent: *mut i32,
    );
}

fn compare(
    graph: &SparseGraph,
    directed: bool,
    colors: Option<&[u32]>,
    manager: &mut SparseCanonautManager,
) {
    let _lock = C_LOCK.lock().unwrap();
    let n = graph.number_of_vertices as usize;
    let m = words_needed(n);
    let mut dense = vec![0; n * m];
    for v in 0..n {
        for &w in graph.neighbors(v) {
            dense[v * m..(v + 1) * m].set_bit(w as usize);
        }
    }
    let mut lab: Vec<i32> = (0..n as i32).collect();
    if let Some(c) = colors {
        lab.sort_unstable_by_key(|&v| (c[v as usize], v));
    }
    let mut ptn: Vec<i32> = (0..n)
        .map(|i| {
            i32::from(
                i + 1 < n && colors.is_none_or(|c| c[lab[i] as usize] == c[lab[i + 1] as usize]),
            )
        })
        .collect();
    let mut orbits = vec![0; n];
    let mut canonical = vec![0; n * m];
    let (mut size, mut exponent) = (0., 0);
    // SAFETY: all matrix and vertex buffers have the dimensions expected by C;
    // input builders guarantee simple adjacency and the lock protects C state.
    unsafe {
        c_nauty_sparse_reference(
            dense.as_ptr(),
            lab.as_mut_ptr(),
            ptn.as_mut_ptr(),
            orbits.as_mut_ptr(),
            canonical.as_mut_ptr(),
            m as i32,
            n as i32,
            directed as i32,
            colors.is_some() as i32,
            &mut size,
            &mut exponent,
        );
    }
    if let Some(c) = colors {
        manager.canonize_graph_with_colors(graph, c);
    } else {
        manager.canonize_graph(graph);
    }
    let mut actual = vec![0; n * m];
    for v in 0..n {
        for &w in manager.canonical_graph.neighbors(v) {
            actual[v * m..(v + 1) * m].set_bit(w as usize);
        }
    }
    assert_eq!(manager.statistics().error_status_code, 0);
    assert_eq!(
        actual, canonical,
        "canonical: n={n}, directed={directed}, colors={colors:?}, graph={graph:?}"
    );
    assert!(
        manager
            .orbits()
            .iter()
            .zip(orbits)
            .all(|(&a, b)| a == b as u32),
        "orbits: n={n}, directed={directed}"
    );
    assert!(
        (manager.statistics().group_size1 / size - 1.).abs() < 1e-9,
        "group size: n={n}, directed={directed}, graph={graph:?}"
    );
    assert_eq!(manager.statistics().group_size2, exponent as u32);
}

#[test]
fn exhaustive_small_graphs_and_colored_digraphs() {
    for schreier in [false, true] {
        for directed in [false, true] {
            let n = if directed { 4 } else { 5 };
            let slots: Vec<_> = (0..n)
                .flat_map(|v| {
                    (0..n)
                        .filter(move |&w| directed || v < w)
                        .map(move |w| (v, w))
                })
                .collect();
            let mut manager = SparseCanonautManager::new(n).with_canonization();
            if directed {
                manager = manager.with_digraph();
            }
            if schreier {
                manager = manager.with_schreier();
            }
            for mask in 0..1usize << slots.len() {
                let pairs: Vec<_> = slots
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| mask & (1 << i) != 0)
                    .map(|(_, &e)| e)
                    .collect();
                let graph = if directed {
                    SparseGraph::from_arcs(n, &pairs)
                } else {
                    SparseGraph::from_edges(n, &pairs)
                };
                compare(&graph, directed, None, &mut manager);
                let colors: Vec<_> = (0..n as u32).map(|v| (v + mask as u32) % 3).collect();
                compare(&graph, directed, Some(&colors), &mut manager);
            }
        }
    }
}

#[test]
fn random_graphs_reuse_across_word_boundaries() {
    let mut seed = 42u64;
    for schreier in [false, true] {
        for directed in [false, true] {
            let mut manager = SparseCanonautManager::new(1).with_canonization();
            if directed {
                manager = manager.with_digraph();
            }
            if schreier {
                manager = manager.with_schreier();
            }
            for trial in 0..400 {
                let n = [1, 2, 9, 16, 33, 63, 64, 65, 127, 128, 129, 193][trial % 12];
                let mut pairs = Vec::new();
                for v in 0..n {
                    for w in 0..n {
                        seed ^= seed << 13;
                        seed ^= seed >> 7;
                        seed ^= seed << 17;
                        if (directed || v < w) && seed % 100 < [2, 10, 50, 90][trial % 4] {
                            pairs.push((v, w));
                        }
                    }
                }
                let graph = if directed {
                    SparseGraph::from_arcs(n, &pairs)
                } else {
                    SparseGraph::from_edges(n, &pairs)
                };
                let colors: Vec<_> = (0..n as u32).map(|v| (v * 7) % 5).collect();
                compare(
                    &graph,
                    directed,
                    if trial % 2 == 0 { Some(&colors) } else { None },
                    &mut manager,
                );
            }
        }
    }
}

fn from_dense(dense: &[usize], n: usize) -> SparseGraph {
    let m = words_needed(n);
    let mut edges = Vec::new();
    for v in 0..n {
        for w in v + 1..n {
            if dense[v * m..(v + 1) * m].is_bit_set(w) {
                edges.push((v, w));
            }
        }
    }
    SparseGraph::from_edges(n, &edges)
}

#[test]
fn smoke_corpora_match_sparse_c_reference() {
    let mut manager = SparseCanonautManager::new(1).with_canonization();
    for entry in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/test_data/smoke")).unwrap()
    {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|e| e != "g6") {
            continue;
        }
        for graph in parse_graph6_file(&std::fs::read(path).unwrap()) {
            let graph = graph.unwrap();
            let sparse = from_dense(&graph.adjacency, graph.number_of_vertices());
            compare(&sparse, false, None, &mut manager);
        }
    }
}

#[test]
fn symmetric_families_distance_prepass_and_loops() {
    for schreier in [false, true] {
        let mut manager = SparseCanonautManager::new(1).with_canonization();
        if schreier {
            manager = manager.with_schreier();
        }
        for n in [8, 16, 33, 65, 129] {
            for family in 0..4 {
                let pairs: Vec<_> = match family {
                    0 => (0..n).map(|v| (v, (v + 1) % n)).collect(),
                    1 => (1..n).map(|v| (0, v)).collect(),
                    2 => (0..n)
                        .flat_map(|v| (v + 1..n).map(move |w| (v, w)))
                        .collect(),
                    _ => (1..n).map(|v| (v - 1, v)).collect(),
                };
                let graph = SparseGraph::from_edges(n, &pairs);
                compare(&graph, false, None, &mut manager);
                let mut colors = vec![0; n];
                colors[0] = 1;
                compare(&graph, false, Some(&colors), &mut manager);
            }
        }
        for (dense, n) in [
            (generate_paley_graph(17), 17),
            (generate_hadamard_graph(16), 32),
            (generate_cfi_graph(6, false), 60),
            (generate_cfi_graph(6, true), 60),
        ] {
            compare(&from_dense(&dense, n), false, None, &mut manager);
        }
        // A loop must enable digraph mode for correct automorphism checks.
        let graph = SparseGraph::from_edges(5, &[(0, 0), (0, 1), (1, 2), (2, 3), (3, 4)]);
        compare(&graph, true, None, &mut manager);
    }
}
