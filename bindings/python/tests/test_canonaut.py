"""
Tests for the ergonomic canonaut Python API.

Run directly (no pytest required):
    .venv-testdata/bin/python3 -m unittest bindings/python/tests/test_canonaut.py -v
or, if pytest is installed:
    pytest bindings/python/tests/
"""

import unittest
import itertools

import canonaut


class TestCanonize(unittest.TestCase):
    def test_arbitrary_string_labels(self):
        r = canonaut.canonize([("a", "b"), ("b", "c"), ("c", "d"), ("d", "a")])
        self.assertEqual(r.num_orbits, 1)
        self.assertEqual(r.group_size1, 8.0)
        self.assertEqual(set(r.labeling), {"a", "b", "c", "d"})

    def test_uncolored_p4_has_two_orbits(self):
        r = canonaut.canonize([(0, 1), (1, 2), (2, 3)])
        self.assertEqual(r.num_orbits, 2)
        self.assertEqual(r.group_size1, 2.0)
        orbit_sets = {frozenset(g) for g in r.orbits}
        self.assertEqual(orbit_sets, {frozenset({0, 3}), frozenset({1, 2})})

    def test_dict_colors_break_symmetry(self):
        r = canonaut.canonize(
            [(0, 1), (1, 2), (2, 3)],
            colors={0: "red", 1: "red", 2: "blue", 3: "blue"},
        )
        self.assertEqual(r.num_orbits, 4)
        self.assertEqual(r.group_size1, 1.0)

    def test_sequence_colors_aligned_to_nodes(self):
        r = canonaut.canonize(
            [(0, 1), (1, 2), (2, 3)],
            nodes=[0, 1, 2, 3],
            colors=[0, 0, 1, 1],
        )
        self.assertEqual(r.num_orbits, 4)

    def test_colors_missing_nodes_share_implicit_bucket(self):
        # P4's only nontrivial automorphism is the reversal 0<->3, 1<->2, which
        # maps {0,3} onto itself and {1,2} onto itself. Coloring exactly {0,3}
        # and leaving 1,2 as an implicit shared bucket must NOT break that
        # automorphism, since it still respects both classes as sets.
        colored = canonaut.canonize(
            [(0, 1), (1, 2), (2, 3)], colors={0: "end", 3: "end"}
        )
        uncolored = canonaut.canonize([(0, 1), (1, 2), (2, 3)])
        # The automorphism group is unchanged, but colors are part of the key.
        self.assertNotEqual(colored.canonical_bytes(), uncolored.canonical_bytes())
        self.assertEqual(colored.num_orbits, uncolored.num_orbits)

    def test_colors_on_one_vertex_breaks_symmetry(self):
        # Coloring only vertex 0 forces it out of {0,3}'s pairing, forbidding
        # the reversal automorphism entirely.
        r = canonaut.canonize([(0, 1), (1, 2), (2, 3)], colors={0: "special"})
        self.assertEqual(r.num_orbits, 4)

    def test_colors_wrong_sequence_length_raises(self):
        with self.assertRaises(ValueError):
            canonaut.canonize([(0, 1), (1, 2)], colors=[0, 1])

    def test_isolated_node_via_nodes(self):
        r = canonaut.canonize([("a", "b")], nodes=["a", "b", "isolated"])
        orbit_sets = {frozenset(g) for g in r.orbits}
        self.assertIn(frozenset({"isolated"}), orbit_sets)

    def test_generators_are_node_to_node_maps(self):
        r = canonaut.canonize(
            [("a", "b"), ("b", "c"), ("c", "d"), ("d", "a")], generators=True
        )
        self.assertEqual(len(r.generators), r.num_generators)
        for gen in r.generators:
            self.assertEqual(set(gen.keys()), {"a", "b", "c", "d"})
            self.assertEqual(set(gen.values()), {"a", "b", "c", "d"})

    def test_canonical_bytes_is_isomorphism_invariant(self):
        k1 = canonaut.canonize(
            [("a", "b"), ("b", "c"), ("c", "d"), ("d", "a")]
        ).canonical_bytes()
        k2 = canonaut.canonize([(1, 2), (2, 3), (3, 4), (4, 1)]).canonical_bytes()
        self.assertEqual(k1, k2)

    def test_networkx_duck_typing(self):
        nx = _import_networkx_or_skip(self)
        g = nx.cycle_graph(["x", "y", "z", "w"])
        r = canonaut.canonize(g)
        self.assertEqual(r.num_orbits, 1)
        self.assertEqual(r.group_size1, 8.0)


class TestCorrectnessRegressions(unittest.TestCase):
    def test_multigraph_objects_keep_their_multiplicities(self):
        nx = _import_networkx_or_skip(self)
        for cls in [nx.MultiGraph, nx.MultiDiGraph]:
            a, b = cls(), cls()
            a.add_edges_from([(0, 1), (0, 1)])
            b.add_edge(0, 1)
            self.assertEqual(canonaut.canonize(a).canonical_edge_colors, [2])
            self.assertFalse(canonaut.are_isomorphic(a, b))
            self.assertTrue(canonaut.are_isomorphic(a, a.copy()))
        triangle = nx.MultiGraph([(0, 1), (0, 1), (1, 2), (2, 0)])
        self.assertEqual(canonaut.automorphism_group_order(triangle), 2)
        with self.assertRaisesRegex(ValueError, "multiplicities"):
            canonaut.to_graph6(triangle)

    def test_directed_path_has_no_nontrivial_automorphism(self):
        r = canonaut.raw.canonize(4, [(0, 2), (1, 0)], directed=True)
        self.assertEqual(r.group_size1, 1.0)
        self.assertEqual(r.num_orbits, 4)

    def test_all_three_vertex_digraph_groups_against_brute_force(self):
        slots = list(itertools.product(range(3), repeat=2))
        permutations = list(itertools.permutations(range(3)))
        for mask in range(1 << len(slots)):
            edges = {edge for i, edge in enumerate(slots) if mask & (1 << i)}
            automorphisms = [p for p in permutations if {(p[u], p[v]) for u, v in edges} == edges]
            r = canonaut.raw.canonize(3, list(edges), directed=True, generators=True)
            self.assertEqual(r.group_size1, len(automorphisms), (mask, edges))
            for p in r.generators:
                self.assertIn(tuple(p), automorphisms)

    def test_colored_keys_do_not_depend_on_node_order(self):
        edges = [(0, 1), (1, 2)]
        colors = {0: "red", 1: "blue", 2: "blue"}
        keys = {canonaut.canonize(edges, nodes=order, colors=colors).canonical_bytes()
                for order in itertools.permutations(range(3))}
        self.assertEqual(len(keys), 1)

    def test_fixed_color_labels_and_partitions_are_in_the_key(self):
        keys = {canonaut.canonize([], nodes=[0, 1], colors=colors).canonical_bytes()
                for colors in [None, [0, 0], [0, 1], [1, 1], ["red", "red"]]}
        self.assertEqual(len(keys), 5)
        raw_keys = {canonaut.raw.canonize(2, [], colors=colors).canonical_bytes()
                    for colors in [None, [0, 0], [0, 1], [1, 1]]}
        self.assertEqual(len(raw_keys), 4)

    def test_colored_keys_are_invariant_under_relabeling(self):
        a = canonaut.canonize([(0, 1), (1, 2)], colors={0: "red", 1: "blue", 2: "blue"})
        b = canonaut.canonize([("z", "x"), ("y", "z")],
                             colors={"y": "red", "z": "blue", "x": "blue"})
        self.assertEqual(a.canonical_bytes(), b.canonical_bytes())

    def test_stable_composite_and_numeric_colors(self):
        for a, b in [(1, 1.0), (True, 1), (0.0, -0.0),
                     (("C", frozenset([1, 2])), ("C", frozenset([2.0, 1.0])))]:
            self.assertEqual(canonaut.canonize([], nodes=[0], colors=[a]).canonical_bytes(),
                             canonaut.canonize([], nodes=[0], colors=[b]).canonical_bytes())
        with self.assertRaises(TypeError):
            canonaut.canonize([], nodes=[0], colors=[object()])
        with self.assertRaises(ValueError):
            canonaut.canonize([], nodes=[0], colors=[float("nan")])

    def test_directedness_is_in_the_key(self):
        self.assertNotEqual(canonaut.canonize([], nodes=[0]).canonical_bytes(),
                            canonaut.canonize([], nodes=[0], directed=True).canonical_bytes())

    def test_empty_graphs(self):
        r = canonaut.canonize([])
        self.assertEqual(r.labeling, [])
        self.assertEqual(r.group_size1, 1.0)
        self.assertEqual(r.num_orbits, 0)
        self.assertTrue(canonaut.are_isomorphic([], []))
        self.assertEqual(r.canonical_bytes(), canonaut.canonize([], colors=[]).canonical_bytes())

    def test_implicit_uncolored_labels_match_an_uncolored_graph(self):
        expected = canonaut.canonize([(0, 1)]).canonical_bytes()
        for colors in [{}, [None, None]]:
            self.assertEqual(expected, canonaut.canonize([(0, 1)], colors=colors).canonical_bytes())

    def test_raw_invalid_vertices_are_value_errors(self):
        for directed in [False, True]:
            with self.assertRaises(ValueError):
                canonaut.raw.canonize(3, [(0, 3)], directed=directed)
            with self.assertRaises(ValueError):
                canonaut.raw.are_isomorphic(3, [(3, 0)], 3, [(0, 1)], directed=directed)

    def test_duplicate_nodes_and_edges_do_not_change_a_simple_graph(self):
        self.assertEqual(len(canonaut.canonize([(0, 1)], nodes=[0, 0, 1]).labeling), 2)
        self.assertTrue(canonaut.are_isomorphic([(0, 1)], [(0, 1), (1, 0)]))

    def test_mixed_graph_kinds_are_not_isomorphic(self):
        nx = _import_networkx_or_skip(self)
        a, b = nx.Graph([(0, 1)]), nx.DiGraph([(0, 1)])
        self.assertFalse(canonaut.are_isomorphic(a, b))
        self.assertFalse(canonaut.are_isomorphic(b, a))

    def test_undirected_loops_preserve_the_correct_group(self):
        r = canonaut.raw.canonize(3, [(0, 0)])
        self.assertEqual(r.group_size1, 2.0)
        self.assertEqual(r.num_orbits, 2)

    def test_networkx_directed_is_detected(self):
        nx = _import_networkx_or_skip(self)
        g = nx.DiGraph([(0, 1), (1, 2), (2, 0)])
        r = canonaut.canonize(g)
        self.assertEqual(r.num_orbits, 1)
        self.assertEqual(r.group_size1, 3.0)


class TestAreIsomorphic(unittest.TestCase):
    def test_string_labels(self):
        self.assertTrue(
            canonaut.are_isomorphic(
                [("p", "q"), ("q", "r"), ("r", "s"), ("s", "p")],
                [(1, 2), (2, 3), (3, 4), (4, 1)],
            )
        )

    def test_non_isomorphic_graphs(self):
        # Path vs cycle on the same vertex count are never isomorphic.
        self.assertFalse(
            canonaut.are_isomorphic(
                [(0, 1), (1, 2), (2, 3)],
                [(0, 1), (1, 2), (2, 3), (3, 0)],
            )
        )

    def test_mismatched_vertex_count_is_false(self):
        self.assertFalse(
            canonaut.are_isomorphic([(0, 1)], [(0, 1), (1, 2)])
        )


def _import_networkx_or_skip(testcase):
    try:
        import networkx as nx
    except ImportError:
        testcase.skipTest("networkx not installed")
    return nx


if __name__ == "__main__":
    unittest.main()


class TestEdgeColors(unittest.TestCase):
    def test_bond_orders(self):
        chain = [("C1", "C2"), ("C2", "C3")]
        single_double = {("C1", "C2"): 1, ("C2", "C3"): 2}
        double_single = {("C2", "C3"): 1, ("C1", "C2"): 2}
        first = canonaut.canonize(chain, edge_colors=single_double)
        second = canonaut.canonize(chain, edge_colors=double_single)
        self.assertEqual(first.canonical_bytes(), second.canonical_bytes())
        self.assertEqual(sorted(first.canonical_edge_colors), [1, 2])
        self.assertEqual(canonaut.automorphism_group_order(chain, edge_colors=single_double), 1)
        self.assertEqual(
            canonaut.automorphism_group_order(chain, edge_colors=[1, 1]), 2
        )
        self.assertTrue(
            canonaut.are_isomorphic(
                chain, chain, edge_colors1=single_double, edge_colors2=double_single
            )
        )

    def test_colors_are_labels_across_graphs(self):
        path = [(0, 1), (1, 2)]
        self.assertFalse(
            canonaut.are_isomorphic(path, path, edge_colors1=[1, 2], edge_colors2=[1, 3])
        )
        self.assertFalse(
            canonaut.are_isomorphic(path, path, edge_colors1=["a", "b"], edge_colors2=[1, 2])
        )
        # Edges missing from a dict share an implicit color.
        partial = canonaut.canonize(path, edge_colors={(0, 1): "x"})
        self.assertEqual(sorted(partial.canonical_edge_colors, key=str), [None, "x"])

    def test_matches_brute_force_on_small_graphs(self):
        import itertools
        import random

        rng = random.Random(7)
        for _ in range(200):
            n = rng.randint(1, 5)
            pairs = [(u, v) for u in range(n) for v in range(u + 1, n) if rng.random() < 0.5]
            colors = [rng.choice([1, 2, 3]) for _ in pairs]
            key = {(u, v): c for (u, v), c in zip(pairs, colors)}

            def image(p):
                return {tuple(sorted((p[u], p[v]))): c for (u, v), c in key.items()}

            count = sum(1 for p in itertools.permutations(range(n)) if image(p) == key)
            self.assertEqual(
                canonaut.automorphism_group_order(pairs, nodes=range(n), edge_colors=colors),
                count,
            )
            p = list(range(n))
            rng.shuffle(p)
            moved = image(p)
            a = canonaut.canonize(pairs, nodes=range(n), edge_colors=colors)
            b = canonaut.canonize(list(moved), nodes=range(n), edge_colors=list(moved.values()))
            self.assertEqual(a.canonical_bytes(), b.canonical_bytes())

    def test_generators_and_orbits(self):
        star = [(0, 1), (0, 2), (0, 3)]
        r = canonaut.canonize(star, edge_colors=[1, 1, 2], generators=True)
        self.assertEqual(r.num_orbits, 3)
        self.assertEqual(sorted(map(sorted, r.orbits)), [[0], [1, 2], [3]])
        self.assertEqual(len(r.generators), 1)
        self.assertEqual(r.group_size1, 2.0)


class TestCanonizeMany(unittest.TestCase):
    def test_matches_canonize_one_by_one(self):
        graphs = list(canonaut.enumerate_graphs(6))
        for threads in [1, 3, None]:
            many = canonaut.canonize_many(graphs, threads=threads, generators=True)
            self.assertEqual(len(many), len(graphs))
            for graph, result in zip(graphs, many):
                one = canonaut.canonize(graph, generators=True)
                self.assertEqual(result.canonical_bytes(), one.canonical_bytes())
                self.assertEqual(result.labeling, one.labeling)
                self.assertEqual(result.generators, one.generators)

    def test_node_lists_labels_and_errors(self):
        a, b = canonaut.canonize_many(
            [[("x", "y")], ((0, 1), (1, 2))], nodes=[["x", "y", "z"], None], threads=2
        )
        self.assertEqual(len(a.labeling), 3)
        self.assertEqual(len(b.labeling), 3)
        self.assertNotEqual(a.canonical_bytes(), b.canonical_bytes())
        self.assertEqual(canonaut.canonize_many([]), [])
        with self.assertRaises(ValueError):
            canonaut.raw.canonize_many([(2, [(0, 5)], False, None, None)])
        with self.assertRaisesRegex(ValueError, "nodes has length"):
            canonaut.canonize_many([[(0, 1)]], nodes=[None, None])
        nx = _import_networkx_or_skip(self)
        # Multigraphs and a mix of directed and undirected graphs give the
        # same results as canonize.
        graphs = [nx.MultiGraph([(0, 1), (0, 1)]), nx.DiGraph([(0, 1)]), nx.Graph([(0, 1)])]
        self.assertEqual(
            [r.canonical_bytes() for r in canonaut.canonize_many(graphs)],
            [canonaut.canonize(g).canonical_bytes() for g in graphs],
        )
