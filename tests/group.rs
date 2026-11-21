use canonaut::{
    generators::{
        generate_cfi_graph, generate_complete_graph, generate_cycle_graph, generate_paley_graph,
        generate_random_graph, generate_star_graph,
    },
    enumerate::{GraphEnumerator, EnumerateOptions},
    group::PermutationGroup,
    structs::{CanonautManager, DenseGraph},
    utilities::words_needed,
};
use std::{collections::BTreeSet, ops::ControlFlow};

fn factorial(n: u128) -> u128 {
    (1..=n).product()
}
fn cycle(n: usize) -> Vec<u32> {
    (0..n as u32).map(|x| (x + 1) % n as u32).collect()
}
fn transposition(n: usize, a: usize, b: usize) -> Vec<u32> {
    let mut p: Vec<u32> = (0..n as u32).collect();
    p.swap(a, b);
    p
}
fn compose(a: &[u32], b: &[u32]) -> Vec<u32> {
    a.iter().map(|&x| b[x as usize]).collect()
}
/// Every permutation of 0..n, by Heap's algorithm.
fn all_permutations(n: usize) -> Vec<Vec<u32>> {
    let mut p: Vec<u32> = (0..n as u32).collect();
    let mut out = vec![p.clone()];
    let mut c = vec![0; n];
    let mut i = 1;
    while i < n {
        if c[i] < i {
            if i % 2 == 0 {
                p.swap(0, i);
            } else {
                p.swap(c[i], i);
            }
            out.push(p.clone());
            c[i] += 1;
            i = 1;
        } else {
            c[i] = 0;
            i += 1;
        }
    }
    out
}
fn check_listing(group: &PermutationGroup) -> BTreeSet<Vec<u32>> {
    let elements = group.elements();
    let n = group.degree();
    assert_eq!(elements.len() as u128, group.order().unwrap());
    assert_eq!(
        elements[0],
        (0..n as u32).collect::<Vec<_>>(),
        "identity first"
    );
    let set: BTreeSet<_> = elements.iter().cloned().collect();
    assert_eq!(set.len(), elements.len(), "elements repeat");
    for e in &elements {
        assert!(group.contains(e));
    }
    for g in group.generators() {
        assert!(set.contains(g));
        for e in elements.iter().take(50) {
            assert!(set.contains(&compose(e, g)), "not closed");
        }
    }
    set
}

#[test]
fn symmetric_alternating_and_dihedral_groups() {
    for n in 1..=7 {
        let sym =
            PermutationGroup::from_generators(n, &[cycle(n), transposition(n, 0, 1.min(n - 1))]);
        assert_eq!(sym.order(), Some(factorial(n as u128)), "S_{n}");
        check_listing(&sym);
        if n >= 3 {
            let three_cycles: Vec<_> = (2..n)
                .map(|k| {
                    let mut p: Vec<u32> = (0..n as u32).collect();
                    (p[0], p[1], p[k]) = (1, k as u32, 0);
                    p
                })
                .collect();
            let alt = PermutationGroup::from_generators(n, &three_cycles);
            assert_eq!(alt.order(), Some(factorial(n as u128) / 2), "A_{n}");
            check_listing(&alt);
            assert!(!alt.contains(&transposition(n, 0, 1)));
            let mut reflection: Vec<u32> =
                (0..n as u32).map(|x| (n as u32 - x) % n as u32).collect();
            let dihedral = PermutationGroup::from_generators(n, &[cycle(n), reflection.clone()]);
            assert_eq!(dihedral.order(), Some(2 * n as u128));
            check_listing(&dihedral);
            // D_3 is S_3; from n = 4 on, a transposed reflection is no symmetry.
            reflection.swap(0, 1);
            assert_eq!(dihedral.contains(&reflection), n == 3, "{n}-gon");
        }
    }
    let trivial = PermutationGroup::from_generators(5, &[(0..5).collect()]);
    assert!(trivial.is_trivial());
    assert_eq!(trivial.order(), Some(1));
    assert_eq!(trivial.elements(), vec![(0..5).collect::<Vec<u32>>()]);
    assert_eq!(
        PermutationGroup::from_generators(0, &[]).elements(),
        vec![Vec::<u32>::new()]
    );
    // Large groups report an order without listing.
    let big = PermutationGroup::from_generators(30, &[cycle(30), transposition(30, 0, 1)]);
    assert_eq!(big.order(), Some(factorial(30)));
    let mut seen = 0;
    let stopped = big.for_each_element(|_| {
        seen += 1;
        if seen == 1000 {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    });
    assert!(stopped.is_break());
    assert_eq!(seen, 1000);
    assert_eq!(
        PermutationGroup::from_generators(40, &[cycle(40), transposition(40, 0, 1)]).order(),
        None
    );
}

/// Brute force over all n! permutations for every graph of order up to 6,
/// uncoloured and with two colourings each.
#[test]
fn automorphism_groups_match_brute_force() {
    for n in 1..=6 {
        let permutations = all_permutations(n);
        let mut manager = CanonautManager::new(n);
        let mut graphs = Vec::new();
        GraphEnumerator::new(EnumerateOptions::new(n))
            .unwrap()
            .generate(|g| {
                graphs.push(g.adjacency().to_vec());
                ControlFlow::Continue(())
            })
            .unwrap();
        for (index, adjacency) in graphs.iter().enumerate() {
            let edge =
                |u: usize, v: usize| adjacency[u] & (1usize << (usize::BITS as usize - 1 - v)) != 0;
            for coloring in 0..3 {
                let colors: Vec<u32> = (0..n)
                    .map(|v| match coloring {
                        0 => 0,
                        1 => (v % 2) as u32,
                        _ => ((v * 7 + index) % 3) as u32,
                    })
                    .collect();
                let group =
                    manager.automorphism_group(adjacency, (coloring > 0).then_some(&colors[..]));
                let expected: BTreeSet<Vec<u32>> = permutations
                    .iter()
                    .filter(|p| {
                        (0..n).all(|v| colors[p[v] as usize] == colors[v])
                            && (0..n).all(|u| {
                                (0..n).all(|v| edge(u, v) == edge(p[u] as usize, p[v] as usize))
                            })
                    })
                    .cloned()
                    .collect();
                assert_eq!(
                    check_listing(&group),
                    expected,
                    "n {n} graph {index} coloring {coloring}"
                );
            }
        }
    }
}

fn nauty_order(manager: &CanonautManager) -> f64 {
    let stats = manager.statistics();
    stats.group_size1 * 10f64.powi(stats.group_size2 as i32)
}

#[test]
fn orders_match_nauty_on_structured_graphs() {
    let cases: Vec<(&str, usize, Vec<usize>)> = vec![
        ("C12", 12, generate_cycle_graph(12)),
        ("K9", 9, generate_complete_graph(9)),
        ("star 10", 11, generate_star_graph(11)),
        ("Paley 13", 13, generate_paley_graph(13)),
        ("Paley 29", 29, generate_paley_graph(29)),
        ("CFI 6", 0, generate_cfi_graph(6, false)),
        ("random 40", 40, generate_random_graph(40, 0.1, 7)),
    ];
    for (name, n, adjacency) in cases {
        let n = if n == 0 {
            // CFI order follows from the flattened length.
            (1..=4096)
                .find(|&n| n * words_needed(n) == adjacency.len())
                .unwrap()
        } else {
            n
        };
        let mut manager = CanonautManager::new(n);
        let group = manager.automorphism_group(&adjacency, None);
        let order = group.order().unwrap() as f64;
        let reference = nauty_order(&manager);
        assert!(
            (order - reference).abs() <= 1e-9 * reference,
            "{name}: {order} vs {reference}"
        );
        // Coloured: fix vertex 0 alone in its own cell.
        let mut colors = vec![1u32; n];
        colors[0] = 0;
        let stabilizer = manager.automorphism_group(&adjacency, Some(&colors));
        let reference = nauty_order(&manager);
        assert_eq!(
            stabilizer.order().unwrap() as f64,
            reference,
            "{name} stabilizer"
        );
    }
    // DenseGraph path with an attached colouring.
    let mut graph = DenseGraph::new(6);
    for v in 0..6 {
        graph.add_edge(v, (v + 1) % 6);
    }
    let mut manager = CanonautManager::new(6);
    assert_eq!(
        manager.automorphism_group_of_graph(&graph).order(),
        Some(12)
    );
    graph.set_colors(vec![0, 1, 0, 1, 0, 1]);
    assert_eq!(manager.automorphism_group_of_graph(&graph).order(), Some(6));
}
