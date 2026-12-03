//! `GraphEnumerator::generate_pruned`: hook semantics and call order.
use canonaut::enumerate::{EnumerateOptions, EnumeratePrune, EnumeratedGraph, GraphEnumerator};
use std::{collections::BTreeSet, ops::ControlFlow};

fn bit(v: usize) -> usize {
    1usize << (usize::BITS as usize - 1 - v)
}
fn vertices(mut row: usize) -> impl Iterator<Item = usize> {
    std::iter::from_fn(move || {
        (row != 0).then(|| {
            let v = row.leading_zeros() as usize;
            row &= !bit(v);
            v
        })
    })
}
/// Triangles through the last vertex of the subgraph induced by `g`'s rows.
fn new_triangles(g: &[usize]) -> usize {
    let mask = !(usize::MAX >> g.len());
    let last = g[g.len() - 1] & mask;
    vertices(last)
        .map(|i| (g[i] & last).count_ones() as usize)
        .sum::<usize>()
        / 2
}
fn triangles(g: &[usize]) -> usize {
    (1..=g.len()).map(|n| new_triangles(&g[..n])).sum()
}
fn has_triangle(g: &[usize]) -> bool {
    triangles(g) > 0
}
fn has_four_cycle(g: &[usize]) -> bool {
    (0..g.len()).any(|u| (u + 1..g.len()).any(|v| (g[u] & g[v]).count_ones() >= 2))
}
fn is_bipartite(g: &[usize]) -> bool {
    let n = g.len();
    let mut side = vec![None; n];
    for start in 0..n {
        if side[start].is_some() {
            continue;
        }
        side[start] = Some(false);
        let mut stack = vec![start];
        while let Some(u) = stack.pop() {
            let s = side[u].unwrap();
            for v in vertices(g[u]) {
                match side[v] {
                    None => {
                        side[v] = Some(!s);
                        stack.push(v);
                    }
                    Some(t) if t == s => return false,
                    _ => {}
                }
            }
        }
    }
    true
}

fn canonical_set(
    options: &EnumerateOptions,
    pruner: Option<&mut dyn EnumeratePrune>,
    keep: impl Fn(&[usize]) -> bool,
) -> BTreeSet<Vec<usize>> {
    let mut options = options.clone();
    options.canonical = true;
    let mut set = BTreeSet::new();
    let mut generator = GraphEnumerator::new(options.clone()).unwrap();
    let visit = |g: EnumeratedGraph<'_>| {
        if keep(g.adjacency()) {
            assert!(set.insert(g.adjacency().to_vec()), "duplicate: {options:?}");
        }
        ControlFlow::Continue(())
    };
    let stats = match pruner {
        Some(pruner) => generator.generate_pruned(pruner, visit),
        None => generator.generate(visit),
    }
    .unwrap();
    assert!(stats.completed);
    set
}

/// Requests covering the plain, symmetric-complement, connected-pair, and
/// tree engines.
fn requests() -> Vec<EnumerateOptions> {
    let mut requests = Vec::new();
    for n in 1..=8 {
        for connected in [false, true] {
            let mut options = EnumerateOptions::new(n);
            options.connected = connected;
            requests.push(options);
        }
    }
    for n in [8, 9] {
        let all = n * (n - 1) / 2;
        for connected in [false, true] {
            for low in [1, 2] {
                let mut options = EnumerateOptions::new(n);
                options.connected = connected;
                options.min_degree = low;
                options.max_degree = Some(n - 1 - low);
                options.min_edges = all / 2 - 2;
                options.max_edges = Some(all - 3);
                requests.push(options);
            }
        }
    }
    for n in [9, 10, 11] {
        let mut options = EnumerateOptions::new(n);
        options.connected = true;
        options.max_degree = Some(4);
        options.max_edges = Some(n + 1);
        requests.push(options);
        let mut trees = EnumerateOptions::new(n);
        trees.connected = true;
        trees.max_edges = Some(n - 1);
        requests.push(trees);
    }
    requests
}

type Property = fn(&[usize]) -> bool;

#[derive(Clone, Copy)]
enum Stage {
    Pre,
    Post,
}
struct Reject {
    stage: Stage,
    bad: Property,
    calls: usize,
}
impl EnumeratePrune for Reject {
    fn preprune(&mut self, g: EnumeratedGraph<'_>, _: usize) -> bool {
        self.calls += 1;
        matches!(self.stage, Stage::Pre) && (self.bad)(g.adjacency())
    }
    fn prune(&mut self, g: EnumeratedGraph<'_>, _: usize) -> bool {
        self.calls += 1;
        matches!(self.stage, Stage::Post) && (self.bad)(g.adjacency())
    }
}

#[test]
fn accepting_hooks_change_nothing() {
    for options in requests() {
        let expected = canonical_set(&options, None, |_| true);
        let mut never = Reject {
            stage: Stage::Post,
            bad: |_| false,
            calls: 0,
        };
        assert_eq!(
            canonical_set(&options, Some(&mut never), |_| true),
            expected,
            "{options:?}"
        );
        assert!(options.order == 1 || expected.is_empty() || never.calls > 0);
        assert_eq!(canonical_set(&options, Some(&mut ()), |_| true), expected);
    }
}

#[test]
fn hereditary_rejection_equals_filtering() {
    let properties: [(&str, Property); 3] = [
        ("triangle", has_triangle),
        ("four-cycle", has_four_cycle),
        ("odd cycle", |g| !is_bipartite(g)),
    ];
    for options in requests() {
        for (name, bad) in properties {
            let expected = canonical_set(&options, None, |g| !bad(g));
            for stage in [Stage::Pre, Stage::Post] {
                let mut pruner = Reject {
                    stage,
                    bad,
                    calls: 0,
                };
                let actual = canonical_set(&options, Some(&mut pruner), |_| true);
                assert!(actual == expected, "{name}: {options:?}");
            }
        }
    }
}

/// Keeps per-order triangle counts derived only from the parent's call, like
/// surge, and checks each against a recount. A stale parent entry means the
/// documented call order was violated.
struct TriangleBudget {
    max: usize,
    stage: Stage,
    pre: [usize; 64],
    post: [usize; 64],
}
impl EnumeratePrune for TriangleBudget {
    fn preprune(&mut self, g: EnumeratedGraph<'_>, target: usize) -> bool {
        let (a, n) = (g.adjacency(), g.order());
        assert!((2..=target).contains(&n));
        self.pre[n] = if n == 2 { 0 } else { self.pre[n - 1] } + new_triangles(a);
        assert_eq!(self.pre[n], triangles(a), "stale preprune state");
        matches!(self.stage, Stage::Pre) && self.pre[n] > self.max
    }
    fn prune(&mut self, g: EnumeratedGraph<'_>, target: usize) -> bool {
        let (a, n) = (g.adjacency(), g.order());
        assert!((1..=target).contains(&n));
        self.post[n] = if n == 1 { 0 } else { self.post[n - 1] } + new_triangles(a);
        assert_eq!(self.post[n], triangles(a), "stale prune state");
        matches!(self.stage, Stage::Post) && self.post[n] > self.max
    }
}

#[test]
fn incremental_state_follows_call_order() {
    for options in requests() {
        for max in [0, 1, 3] {
            let expected = canonical_set(&options, None, |g| triangles(g) <= max);
            for stage in [Stage::Pre, Stage::Post] {
                let mut pruner = TriangleBudget {
                    max,
                    stage,
                    pre: [usize::MAX; 64],
                    post: [usize::MAX; 64],
                };
                let actual = canonical_set(&options, Some(&mut pruner), |_| true);
                assert!(actual == expected, "max {max}: {options:?}");
            }
        }
    }
}

#[test]
fn pruned_and_plain_runs_share_a_generator() {
    // Symmetric bounds: plain runs use complements, pruned runs do not.
    let mut options = EnumerateOptions::new(8);
    options.min_degree = 1;
    options.max_degree = Some(6);
    let mut generator = GraphEnumerator::new(options).unwrap();
    let all = generator.count().unwrap();
    let mut free = Reject {
        stage: Stage::Post,
        bad: has_triangle,
        calls: 0,
    };
    let pruned = generator
        .generate_pruned(&mut free, |_| ControlFlow::Continue(()))
        .unwrap();
    assert_eq!(generator.count().unwrap(), all);
    let again = generator
        .generate_pruned(&mut free, |_| ControlFlow::Continue(()))
        .unwrap();
    assert_eq!(pruned, again);
    assert!(pruned.graphs < all.graphs);
    let mut stops = 0;
    let stopped = generator
        .generate_pruned((), |_| {
            stops += 1;
            if stops == 5 {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        })
        .unwrap();
    assert_eq!(stopped.graphs, 5);
    assert!(!stopped.completed);
}

#[test]
fn order_one_bypasses_hooks_like_the_c_original() {
    let mut always = Reject {
        stage: Stage::Post,
        bad: |_| true,
        calls: 0,
    };
    let stats = GraphEnumerator::new(EnumerateOptions::new(1))
        .unwrap()
        .generate_pruned(&mut always, |_| ControlFlow::Continue(()))
        .unwrap();
    assert_eq!((stats.graphs, always.calls), (1, 0));
    // From order 2 on, rejecting the root rejects everything.
    let stats = GraphEnumerator::new(EnumerateOptions::new(2))
        .unwrap()
        .generate_pruned(&mut always, |_| ControlFlow::Continue(()))
        .unwrap();
    assert_eq!(stats.graphs, 0);
}
