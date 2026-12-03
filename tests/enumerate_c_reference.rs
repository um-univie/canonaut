//! Full output-set comparisons with the C original of this port, nauty 2.8.9's
//! geng, not just counts. Requires its executable in C_ENUMERATION_REFERENCE,
//! in addition to the usual C oracle setup.
#![cfg(feature = "c-nauty-bench")]
use canonaut::{
    enumerate::{EnumerateOptions, EnumeratePrune, EnumeratedGraph, GraphEnumerator},
    graph6::{parse_graph6, write_graph6},
    structs::CanonautManager,
};
use std::{collections::BTreeSet, ops::ControlFlow, process::Command};

fn compare(options: EnumerateOptions) {
    compare_with(options, &[], None);
}
/// Compare with extra switches of the C original, emulated here by `pruner`.
fn compare_with(
    options: EnumerateOptions,
    flags: &[&str],
    pruner: Option<&mut dyn EnumeratePrune>,
) {
    let n = options.order;
    let lower = options
        .min_edges
        .max((n * options.min_degree).div_ceil(2))
        .max(if options.connected { n - 1 } else { 0 });
    let upper = options
        .max_edges
        .unwrap_or(n * (n - 1) / 2)
        .min(n * options.max_degree.unwrap_or(n - 1).min(n - 1) / 2);
    if lower > upper {
        assert_eq!(
            GraphEnumerator::new(options)
                .unwrap()
                .count()
                .unwrap()
                .graphs,
            0
        );
        return; // C reports an argument error for mathematically impossible bounds.
    }
    let executable = std::env::var_os("C_ENUMERATION_REFERENCE")
        .expect("set C_ENUMERATION_REFERENCE to the nauty 2.8.9 geng executable");
    let mut command = Command::new(executable);
    command.arg("-lq");
    command.args(flags);
    if options.connected {
        command.arg("-c");
    }
    command.arg(format!("-d{}", options.min_degree));
    if let Some(max) = options.max_degree {
        command.arg(format!("-D{max}"));
    }
    command.arg(options.order.to_string());
    command.arg(format!(
        "{}:{}",
        options.min_edges,
        options
            .max_edges
            .unwrap_or(options.order * (options.order - 1) / 2)
    ));
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "the C original failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let expected: BTreeSet<_> = output
        .stdout
        .split_inclusive(|&b| b == b'\n')
        .map(|s| s.to_vec())
        .collect();
    let mut actual = BTreeSet::new();
    let mut manager = CanonautManager::new(options.order).with_canonization();
    let canonical = options.canonical;
    let mut generator = GraphEnumerator::new(options.clone()).unwrap();
    let visit = |graph: EnumeratedGraph<'_>| {
        let mut bytes = Vec::new();
        graph.write_graph6(&mut bytes).unwrap();
        if !canonical {
            let mut dense = parse_graph6(&bytes).unwrap();
            manager.canonize_graph(&dense);
            dense.adjacency.copy_from_slice(&manager.canonical_graph);
            bytes.clear();
            write_graph6(&dense, &mut bytes).unwrap();
        }
        assert!(
            actual.insert(bytes),
            "duplicate isomorphism class: {options:?}"
        );
        ControlFlow::Continue(())
    };
    let stats = match pruner {
        Some(pruner) => generator.generate_pruned(pruner, visit),
        None => generator.generate(visit),
    }
    .unwrap();
    assert_eq!(
        stats.graphs as usize,
        expected.len(),
        "count: {options:?} {flags:?}"
    );
    assert!(
        actual == expected,
        "output sets differ: {options:?} {flags:?}; missing {:?}, extra {:?}",
        expected.difference(&actual).take(3).collect::<Vec<_>>(),
        actual.difference(&expected).take(3).collect::<Vec<_>>()
    );
}
#[test]
fn all_graphs_through_order_nine() {
    for n in 1..=9 {
        let mut options = EnumerateOptions::new(n);
        // Exercise both final output canonicalization and construction labels.
        options.canonical = n % 2 == 0;
        compare(options);
    }
}
#[test]
fn connected_graphs_through_order_eight() {
    for n in 1..=8 {
        let mut options = EnumerateOptions::new(n);
        options.connected = true;
        options.canonical = true;
        compare(options);
    }
}
#[test]
fn bounded_graphs_and_regular_families() {
    for n in 2..=8 {
        for connected in [false, true] {
            for (min_degree, max_degree) in [(0, 1), (0, 3), (1, 3), (2, 2), (3, 3)] {
                if min_degree >= n {
                    continue;
                }
                for (min_edges, max_edges) in [(0, n * (n - 1) / 2), (n - 1, n + 1)] {
                    let mut options = EnumerateOptions::new(n);
                    options.min_degree = min_degree;
                    options.max_degree = Some(max_degree.min(n - 1));
                    options.min_edges = min_edges;
                    options.max_edges = Some(max_edges);
                    options.connected = connected;
                    options.canonical = true;
                    compare(options);
                }
            }
        }
    }
    for n in [10, 12, 16] {
        let mut options = EnumerateOptions::new(n);
        options.max_degree = Some(2);
        options.canonical = true;
        compare(options);
    }
    for n in [10, 12] {
        let mut options = EnumerateOptions::new(n);
        options.min_degree = 3;
        options.max_degree = Some(3);
        options.connected = true;
        compare(options);
    }
}
#[test]
fn all_exact_edge_counts_at_order_seven() {
    for edges in 0..=21 {
        let mut options = EnumerateOptions::new(7);
        options.min_edges = edges;
        options.max_edges = Some(edges);
        compare(options);
    }
}
#[test]
fn inferred_bounds_and_trees() {
    for n in [12, 16, 32] {
        let mut options = EnumerateOptions::new(n);
        options.min_degree = 1;
        options.max_edges = Some(n / 2);
        compare(options);
    }
    let mut cycles = EnumerateOptions::new(12);
    cycles.min_degree = 2;
    cycles.max_edges = Some(12);
    compare(cycles);
    for n in 2..=12 {
        for max_degree in [None, Some(3)] {
            let mut trees = EnumerateOptions::new(n);
            trees.connected = true;
            trees.max_edges = Some(n - 1);
            trees.max_degree = max_degree;
            trees.canonical = n % 2 == 0;
            compare(trees);
        }
    }
}

#[test]
fn connected_edge_budgets_across_precheck_threshold() {
    for edges in [12, 13, 14, 15] {
        let mut options = EnumerateOptions::new(9);
        options.connected = true;
        options.min_edges = edges;
        options.max_edges = Some(edges);
        options.canonical = edges % 2 == 0;
        compare(options);
    }
}

#[test]
fn rank_fallback_under_tight_table_budget() {
    let mut options = EnumerateOptions::new(8);
    // Reserve exactly the original subset/orbit/start tables, leaving no room
    // for optional inverse tables. Compare complete output against the oracle.
    options.table_memory_limit = (1..options.order)
        .map(|m| (2 * (1usize << m) + m + 2) * size_of::<usize>())
        .sum();
    compare(options);
}

#[test]
fn symmetric_degree_bounds_through_complements() {
    // Requests whose degree interval is closed under d -> n - 1 - d are
    // generated partly as complements; check edge ranges on both sides of
    // half the possible edges, and ranges lying entirely on the dense side.
    for n in [8, 9] {
        let all = n * (n - 1) / 2;
        for low in 0..=3 {
            for (min_edges, max_edges) in
                [(0, all), (all / 2 - 1, all / 2 + 2), (all / 2 + 1, all - 3)]
            {
                let mut options = EnumerateOptions::new(n);
                options.min_degree = low;
                options.max_degree = Some(n - 1 - low);
                options.min_edges = min_edges;
                options.max_edges = Some(max_edges);
                options.canonical = low % 2 == 0;
                compare(options);
            }
        }
    }
}

#[test]
fn connected_requests_through_complements() {
    // Connected requests above half the possible edges are generated as
    // complements whose complement is connected; check both halves and
    // dense-only ranges, with and without degree bounds.
    for n in [8, 9] {
        let all = n * (n - 1) / 2;
        for (min_degree, max_degree) in [(0, None), (2, None), (1, Some(n - 2)), (2, Some(5))] {
            for (min_edges, max_edges) in
                [(0, all), (all / 2 - 1, all / 2 + 2), (all / 2 + 1, all - 2)]
            {
                let mut options = EnumerateOptions::new(n);
                options.connected = true;
                options.min_degree = min_degree;
                options.max_degree = max_degree;
                options.min_edges = min_edges;
                options.max_edges = Some(max_edges);
                options.canonical = min_degree % 2 == 0;
                compare(options);
            }
        }
    }
}

/// Forbidden-subgraph switches of the C original, reproduced by pruning hooks.
struct Forbid {
    triangles: bool,
    squares: bool,
    odd_cycles: bool,
    early: bool,
}
impl Forbid {
    fn rejects(&self, g: &[usize]) -> bool {
        let n = g.len();
        let bit = |v: usize| 1usize << (usize::BITS as usize - 1 - v);
        let last = g[n - 1];
        // The parent passed, so only subgraphs through the new vertex matter.
        (self.triangles && (0..n - 1).any(|i| last & bit(i) != 0 && g[i] & last != 0))
            || (self.squares && (0..n - 1).any(|i| (g[i] & last).count_ones() >= 2))
            || (self.odd_cycles && {
                let mut side = vec![2u8; n];
                let mut odd = false;
                for s in 0..n {
                    if side[s] != 2 {
                        continue;
                    }
                    side[s] = 0;
                    let mut stack = vec![s];
                    while let Some(u) = stack.pop() {
                        for v in 0..n {
                            if g[u] & bit(v) != 0 {
                                if side[v] == 2 {
                                    side[v] = 1 - side[u];
                                    stack.push(v);
                                } else if side[v] == side[u] {
                                    odd = true;
                                }
                            }
                        }
                    }
                }
                odd
            })
    }
}
impl EnumeratePrune for Forbid {
    fn preprune(&mut self, g: EnumeratedGraph<'_>, _: usize) -> bool {
        self.early && self.rejects(g.adjacency())
    }
    fn prune(&mut self, g: EnumeratedGraph<'_>, _: usize) -> bool {
        !self.early && self.rejects(g.adjacency())
    }
}

#[test]
fn pruning_hooks_reproduce_restricted_classes() {
    let classes = [
        ("-t", (true, false, false)),
        ("-f", (false, true, false)),
        ("-tf", (true, true, false)),
        ("-b", (false, false, true)),
    ];
    for (flag, (triangles, squares, odd_cycles)) in classes {
        for n in 1..=10 {
            for (connected, max_degree) in [(false, None), (true, None), (true, Some(4))] {
                let mut options = EnumerateOptions::new(n);
                options.connected = connected;
                options.max_degree = max_degree.map(|d: usize| d.min(n - 1));
                options.canonical = n % 2 == 0;
                let mut forbid = Forbid {
                    triangles,
                    squares,
                    odd_cycles,
                    early: n % 3 == 0,
                };
                compare_with(options, &[flag], Some(&mut forbid));
            }
        }
    }
    // Molecule-like requests, as surge issues them: connected, degree at most
    // four, a narrow edge window.
    for n in [11, 12] {
        let mut options = EnumerateOptions::new(n);
        options.connected = true;
        options.min_degree = 1;
        options.max_degree = Some(4);
        options.min_edges = n;
        options.max_edges = Some(n + 2);
        let mut forbid = Forbid {
            triangles: true,
            squares: true,
            odd_cycles: false,
            early: false,
        };
        compare_with(options, &["-tf"], Some(&mut forbid));
    }
}
