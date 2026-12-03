//! Built-in restricted classes: triangle-free, square-free and bipartite.

use canonaut::enumerate::{EnumerateOptions, EnumeratePrune, EnumeratedGraph, GraphEnumerator};
use canonaut::graph6::Graph6Reader;
use canonaut::structs::CanonautManager;
use std::{collections::BTreeSet, ops::ControlFlow};

fn has_triangle(g: &[usize]) -> bool {
    let n = g.len();
    let edge = |u: usize, v: usize| g[u] >> (usize::BITS as usize - 1 - v) & 1 == 1;
    (0..n).any(|a| (a + 1..n).any(|b| edge(a, b) && (b + 1..n).any(|c| edge(a, c) && edge(b, c))))
}
fn has_four_cycle(g: &[usize]) -> bool {
    (0..g.len()).any(|u| (u + 1..g.len()).any(|v| (g[u] & g[v]).count_ones() >= 2))
}
fn is_bipartite(g: &[usize]) -> bool {
    let n = g.len();
    let edge = |u: usize, v: usize| g[u] >> (usize::BITS as usize - 1 - v) & 1 == 1;
    let mut side = vec![None; n];
    for start in 0..n {
        if side[start].is_some() {
            continue;
        }
        side[start] = Some(false);
        let mut stack = vec![start];
        while let Some(u) = stack.pop() {
            for v in 0..n {
                if edge(u, v) {
                    match side[v] {
                        None => {
                            side[v] = Some(!side[u].unwrap());
                            stack.push(v);
                        }
                        Some(s) if s == side[u].unwrap() => return false,
                        _ => {}
                    }
                }
            }
        }
    }
    true
}

/// Canonical forms under the dense manager, independent of the enumeration's labelling.
fn classes(
    options: &EnumerateOptions,
    keep: impl Fn(&[usize]) -> bool,
) -> (BTreeSet<Vec<usize>>, Vec<u64>) {
    let mut manager = CanonautManager::new(options.order).with_canonization();
    let mut set = BTreeSet::new();
    let stats = GraphEnumerator::new(options.clone())
        .unwrap()
        .generate(|g| {
            if keep(g.adjacency()) {
                manager.canonize(g.adjacency());
                assert!(set.insert(manager.canonical_graph.clone()), "duplicate");
            }
            ControlFlow::Continue(())
        })
        .unwrap();
    (set, stats.by_edges)
}

type Flags = (bool, bool, bool);
const FLAG_SETS: [Flags; 7] = [
    (true, false, false),
    (false, true, false),
    (false, false, true),
    (true, true, false),
    (true, false, true),
    (false, true, true),
    (true, true, true),
];

fn restricted(options: &EnumerateOptions, (t, f, b): Flags) -> EnumerateOptions {
    let mut options = options.clone();
    options.triangle_free = t;
    options.square_free = f;
    options.bipartite = b;
    options
}

fn requests() -> Vec<EnumerateOptions> {
    let mut requests = Vec::new();
    for n in 1..=8 {
        for connected in [false, true] {
            let mut options = EnumerateOptions::new(n);
            options.connected = connected;
            requests.push(options.clone());
            options.min_degree = 1;
            options.max_degree = Some(3);
            requests.push(options.clone());
            options.min_degree = 0;
            options.max_degree = None;
            options.min_edges = n / 2;
            options.max_edges = Some(n + 2);
            requests.push(options);
        }
    }
    requests
}

#[test]
fn classes_equal_filtered_unrestricted_output() {
    for options in requests() {
        for flags in FLAG_SETS {
            let (t, f, b) = flags;
            let keep = |g: &[usize]| {
                !(t && has_triangle(g)) && !(f && has_four_cycle(g)) && !(b && !is_bipartite(g))
            };
            let (expected, _) = classes(&options, keep);
            let (got, by_edges) = classes(&restricted(&options, flags), |_| true);
            assert_eq!(got, expected, "{flags:?} {options:?}");
            assert_eq!(by_edges.iter().sum::<u64>(), got.len() as u64);
        }
    }
}

#[test]
fn class_counts_match_oeis() {
    // A006785 triangle-free, A006786 square-free, A033995 bipartite graphs.
    let expected: [(Flags, [u64; 10]); 3] = [
        (
            (true, false, false),
            [1, 2, 3, 7, 14, 38, 107, 410, 1897, 12172],
        ),
        (
            (false, true, false),
            [1, 2, 4, 8, 18, 44, 117, 351, 1230, 5069],
        ),
        (
            (false, false, true),
            [1, 2, 3, 7, 13, 35, 88, 303, 1119, 5479],
        ),
    ];
    for (flags, counts) in expected {
        for (index, &count) in counts.iter().enumerate() {
            let options = restricted(&EnumerateOptions::new(index + 1), flags);
            assert_eq!(
                GraphEnumerator::new(options)
                    .unwrap()
                    .count()
                    .unwrap()
                    .graphs,
                count,
                "{flags:?} n={}",
                index + 1
            );
        }
    }
}

#[test]
fn caller_hooks_see_only_graphs_in_the_class() {
    struct Check(u64);
    impl EnumeratePrune for Check {
        fn preprune(&mut self, graph: EnumeratedGraph<'_>, _: usize) -> bool {
            assert!(!has_triangle(graph.adjacency()));
            self.0 += 1;
            false
        }
        fn prune(&mut self, graph: EnumeratedGraph<'_>, _: usize) -> bool {
            assert!(!has_triangle(graph.adjacency()));
            false
        }
    }
    let mut options = EnumerateOptions::new(9);
    options.triangle_free = true;
    let mut check = Check(0);
    let stats = GraphEnumerator::new(options)
        .unwrap()
        .generate_pruned(&mut check, |_| ControlFlow::Continue(()))
        .unwrap();
    assert_eq!(stats.graphs, 1897);
    assert!(check.0 > 0);
}

/// With `C_ENUMERATION_REFERENCE` set to the C original (nauty 2.8.9's geng
/// executable), compare output sets.
#[test]
fn classes_match_the_c_original() {
    let Some(reference) = std::env::var_os("C_ENUMERATION_REFERENCE") else {
        eprintln!("C_ENUMERATION_REFERENCE not set; skipping");
        return;
    };
    for n in 1..=9 {
        for connected in [false, true] {
            for (t, f, b) in FLAG_SETS {
                let mut flags = String::from("-q");
                for (on, c) in [(connected, 'c'), (t, 't'), (f, 'f'), (b, 'b')] {
                    if on {
                        flags.push(c);
                    }
                }
                let output = std::process::Command::new(&reference)
                    .args([&flags, &n.to_string()])
                    .output()
                    .unwrap();
                assert!(output.status.success());
                let mut manager = CanonautManager::new(n).with_canonization();
                let expected: BTreeSet<_> = Graph6Reader::new(&output.stdout[..])
                    .map(|g| {
                        manager.canonize_graph(&g.unwrap());
                        manager.canonical_graph.clone()
                    })
                    .collect();
                let mut options = EnumerateOptions::new(n);
                options.connected = connected;
                let (got, _) = classes(&restricted(&options, (t, f, b)), |_| true);
                assert_eq!(got, expected, "C original {flags} {n}");
            }
        }
    }
}
