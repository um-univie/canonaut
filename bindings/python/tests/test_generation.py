"""Tests for graph enumeration, graph6 I/O and exact automorphism group orders."""

import doctest
import itertools
import math
import unittest

import canonaut


class TestEnumerateGraphs(unittest.TestCase):
    def test_counts_match_oeis(self):
        # A000088 all graphs, A001349 connected graphs.
        all_graphs = [1, 2, 4, 11, 34, 156, 1044, 12346]
        connected = [1, 1, 2, 6, 21, 112, 853, 11117]
        for n in range(1, 9):
            self.assertEqual(canonaut.count_graphs(n)[0], all_graphs[n - 1])
            self.assertEqual(canonaut.count_graphs(n, connected=True)[0], connected[n - 1])

    def test_iterator_yields_distinct_classes(self):
        keys = set()
        for edges in canonaut.enumerate_graphs(6):
            self.assertTrue(all(0 <= u < v < 6 for u, v in edges))
            keys.add(canonaut.canonize(edges, nodes=range(6)).canonical_bytes())
        self.assertEqual(len(keys), 156)

    def test_histogram_and_bounds(self):
        total, by_edges = canonaut.count_graphs(7, min_edges=5, max_edges=8, max_degree=3)
        self.assertEqual(total, sum(by_edges))
        self.assertTrue(all(c == 0 for e, c in enumerate(by_edges) if not 5 <= e <= 8))
        graphs = list(canonaut.enumerate_graphs(7, min_edges=5, max_edges=8, max_degree=3))
        self.assertEqual(len(graphs), total)
        for edges in graphs:
            self.assertTrue(5 <= len(edges) <= 8)
            degree = [0] * 7
            for u, v in edges:
                degree[u] += 1
                degree[v] += 1
            self.assertLessEqual(max(degree), 3)

    def test_restricted_classes(self):
        self.assertEqual(canonaut.count_graphs(8, triangle_free=True)[0], 410)
        self.assertEqual(canonaut.count_graphs(8, square_free=True)[0], 351)
        self.assertEqual(canonaut.count_graphs(8, bipartite=True)[0], 303)
        for edges in canonaut.enumerate_graphs(7, triangle_free=True):
            edge_set = set(edges)
            for a, b, c in itertools.combinations(range(7), 3):
                self.assertFalse({(a, b), (a, c), (b, c)} <= edge_set)

    def test_graph6_output_round_trips(self):
        records = list(canonaut.enumerate_graphs(5, graph6=True))
        self.assertEqual(len(records), 34)
        parsed = canonaut.from_graph6(b"\n".join(records))
        self.assertEqual(parsed, [(5, edges) for edges in canonaut.enumerate_graphs(5)])

    def test_early_stop_and_many_iterators(self):
        for _ in range(50):
            iterator = canonaut.enumerate_graphs(10)
            self.assertEqual(len(next(iterator)), 0)
            del iterator
        first = list(itertools.islice(canonaut.enumerate_graphs(9), 100))
        self.assertEqual(len(first), 100)

    def test_threads_can_share_one_iterator(self):
        # Waiting for the next graph releases the GIL; a second thread's
        # next() used to fail with "Already borrowed" instead of waiting.
        import threading

        shared = canonaut.enumerate_graphs(8)
        parts = [[] for _ in range(4)]
        errors = []

        def drain(out):
            try:
                out.extend(shared)
            except Exception as error:  # noqa: BLE001 - reported below
                errors.append(error)

        threads = [threading.Thread(target=drain, args=(out,)) for out in parts]
        for thread in threads:
            thread.start()
        for thread in threads:
            thread.join()
        self.assertEqual(errors, [])
        graphs = [tuple(g) for out in parts for g in out]
        self.assertEqual(len(graphs), 12346)
        self.assertEqual(len(set(graphs)), 12346)

    def test_res_mod_parts_partition_the_output(self):
        whole = sorted(canonaut.enumerate_graphs(7, canonical=True, graph6=True))
        parts = sorted(
            g
            for res in range(5)
            for g in canonaut.enumerate_graphs(7, canonical=True, graph6=True, res=res, modulus=5)
        )
        self.assertEqual(parts, whole)
        total = sum(canonaut.count_graphs(9, res=r, modulus=3)[0] for r in range(3))
        self.assertEqual(total, 274668)
        with self.assertRaises(ValueError):
            canonaut.count_graphs(5, res=2, modulus=2)

    def test_invalid_requests_raise(self):
        with self.assertRaises(ValueError):
            canonaut.enumerate_graphs(0)
        with self.assertRaises(ValueError):
            canonaut.enumerate_graphs(5, min_edges=4, max_edges=3)
        with self.assertRaises(ValueError):
            canonaut.count_graphs(65)


class TestGraph6(unittest.TestCase):
    def test_round_trip_with_labels(self):
        record = canonaut.to_graph6([("a", "b"), ("b", "c"), ("c", "a")])
        self.assertEqual(record, b"Bw\n")
        self.assertEqual(canonaut.from_graph6(record), [(3, [(0, 1), (0, 2), (1, 2)])])
        self.assertEqual(canonaut.from_graph6("Bw\r\n\nA_"), [(3, [(0, 1), (0, 2), (1, 2)]), (2, [(0, 1)])])

    def test_isolated_vertices_need_nodes(self):
        self.assertEqual(canonaut.to_graph6([], nodes=range(4)), b"C?\n")

    def test_errors(self):
        with self.assertRaisesRegex(ValueError, "line 2"):
            canonaut.from_graph6(b"Bw\nB?x\n")
        with self.assertRaises(ValueError):
            canonaut.to_graph6([(0, 0)])


class TestGroupOrder(unittest.TestCase):
    def test_known_orders(self):
        cycle = [(i, (i + 1) % 12) for i in range(12)]
        self.assertEqual(canonaut.automorphism_group_order(cycle), 24)
        self.assertEqual(canonaut.automorphism_group_order([], nodes=range(20)), 2432902008176640000)
        complete = list(itertools.combinations(range(25), 2))
        self.assertEqual(canonaut.automorphism_group_order(complete), 15511210043330985984000000)
        directed = canonaut.automorphism_group_order(cycle, directed=True)
        self.assertEqual(directed, 12)

    def test_colors_restrict_the_group(self):
        path = [(0, 1), (1, 2), (2, 3)]
        self.assertEqual(canonaut.automorphism_group_order(path), 2)
        self.assertEqual(canonaut.automorphism_group_order(path, colors={0: "x"}), 1)

    def test_matches_canonize_estimate(self):
        for edges in itertools.islice(canonaut.enumerate_graphs(7), 0, None, 37):
            r = canonaut.canonize(edges, nodes=range(7))
            order = canonaut.automorphism_group_order(edges, nodes=range(7))
            self.assertAlmostEqual(order, r.group_size1 * 10**r.group_size2)

    def test_beyond_128_bits_is_exact(self):
        self.assertEqual(
            canonaut.automorphism_group_order([], nodes=range(40)), math.factorial(40)
        )
        self.assertEqual(canonaut.raw.automorphism_group_order(40, []), math.factorial(40))
        self.assertEqual(
            canonaut.raw.automorphism_group_order_edge_colored(40, []), math.factorial(40)
        )
        self.assertEqual(canonaut.raw.automorphism_group_order(0, []), 1)


class TestDocstrings(unittest.TestCase):
    def test_examples(self):
        for module in (canonaut, canonaut.raw):
            failed, attempted = doctest.testmod(module)
            self.assertEqual(failed, 0, module.__name__)
            self.assertGreater(attempted, 0)
