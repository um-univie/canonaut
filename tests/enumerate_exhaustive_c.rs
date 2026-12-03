//! Exhaustive differential tests of graph enumeration against the C original
//! of this port, nauty 2.8.9's `geng`.
//!
//! Requires the C oracle setup of `enumerate_c_reference`
//! (`C_ENUMERATION_REFERENCE` pointing at the C original's executable) and the
//! `c-nauty-bench` feature.
//!
//! For each connectivity flag and degree interval, C generates every edge count
//! once (with canonical labels, `-l`); its graphs are grouped by edge count.
//! The expected output of any edge interval is the union of those groups, so
//! every edge interval can be checked against one C run. Each Rust request is
//! checked for:
//!
//! - the exact multiset of isomorphism classes (no missing, extra or
//!   duplicate classes), compared by canonical form;
//! - the per-edge-count histogram and total in `EnumerationStats`;
//! - validity of every emitted graph: order, simple and symmetric adjacency,
//!   edge count and degrees within bounds, connectivity when requested;
//! - both output modes: canonical labels (`canonical = true`) must equal C's
//!   `-l` output exactly; construction labels are canonicalized independently.
//!
//! By default this checks every request through order 7, every degree
//! interval at order 8 (exact edge counts, prefixes, suffixes and windows
//! around half the edges), minimal table budgets, and early-stop prefixes
//! (about 40 s in release). Orders 9 and 10 and larger families are
//! `#[ignore]`d (about two minutes and 1 GiB); run them with
//! `cargo test --release --features c-nauty-bench --test enumerate_exhaustive_c -- --include-ignored`.
#![cfg(feature = "c-nauty-bench")]
use canonaut::{
    enumerate::{EnumerateError, EnumerateOptions, EnumerationStats, GraphEnumerator, MAX_ORDER},
    graph6::parse_graph6,
    structs::{CanonautManager, DenseGraph},
};
use std::{ops::ControlFlow, process::Command};

/// A canonical graph representation that sorts and compares exactly.
trait Key: Ord + Clone {
    fn from_rows(rows: &[usize]) -> Self;
}
/// Upper triangle packed into 120 bits: compact for orders up to 16.
impl Key for u128 {
    fn from_rows(rows: &[usize]) -> Self {
        let n = rows.len();
        assert!(n <= 16);
        let mut key = 0u128;
        for (i, &row) in rows.iter().enumerate() {
            for j in i + 1..n {
                key = key << 1 | u128::from(row & bit(j) != 0);
            }
        }
        // Distinguish orders sharing a triangle length (only 0 and 1).
        key << 4 | n as u128
    }
}
/// Rows themselves, for any order.
impl Key for Vec<usize> {
    fn from_rows(rows: &[usize]) -> Self {
        rows.to_vec()
    }
}

fn bit(v: usize) -> usize {
    1usize << (MAX_ORDER - 1 - v)
}
fn all_edges(n: usize) -> usize {
    n * (n - 1) / 2
}
fn edge_count(rows: &[usize]) -> usize {
    rows.iter().map(|r| r.count_ones() as usize).sum::<usize>() / 2
}

/// C output for one connectivity flag and degree interval, by edge count.
/// `None` when C rejects the arguments (mathematically impossible bounds).
struct Oracle<K> {
    n: usize,
    by_edges: Option<Vec<Vec<K>>>,
}
fn oracle<K: Key>(
    n: usize,
    connected: bool,
    min_degree: usize,
    max_degree: Option<usize>,
) -> Oracle<K> {
    oracle_range(n, connected, min_degree, max_degree, (0, all_edges(n)))
}
/// As `oracle`, but C generates only the edge counts in `edges`; requests
/// checked against it must lie within that range.
fn oracle_range<K: Key>(
    n: usize,
    connected: bool,
    min_degree: usize,
    max_degree: Option<usize>,
    edges: (usize, usize),
) -> Oracle<K> {
    let executable = std::env::var_os("C_ENUMERATION_REFERENCE")
        .expect("set C_ENUMERATION_REFERENCE to the nauty 2.8.9 geng executable");
    let mut command = Command::new(executable);
    command.arg("-lq");
    if connected {
        command.arg("-c");
    }
    command.arg(format!("-d{min_degree}"));
    if let Some(max) = max_degree {
        command.arg(format!("-D{max}"));
    }
    command
        .arg(n.to_string())
        .arg(format!("{}:{}", edges.0, edges.1));
    let output = command.output().unwrap();
    if !output.status.success() {
        let message = String::from_utf8_lossy(&output.stderr);
        assert!(
            message.contains(">E"),
            "unexpected failure of the C original for n={n} c={connected} d={min_degree} D={max_degree:?}: {message}"
        );
        return Oracle { n, by_edges: None };
    }
    let mut by_edges = vec![Vec::new(); all_edges(n) + 1];
    for line in output
        .stdout
        .split(|&b| b == b'\n')
        .filter(|l| !l.is_empty())
    {
        let graph = parse_graph6(line).unwrap();
        assert_eq!(graph.number_of_vertices(), n);
        let rows = &graph.adjacency[..n];
        by_edges[edge_count(rows)].push(K::from_rows(rows));
    }
    for bucket in &mut by_edges {
        bucket.sort();
    }
    Oracle {
        n,
        by_edges: Some(by_edges),
    }
}

/// Generate `options` and return sorted canonical keys, checking validity of
/// every graph against the requested constraints.
fn rust_keys<K: Key>(
    generator: &mut GraphEnumerator,
    options: &EnumerateOptions,
    manager: &mut CanonautManager,
) -> (Vec<K>, EnumerationStats) {
    let n = options.order;
    let mut keys = Vec::new();
    let mut dense = DenseGraph::new(n);
    let stats = generator
        .generate(|graph| {
            let rows = graph.adjacency();
            assert_eq!(rows.len(), n);
            let live = if n == MAX_ORDER {
                usize::MAX
            } else {
                !(usize::MAX >> n)
            };
            for (u, &row) in rows.iter().enumerate() {
                assert_eq!(row & !live, 0, "bits beyond the order");
                assert_eq!(row & bit(u), 0, "loop at {u}");
                for (v, &other) in rows.iter().enumerate() {
                    assert_eq!(row & bit(v) != 0, other & bit(u) != 0, "asymmetric");
                }
                let degree = row.count_ones() as usize;
                assert!(degree >= options.min_degree, "{options:?}: degree {degree}");
                assert!(
                    options.max_degree.is_none_or(|max| degree <= max),
                    "{options:?}"
                );
            }
            let edges = edge_count(rows);
            assert!(edges >= options.min_edges, "{options:?}: {edges} edges");
            assert!(
                options.max_edges.is_none_or(|max| edges <= max),
                "{options:?}"
            );
            if options.connected {
                let mut seen = bit(0);
                let mut frontier = seen;
                while frontier != 0 {
                    let v = frontier.leading_zeros() as usize;
                    frontier &= !bit(v);
                    let next = rows[v] & !seen;
                    seen |= next;
                    frontier |= next;
                }
                assert_eq!(seen.count_ones() as usize, n, "{options:?}: disconnected");
            }
            if options.canonical {
                keys.push(K::from_rows(rows));
            } else {
                dense.adjacency[..n].copy_from_slice(rows);
                manager.canonize_graph(&dense);
                keys.push(K::from_rows(&manager.canonical_graph[..n]));
            }
            ControlFlow::Continue(())
        })
        .unwrap();
    assert!(stats.completed);
    keys.sort();
    (keys, stats)
}

/// Check one request against the oracle. Returns false if `GraphEnumerator::new`
/// rejected it as reversed bounds (which C cannot express either).
fn check<K: Key + std::fmt::Debug>(
    oracle: &Oracle<K>,
    options: &EnumerateOptions,
    manager: &mut CanonautManager,
) -> bool {
    let n = oracle.n;
    let mut generator = match GraphEnumerator::new(options.clone()) {
        Ok(generator) => generator,
        Err(EnumerateError::InvalidBounds) => {
            assert!(
                options.max_edges.is_some_and(|m| m < options.min_edges)
                    || options.max_degree.is_some_and(|m| m < options.min_degree)
            );
            return false;
        }
        Err(error) => panic!("{options:?}: {error}"),
    };
    let (actual, stats) = rust_keys::<K>(&mut generator, options, manager);
    let hi = options.max_edges.unwrap_or(all_edges(n)).min(all_edges(n));
    let Some(by_edges) = &oracle.by_edges else {
        assert_eq!(stats.graphs, 0, "{options:?}: C rejects these bounds");
        return true;
    };
    let mut expected: Vec<K> = (options.min_edges..=hi)
        .filter_map(|e| by_edges.get(e))
        .flatten()
        .cloned()
        .collect();
    expected.sort();
    if actual != expected {
        let missing = expected
            .iter()
            .filter(|k| actual.binary_search(k).is_err())
            .count();
        let mut duplicates = actual.clone();
        duplicates.dedup();
        panic!(
            "{options:?}: {} graphs, expected {}; {missing} classes missing, {} duplicates",
            actual.len(),
            expected.len(),
            actual.len() - duplicates.len()
        );
    }
    assert_eq!(stats.graphs as usize, expected.len(), "{options:?}");
    for (e, &count) in stats.by_edges.iter().enumerate() {
        let wanted = if (options.min_edges..=hi).contains(&e) {
            by_edges[e].len() as u64
        } else {
            0
        };
        assert_eq!(count, wanted, "{options:?}: histogram at {e} edges");
    }
    // Reuse must reproduce the same output.
    let (again, again_stats) = rust_keys::<K>(&mut generator, options, manager);
    assert_eq!(again, actual, "{options:?}: reuse");
    assert_eq!(again_stats, stats);
    true
}

/// Degree intervals to sweep: every min_degree up to n (n itself is
/// impossible), with no upper bound and every upper bound from min to n - 1.
fn degree_pairs(n: usize) -> Vec<(usize, Option<usize>)> {
    let mut pairs = Vec::new();
    for low in 0..=n {
        pairs.push((low, None));
        pairs.extend((low..n).map(|high| (low, Some(high))));
    }
    pairs
}

fn options(
    n: usize,
    connected: bool,
    (min_degree, max_degree): (usize, Option<usize>),
    (min_edges, max_edges): (usize, Option<usize>),
    canonical: bool,
) -> EnumerateOptions {
    let mut options = EnumerateOptions::new(n);
    options.connected = connected;
    options.min_degree = min_degree;
    options.max_degree = max_degree;
    options.min_edges = min_edges;
    options.max_edges = max_edges;
    options.canonical = canonical;
    options
}

#[test]
fn every_request_through_order_seven() {
    let mut requests = 0;
    for n in 1..=7 {
        let mut manager = CanonautManager::new(n).with_canonization();
        let e = all_edges(n);
        for connected in [false, true] {
            for degrees in degree_pairs(n) {
                let oracle = oracle::<u128>(n, connected, degrees.0, degrees.1);
                // Every edge interval, including an unbounded maximum and a
                // minimum beyond the possible edge count.
                for lo in 0..=e + 1 {
                    for hi in (lo..=e).map(Some).chain([None]) {
                        let canonical = (lo + hi.unwrap_or(0)) % 2 == 0;
                        let request = options(n, connected, degrees, (lo, hi), canonical);
                        requests += usize::from(check(&oracle, &request, &mut manager));
                    }
                }
            }
        }
    }
    assert!(requests > 20_000, "{requests}");
}

#[test]
fn every_degree_interval_at_order_eight() {
    let n = 8;
    let e = all_edges(n);
    let half = e / 2;
    let mut manager = CanonautManager::new(n).with_canonization();
    // Each exact edge count, every prefix and suffix, and windows around half.
    let mut ranges: Vec<(usize, Option<usize>)> = (0..=e).map(|k| (k, Some(k))).collect();
    ranges.extend((0..=e).map(|k| (0, Some(k))));
    ranges.extend((0..=e).map(|k| (k, None)));
    for lo in half - 3..=half + 1 {
        ranges.extend((lo..=half + 4).map(|hi| (lo, Some(hi))));
    }
    for connected in [false, true] {
        for degrees in degree_pairs(n) {
            let oracle = oracle::<u128>(n, connected, degrees.0, degrees.1);
            for (i, &range) in ranges.iter().enumerate() {
                check(
                    &oracle,
                    &options(n, connected, degrees, range, i % 2 == 0),
                    &mut manager,
                );
            }
        }
    }
}

#[test]
#[ignore = "heavy: orders 9 and 10"]
fn orders_nine_and_ten() {
    // Order 9: selected degree intervals, every exact edge count.
    let n = 9;
    let e = all_edges(n);
    let mut manager = CanonautManager::new(n).with_canonization();
    for connected in [false, true] {
        for degrees in [
            (0, None),
            (1, None),
            (2, Some(6)),
            (3, None),
            (0, Some(4)),
            (4, Some(4)),
        ] {
            let oracle = oracle::<u128>(n, connected, degrees.0, degrees.1);
            check(
                &oracle,
                &options(n, connected, degrees, (0, None), true),
                &mut manager,
            );
            check(
                &oracle,
                &options(n, connected, degrees, (0, None), false),
                &mut manager,
            );
            for k in 0..=e {
                check(
                    &oracle,
                    &options(n, connected, degrees, (k, Some(k)), k % 2 == 0),
                    &mut manager,
                );
            }
            for (lo, hi) in [(0, 17), (17, 19), (18, 36), (10, 30)] {
                check(
                    &oracle,
                    &options(n, connected, degrees, (lo, Some(hi)), true),
                    &mut manager,
                );
            }
        }
    }
    // Order 10: every graph, connected graphs, and two degree-bounded families.
    let n = 10;
    let mut manager = CanonautManager::new(n).with_canonization();
    for (connected, degrees, ranges) in [
        (false, (0, None), vec![(0, None), (20, Some(25))]),
        (true, (0, None), vec![(0, None), (25, None)]),
        (false, (2, Some(7)), vec![(0, None)]),
        (true, (1, Some(4)), vec![(0, None)]),
    ] {
        let oracle = oracle::<u128>(n, connected, degrees.0, degrees.1);
        for range in ranges {
            check(
                &oracle,
                &options(n, connected, degrees, range, true),
                &mut manager,
            );
        }
    }
}

/// Compare one family, asking C for the requested edge range only: full
/// ranges at these orders are far too large.
fn family<K: Key + std::fmt::Debug>(
    n: usize,
    connected: bool,
    degrees: (usize, Option<usize>),
    range: (usize, Option<usize>),
) {
    let mut manager = CanonautManager::new(n).with_canonization();
    let hi = range.1.unwrap_or(all_edges(n)).min(all_edges(n));
    let oracle = oracle_range::<K>(n, connected, degrees.0, degrees.1, (range.0, hi));
    for canonical in [true, false] {
        check(
            &oracle,
            &options(n, connected, degrees, range, canonical),
            &mut manager,
        );
    }
}

#[test]
#[ignore = "heavy: sparse and regular families at larger orders"]
fn larger_orders_and_families() {
    let run = |n: usize,
               connected: bool,
               degrees: (usize, Option<usize>),
               range: (usize, Option<usize>)| {
        if n <= 16 {
            family::<u128>(n, connected, degrees, range);
        } else {
            family::<Vec<usize>>(n, connected, degrees, range);
        }
    };
    // Regular graphs, including complements of each other.
    for (n, d) in [
        (10, 3),
        (10, 6),
        (12, 3),
        (12, 8),
        (14, 3),
        (14, 10),
        (11, 4),
        (11, 6),
        (9, 4),
        (8, 5),
    ] {
        run(n, false, (d, Some(d)), (0, None));
        run(n, true, (d, Some(d)), (0, None));
    }
    // Low maximum degree, trees, forests and matchings.
    for n in [12, 16, 20] {
        run(n, false, (0, Some(2)), (0, None));
    }
    for n in [11, 13] {
        run(n, false, (0, Some(3)), (0, None));
        run(n, true, (1, Some(3)), (0, None));
    }
    for n in 2..=16 {
        run(n, true, (0, None), (n - 1, Some(n - 1)));
    }
    run(14, true, (0, Some(3)), (13, Some(13)));
    run(12, false, (0, None), (0, Some(8)));
    for n in [16, 24, 32] {
        run(n, false, (1, None), (0, Some(n / 2)));
    }
    // Dense requests near the complement threshold.
    run(11, false, (0, None), (45, None));
    run(11, true, (0, None), (44, None));
    run(10, false, (3, Some(6)), (21, Some(24)));
}

#[test]
fn minimal_table_budgets() {
    // The smallest accepted budget forces every optional table off and, for
    // connected requests, may force the single-engine fallback. Midway budgets
    // mix inverse lookup with rank fallback. Outputs must not change.
    for (n, connected, degrees) in [
        (8, false, (0, None)),
        (8, true, (0, None)),
        (9, true, (2, Some(6))),
        (9, false, (0, Some(4))),
        (8, true, (1, Some(3))),
    ] {
        let mut manager = CanonautManager::new(n).with_canonization();
        let oracle = oracle::<u128>(n, connected, degrees.0, degrees.1);
        let base = options(n, connected, degrees, (0, None), true);
        let (mut low, mut high) = (0usize, 1usize << 30);
        while low < high {
            let mid = low + (high - low) / 2;
            let mut probe = base.clone();
            probe.table_memory_limit = mid;
            match GraphEnumerator::new(probe) {
                Ok(_) => high = mid,
                Err(EnumerateError::TableMemoryLimit) => low = mid + 1,
                Err(error) => panic!("{error}"),
            }
        }
        for limit in [low, low + 64, low + 4096, low + 40_000, low * 2] {
            for (lo, hi) in [
                (0, None),
                (all_edges(n) / 2 - 2, Some(all_edges(n) / 2 + 3)),
            ] {
                let mut request = options(n, connected, degrees, (lo, hi), lo % 2 == 0);
                request.table_memory_limit = limit;
                check(&oracle, &request, &mut manager);
            }
        }
    }
}

#[test]
fn early_stop_yields_a_prefix() {
    // Construction-label output is deterministic: stopping after k graphs
    // must yield exactly the first k graphs of a complete run, for every path
    // (general, complement, connected pair, forest).
    for (n, connected, degrees, range) in [
        (7, false, (0, None), (0, None)),
        (7, false, (0, None), (12, None)),
        (7, true, (0, None), (0, None)),
        (7, true, (1, Some(4)), (12, Some(18))),
        (9, true, (0, None), (8, Some(8))),
        (8, false, (3, Some(4)), (0, None)),
    ] {
        let request = options(n, connected, degrees, range, false);
        let mut generator = GraphEnumerator::new(request).unwrap();
        let mut full = Vec::new();
        generator
            .generate(|g| {
                full.push(g.adjacency().to_vec());
                ControlFlow::Continue(())
            })
            .unwrap();
        for k in [
            1,
            2,
            full.len() / 2,
            full.len().saturating_sub(1),
            full.len(),
        ] {
            if k == 0 {
                continue;
            }
            let mut prefix = Vec::new();
            let stats = generator
                .generate(|g| {
                    prefix.push(g.adjacency().to_vec());
                    if prefix.len() == k {
                        ControlFlow::Break(())
                    } else {
                        ControlFlow::Continue(())
                    }
                })
                .unwrap();
            assert_eq!(prefix, full[..k], "n={n} c={connected} k={k}");
            assert_eq!(stats.graphs as usize, k);
            assert!(!stats.completed);
        }
    }
}
