//! Checks the edge-coloured canonizer against brute force over all vertex
//! permutations of small graphs.
use canonaut::edge_colored::{EdgeColoredCanonizer, EdgeColoredGraph};

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, bound: usize) -> usize {
        (self.next() % bound as u64) as usize
    }
}

fn permutations(n: usize) -> Vec<Vec<usize>> {
    if n == 0 {
        return vec![vec![]];
    }
    let mut all = Vec::new();
    for smaller in permutations(n - 1) {
        for slot in 0..n {
            let mut p = smaller.clone();
            p.insert(slot, n - 1);
            all.push(p);
        }
    }
    all
}

fn relabel(graph: &EdgeColoredGraph, p: &[usize]) -> EdgeColoredGraph {
    let n = graph.number_of_vertices();
    let mut image = if graph.is_directed() {
        EdgeColoredGraph::new_directed(n)
    } else {
        EdgeColoredGraph::new(n)
    };
    for (u, v, color) in graph.edges() {
        image.add_edge(p[u], p[v], color);
    }
    if let Some(colors) = graph.vertex_colors() {
        let mut moved = vec![0; n];
        for v in 0..n {
            moved[p[v]] = colors[v];
        }
        image.set_vertex_colors(moved);
    }
    image
}

fn brute_isomorphic(a: &EdgeColoredGraph, b: &EdgeColoredGraph, all: &[Vec<usize>]) -> bool {
    a.number_of_vertices() == b.number_of_vertices()
        && a.is_directed() == b.is_directed()
        && all.iter().any(|p| relabel(a, p) == *b)
}

fn random_graph(rng: &mut Rng, n: usize, directed: bool) -> EdgeColoredGraph {
    let palette = [1u32, 2, 5, 9, 1000];
    let colors = 1 + rng.below(palette.len());
    let mut graph = if directed {
        EdgeColoredGraph::new_directed(n)
    } else {
        EdgeColoredGraph::new(n)
    };
    for u in 0..n {
        for v in 0..n {
            if (directed || u <= v) && rng.below(3) == 0 && (u != v || rng.below(3) == 0) {
                graph.add_edge(u, v, palette[rng.below(colors)]);
            }
        }
    }
    if rng.below(3) == 0 {
        graph.set_vertex_colors((0..n).map(|_| [0, 7][rng.below(2)]).collect());
    }
    graph
}

#[test]
fn canonical_forms_and_groups_match_brute_force() {
    let mut rng = Rng(0x2545_f491_4f6c_dd1d);
    let mut canonizer = EdgeColoredCanonizer::new();
    for n in 0..=6 {
        let all = permutations(n);
        for round in 0..if n <= 4 { 120 } else { 40 } {
            let directed = round % 2 == 1;
            let graph = random_graph(&mut rng, n, directed);

            // The group order is the number of colour-preserving permutations.
            let automorphisms = all.iter().filter(|p| relabel(&graph, p) == graph).count();
            let group = canonizer.automorphism_group(&graph);
            assert_eq!(group.order(), Some(automorphisms as u128), "{graph:?}");
            for generator in group.generators() {
                let p: Vec<usize> = generator.iter().map(|&v| v as usize).collect();
                assert_eq!(relabel(&graph, &p), graph);
            }

            // The form is the graph relabeled by the labeling, and every
            // relabeling of the graph has the same form.
            let canonical = canonizer.canonize(&graph);
            let mut new_index = vec![0; n];
            for (position, &vertex) in canonical.labeling.iter().enumerate() {
                new_index[vertex as usize] = position;
            }
            assert_eq!(relabel(&graph, &new_index), canonical.form);
            let p = &all[rng.below(all.len())];
            let image = relabel(&graph, p);
            assert_eq!(canonizer.canonical_form(&image), canonical.form);

            // A random second graph: equal forms exactly when isomorphic.
            let other = random_graph(&mut rng, n, directed);
            assert_eq!(
                canonizer.is_isomorphic(&graph, &other),
                brute_isomorphic(&graph, &other, &all),
                "{graph:?} {other:?}"
            );
        }
    }
}

#[test]
fn colours_are_compared_by_value() {
    let mut canonizer = EdgeColoredCanonizer::new();
    let path = |a: u32, b: u32| {
        let mut graph = EdgeColoredGraph::new(3);
        graph.add_edge(0, 1, a);
        graph.add_edge(1, 2, b);
        graph
    };
    // Same pattern of colours, different values: not isomorphic.
    assert!(!canonizer.is_isomorphic(&path(1, 2), &path(1, 3)));
    assert!(canonizer.is_isomorphic(&path(1, 2), &path(2, 1)));
    let mut colored = path(1, 1);
    colored.set_vertex_colors(vec![5, 0, 0]);
    let mut other = path(1, 1);
    other.set_vertex_colors(vec![6, 0, 0]);
    assert!(!canonizer.is_isomorphic(&colored, &other));
}

#[test]
fn multigraphs_use_multiplicities() {
    let mut canonizer = EdgeColoredCanonizer::new();
    // A triangle with one doubled edge, given in two vertex orders.
    let first = EdgeColoredGraph::from_multigraph_edges(3, &[(0, 1), (1, 0), (1, 2), (2, 0)]);
    let second = EdgeColoredGraph::from_multigraph_edges(3, &[(2, 0), (1, 2), (0, 2), (0, 1)]);
    assert!(canonizer.is_isomorphic(&first, &second));
    assert_eq!(canonizer.automorphism_group(&first).order(), Some(2));
    let simple = EdgeColoredGraph::from_multigraph_edges(3, &[(0, 1), (1, 2), (2, 0)]);
    assert_eq!(canonizer.automorphism_group(&simple).order(), Some(6));
}

#[test]
fn many_colours_and_large_graphs() {
    // 1000 distinct colours need 10 layers; a cycle on 500 vertices with
    // colours 0, 1, 0, 1, ... has the dihedral group of order 500.
    let mut canonizer = EdgeColoredCanonizer::new();
    let mut cycle = EdgeColoredGraph::new(500);
    for v in 0..500 {
        cycle.add_edge(v, (v + 1) % 500, (v % 2) as u32);
    }
    assert_eq!(canonizer.automorphism_group(&cycle).order(), Some(500));
    let mut rainbow = EdgeColoredGraph::new(1001);
    for v in 0..1000 {
        rainbow.add_edge(v, v + 1, v as u32 * 7);
    }
    assert_eq!(canonizer.automorphism_group(&rainbow).order(), Some(1));
    let mut reversed = EdgeColoredGraph::new(1001);
    for v in 0..1000 {
        reversed.add_edge(1000 - v, 999 - v, v as u32 * 7);
    }
    assert!(canonizer.is_isomorphic(&rainbow, &reversed));
}
