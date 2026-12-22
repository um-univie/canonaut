"""
Python bindings for canonaut, a safe Rust port of nauty.

High-level API (this module): works with arbitrary hashable node labels
(ints, strings, tuples, ...), dict-based vertex and edge colors, and
duck-types networkx-like graph objects, including multigraphs (whose edge
multiplicities act as edge colors).

- Canonical forms and isomorphism: `canonize`, `canonize_many`,
  `are_isomorphic`, `isomorphism`, `isomorphism_classes`, `unique`.
- Symmetry: `automorphism_group`, `automorphism_group_order`, and the
  vertex and edge orbits on every `canonize` result.
- Hypergraphs: `canonize_hypergraph`.
- Files: `read_graphs`, `write_graphs`, `decode`, `encode` (graph6,
  sparse6 and digraph6), and the `Graph` value type they use.
- Generation: `enumerate_graphs`, `count_graphs`.

Low-level API (`canonaut.raw`): the compiled extension's raw functions,
operating on 0..n-1 integer vertex indices only. Use these if you already
have integer-labeled graphs and want to skip the node-translation overhead.
"""

import gc
import hashlib
import itertools
import math
import os
import sys

from . import _canonaut as raw
from ._canonaut import CanonResult as _RawCanonResult
from ._graph import Graph, _encode_prepared, decode, read_graphs
from ._group import AutomorphismGroup
from ._hypergraph import HypergraphResult, canonize_hypergraph

__all__ = [
    "canonize",
    "canonize_many",
    "are_isomorphic",
    "isomorphism",
    "isomorphism_classes",
    "unique",
    "automorphism_group",
    "automorphism_group_order",
    "canonize_hypergraph",
    "enumerate_graphs",
    "count_graphs",
    "read_graphs",
    "write_graphs",
    "decode",
    "encode",
    "from_graph6",
    "to_graph6",
    "Graph",
    "CanonResult",
    "AutomorphismGroup",
    "HypergraphResult",
    "raw",
]

_UNCOLORED = object()


def _graph_like(g):
    """Duck-type networkx-like graph objects: anything with .edges()/.nodes().

    Returns (edges, nodes, directed, multigraph) or None. A multigraph's
    edges() lists each parallel edge, so repeated pairs carry multiplicity.
    """
    if isinstance(g, (list, tuple)):
        return None
    if not (hasattr(g, "edges") and hasattr(g, "nodes")):
        return None
    is_multigraph = getattr(g, "is_multigraph", None)
    multigraph = bool(callable(is_multigraph) and is_multigraph())
    is_directed = getattr(g, "is_directed", None)
    directed = is_directed() if callable(is_directed) else None
    return g.edges(), g.nodes(), directed, multigraph


def _pack_color_parts(tag, parts):
    return tag + b"".join(len(part).to_bytes(8, "big") + part for part in parts)


def _encode_color(value):
    """Stable, injective tokens for supported color labels, respecting 1 == 1.0."""
    if value is _UNCOLORED or value is None:
        return b"u"
    if isinstance(value, (int, float)):
        if isinstance(value, float):
            if value != value:
                raise ValueError("NaN is not a valid vertex color")
            if value in (float("inf"), float("-inf")):
                return b"n+inf" if value > 0 else b"n-inf"
            numerator, denominator = value.as_integer_ratio()
        else:
            numerator, denominator = int(value), 1
        return f"n{numerator}/{denominator}".encode("ascii")
    if isinstance(value, str):
        return b"s" + value.encode("utf-8", "surrogatepass")
    if isinstance(value, bytes):
        return b"b" + value
    if isinstance(value, tuple):
        return _pack_color_parts(b"t", [_encode_color(item) for item in value])
    if isinstance(value, frozenset):
        return _pack_color_parts(b"f", sorted({_encode_color(item) for item in value}))
    raise TypeError(
        "vertex colors must be numbers, strings, bytes, None, or tuples/frozensets "
        "of these; map custom objects to stable color labels first"
    )


def _python_values(values):
    """A NumPy array (or pandas series) as a list of Python scalars, so its
    values are colors like any other numbers; other sequences unchanged."""
    if isinstance(values, (list, tuple)):
        return values
    tolist = getattr(values, "tolist", None)
    return tolist() if callable(tolist) else values


def _array_kind(graph):
    """"edges" for a NumPy array, "adjacency" for a SciPy sparse matrix or
    array, else None. Neither library is imported here."""
    numpy = sys.modules.get("numpy")
    if numpy is not None and isinstance(graph, numpy.ndarray):
        return "edges"
    sparse = sys.modules.get("scipy.sparse")
    if sparse is not None and sparse.issparse(graph):
        return "adjacency"
    return None


def _edge_array(array, nodes):
    """(edges, (node_list, edge_idx)) for an (m, 2) NumPy array of integer
    nodes, numbered in Rust from the raw int64 data; (edges, None) for
    other dtypes, which take the general path as a list of pairs."""
    numpy = sys.modules["numpy"]
    if array.ndim != 2 or array.shape[1] != 2:
        raise ValueError(f"an edge array must have shape (m, 2), not {array.shape}")
    exact = array.dtype.kind == "i" or (
        array.dtype.kind == "u"
        and (array.dtype.itemsize < 8 or array.size == 0 or int(array.max()) < 2**63)
    )
    if not exact:
        return [tuple(pair) for pair in array.tolist()], None
    data = numpy.ascontiguousarray(array, dtype=numpy.int64).tobytes()
    return array, raw.index_edge_array(data, nodes)


def _adjacency_matrix(matrix, nodes, edge_colors, directed):
    """(edges, (node_list, edge_idx), edge_colors) for a SciPy sparse
    adjacency matrix: an edge for every nonzero entry, on vertices
    ``0..n-1`` or the labels in `nodes`. With ``edge_colors="weight"`` the
    entries are the edge colors."""
    numpy = sys.modules["numpy"]
    n, columns = matrix.shape
    if n != columns:
        raise ValueError(f"an adjacency matrix must be square, not {matrix.shape}")
    if edge_colors not in (None, "weight"):
        raise TypeError(
            "for a sparse matrix, pass edge_colors='weight' to use its entries as "
            "edge colors"
        )
    coo = matrix.tocoo()
    keep = coo.data != 0
    row, col, data = coo.row[keep], coo.col[keep], coo.data[keep]
    edges = None
    if edge_colors == "weight":
        if directed:
            edges = list(zip(row.tolist(), col.tolist()))
            edge_colors = data.tolist()
        else:
            # One color per undirected edge; both stored entries must agree.
            colors = {}
            for u, v, value in zip(row.tolist(), col.tolist(), data.tolist()):
                pair = (u, v) if u <= v else (v, u)
                if colors.setdefault(pair, value) != value:
                    raise ValueError(
                        f"entries ({u}, {v}) and ({v}, {u}) differ in an undirected graph"
                    )
            edges = list(colors)
            edge_colors = list(colors.values())
        pairs = numpy.array(edges, dtype=numpy.int64).reshape(-1, 2)
    else:
        pairs = numpy.stack([row, col], axis=1).astype(numpy.int64)
    node_list, edge_idx = raw.index_edge_array(pairs.tobytes(), range(n))
    if nodes is not None:
        labels = list(nodes)
        if len(labels) != n or len(set(labels)) != n:
            raise ValueError(f"nodes must be {n} distinct labels, one per matrix row")
        node_list = labels
    if edges is None:
        edges = range(len(edge_idx))
    return edges, (node_list, edge_idx), edge_colors


def _resolve_colors(colors, node_list):
    """(color ids, sorted palette of tokens, color value per node), or
    (None, None, None) for an uncolored graph."""
    if colors is None:
        return None, None, None
    if hasattr(colors, "get"):
        raw_values = [colors.get(node, _UNCOLORED) for node in node_list]
    else:
        raw_values = list(_python_values(colors))
        if len(raw_values) != len(node_list):
            raise ValueError(
                f"colors has length {len(raw_values)} but there are {len(node_list)} nodes"
            )
    if not raw_values:
        return None, None, None
    raw_values = [_UNCOLORED if value is None else value for value in raw_values]
    if all(value is _UNCOLORED for value in raw_values):
        return None, None, None
    tokens = {value: _encode_color(value) for value in dict.fromkeys(raw_values)}
    palette = sorted(set(tokens.values()))
    ids = {token: index for index, token in enumerate(palette)}
    values = [None if value is _UNCOLORED else value for value in raw_values]
    return [ids[tokens[value]] for value in raw_values], palette, values


class _Prepared:
    __slots__ = (
        "node_list",
        "edge_idx",
        "color_idx",
        "color_palette",
        "color_values",
        "directed",
        "colored_edges",
        "edge_palette",
        "edge_values",
    )

    def without_edges(self):
        """A copy without the input edges, which a finished result no longer
        needs; it is what a pickled result keeps."""
        copy = _Prepared()
        for name in self.__slots__:
            setattr(copy, name, getattr(self, name))
        copy.edge_idx = None
        return copy

    def raw_item(self):
        """The graph as `raw.canonize_many` takes it."""
        if self.colored_edges is None:
            return (len(self.node_list), self.edge_idx, self.directed, self.color_idx, None)
        return (
            len(self.node_list),
            [(u, v) for u, v, _ in self.colored_edges],
            self.directed,
            self.color_idx,
            [color for _, _, color in self.colored_edges],
        )


def _resolve_edge_colors(edge_colors, edges, edge_idx, directed, multigraph):
    """(u, v, color id) triples, the sorted palette of color tokens and the
    value of each id, or (None, None, None) for a plain graph.

    Each pair gets one triple: a pair listed again keeps its last color,
    except in a multigraph, where its color is the tuple of all of them."""
    if edge_colors is None and not multigraph:
        return None, None, None
    # (u, v) and (v, u) are the same pair unless directed.
    pairs = edge_idx if directed else [(u, v) if u <= v else (v, u) for u, v in edge_idx]
    if edge_colors is None:
        by_pair = {}
        for pair in pairs:
            by_pair[pair] = by_pair.get(pair, 0) + 1
    else:
        if hasattr(edge_colors, "get"):
            raw_values = []
            for u, v in edges:
                value = edge_colors.get((u, v), _UNCOLORED)
                if value is _UNCOLORED and not directed:
                    value = edge_colors.get((v, u), _UNCOLORED)
                raw_values.append(value)
        else:
            raw_values = list(_python_values(edge_colors))
            if len(raw_values) != len(edges):
                raise ValueError(
                    f"edge_colors has length {len(raw_values)} but there are "
                    f"{len(edges)} edges"
                )
        if multigraph:
            groups = {}
            for pair, value in zip(pairs, raw_values):
                groups.setdefault(pair, []).append(None if value is _UNCOLORED else value)
            by_pair = {pair: _parallel_color(values) for pair, values in groups.items()}
        else:
            by_pair = dict(zip(pairs, raw_values))
    raw_values = by_pair.values()
    tokens = {}
    for value in raw_values:
        if value not in tokens:
            tokens[value] = _encode_color(value)
    palette = sorted(set(tokens.values()))
    ids = {token: index for index, token in enumerate(palette)}
    values = [None] * len(palette)
    for value, token in tokens.items():
        values[ids[token]] = None if value is _UNCOLORED else value
    triples = [(u, v, ids[tokens[value]]) for (u, v), value in by_pair.items()]
    return triples, palette, values


def _node_attribute_colors(graph, attribute):
    nodes = getattr(graph, "nodes", None)
    try:
        return dict(nodes(data=attribute))
    except TypeError:
        raise TypeError(
            f"colors={attribute!r} names a node attribute, which needs a graph "
            "object with nodes(data=...), such as a networkx graph"
        ) from None


def _parallel_color(values):
    """The color of a pair of vertices from those of its parallel edges: the
    multiset of the values, as a tuple in a canonical order."""
    return tuple(sorted(values, key=_encode_color))


def _edge_attribute_colors(graph, attribute, directed, multigraph):
    edges = getattr(graph, "edges", None)
    try:
        triples = list(edges(data=attribute))
    except TypeError:
        raise TypeError(
            f"edge_colors={attribute!r} names an edge attribute, which needs a graph "
            "object with edges(data=...), such as a networkx graph"
        ) from None
    if not multigraph:
        return {(u, v): value for u, v, value in triples}
    groups = {}
    for u, v, value in triples:
        key = (u, v)
        if not directed and key not in groups and (v, u) in groups:
            key = (v, u)
        groups.setdefault(key, []).append(value)
    return {pair: _parallel_color(values) for pair, values in groups.items()}


_NETWORKX_TYPES = {}


def _networkx_adjacency(graph):
    """The adjacency dict of a networkx graph class, or None for other
    graph objects (including subclasses defined outside networkx, which
    may override edges())."""
    cls = type(graph)
    known = _NETWORKX_TYPES.get(cls)
    if known is None:
        known = _NETWORKX_TYPES[cls] = cls.__module__.startswith("networkx.classes.")
    adjacency = getattr(graph, "_adj", None) if known else None
    return adjacency if type(adjacency) is dict else None


def _prepare(graph, nodes, colors, directed, edge_colors=None):
    """Resolve a graph and its colorings to integer vertices for the raw API."""
    multigraph = False
    adjacency = None
    indexed = None
    kind = None if isinstance(graph, (list, tuple, Graph)) else _array_kind(graph)
    if kind is not None:
        if isinstance(colors, str) or (
            isinstance(edge_colors, str) and not (kind == "adjacency" and edge_colors == "weight")
        ):
            raise TypeError(
                "attribute names as colors need a graph object such as a networkx "
                "graph; for a sparse matrix, edge_colors='weight' uses its entries"
            )
        if kind == "edges":
            edges, indexed = _edge_array(graph, nodes)
        else:
            edges, indexed, edge_colors = _adjacency_matrix(graph, nodes, edge_colors, directed)
    elif isinstance(graph, Graph):
        if isinstance(colors, str) or isinstance(edge_colors, str):
            raise TypeError("a Graph has no named attributes; pass the colors themselves")
        edges = graph._edges
        directed = graph.directed
        if colors is None:
            colors = graph.colors
            if colors is not None and nodes is not None:
                # They follow the graph's own vertex order, not `nodes`.
                colors = dict(enumerate(colors))
        if nodes is None:
            nodes = graph.nodes()
        if edge_colors is None:
            edge_colors = graph.edge_colors
    else:
        like = _graph_like(graph)
        if like is None:
            if isinstance(colors, str) or isinstance(edge_colors, str):
                raise TypeError(
                    "attribute names as colors need a graph object such as a "
                    "networkx graph, not an edge list"
                )
            edges = graph
        else:
            edges, inferred_nodes, inferred_directed, multigraph = like
            if nodes is None:
                nodes = inferred_nodes
                adjacency = _networkx_adjacency(graph)
            if inferred_directed is not None:
                directed = inferred_directed
            if isinstance(colors, str):
                colors = _node_attribute_colors(graph, colors)
            if isinstance(edge_colors, str):
                edge_colors = _edge_attribute_colors(graph, edge_colors, directed, multigraph)
                if multigraph:
                    # Collapse parallel edges; the color holds them all.
                    edges = list(edge_colors)
                    multigraph = False
    if edge_colors is not None and not isinstance(edges, (list, tuple, range)):
        # Edge colors are looked up per edge after indexing, so a one-shot
        # iterable has to be kept.
        edges = list(edges)
    prepared = _Prepared()
    if indexed is not None:
        prepared.node_list, prepared.edge_idx = indexed
    elif adjacency is not None and edge_colors is None:
        # Same nodes and edges, in the same order, as nodes() and edges(),
        # without networkx's per-edge Python code.
        prepared.node_list, prepared.edge_idx = raw.index_adjacency(
            adjacency, bool(directed), multigraph
        )
    else:
        prepared.node_list, prepared.edge_idx = raw.index_edges(edges, nodes)
    (
        prepared.color_idx,
        prepared.color_palette,
        prepared.color_values,
    ) = _resolve_colors(colors, prepared.node_list)
    prepared.directed = bool(directed)
    (
        prepared.colored_edges,
        prepared.edge_palette,
        prepared.edge_values,
    ) = _resolve_edge_colors(edge_colors, edges, prepared.edge_idx, directed, multigraph)
    return prepared


_BACKENDS = ("auto", "dense", "sparse")


def _check_backend(backend, prepared):
    if backend not in _BACKENDS:
        raise ValueError(f"backend must be 'auto', 'dense' or 'sparse', not {backend!r}")
    if backend == "dense" and any(p.colored_edges is not None for p in prepared):
        raise ValueError(
            "edge-colored graphs and multigraphs are canonized by the sparse backend; "
            "use backend='auto' or 'sparse'"
        )


def _canonize_prepared(p, backend="auto"):
    _check_backend(backend, (p,))
    n = len(p.node_list)
    if p.colored_edges is not None:
        raw_result = raw.canonize_edge_colored(
            n, p.colored_edges, directed=p.directed, colors=p.color_idx
        )
    else:
        raw_result = raw.canonize(
            n, p.edge_idx, directed=p.directed, colors=p.color_idx, backend=backend
        )
    return CanonResult(raw_result, p)


class CanonResult:
    """The canonical form of a graph, with its automorphism group's orbits
    and generators.

    Two results compare equal (and hash equal) exactly when their graphs
    are isomorphic, colors included, so results can go in sets and dict
    keys directly.

    Attributes
    ----------
    labeling : list
        Original nodes in canonical order: ``labeling[i]`` is the node placed
        at canonical position ``i``.
    positions : dict
        The inverse of `labeling`: ``positions[node]`` is the canonical
        position of `node`.
    canonical_graph : Graph
        The canonical form as a `Graph` on positions ``0..n-1``, with the
        vertex and edge colors carried over. Isomorphic graphs give equal
        canonical graphs.
    canonical_edges : list[tuple[int, int]]
        Edges of the canonical form, on canonical positions ``0..n-1``. They
        do not depend on your node labels.
    canonical_edge_colors : list or None
        For edge-colored graphs and multigraphs, the color (or multiplicity)
        of each edge in ``canonical_edges``; otherwise ``None``.
    orbits : list[list]
        Automorphism-group orbits, as groups of original nodes: nodes that
        some automorphism maps onto each other share a group.
    edge_orbits : list[list[tuple]]
        Orbits of the automorphism group on the edges, as groups of
        ``(node, node)`` pairs: edges that some automorphism maps onto each
        other share a group. Each edge appears once; parallel edges of a
        multigraph count as one.
    num_edge_orbits : int
    generators : list[dict]
        Automorphism generators as ``{node: image_node}`` maps.
    group_order : int
        Exact order of the automorphism group.
    backend : str
        ``"dense"`` or ``"sparse"``, the backend that canonized the graph
        (see `canonize`).
    group_size1, group_size2 : float, int
        ``|Aut(G)| ~= group_size1 * 10**group_size2``.
    num_generators, num_orbits : int
    """

    # The attributes are converted from the raw result on first access and
    # cached, so results whose only use is canonical_bytes() stay cheap.
    __slots__ = (
        "_raw",
        "_prepared",
        "_labeling",
        "_orbits",
        "_canonical_edges",
        "_canonical_edge_colors",
        "_generators",
        "_edge_orbits",
        "_key",
    )

    def __init__(self, raw_result: _RawCanonResult, prepared):
        self._raw = raw_result
        self._prepared = prepared
        self._labeling = self._orbits = self._canonical_edges = None
        self._canonical_edge_colors = self._generators = self._key = None
        self._edge_orbits = None

    def __reduce__(self):
        # Caches are rebuilt on demand; the input edges are not needed.
        return (CanonResult, (self._raw, self._prepared.without_edges()))

    @property
    def labeling(self) -> list:
        if self._labeling is None:
            node_list = self._prepared.node_list
            self._labeling = [node_list[vertex] for vertex in self._raw.labeling]
        return self._labeling

    @property
    def positions(self) -> dict:
        return {node: position for position, node in enumerate(self.labeling)}

    @property
    def orbits(self) -> list:
        if self._orbits is None:
            # PyO3 Vec getters copy the list; fetch once to stay linear.
            raw_orbits = self._raw.orbits
            groups: dict = {}
            for v, node in enumerate(self._prepared.node_list):
                groups.setdefault(raw_orbits[v], []).append(node)
            self._orbits = list(groups.values())
        return self._orbits

    @property
    def edge_orbits(self) -> list:
        if self._edge_orbits is None:
            edges, ids = self._raw.edge_orbits()
            labeling = self.labeling
            groups: dict = {}
            for (u, v), orbit in zip(edges, ids):
                groups.setdefault(orbit, []).append((labeling[u], labeling[v]))
            self._edge_orbits = list(groups.values())
        return self._edge_orbits

    @property
    def num_edge_orbits(self) -> int:
        return len(self.edge_orbits)

    @property
    def canonical_edges(self) -> list:
        if self._canonical_edges is None:
            self._canonical_edges = self._raw.canonical_edges
        return self._canonical_edges

    @property
    def canonical_edge_colors(self):
        if self._canonical_edge_colors is None:
            raw_edge_colors = self._raw.canonical_edge_colors
            if raw_edge_colors is None:
                return None
            values = self._prepared.edge_values
            self._canonical_edge_colors = [values[color] for color in raw_edge_colors]
        return self._canonical_edge_colors

    @property
    def canonical_graph(self) -> Graph:
        p = self._prepared
        colors = None
        if p.color_values is not None:
            colors = [p.color_values[v] for v in self._raw.labeling]
        edges = self.canonical_edges
        if not p.directed and p.colored_edges is None:
            # The plain backend lists both orientations of each edge.
            edges = [(u, v) for u, v in edges if u <= v]
        return Graph(
            len(p.node_list),
            edges,
            directed=p.directed,
            colors=colors,
            edge_colors=self.canonical_edge_colors,
        )

    @property
    def backend(self) -> str:
        """``"dense"`` or ``"sparse"``: the backend that produced the
        canonical form."""
        return self._raw.backend

    @property
    def group_size1(self) -> float:
        return self._raw.group_size1

    @property
    def group_size2(self) -> int:
        return self._raw.group_size2

    @property
    def group_order(self) -> int:
        return math.prod(self._raw.group_order_factors)

    @property
    def num_generators(self) -> int:
        return self._raw.num_generators

    @property
    def num_orbits(self) -> int:
        return self._raw.num_orbits

    @property
    def generators(self) -> list:
        if self._generators is None:
            node_list = self._prepared.node_list
            self._generators = [
                {node: node_list[image] for node, image in zip(node_list, perm)}
                for perm in self._raw.generators
            ]
        return self._generators

    def automorphism_group(self) -> AutomorphismGroup:
        """The automorphism group, built from the generators."""
        p = self._prepared
        return AutomorphismGroup(
            raw.PermutationGroup(len(p.node_list), self._raw.generators), p.node_list
        )

    def canonical_bytes(self) -> bytes:
        """Hashable canonical key: equal iff the two graphs are isomorphic."""
        if self._key is None:
            key = self._raw.canonical_bytes()
            if self._prepared.color_palette is not None:
                key += _pack_color_parts(b"COL\x01", self._prepared.color_palette)
            if self._prepared.edge_palette is not None:
                key += _pack_color_parts(b"ECOL\x01", self._prepared.edge_palette)
            self._key = key
        return self._key

    def canonical_hash(self) -> str:
        """A SHA-256 hex digest of `canonical_bytes`: a short, stable
        identifier for the isomorphism class, for databases and file names."""
        return hashlib.sha256(self.canonical_bytes()).hexdigest()

    def __eq__(self, other):
        if not isinstance(other, CanonResult):
            return NotImplemented
        return self.canonical_bytes() == other.canonical_bytes()

    def __hash__(self):
        return hash(self.canonical_bytes())

    def __repr__(self) -> str:
        return (
            f"CanonResult(n={len(self._prepared.node_list)}, "
            f"num_orbits={self.num_orbits}, group_order={self.group_order})"
        )


def canonize(
    edges,
    *,
    nodes=None,
    colors=None,
    edge_colors=None,
    directed=False,
    generators=False,
    backend="auto",
):
    """
    Compute the canonical form of a graph with arbitrary hashable node labels.

    Parameters
    ----------
    edges : iterable of (node, node) pairs, or a graph object
        Edge list, a `Graph`, or any object exposing ``.edges()`` and
        ``.nodes()`` (e.g. a ``networkx.Graph``/``DiGraph``). Nodes can be
        any hashable value. Multigraph objects (``networkx.MultiGraph``) are
        canonized with each edge's multiplicity as its color. An integer
        NumPy array of shape ``(m, 2)`` is an edge list, and a SciPy sparse
        matrix is an adjacency matrix (an edge per nonzero entry, on
        ``0..n-1`` or the labels in `nodes`; ``edge_colors="weight"`` uses
        the entries as colors); both are read without per-edge Python work.
    nodes : iterable, optional
        All nodes, in the order you want them considered. Only needed to
        include isolated vertices or to fix the order.
    colors : dict, sequence or str, optional
        Vertex coloring (partition). As a dict ``{node: color}``, nodes not
        present get an implicit shared color distinct from any color you
        supplied. As a sequence: one color per node, aligned with the
        resolved node order (see `nodes`). As a string: the name of a node
        attribute of a networkx-like graph, such as ``"element"``. Colors
        may be numbers, strings, bytes, None, or tuples/frozensets of these;
        color values are fixed labels across graphs. Vertices with different
        colors are never mapped onto each other by any automorphism, and the
        canonical form respects the coloring.
    edge_colors : dict, sequence or str, optional
        Edge colors, such as bond orders. As a dict ``{(u, v): color}``
        (either orientation for undirected graphs), edges not present get an
        implicit shared color. As a sequence: one color per edge, aligned
        with the edges. As a string: the name of an edge attribute of a
        networkx-like graph. On a multigraph, a pair's color is the tuple of
        its parallel edges' colors, in a fixed order; in any other input, a
        pair listed twice keeps its last color. Colors take the same values as
        vertex colors and are fixed labels across graphs. Automorphisms and
        isomorphisms preserve edge colors; ``canonical_edge_colors`` lists
        them for the canonical form. Uses nauty's layering method on the
        sparse backend, so the canonical form differs from the plain one
        even with a single color.
    directed : bool, optional
        Treat edges as one-directional. Overridden if `edges` is a graph
        object exposing ``.is_directed()``.
    generators : bool, optional
        Accepted for compatibility; generators are always collected.
    backend : {"auto", "dense", "sparse"}, optional
        The search backend. The dense one works on an adjacency bit matrix,
        the sparse one on adjacency lists; they give different canonical
        forms (each valid), so compare only results from the same backend.
        ``"auto"`` picks the sparse backend when ``n >= 64`` and the
        average degree is below ``0.6 * sqrt(n)``, where it is faster (up
        to several hundred times on large cycles and trees). The choice
        depends only on the number of vertices and distinct edges, so
        isomorphic graphs always get the same backend. ``"dense"`` gives
        the canonical forms of canonaut 1.2.0. Edge-colored graphs and
        multigraphs always use the sparse backend.

    Returns
    -------
    CanonResult

    Examples
    --------
    >>> import canonaut
    >>> r = canonaut.canonize([("a","b"),("b","c"),("c","d"),("d","a")])
    >>> r.num_orbits, r.group_order
    (1, 8)
    >>> r2 = canonaut.canonize(
    ...     [(0,1),(1,2),(2,3)],
    ...     colors={0: "red", 1: "red", 2: "blue", 3: "blue"},
    ... )
    >>> r2.num_orbits
    4
    >>> bonds = canonaut.canonize(
    ...     [("C1", "C2"), ("C2", "O")], edge_colors={("C1", "C2"): 1, ("C2", "O"): 2}
    ... )
    >>> sorted(bonds.canonical_edge_colors)
    [1, 2]
    """
    return _canonize_prepared(_prepare(edges, nodes, colors, directed, edge_colors), backend)


def _per_graph(value, count, name):
    """A per-graph argument of canonize_many: None, an attribute name used
    for every graph, or one value per graph."""
    if value is None or isinstance(value, str):
        return [value] * count
    values = list(value)
    if len(values) != count:
        raise ValueError(f"{name} has length {len(values)} but there are {count} graphs")
    return values


def _prepare_many(graphs, nodes, colors, edge_colors, directed):
    count = len(graphs)
    rows = zip(
        graphs,
        _per_graph(nodes, count, "nodes"),
        _per_graph(colors, count, "colors"),
        _per_graph(edge_colors, count, "edge_colors"),
    )
    return [
        _prepare(graph, graph_nodes, graph_colors, directed, graph_edge_colors)
        for graph, graph_nodes, graph_colors, graph_edge_colors in rows
    ]


def canonize_many(
    graphs,
    *,
    nodes=None,
    colors=None,
    edge_colors=None,
    directed=False,
    generators=False,
    threads=None,
    backend="auto",
):
    """
    Canonize many graphs at once, on several threads.

    Each graph is anything `canonize` takes. The graphs are translated to
    integer vertices here, then canonized in Rust without holding the GIL,
    one manager per thread. The results are the same as calling `canonize`
    on each graph, in the same order.

    Parameters
    ----------
    graphs : iterable
    nodes : list, optional
        One node list (or ``None``) per graph, as `canonize`'s ``nodes``.
    colors, edge_colors : list or str, optional
        One coloring (or ``None``) per graph, as for `canonize`, or one
        attribute name used for every graph.
    directed : bool, optional
        Applied to every graph that does not say otherwise itself.
    generators : bool, optional
        Accepted for compatibility; generators are always collected.
    threads : int, optional
        Worker threads; ``None`` uses one per core.
    backend : {"auto", "dense", "sparse"}, optional
        As for `canonize`, for every graph.

    Returns
    -------
    list[CanonResult]

    Examples
    --------
    >>> import canonaut
    >>> results = canonaut.canonize_many([[(0, 1), (1, 2)], [("a", "b"), ("b", "c")]])
    >>> results[0] == results[1]
    True
    """
    graphs = list(graphs)
    # Building many small containers would otherwise trigger collections
    # that rescan everything built so far, which costs more than the
    # canonization itself on small graphs.
    collecting = gc.isenabled()
    gc.disable()
    try:
        prepared = _prepare_many(graphs, nodes, colors, edge_colors, directed)
        _check_backend(backend, prepared)
        raw_results = raw.canonize_many(
            [p.raw_item() for p in prepared], threads=threads, backend=backend
        )
        return [CanonResult(r, p) for r, p in zip(raw_results, prepared)]
    finally:
        if collecting:
            gc.enable()


def isomorphism_classes(graphs, **options):
    """
    Group graphs into isomorphism classes.

    Takes the keyword arguments of `canonize_many` (``nodes``, ``colors``,
    ``edge_colors``, ``directed``, ``threads``), and canonizes on several
    threads.

    Returns
    -------
    list[list]
        The input graphs grouped by class; classes are ordered by their
        first member, and members keep their input order.

    Examples
    --------
    >>> import canonaut
    >>> canonaut.isomorphism_classes([[(0, 1)], [(1, 2), (2, 3)], [("a", "b")]])
    [[[(0, 1)], [('a', 'b')]], [[(1, 2), (2, 3)]]]
    """
    graphs = list(graphs)
    classes = {}
    for graph, result in zip(graphs, canonize_many(graphs, **options)):
        classes.setdefault(result.canonical_bytes(), []).append(graph)
    return list(classes.values())


def unique(graphs, **options):
    """
    One graph from each isomorphism class: the first of each, in input
    order. Keyword arguments as for `isomorphism_classes`.

    Examples
    --------
    >>> import canonaut
    >>> len(canonaut.unique([[(0, 1), (1, 2)], [(5, 6), (6, 7)], [(0, 1)]]))
    2
    """
    return [members[0] for members in isomorphism_classes(graphs, **options)]


def isomorphism(
    graph1,
    graph2,
    *,
    nodes1=None,
    nodes2=None,
    colors1=None,
    colors2=None,
    edge_colors1=None,
    edge_colors2=None,
    directed=False,
):
    """
    An isomorphism from `graph1` to `graph2`, or ``None`` if there is none.

    Arguments as for `are_isomorphic`. The isomorphism preserves vertex and
    edge colors.

    Returns
    -------
    dict or None
        ``{node of graph1: node of graph2}`` mapping every node, such that
        ``(u, v)`` is an edge of `graph1` exactly when ``(m[u], m[v])`` is
        an edge of `graph2`.

    Examples
    --------
    >>> import canonaut
    >>> m = canonaut.isomorphism([("a", "b"), ("b", "c")], [(1, 2), (0, 1)])
    >>> m["b"]
    1
    """
    first = canonize(
        graph1, nodes=nodes1, colors=colors1, edge_colors=edge_colors1, directed=directed
    )
    second = canonize(
        graph2, nodes=nodes2, colors=colors2, edge_colors=edge_colors2, directed=directed
    )
    if first.canonical_bytes() != second.canonical_bytes():
        return None
    return dict(zip(first.labeling, second.labeling))


def are_isomorphic(
    edges1,
    edges2,
    *,
    nodes1=None,
    nodes2=None,
    colors1=None,
    colors2=None,
    edge_colors1=None,
    edge_colors2=None,
    directed=False,
):
    """
    Test whether two graphs (arbitrary hashable node labels) are isomorphic.

    Parameters
    ----------
    edges1, edges2 : edge lists or graph objects
        Multigraph objects compare edge multiplicities.
    nodes1, nodes2 : iterable, optional
        Full node sets, only needed for isolated vertices or an explicit order.
    colors1, colors2 : dict, sequence or str, optional
        Vertex colors of each graph, as for `canonize`; isomorphisms must
        map each vertex to one with the same color value.
    edge_colors1, edge_colors2 : dict, sequence or str, optional
        Edge colors of each graph, as for `canonize`; isomorphisms must
        preserve them.
    directed : bool, optional
        Overridden per graph if that graph says whether it is directed.

    Returns
    -------
    bool
    """
    plain = all(
        value is None for value in (colors1, colors2, edge_colors1, edge_colors2)
    ) and not any(isinstance(g, Graph) or _is_multigraph(g) for g in (edges1, edges2))
    if not plain:
        return isomorphism(
            edges1,
            edges2,
            nodes1=nodes1,
            nodes2=nodes2,
            colors1=colors1,
            colors2=colors2,
            edge_colors1=edge_colors1,
            edge_colors2=edge_colors2,
            directed=directed,
        ) is not None

    p1 = _prepare(edges1, nodes1, None, directed)
    p2 = _prepare(edges2, nodes2, None, directed)
    if p1.directed != p2.directed or len(p1.node_list) != len(p2.node_list):
        return False
    return raw.are_isomorphic(
        len(p1.node_list), p1.edge_idx, len(p2.node_list), p2.edge_idx, directed=p1.directed
    )


def _is_multigraph(g):
    like = _graph_like(g)
    return like is not None and like[3]


def automorphism_group(graph, *, nodes=None, colors=None, edge_colors=None, directed=False):
    """
    The automorphism group of a graph, as an `AutomorphismGroup` acting on
    its nodes. Arguments as for `canonize`; with colors, only
    color-preserving automorphisms belong to it.

    Examples
    --------
    >>> import canonaut
    >>> group = canonaut.automorphism_group([(0, 1), (1, 2), (2, 3), (3, 0)])
    >>> group.order, len(group.orbits)
    (8, 1)
    >>> group[0]
    {0: 0, 1: 1, 2: 2, 3: 3}
    """
    p = _prepare(graph, nodes, colors, directed, edge_colors)
    n = len(p.node_list)
    if p.colored_edges is not None:
        group = raw.automorphism_group_edge_colored(
            n, p.colored_edges, directed=p.directed, colors=p.color_idx
        )
    else:
        group = raw.automorphism_group(n, p.edge_idx, directed=p.directed, colors=p.color_idx)
    return AutomorphismGroup(group, p.node_list)


def automorphism_group_order(edges, *, nodes=None, colors=None, edge_colors=None, directed=False):
    """
    Exact order of the automorphism group, as a Python ``int``.

    Takes the same graph, ``nodes``, ``colors``, ``edge_colors`` and
    ``directed`` arguments as `canonize`; with colors, only color-preserving
    automorphisms count.

    Examples
    --------
    >>> import canonaut
    >>> canonaut.automorphism_group_order([(0, 1), (1, 2), (2, 3), (3, 0)])
    8
    """
    return canonize(
        edges, nodes=nodes, colors=colors, edge_colors=edge_colors, directed=directed
    ).group_order


def enumerate_graphs(
    n,
    *,
    connected=False,
    min_edges=0,
    max_edges=None,
    min_degree=0,
    max_degree=None,
    triangle_free=False,
    square_free=False,
    bipartite=False,
    canonical=False,
    graph6=False,
    as_graph=False,
    res=0,
    modulus=1,
):
    """
    Iterate over one graph from each isomorphism class on ``n`` vertices
    (ported from nauty's ``geng``). All bounds are inclusive.

    Each graph is a list of edges ``(u, v)`` with ``0 <= u < v < n``, or graph6
    bytes without a newline if ``graph6=True``. Generation runs ahead on a
    background thread without holding the GIL; stop early by breaking out of
    the loop. ``n`` is limited to the machine word size (64).

    Parameters
    ----------
    connected : bool
    min_edges, max_edges : int, optional
    min_degree, max_degree : int, optional
    triangle_free, square_free, bipartite : bool
        Restrict to graphs without triangles, without 4-cycles, or bipartite
        graphs (the C original's ``-t``, ``-f``, ``-b``).
    canonical : bool
        Canonically label each graph.
    graph6 : bool
        Yield graph6 bytes instead of edge lists.
    as_graph : bool
        Yield `Graph` objects instead of edge lists. Unlike an edge list, a
        `Graph` keeps isolated vertices, so it can go straight to
        `canonize` or `write_graphs`.
    res, modulus : int
        Generate only part ``res`` of ``modulus`` disjoint parts (the C original's
        ``res/mod``); the parts together give the whole output, so they can
        run in separate processes or threads.

    Examples
    --------
    >>> import canonaut
    >>> sum(1 for _ in canonaut.enumerate_graphs(5, connected=True))
    21
    >>> next(iter(canonaut.enumerate_graphs(4, graph6=True)))
    b'C?'
    >>> next(iter(canonaut.enumerate_graphs(3, as_graph=True)))
    Graph(3, [])
    """
    if as_graph and graph6:
        raise ValueError("choose one of graph6 and as_graph")
    graphs = raw.enumerate_graphs(
        n,
        connected=connected,
        min_edges=min_edges,
        max_edges=max_edges,
        min_degree=min_degree,
        max_degree=max_degree,
        triangle_free=triangle_free,
        square_free=square_free,
        bipartite=bipartite,
        canonical=canonical,
        graph6=graph6,
        res=res,
        modulus=modulus,
    )
    if as_graph:
        return (Graph(n, edges) for edges in graphs)
    return graphs


def count_graphs(
    n,
    *,
    connected=False,
    min_edges=0,
    max_edges=None,
    min_degree=0,
    max_degree=None,
    triangle_free=False,
    square_free=False,
    bipartite=False,
    res=0,
    modulus=1,
):
    """
    Count the graphs `enumerate_graphs` would produce, without creating them
    in Python.

    Returns
    -------
    tuple[int, list[int]]
        The total, and the number of graphs with each edge count
        ``0..n*(n-1)/2``.

    Examples
    --------
    >>> import canonaut
    >>> canonaut.count_graphs(4)[0]
    11
    """
    return raw.count_graphs(
        n,
        connected=connected,
        min_edges=min_edges,
        max_edges=max_edges,
        min_degree=min_degree,
        max_degree=max_degree,
        triangle_free=triangle_free,
        square_free=square_free,
        bipartite=bipartite,
        res=res,
        modulus=modulus,
    )


def from_graph6(data):
    """
    Parse graph6 records, one per line, from ``bytes`` or ``str``.

    Returns
    -------
    list[tuple[int, list[tuple[int, int]]]]
        ``(n, edges)`` for each graph. Raises ``ValueError`` with the line
        number of the first invalid record.

    Examples
    --------
    >>> import canonaut
    >>> canonaut.from_graph6("Bw\\n")
    [(3, [(0, 1), (0, 2), (1, 2)])]
    """
    if isinstance(data, str):
        data = data.encode("ascii")
    return raw.parse_graph6_lines(data)


def to_graph6(edges, *, nodes=None):
    """
    Encode a simple undirected graph as one graph6 record, with newline.

    Nodes are numbered in the order used by `canonize` (``nodes`` first,
    then first appearance in ``edges``). Loops and directed graph objects are
    rejected.

    Examples
    --------
    >>> import canonaut
    >>> canonaut.to_graph6([("a", "b"), ("b", "c"), ("c", "a")])
    b'Bw\\n'
    """
    p = _prepare(edges, nodes, None, False)
    if p.directed:
        raise ValueError("graph6 encodes undirected graphs only")
    if p.colored_edges is not None:
        raise ValueError("graph6 cannot encode edge multiplicities")
    return raw.to_graph6(len(p.node_list), p.edge_idx)


def encode(graph, format=None, *, nodes=None, directed=False):
    """
    Encode a graph as one graph6, sparse6 or digraph6 record, with newline.

    Parameters
    ----------
    graph : edge list or graph object
        Nodes are numbered in the order used by `canonize` (``nodes``
        first, then first appearance in the edges). Colors are not encoded.
    format : str, optional
        ``"graph6"``, ``"sparse6"`` or ``"digraph6"``. By default digraph6
        for a directed graph, sparse6 for a graph with loops, and graph6
        otherwise.

    Examples
    --------
    >>> import canonaut
    >>> canonaut.encode([("a", "b"), ("b", "c"), ("c", "a")])
    b'Bw\\n'
    >>> canonaut.encode([(0, 0)])
    b':@^\\n'
    """
    p = _prepare(graph, nodes, None, directed)
    if p.colored_edges is not None:
        raise ValueError("these formats cannot encode edge multiplicities")
    return _encode_prepared(len(p.node_list), p.edge_idx, p.directed, format)


def write_graphs(graphs, destination, format=None, *, directed=False):
    """
    Write graphs to a file, one record per line.

    Parameters
    ----------
    graphs : iterable of edge lists or graph objects
    destination : path or binary file object
        A ``str`` or ``os.PathLike`` is opened for writing (replacing the
        file); otherwise ``destination.write`` receives ``bytes``.
    format : str, optional
        As for `encode`; by default chosen per graph.

    Returns
    -------
    int
        Number of graphs written.
    """
    if isinstance(destination, (str, os.PathLike)):
        with open(destination, "wb") as file:
            return write_graphs(graphs, file, format, directed=directed)
    count = 0
    for graph in graphs:
        destination.write(encode(graph, format, directed=directed))
        count += 1
    return count
