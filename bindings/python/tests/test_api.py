"""Tests for Graph, file formats, isomorphisms, automorphism groups and the
batch helpers, checked against brute force on small graphs."""

import doctest
import io
import itertools
import math
import os
import pickle
import random
import tempfile
import unittest

import canonaut
from canonaut import _graph, _group, _hypergraph


def _networkx_or_skip(test):
    try:
        import networkx
    except ImportError:
        test.skipTest("networkx not installed")
    return networkx


def random_graph(rng, n, p, directed=False, loops=False):
    pairs = (
        itertools.product(range(n), repeat=2)
        if directed
        else itertools.combinations_with_replacement(range(n), 2)
    )
    return [(u, v) for u, v in pairs if (loops or u != v) and rng.random() < p]


def edge_set(edges, directed):
    return {(u, v) if directed or u <= v else (v, u) for u, v in edges}


def brute_automorphisms(n, edges, directed=False, colors=None, edge_colors=None):
    """Every automorphism as a tuple p with p[v] the image of v."""
    if edge_colors is None:
        colored = {e: None for e in edge_set(edges, directed)}
    else:
        colored = {}
        for (u, v), c in zip(edges, edge_colors):
            colored[(u, v) if directed or u <= v else (v, u)] = c
    found = []
    for p in itertools.permutations(range(n)):
        if colors is not None and any(colors[p[v]] != colors[v] for v in range(n)):
            continue
        image = {}
        for (u, v), c in colored.items():
            a, b = p[u], p[v]
            image[(a, b) if directed or a <= b else (b, a)] = c
        if image == colored:
            found.append(p)
    return found


def relabel(rng, n, edges):
    perm = list(range(n))
    rng.shuffle(perm)
    return perm, [(perm[u], perm[v]) for u, v in edges]


class TestGraph(unittest.TestCase):
    def test_interface_and_equality(self):
        g = canonaut.Graph(4, [(0, 1), (2, 1)])
        self.assertEqual(list(g.nodes()), [0, 1, 2, 3])
        self.assertEqual(g.edges(), [(0, 1), (2, 1)])
        self.assertEqual((g.n, len(g), g.number_of_edges()), (4, 4, 2))
        self.assertFalse(g.is_directed() or g.is_multigraph())
        # Undirected equality ignores edge orientation and order.
        self.assertEqual(g, canonaut.Graph(4, [(1, 2), (1, 0)]))
        self.assertEqual(hash(g), hash(canonaut.Graph(4, [(1, 2), (1, 0)])))
        self.assertNotEqual(g, canonaut.Graph(4, [(1, 2), (1, 0)], directed=True))
        self.assertNotEqual(g, canonaut.Graph(5, [(0, 1), (2, 1)]))
        self.assertNotEqual(
            canonaut.Graph(2, [(0, 1)], directed=True), canonaut.Graph(2, [(1, 0)], directed=True)
        )
        self.assertEqual(repr(g), "Graph(4, [(0, 1), (2, 1)])")

    def test_validation(self):
        with self.assertRaisesRegex(ValueError, "outside"):
            canonaut.Graph(2, [(0, 2)])
        with self.assertRaisesRegex(ValueError, "colors has length"):
            canonaut.Graph(2, [], colors=[1])
        with self.assertRaisesRegex(ValueError, "edge_colors has length"):
            canonaut.Graph(2, [(0, 1)], edge_colors=[])
        with self.assertRaises(ValueError):
            canonaut.Graph(-1)

    def test_isolated_vertices_count(self):
        # An edge list loses isolated vertices; a Graph keeps them.
        self.assertNotEqual(
            canonaut.canonize(canonaut.Graph(3, [(0, 1)])),
            canonaut.canonize([(0, 1)]),
        )
        self.assertEqual(canonaut.canonize(canonaut.Graph(3, [(0, 1)])).num_orbits, 2)

    def test_stored_colors_are_used(self):
        g = canonaut.Graph(3, [(0, 1), (1, 2)], colors=["a", "b", "b"])
        self.assertEqual(canonaut.automorphism_group_order(g), 1)
        # Explicit colors override the stored ones.
        self.assertEqual(canonaut.automorphism_group_order(g, colors=[0, 0, 0]), 2)
        h = canonaut.Graph(3, [(0, 1), (1, 2)], edge_colors=[1, 2])
        self.assertEqual(canonaut.automorphism_group_order(h), 1)
        with self.assertRaises(TypeError):
            canonaut.canonize(g, colors="element")

    def test_to_networkx(self):
        nx = _networkx_or_skip(self)
        g = canonaut.Graph(3, [(0, 1)], colors=["x", "y", "y"], edge_colors=[2])
        h = g.to_networkx()
        self.assertEqual(sorted(h.nodes), [0, 1, 2])
        self.assertEqual(h.nodes[2]["color"], "y")
        self.assertEqual(h.edges[0, 1]["color"], 2)
        d = canonaut.Graph(2, [(1, 0)], directed=True).to_networkx()
        self.assertIsInstance(d, nx.DiGraph)
        self.assertEqual(
            canonaut.canonize(g),
            canonaut.canonize(h, colors="color", edge_colors="color"),
        )


class TestFormats(unittest.TestCase):
    def test_known_records(self):
        # Records checked with nauty's copyg.
        self.assertEqual(canonaut.decode("Bw"), canonaut.Graph(3, [(0, 1), (0, 2), (1, 2)]))
        self.assertEqual(canonaut.decode(":Bf"), canonaut.Graph(3, [(0, 1)]))
        self.assertEqual(canonaut.decode(":@^"), canonaut.Graph(1, [(0, 0)]))
        self.assertEqual(canonaut.decode("&AO"), canonaut.Graph(2, [(0, 1)], directed=True))
        self.assertEqual(canonaut.decode(b">>graph6<<Bw\n").number_of_edges(), 3)
        self.assertEqual(canonaut.encode(canonaut.Graph(3, [(0, 1)]), "sparse6"), b":Bf\n")
        self.assertEqual(canonaut.encode(canonaut.Graph(2, [(0, 1)], directed=True)), b"&AO\n")
        # An undirected graph written as digraph6 has both arcs.
        both = canonaut.decode(canonaut.encode([(0, 1)], "digraph6"))
        self.assertEqual(both, canonaut.Graph(2, [(0, 1), (1, 0)], directed=True))

    def test_round_trips(self):
        rng = random.Random(1)
        for _ in range(300):
            n = rng.randrange(0, 70)
            directed = rng.random() < 0.3
            loops = rng.random() < 0.3
            g = canonaut.Graph(
                n,
                random_graph(rng, n, rng.random() * 0.3, directed, loops),
                directed=directed,
            )
            formats = ["digraph6"] if directed else (["sparse6", "digraph6"] if loops else list(_graph.FORMATS))
            for fmt in formats:
                back = canonaut.decode(canonaut.encode(g, fmt))
                if fmt == "digraph6" and not directed:
                    self.assertEqual(
                        edge_set(back.edges(), True),
                        edge_set(g.edges(), False) | {(v, u) for u, v in edge_set(g.edges(), False)},
                    )
                else:
                    self.assertEqual(back, g, fmt)

    def test_default_format(self):
        self.assertEqual(canonaut.encode([(0, 1)])[:1], b"A")
        self.assertEqual(canonaut.encode([(0, 0)])[:1], b":")
        self.assertEqual(canonaut.encode([(0, 1)], directed=True)[:1], b"&")

    def test_encode_errors(self):
        with self.assertRaisesRegex(ValueError, "loops"):
            canonaut.encode([(0, 0)], "graph6")
        with self.assertRaisesRegex(ValueError, "undirected"):
            canonaut.encode([(0, 1)], "sparse6", directed=True)
        with self.assertRaisesRegex(ValueError, "unknown format"):
            canonaut.encode([(0, 1)], "dot")

    def test_read_sources(self):
        data = b">>graph6<<Bw\n\n:Bf\n&AO\r\n"
        expected = [
            canonaut.Graph(3, [(0, 1), (0, 2), (1, 2)]),
            canonaut.Graph(3, [(0, 1)]),
            canonaut.Graph(2, [(0, 1)], directed=True),
        ]
        self.assertEqual(list(canonaut.read_graphs(data)), expected)
        self.assertEqual(list(canonaut.read_graphs(io.BytesIO(data))), expected)
        self.assertEqual(list(canonaut.read_graphs(io.StringIO(data.decode()))), expected)
        self.assertEqual(list(canonaut.read_graphs(["Bw", ":Bf", "&AO"])), expected)
        with tempfile.TemporaryDirectory() as directory:
            path = os.path.join(directory, "graphs.g6")
            self.assertEqual(canonaut.write_graphs(expected, path), 3)
            self.assertEqual(list(canonaut.read_graphs(path)), expected)
            with open(path, "rb") as file:
                self.assertEqual(file.read(), b"Bw\nB_\n&AO\n")

    def test_read_is_lazy_and_reports_lines(self):
        graphs = canonaut.read_graphs(b"Bw\nB~~\n")
        self.assertEqual(next(graphs).n, 3)
        with self.assertRaisesRegex(ValueError, "line 2"):
            next(graphs)

    def test_write_to_file_object(self):
        out = io.BytesIO()
        canonaut.write_graphs([[("a", "b")], canonaut.Graph(2, [(0, 0)])], out)
        self.assertEqual(out.getvalue(), b"A_\n:AF\n")


class TestCanonResult(unittest.TestCase):
    def test_canonical_graph_is_a_fixed_point_and_invariant(self):
        rng = random.Random(2)
        for trial in range(300):
            n = rng.randrange(1, 9)
            directed = trial % 3 == 0
            edges = random_graph(rng, n, 0.4, directed, loops=trial % 5 == 0)
            colors = [rng.randrange(2) for _ in range(n)] if trial % 2 else None
            edge_colors = [rng.randrange(3) for _ in edges] if trial % 4 == 1 else None
            g = canonaut.Graph(n, edges, directed=directed, colors=colors, edge_colors=edge_colors)
            r = canonaut.canonize(g)
            self.assertEqual(canonaut.canonize(r.canonical_graph), r)
            perm, moved = relabel(rng, n, edges)
            moved_colors = None
            if colors is not None:
                moved_colors = [None] * n
                for v in range(n):
                    moved_colors[perm[v]] = colors[v]
            h = canonaut.Graph(
                n, moved, directed=directed, colors=moved_colors, edge_colors=edge_colors
            )
            self.assertEqual(canonaut.canonize(h).canonical_graph, r.canonical_graph)

    def test_positions_invert_labeling(self):
        r = canonaut.canonize([("a", "b"), ("b", "c"), ("c", "d")])
        for position, node in enumerate(r.labeling):
            self.assertEqual(r.positions[node], position)
        # Canonical edges are the original edges moved by positions.
        moved = {
            tuple(sorted((r.positions[u], r.positions[v])))
            for u, v in [("a", "b"), ("b", "c"), ("c", "d")]
        }
        self.assertEqual(moved, set(r.canonical_graph.edges()))
        self.assertEqual(r.canonical_graph.number_of_edges(), 3)

    def test_equality_hash_and_digest(self):
        a = canonaut.canonize([(0, 1), (1, 2)])
        b = canonaut.canonize([("x", "y"), ("z", "x")])
        c = canonaut.canonize([(0, 1), (1, 2), (2, 0)])
        self.assertEqual(a, b)
        self.assertNotEqual(a, c)
        self.assertEqual(len({a, b, c}), 2)
        self.assertEqual(a.canonical_hash(), b.canonical_hash())
        self.assertEqual(len(a.canonical_hash()), 64)
        self.assertNotEqual(a.canonical_hash(), c.canonical_hash())
        self.assertNotEqual(a, "not a result")

    def test_generators_without_asking(self):
        r = canonaut.canonize([(0, 1), (1, 2), (2, 3), (3, 0)])
        self.assertEqual(len(r.generators), r.num_generators)
        self.assertGreater(r.num_generators, 0)
        group = r.automorphism_group()
        self.assertEqual(group.order, 8)
        for generator in r.generators:
            self.assertIn(generator, group)

    def test_group_order_exact(self):
        cases = [
            (canonaut.Graph(40), math.factorial(40)),
            (canonaut.Graph(30, itertools.combinations(range(30), 2)), math.factorial(30)),
            # Two disjoint K_12: 12!^2 * 2.
            (
                canonaut.Graph(
                    24,
                    list(itertools.combinations(range(12), 2))
                    + list(itertools.combinations(range(12, 24), 2)),
                ),
                math.factorial(12) ** 2 * 2,
            ),
            (canonaut.Graph(5, [(0, 1), (1, 2), (2, 3), (3, 4), (4, 0)]), 10),
            (canonaut.Graph(0), 1),
        ]
        for graph, order in cases:
            r = canonaut.canonize(graph)
            self.assertEqual(r.group_order, order)
            self.assertEqual(canonaut.automorphism_group(graph).order, order)
            self.assertAlmostEqual(
                math.log10(order), math.log10(r.group_size1) + r.group_size2, places=6
            )
        # Edge colors: K_6 with a perfect matching colored apart.
        edges = list(itertools.combinations(range(6), 2))
        colors = [2 if (u, v) in {(0, 1), (2, 3), (4, 5)} else 1 for u, v in edges]
        self.assertEqual(canonaut.automorphism_group_order(edges, edge_colors=colors), 48)


class TestIsomorphism(unittest.TestCase):
    def test_mapping_is_an_isomorphism(self):
        rng = random.Random(3)
        for trial in range(300):
            n = rng.randrange(1, 10)
            directed = trial % 3 == 0
            edges = random_graph(rng, n, 0.4, directed, loops=trial % 7 == 0)
            colors = {v: rng.randrange(2) for v in range(n)} if trial % 2 else None
            perm, moved = relabel(rng, n, edges)
            moved_colors = None if colors is None else {perm[v]: c for v, c in colors.items()}
            labels = [f"v{v}" for v in range(n)]
            g1 = [(labels[u], labels[v]) for u, v in edges]
            m = canonaut.isomorphism(
                g1,
                moved,
                nodes1=labels,
                nodes2=range(n),
                colors1=None if colors is None else {labels[v]: c for v, c in colors.items()},
                colors2=moved_colors,
                directed=directed,
            )
            self.assertIsNotNone(m)
            self.assertEqual(sorted(m), sorted(labels))
            self.assertEqual(sorted(m.values()), list(range(n)))
            image = edge_set([(m[u], m[v]) for u, v in g1], directed)
            self.assertEqual(image, edge_set(moved, directed))
            if colors is not None:
                for v in range(n):
                    self.assertEqual(moved_colors[m[labels[v]]], colors[v])

    def test_none_when_not_isomorphic(self):
        self.assertIsNone(canonaut.isomorphism([(0, 1), (1, 2)], [(0, 1), (1, 2), (2, 0)]))
        self.assertIsNone(
            canonaut.isomorphism([(0, 1)], [(0, 1)], colors1={0: "a"}, colors2={0: "b"})
        )
        self.assertIsNone(
            canonaut.isomorphism([(0, 1)], [(0, 1)], edge_colors1=[1], edge_colors2=[2])
        )

    def test_are_isomorphic_with_colors(self):
        path = [(0, 1), (1, 2)]
        self.assertTrue(
            canonaut.are_isomorphic(path, path, colors1={0: "end"}, colors2={2: "end"})
        )
        self.assertFalse(
            canonaut.are_isomorphic(path, path, colors1={0: "end"}, colors2={1: "end"})
        )
        self.assertTrue(canonaut.are_isomorphic(canonaut.Graph(3, path), path))
        self.assertFalse(canonaut.are_isomorphic(canonaut.Graph(4, path), path))

    def test_edge_colored_mapping(self):
        g1 = [("a", "b"), ("b", "c"), ("c", "a")]
        g2 = [(0, 1), (1, 2), (2, 0)]
        m = canonaut.isomorphism(
            g1, g2, edge_colors1={("a", "b"): 2}, edge_colors2={(2, 1): 2}
        )
        self.assertEqual({m["a"], m["b"]}, {1, 2})


class TestAutomorphismGroup(unittest.TestCase):
    def test_matches_brute_force(self):
        rng = random.Random(4)
        for trial in range(200):
            n = rng.randrange(1, 7)
            directed = trial % 3 == 0
            edges = random_graph(rng, n, rng.choice([0.2, 0.5, 0.8]), directed, trial % 5 == 0)
            colors = [rng.randrange(2) for _ in range(n)] if trial % 2 else None
            edge_colors = [rng.randrange(2) for _ in edges] if trial % 4 == 1 else None
            expected = {
                p
                for p in brute_automorphisms(n, edges, directed, colors, edge_colors)
            }
            group = canonaut.automorphism_group(
                canonaut.Graph(n, edges, directed=directed, colors=colors, edge_colors=edge_colors)
            )
            self.assertEqual(group.order, len(expected))
            listed = [tuple(e[v] for v in range(n)) for e in group]
            self.assertEqual(len(listed), len(set(listed)))
            self.assertEqual(set(listed), expected)
            self.assertEqual(listed[0], tuple(range(n)))
            self.assertEqual(group[-1], group[group.order - 1])
            for p in itertools.islice(itertools.permutations(range(n)), 50):
                self.assertEqual(dict(enumerate(p)) in group, p in expected)
            r = canonaut.canonize(
                canonaut.Graph(n, edges, directed=directed, colors=colors, edge_colors=edge_colors)
            )
            self.assertEqual(
                sorted(map(sorted, group.orbits)), sorted(map(sorted, r.orbits))
            )

    def test_node_labels_and_api(self):
        group = canonaut.automorphism_group(
            [("a", "b"), ("b", "c"), ("c", "d")], nodes=["a", "b", "c", "d", "e"]
        )
        self.assertEqual(group.order, 2)
        self.assertEqual(len(group), 2)
        self.assertFalse(group.is_trivial())
        self.assertEqual(sorted(group.orbit("a")), ["a", "d"])
        self.assertEqual(group.orbit("e"), ["e"])
        flip = {"a": "d", "b": "c", "c": "b", "d": "a", "e": "e"}
        self.assertIn(flip, group)
        self.assertEqual(group.generators, [flip])
        self.assertNotIn({"a": "d"}, group)  # incomplete
        self.assertNotIn({"a": "a", "b": "b", "c": "b", "d": "d", "e": "e"}, group)
        self.assertNotIn({**flip, "e": "zzz"}, group)
        with self.assertRaises(IndexError):
            group[2]
        self.assertIn(group.random(random.Random(0)), group)
        self.assertEqual(repr(group), "AutomorphismGroup(order=2, degree=5)")

    def test_large_group_indexing(self):
        group = canonaut.automorphism_group(canonaut.Graph(30))
        self.assertEqual(group.order, math.factorial(30))
        with self.assertRaises(OverflowError):
            len(group)
        rng = random.Random(5)
        for _ in range(20):
            element = group.random(rng)
            self.assertEqual(sorted(element.values()), list(range(30)))
            self.assertIn(element, group)
        self.assertEqual(group[0], {v: v for v in range(30)})
        self.assertNotEqual(group[-1], group[0])

    def test_raw_group(self):
        g = canonaut.raw.PermutationGroup(4, [[1, 2, 3, 0], [0, 3, 2, 1]])
        self.assertEqual(math.prod(g.orbit_lengths), 8)
        self.assertEqual(g.degree, 4)
        self.assertTrue(g.contains([3, 2, 1, 0]))
        self.assertFalse(g.contains([1, 0, 2, 3]))
        self.assertIsNone(g.element(8))
        with self.assertRaisesRegex(ValueError, "permutation"):
            canonaut.raw.PermutationGroup(3, [[0, 0, 1]])
        with self.assertRaisesRegex(ValueError, "length"):
            g.contains([0, 1])


class TestAttributes(unittest.TestCase):
    def test_networkx_attribute_names(self):
        nx = _networkx_or_skip(self)
        g = nx.Graph()
        g.add_nodes_from([(0, {"element": "C"}), (1, {"element": "C"}), (2, {"element": "O"})])
        g.add_edge(0, 1, order=1)
        g.add_edge(1, 2, order=2)
        explicit = canonaut.canonize(
            [(0, 1), (1, 2)],
            colors={0: "C", 1: "C", 2: "O"},
            edge_colors={(0, 1): 1, (1, 2): 2},
        )
        self.assertEqual(canonaut.canonize(g, colors="element", edge_colors="order"), explicit)
        self.assertEqual(
            canonaut.canonize_many([g, g], colors="element", edge_colors="order"),
            [explicit, explicit],
        )
        with self.assertRaisesRegex(TypeError, "graph object"):
            canonaut.canonize([(0, 1)], colors="element")

    def test_multigraph_edge_attribute(self):
        nx = _networkx_or_skip(self)
        a = nx.MultiGraph()
        a.add_edge(0, 1, kind="x")
        a.add_edge(1, 0, kind="y")
        a.add_edge(1, 2, kind="x")
        b = nx.MultiGraph()
        b.add_edge(5, 6, kind="x")
        b.add_edge(6, 7, kind="y")
        b.add_edge(7, 6, kind="x")
        c = nx.MultiGraph()
        c.add_edge(5, 6, kind="x")
        c.add_edge(6, 7, kind="y")
        c.add_edge(6, 7, kind="y")
        ra = canonaut.canonize(a, edge_colors="kind")
        self.assertEqual(sorted(ra.canonical_edge_colors), [("x",), ("x", "y")])
        self.assertTrue(canonaut.are_isomorphic(a, b, edge_colors1="kind", edge_colors2="kind"))
        self.assertFalse(canonaut.are_isomorphic(a, c, edge_colors1="kind", edge_colors2="kind"))


class TestBatch(unittest.TestCase):
    def test_canonize_many_matches_canonize(self):
        rng = random.Random(6)
        graphs, colors, edge_colors = [], [], []
        for trial in range(400):
            n = rng.randrange(0, 10)
            directed = trial % 3 == 0
            edges = random_graph(rng, n, 0.4, directed, trial % 5 == 0)
            graphs.append(canonaut.Graph(n, edges, directed=directed))
            colors.append([rng.randrange(3) for _ in range(n)] if trial % 2 else None)
            edge_colors.append([rng.randrange(2) for _ in edges] if trial % 4 == 1 else None)
        many = canonaut.canonize_many(graphs, colors=colors, edge_colors=edge_colors, threads=4)
        one = [
            canonaut.canonize(g, colors=c, edge_colors=e)
            for g, c, e in zip(graphs, colors, edge_colors)
        ]
        self.assertEqual([r.canonical_bytes() for r in many], [r.canonical_bytes() for r in one])
        self.assertEqual([r.labeling for r in many], [r.labeling for r in one])
        self.assertEqual([r.group_order for r in many], [r.group_order for r in one])
        with self.assertRaisesRegex(ValueError, "colors has length"):
            canonaut.canonize_many(graphs, colors=[None])

    def test_classes_of_labeled_graphs(self):
        # All 2^6 labeled graphs on 4 vertices fall into 11 classes.
        pairs = list(itertools.combinations(range(4), 2))
        graphs = [
            canonaut.Graph(4, [p for p, keep in zip(pairs, mask) if keep])
            for mask in itertools.product([0, 1], repeat=6)
        ]
        classes = canonaut.isomorphism_classes(graphs, threads=3)
        self.assertEqual(len(classes), 11)
        self.assertEqual(sorted(map(len, classes)), sorted([1, 6, 3, 12, 4, 12, 4, 3, 12, 6, 1]))
        self.assertEqual(sum(map(len, classes)), 64)
        self.assertIs(classes[0][0], graphs[0])
        self.assertEqual(canonaut.unique(graphs), [members[0] for members in classes])

    def test_enumerate_as_graph(self):
        graphs = list(canonaut.enumerate_graphs(5, as_graph=True))
        self.assertEqual(len(graphs), 34)
        self.assertTrue(all(g.n == 5 for g in graphs))
        self.assertEqual(len(canonaut.unique(graphs)), 34)
        with self.assertRaises(ValueError):
            canonaut.enumerate_graphs(3, as_graph=True, graph6=True)


class TestBackends(unittest.TestCase):
    """The dense and sparse backends give different canonical forms, so
    each is checked on its own, and the automatic choice for consistency."""

    def check_result(self, n, edges, directed, colors, r):
        # The canonical edges are the input moved by the labeling.
        position = {v: i for i, v in enumerate(r.labeling)}
        moved = {(position[u], position[v]) for u, v in edges}
        if not directed:
            moved |= {(b, a) for a, b in moved}
        self.assertEqual(set(r.canonical_edges), moved)
        self.assertEqual(len(r.canonical_edges), len(moved))
        arcs = edge_set(edges, directed)
        for generator in r.generators:
            p = [generator[v] for v in range(n)]
            self.assertEqual(edge_set([(p[u], p[v]) for u, v in arcs], directed), arcs)
            if colors is not None:
                self.assertTrue(all(colors[p[v]] == colors[v] for v in range(n)))

    def test_each_backend_against_brute_force(self):
        rng = random.Random(12)
        for backend in ("dense", "sparse"):
            for trial in range(250):
                n = rng.randrange(0, 7)
                directed = trial % 3 == 0
                edges = random_graph(rng, n, rng.choice([0.2, 0.5, 0.8]), directed, trial % 4 == 0)
                colors = [rng.randrange(2) for _ in range(n)] if trial % 2 else None
                r = canonaut.canonize(
                    edges, nodes=range(n), colors=colors, directed=directed, backend=backend
                )
                self.assertEqual(r.backend, backend)
                expected = brute_automorphisms(n, edges, directed, colors)
                self.assertEqual(r.group_order, len(expected))
                orbit = {v: {p[v] for p in expected} for v in range(n)}
                self.assertEqual(
                    sorted(map(sorted, r.orbits)), sorted(map(sorted, set(map(frozenset, orbit.values()))))
                )
                self.check_result(n, edges, directed, colors, r)
                # Relabeled copies get the same key.
                perm, moved = relabel(rng, n, edges)
                moved_colors = None
                if colors is not None:
                    moved_colors = [None] * n
                    for v in range(n):
                        moved_colors[perm[v]] = colors[v]
                again = canonaut.canonize(
                    moved, nodes=range(n), colors=moved_colors, directed=directed, backend=backend
                )
                self.assertEqual(again, r)

    def test_sparse_on_larger_graphs(self):
        rng = random.Random(13)
        for trial in range(40):
            n = rng.randrange(60, 200)
            directed = trial % 3 == 0
            edges = random_graph(rng, n, 3 / n, directed, loops=trial % 4 == 0)
            colors = [rng.randrange(3) for _ in range(n)] if trial % 2 else None
            results = {}
            for backend in ("dense", "sparse"):
                r = canonaut.canonize(
                    edges, nodes=range(n), colors=colors, directed=directed, backend=backend
                )
                self.check_result(n, edges, directed, colors, r)
                perm, moved = relabel(rng, n, edges)
                moved_colors = None if colors is None else [colors[perm.index(v)] for v in range(n)]
                self.assertEqual(
                    canonaut.canonize(
                        moved, nodes=range(n), colors=moved_colors, directed=directed, backend=backend
                    ),
                    r,
                )
                results[backend] = r
            self.assertEqual(results["dense"].group_order, results["sparse"].group_order)
            self.assertEqual(
                sorted(map(sorted, results["dense"].orbits)),
                sorted(map(sorted, results["sparse"].orbits)),
            )

    def test_automatic_choice(self):
        cycle = lambda n: [(i, (i + 1) % n) for i in range(n)]
        self.assertEqual(canonaut.canonize(cycle(63)).backend, "dense")
        self.assertEqual(canonaut.canonize(cycle(64)).backend, "sparse")
        complete = list(itertools.combinations(range(64), 2))
        self.assertEqual(canonaut.canonize(complete).backend, "dense")
        # Repeated edges and both orientations count once, so the choice
        # stays an isomorphism invariant.
        doubled = cycle(200) + [(v, u) for u, v in cycle(200)] * 40
        self.assertEqual(canonaut.canonize(doubled).backend, "sparse")
        self.assertEqual(canonaut.canonize(doubled), canonaut.canonize(cycle(200)))
        # Results from different backends are never equal.
        self.assertNotEqual(
            canonaut.canonize(cycle(64), backend="dense"), canonaut.canonize(cycle(64))
        )
        r = canonaut.canonize(cycle(5000))
        self.assertEqual(r.group_order, 10000)
        self.assertTrue(canonaut.are_isomorphic(cycle(500), relabel(random.Random(1), 500, cycle(500))[1]))
        self.assertFalse(canonaut.are_isomorphic(cycle(500), cycle(250) + [(250 + u, 250 + v) for u, v in cycle(250)]))
        self.assertEqual(canonaut.automorphism_group_order(cycle(300)), 600)
        self.assertEqual(canonaut.raw.automorphism_group_order(300, cycle(300)), 600)
        self.assertEqual(canonaut.automorphism_group(cycle(300)).order, 600)

    def test_batch_and_errors(self):
        rng = random.Random(14)
        graphs = [random_graph(rng, rng.randrange(1, 150), 0.03) for _ in range(30)]
        for backend in ("auto", "dense", "sparse"):
            self.assertEqual(
                canonaut.canonize_many(graphs, backend=backend),
                [canonaut.canonize(g, backend=backend) for g in graphs],
            )
        with self.assertRaisesRegex(ValueError, "backend"):
            canonaut.canonize([(0, 1)], backend="fast")
        with self.assertRaisesRegex(ValueError, "backend"):
            canonaut.raw.canonize(2, [(0, 1)], backend="fast")
        with self.assertRaisesRegex(ValueError, "sparse backend"):
            canonaut.canonize([(0, 1)], edge_colors=[1], backend="dense")
        self.assertEqual(canonaut.canonize([(0, 1)], edge_colors=[1], backend="sparse").backend, "sparse")
        with self.assertRaisesRegex(ValueError, "outside"):
            canonaut.raw.canonize(100, [(0, 100)], backend="sparse")


class TestPickling(unittest.TestCase):
    def round_trip(self, value):
        for protocol in range(2, pickle.HIGHEST_PROTOCOL + 1):
            yield pickle.loads(pickle.dumps(value, protocol))

    def test_results(self):
        rng = random.Random(15)
        cases = [
            canonaut.canonize([("a", "b"), ("b", "c"), ("c", "a")], colors={"a": 1}),
            canonaut.canonize([(i, (i + 1) % 100) for i in range(100)]),  # sparse
            canonaut.canonize([(0, 1), (1, 2)], edge_colors=["x", 2.5]),
            canonaut.canonize([(0, 1), (1, 0)], directed=True),
            canonaut.canonize([]),
            canonaut.canonize(random_graph(rng, 30, 0.3, loops=True)),
        ]
        for r in cases:
            r.labeling  # a filled cache must not matter
            for copy in self.round_trip(r):
                self.assertEqual(copy, r)
                self.assertEqual(copy.canonical_bytes(), r.canonical_bytes())
                self.assertEqual(copy.labeling, r.labeling)
                self.assertEqual(copy.orbits, r.orbits)
                self.assertEqual(copy.generators, r.generators)
                self.assertEqual(copy.group_order, r.group_order)
                self.assertEqual(copy.backend, r.backend)
                self.assertEqual(copy.canonical_graph, r.canonical_graph)
                self.assertEqual(copy.canonical_edge_colors, r.canonical_edge_colors)
                self.assertEqual(copy.automorphism_group().order, r.group_order)

    def test_groups_and_raw_objects(self):
        group = canonaut.automorphism_group([("a", "b"), ("b", "c"), ("c", "d"), ("d", "a")])
        for copy in self.round_trip(group):
            self.assertEqual(copy.order, 8)
            self.assertEqual(list(copy), list(group))
        raw_group = canonaut.raw.PermutationGroup(4, [[1, 0, 2, 3], [0, 1, 3, 2]])
        for copy in self.round_trip(raw_group):
            self.assertEqual(copy.orbit_lengths, raw_group.orbit_lengths)
        _, indexed = canonaut.raw.index_edges([("a", "b"), ("b", "c")])
        for copy in self.round_trip(indexed):
            self.assertEqual(copy.tolist(), [(0, 1), (1, 2)])
        graph = canonaut.Graph(3, [(0, 1)], colors=[1, 2, 3])
        for copy in self.round_trip(graph):
            self.assertEqual(copy, graph)
            self.assertEqual(copy.colors, graph.colors)

    def test_damaged_state_raises(self):
        r = canonaut.raw.canonize(3, [(0, 1)])
        restore, (state,) = r.__reduce__()
        (arrays, scalars) = state
        damaged = ((arrays[0][:2],) + arrays[1:], scalars)
        with self.assertRaises(ValueError):
            restore(damaged)
        damaged = ((arrays[:5] + ([],) + arrays[6:]), scalars)
        with self.assertRaises(ValueError):
            restore(damaged)
        with self.assertRaises(ValueError):
            restore((arrays, scalars[:6] + ("fast",)))
        self.assertEqual(restore(state).canonical_bytes(), r.canonical_bytes())

    def test_multiprocessing(self):
        import concurrent.futures
        import multiprocessing

        graphs = [[(0, 1), (1, 2)], [("x", "y"), ("y", "z")], [(0, 1), (1, 2), (2, 0)]]
        context = multiprocessing.get_context("spawn")
        with concurrent.futures.ProcessPoolExecutor(2, mp_context=context) as pool:
            results = list(pool.map(canonaut.canonize, graphs))
        self.assertEqual(results, [canonaut.canonize(g) for g in graphs])
        self.assertEqual(results[0], results[1])


def _numpy_or_skip(test):
    try:
        import numpy
        import scipy.sparse
    except ImportError:
        test.skipTest("numpy or scipy not installed")
    return numpy, scipy.sparse


class TestArrays(unittest.TestCase):
    def test_edge_arrays_match_lists(self):
        numpy, _ = _numpy_or_skip(self)
        rng = random.Random(16)
        for trial in range(60):
            n = rng.randrange(1, 120)
            directed = trial % 3 == 0
            edges = random_graph(rng, n, min(1.0, 4 / n), directed, loops=trial % 4 == 0)
            offset = rng.choice([0, 0, 5, 70000, -3])
            edges = [(u + offset, v + offset) for u, v in edges]
            colors = {v + offset: rng.randrange(3) for v in range(0, n, 2)} if trial % 2 else None
            for dtype in (numpy.int64, numpy.int32, numpy.uint32 if offset >= 0 else numpy.int16):
                array = numpy.array(edges, dtype=dtype).reshape(-1, 2)
                got = canonaut.canonize(array, colors=colors, directed=directed)
                want = canonaut.canonize(edges, colors=colors, directed=directed)
                self.assertEqual(got, want)
                self.assertEqual(got.labeling, want.labeling)
                self.assertTrue(all(type(node) is int for node in got.labeling))
        # Isolated nodes, edge colors as arrays, and are_isomorphic.
        array = numpy.array([[0, 1], [1, 2]])
        self.assertEqual(
            canonaut.canonize(array, nodes=range(4), edge_colors=numpy.array([1, 2])),
            canonaut.canonize([(0, 1), (1, 2)], nodes=range(4), edge_colors=[1, 2]),
        )
        self.assertTrue(canonaut.are_isomorphic(array, numpy.array([[5, 3], [3, 9]])))
        self.assertEqual(
            canonaut.canonize([(0, 1)], colors=numpy.array([1, 2])),
            canonaut.canonize([(0, 1)], colors=[1, 2]),
        )
        # Non-integer arrays take the general path with the same meaning.
        floats = numpy.array([[0.5, 1.5], [1.5, 2.5]])
        self.assertEqual(
            canonaut.canonize(floats).labeling,
            canonaut.canonize([(0.5, 1.5), (1.5, 2.5)]).labeling,
        )
        big = numpy.array([[2**64 - 1, 0]], dtype=numpy.uint64)
        self.assertEqual(sorted(canonaut.canonize(big).labeling), [0, 2**64 - 1])
        with self.assertRaisesRegex(ValueError, "shape"):
            canonaut.canonize(numpy.zeros((3, 3), dtype=int))
        with self.assertRaises(TypeError):
            canonaut.canonize(array, colors="color")
        self.assertEqual(
            canonaut.canonize_many([array, [(7, 8), (8, 9)]])[0],
            canonaut.canonize([(0, 1), (1, 2)]),
        )

    def test_sparse_matrices(self):
        numpy, sparse = _numpy_or_skip(self)
        rng = random.Random(17)
        for trial in range(40):
            n = rng.randrange(1, 100)
            directed = trial % 3 == 0
            edges = random_graph(rng, n, min(1.0, 4 / n), directed, loops=trial % 4 == 0)
            rows = [u for u, v in edges] + ([] if directed else [v for u, v in edges])
            cols = [v for u, v in edges] + ([] if directed else [u for u, v in edges])
            matrix = sparse.coo_array(
                (numpy.ones(len(rows)), (rows, cols)), shape=(n, n)
            ).tocsr()
            for form in (matrix, sparse.csr_matrix(matrix), matrix.tolil()):
                got = canonaut.canonize(form, directed=directed)
                self.assertEqual(
                    got, canonaut.canonize(edges, nodes=range(n), directed=directed)
                )
        # Labels, explicit zeros, and entries as edge colors.
        matrix = sparse.csr_array(numpy.array([[0, 2, 0], [2, 0, 1], [0, 1, 0]]))
        r = canonaut.canonize(matrix, nodes=["a", "b", "c"], edge_colors="weight")
        self.assertEqual(
            r, canonaut.canonize([("a", "b"), ("b", "c")], edge_colors=[2, 1])
        )
        self.assertEqual(sorted(r.labeling), ["a", "b", "c"])
        with_zero = sparse.csr_array((numpy.array([1.0, 0.0]), ([0, 1], [1, 2])), shape=(3, 3))
        self.assertEqual(canonaut.canonize(with_zero), canonaut.canonize([(0, 1)], nodes=range(3)))
        arcs = sparse.csr_array(numpy.array([[0, 1], [3, 0]]))
        self.assertEqual(
            canonaut.canonize(arcs, directed=True, edge_colors="weight"),
            canonaut.canonize([(0, 1), (1, 0)], directed=True, edge_colors=[1, 3]),
        )
        with self.assertRaisesRegex(ValueError, "differ"):
            canonaut.canonize(arcs, edge_colors="weight")
        with self.assertRaisesRegex(ValueError, "square"):
            canonaut.canonize(sparse.csr_array((2, 3)))
        with self.assertRaisesRegex(ValueError, "distinct"):
            canonaut.canonize(matrix, nodes=["a", "a", "b"])
        with self.assertRaises(TypeError):
            canonaut.canonize(matrix, edge_colors=[1, 2])


class TestEdgeOrbits(unittest.TestCase):
    def test_matches_brute_force(self):
        rng = random.Random(18)
        for trial in range(300):
            n = rng.randrange(1, 7)
            directed = trial % 3 == 0
            edges = random_graph(rng, n, rng.choice([0.3, 0.6]), directed, loops=trial % 4 == 0)
            colors = [rng.randrange(2) for _ in range(n)] if trial % 2 else None
            edge_colors = [rng.randrange(2) for _ in edges] if trial % 5 == 1 else None
            automorphisms = brute_automorphisms(n, edges, directed, colors, edge_colors)
            arcs = sorted(edge_set(edges, directed))
            normal = lambda u, v: (u, v) if directed or u <= v else (v, u)
            expected = {
                frozenset(normal(p[u], p[v]) for p in automorphisms) for u, v in arcs
            }
            for backend in ("dense", "sparse") if edge_colors is None else ("auto",):
                r = canonaut.canonize(
                    edges,
                    nodes=range(n),
                    colors=colors,
                    edge_colors=edge_colors,
                    directed=directed,
                    backend=backend,
                )
                got = {frozenset(normal(u, v) for u, v in orbit) for orbit in r.edge_orbits}
                self.assertEqual(got, expected)
                self.assertEqual(sum(map(len, r.edge_orbits)), len(arcs))
                self.assertEqual(r.num_edge_orbits, len(expected))

    def test_labels_large_graphs_and_pickling(self):
        petersen = [(i, (i + 1) % 5) for i in range(5)] + [
            (5 + i, 5 + (i + 2) % 5) for i in range(5)
        ] + [(i, i + 5) for i in range(5)]
        named = [(f"v{u}", f"v{v}") for u, v in petersen]
        r = canonaut.canonize(named)
        self.assertEqual(r.num_edge_orbits, 1)
        self.assertEqual(sorted(map(sorted, r.edge_orbits[0])), sorted(map(sorted, named)))
        path = canonaut.canonize([(i, i + 1) for i in range(199)])  # sparse
        self.assertEqual(path.backend, "sparse")
        self.assertEqual(path.num_edge_orbits, 100)
        copy = pickle.loads(pickle.dumps(r))
        self.assertEqual(copy.edge_orbits, r.edge_orbits)
        self.assertEqual(canonaut.canonize([], nodes=range(3)).edge_orbits, [])


def brute_hypergraph_automorphisms(n, members, colors, edge_colors):
    def multiset(p):
        return sorted(
            (tuple(sorted(p[v] for v in edge)), repr(c))
            for edge, c in zip(members, edge_colors or [None] * len(members))
        )
    target = multiset(range(n))
    return [
        p
        for p in itertools.permutations(range(n))
        if (colors is None or all(colors[p[v]] == colors[v] for v in range(n)))
        and multiset(p) == target
    ]


class TestHypergraphs(unittest.TestCase):
    def random_hypergraph(self, rng, n):
        members = [
            frozenset(rng.sample(range(n), rng.randrange(0, n + 1)))
            for _ in range(rng.randrange(0, 6))
        ]
        if members and rng.random() < 0.4:
            members.append(rng.choice(members))
        return members

    def test_matches_brute_force(self):
        rng = random.Random(19)
        for trial in range(250):
            n = rng.randrange(1, 6)
            members = self.random_hypergraph(rng, n)
            colors = [rng.randrange(2) for _ in range(n)] if trial % 2 else None
            edge_colors = [rng.randrange(2) for _ in members] if trial % 3 == 1 else None
            automorphisms = brute_hypergraph_automorphisms(n, members, colors, edge_colors)
            r = canonaut.canonize_hypergraph(
                members, nodes=range(n), colors=colors, edge_colors=edge_colors
            )
            self.assertEqual(r.group_order, len(automorphisms))
            self.assertEqual(r.automorphism_group().order, len(automorphisms))
            orbit = {frozenset(p[v] for p in automorphisms) for v in range(n)}
            self.assertEqual({frozenset(o) for o in r.orbits}, orbit)
            # Hyperedge k and l share an orbit when some automorphism maps
            # k's vertex set (and color) onto l's.
            colored = list(zip(members, edge_colors or [None] * len(members)))
            expected = {
                frozenset(
                    l
                    for l, (other, c) in enumerate(colored)
                    for p in automorphisms
                    if c == colored[k][1] and frozenset(p[v] for v in colored[k][0]) == other
                )
                for k in range(len(members))
            }
            self.assertEqual({frozenset(o) for o in r.edge_orbits}, expected)
            for generator in r.generators:
                self.assertIn(tuple(generator[v] for v in range(n)), automorphisms)
            # Relabeling vertices and shuffling hyperedges keeps the form.
            perm = list(range(n))
            rng.shuffle(perm)
            order = list(range(len(members)))
            rng.shuffle(order)
            moved_colors = None
            if colors is not None:
                moved_colors = [None] * n
                for v in range(n):
                    moved_colors[perm[v]] = colors[v]
            moved = canonaut.canonize_hypergraph(
                [{perm[v] for v in members[k]} for k in order],
                nodes=range(n),
                colors=moved_colors,
                edge_colors=None if edge_colors is None else [edge_colors[k] for k in order],
            )
            self.assertEqual(moved, r)
            self.assertEqual(moved.canonical_hyperedges, r.canonical_hyperedges)
            self.assertEqual(moved.canonical_edge_colors, r.canonical_edge_colors)

    def test_equality_means_isomorphism(self):
        rng = random.Random(20)
        graphs = [(4, self.random_hypergraph(rng, 4)) for _ in range(150)]
        results = [canonaut.canonize_hypergraph(m, nodes=range(n)) for n, m in graphs]
        for (n, a), ra in zip(graphs[:40], results[:40]):
            for (_, b), rb in zip(graphs, results):
                iso = any(
                    sorted(tuple(sorted(p[v] for v in e)) for e in a)
                    == sorted(tuple(sorted(e)) for e in b)
                    for p in itertools.permutations(range(4))
                )
                self.assertEqual(ra == rb, iso)

    def test_api(self):
        r = canonaut.canonize_hypergraph(
            {"x": ["a", "b", "c"], "y": ["c", "d"], "z": ["d", "a"]},
            colors={"a": 1},
            edge_colors={"x": "big"},
        )
        self.assertEqual(sorted(r.labeling), ["a", "b", "c", "d"])
        self.assertEqual(sorted(r.edge_labeling), ["x", "y", "z"])
        self.assertEqual(r.canonical_edge_colors.count("big"), 1)
        self.assertEqual(r.positions[r.labeling[0]], 0)
        copy = pickle.loads(pickle.dumps(r))
        self.assertEqual(copy, r)
        self.assertEqual(copy.edge_orbits, r.edge_orbits)
        self.assertEqual(len(r.canonical_hash()), 64)
        empty = canonaut.canonize_hypergraph([])
        self.assertEqual((empty.group_order, empty.canonical_hyperedges), (1, []))
        with self.assertRaisesRegex(ValueError, "edge_colors"):
            canonaut.canonize_hypergraph([[0, 1]], edge_colors=[1, 2])
        big = canonaut.canonize_hypergraph([(i, i + 1, i + 2) for i in range(300)])
        self.assertEqual(big.backend, "sparse")
        self.assertEqual(big.group_order, 2)


class TestIndexing(unittest.TestCase):
    """Node labels are numbered in Rust; the numbering must match the pure
    Python definition (dict.fromkeys over nodes, then edge endpoints)."""

    @staticmethod
    def reference(edges, nodes=None):
        node_list = list(dict.fromkeys(itertools.chain(nodes or (), *edges)))
        index = {node: i for i, node in enumerate(node_list)}
        return node_list, [(index[u], index[v]) for u, v in edges]

    def check(self, edges, nodes=None):
        node_list, indexed = canonaut.raw.index_edges(edges, nodes)
        expected_nodes, expected_edges = self.reference(edges, nodes)
        self.assertEqual(node_list, expected_nodes)
        self.assertEqual([type(node) for node in node_list], [type(node) for node in expected_nodes])
        self.assertEqual(indexed.tolist(), expected_edges)
        self.assertEqual(list(indexed), expected_edges)
        self.assertEqual(len(indexed), len(edges))

    def test_matches_python_numbering(self):
        rng = random.Random(5)
        self.check([])
        self.check([], nodes=[3, 1, 3])
        self.check([(5, 2), (2, 9), (9, 5)], nodes=[7])
        # Python key equality: 1 == 1.0 == True, so they are one node.
        self.check([(1, 2.0), (True, 2), (1.0, 3)])
        self.check([(2, 1), ("a", 1), (1.0, "a")])
        # Ints outside the lookup table, negative ints and big ints.
        self.check([(0, 1 << 40), (-3, 0), (1 << 70, -3), (1 << 16, 0)])
        self.check([(("x", 1), frozenset({2})), (frozenset({2}), None)])
        self.check([[0, 1], (1, 2)])
        for _ in range(50):
            labels = [rng.choice([rng.randrange(20), f"v{rng.randrange(20)}"]) for _ in range(30)]
            edges = [(rng.choice(labels), rng.choice(labels)) for _ in range(40)]
            self.check(edges, nodes=labels[:5] if rng.random() < 0.5 else None)

    def test_errors(self):
        with self.assertRaises(TypeError):
            canonaut.raw.index_edges([([1], 2)])
        with self.assertRaisesRegex(ValueError, "too many values"):
            canonaut.raw.index_edges([(1, 2, 3)])
        with self.assertRaisesRegex(ValueError, "not enough values"):
            canonaut.raw.index_edges([(1,)])
        with self.assertRaisesRegex(TypeError, "cannot unpack"):
            canonaut.raw.index_edges([5])

    def test_one_shot_iterables(self):
        edges = [(0, 1), (1, 2)]
        result = canonaut.canonize(iter(edges), edge_colors=["a", "b"])
        self.assertEqual(result, canonaut.canonize(edges, edge_colors=["a", "b"]))
        self.assertEqual(canonaut.canonize(e for e in edges), canonaut.canonize(edges))

    def test_networkx_adjacency_matches_views(self):
        nx = _networkx_or_skip(self)
        rng = random.Random(9)
        for cls in (nx.Graph, nx.DiGraph, nx.MultiGraph, nx.MultiDiGraph):
            for _ in range(30):
                g = cls()
                g.add_nodes_from(rng.sample(["a", 3, 7, "q", 0, (1, 2)], rng.randrange(4)))
                labels = list(range(8)) + ["a", "b"]
                g.add_edges_from(
                    (rng.choice(labels), rng.choice(labels)) for _ in range(rng.randrange(25))
                )
                node_list, indexed = canonaut.raw.index_adjacency(
                    g._adj, g.is_directed(), g.is_multigraph()
                )
                expected_nodes, expected_edges = self.reference(list(g.edges()), list(g.nodes()))
                self.assertEqual(node_list, expected_nodes)
                self.assertEqual(indexed.tolist(), expected_edges, cls.__name__)

    def test_networkx_subclass_uses_its_edges(self):
        nx = _networkx_or_skip(self)

        class Pruned(nx.Graph):
            def edges(self, *args, **kwargs):
                return [(u, v) for u, v in super().edges(*args, **kwargs) if u != v]

        g = Pruned([(0, 1), (1, 1), (1, 2)])
        self.assertEqual(canonaut.canonize(g), canonaut.canonize([(0, 1), (1, 2)]))


class TestReviewedInputs(unittest.TestCase):
    """Colors that must follow their vertex or edge, and sizes at the limits."""

    def test_graph_colors_follow_the_graph_not_nodes(self):
        g = canonaut.Graph(3, [(0, 1)], colors=["a", "b", "c"])
        for nodes in itertools.permutations(range(3)):
            self.assertEqual(canonaut.canonize(g, nodes=nodes), canonaut.canonize(g))
            self.assertTrue(canonaut.are_isomorphic(g, g, nodes2=nodes))

    def test_colors_argument_still_follows_nodes(self):
        g = canonaut.Graph(3, [(0, 1)], colors=["a", "b", "c"])
        self.assertEqual(canonaut.canonize(g, nodes=[2, 1, 0], colors=["c", "b", "a"]), canonaut.canonize(g))

    def test_multigraph_edge_colors_keep_parallel_edges(self):
        nx = _networkx_or_skip(self)
        double = nx.MultiGraph([(0, 1), (0, 1)])
        single = nx.MultiGraph([(0, 1)])
        colors = {(0, 1): "a"}
        self.assertFalse(
            canonaut.are_isomorphic(double, single, edge_colors1=colors, edge_colors2=colors)
        )
        first = canonaut.canonize(double, edge_colors=[1, 2])
        self.assertEqual(first, canonaut.canonize(double, edge_colors=[2, 1]))
        self.assertNotEqual(first, canonaut.canonize(double, edge_colors=[2, 2]))
        self.assertEqual(first.canonical_edge_colors, [(1, 2)])
        self.assertEqual(canonaut.canonize(double, edge_colors={}).canonical_edge_colors, [(None, None)])
        named = nx.MultiGraph()
        named.add_edge(0, 1, kind=2)
        named.add_edge(1, 0, kind=1)
        self.assertEqual(canonaut.canonize(named, edge_colors="kind"), first)
        arcs = nx.MultiDiGraph([(0, 1), (1, 0)])
        self.assertEqual(
            sorted(canonaut.canonize(arcs, edge_colors=[1, 2]).canonical_edge_colors), [(1,), (2,)]
        )

    def test_overwritten_edge_colors_leave_no_trace(self):
        self.assertTrue(
            canonaut.are_isomorphic([(0, 1), (1, 0)], [(0, 1)], edge_colors1=[1, 2], edge_colors2=[2])
        )
        self.assertFalse(
            canonaut.are_isomorphic(
                [(0, 1), (1, 0)], [(0, 1)], edge_colors1=[1, 2], edge_colors2=[2], directed=True
            )
        )

    def test_elements_of_groups_beyond_128_bits(self):
        group = canonaut.automorphism_group([(0, i) for i in range(1, 41)])
        self.assertEqual(group.order, math.factorial(40))
        for element in (group[-1], group[group.order - 1], group[2**128], group.random(random.Random(1))):
            self.assertIn(element, group)
        self.assertNotEqual(group[2**128], group[2**128 + 1])
        self.assertIsNone(group.raw.element(group.order))
        with self.assertRaises(IndexError):
            group[group.order]
        with self.assertRaises(ValueError):
            group.raw.element(-1)

    def test_large_edge_colored_star(self):
        star = [(0, i) for i in range(1, 1001)]
        result = canonaut.canonize(star, edge_colors=[1] * 1000)
        self.assertEqual(result.group_order, math.factorial(1000))
        self.assertEqual(result.num_orbits, 2)

    def test_short_record_with_a_huge_order(self):
        with self.assertRaisesRegex(ValueError, "supported limit"):
            canonaut.decode(":~~@?????")
        with self.assertRaisesRegex(ValueError, "line 2"):
            list(canonaut.read_graphs(b"Bw\n:~~@?????\n"))


class TestDocstrings(unittest.TestCase):
    def test_module_examples(self):
        for module in (_graph, _group, _hypergraph):
            failed, attempted = doctest.testmod(module, extraglobs={"canonaut": canonaut})
            self.assertEqual(failed, 0, module.__name__)
            self.assertGreater(attempted, 0)


if __name__ == "__main__":
    unittest.main()
