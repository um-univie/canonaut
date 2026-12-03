"""
Python bindings for canonaut, a safe Rust port of nauty.

High-level API (this module): works with arbitrary hashable node labels
(ints, strings, tuples, ...), dict-based vertex and edge colors, and
duck-types networkx-like graph objects, including multigraphs (whose edge
multiplicities act as edge colors). See `canonize()`, `are_isomorphic()` and
`automorphism_group_order()`. `enumerate_graphs()` generates nonisomorphic
graphs, and `from_graph6()`/`to_graph6()` read and write graph6.

Low-level API (`canonaut.raw`): the compiled extension's raw functions,
operating on 0..n-1 integer vertex indices only. Use these if you already
have integer-labeled graphs and want to skip the node-translation overhead.
"""

import gc

from . import _canonaut as raw
from ._canonaut import CanonResult as _RawCanonResult

__all__ = [
    "canonize",
    "canonize_many",
    "are_isomorphic",
    "automorphism_group_order",
    "enumerate_graphs",
    "count_graphs",
    "from_graph6",
    "to_graph6",
    "CanonResult",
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
    return list(g.edges()), list(g.nodes()), directed, multigraph


def _resolve_nodes(edges, nodes):
    """Node list in a deterministic order: `nodes` first (if given), then any
    further nodes seen only in `edges`, in first-appearance order."""
    resolved = list(dict.fromkeys(nodes)) if nodes is not None else []
    seen = set(resolved)
    for u, v in edges:
        for node in (u, v):
            if node not in seen:
                resolved.append(node)
                seen.add(node)
    return resolved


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


def _resolve_colors(colors, node_list):
    if colors is None:
        return None, None
    if hasattr(colors, "get"):
        raw_values = [colors.get(node, _UNCOLORED) for node in node_list]
    else:
        raw_values = list(colors)
        if len(raw_values) != len(node_list):
            raise ValueError(
                f"colors has length {len(raw_values)} but there are {len(node_list)} nodes"
            )
    if not raw_values:
        return None, None
    raw_values = [_UNCOLORED if value is None else value for value in raw_values]
    if all(value is _UNCOLORED for value in raw_values):
        return None, None
    tokens = {value: _encode_color(value) for value in dict.fromkeys(raw_values)}
    palette = sorted(set(tokens.values()))
    ids = {token: index for index, token in enumerate(palette)}
    return [ids[tokens[value]] for value in raw_values], palette


class _Prepared:
    __slots__ = (
        "node_list",
        "edge_idx",
        "color_idx",
        "color_palette",
        "directed",
        "colored_edges",
        "edge_palette",
        "edge_values",
    )


def _resolve_edge_colors(edge_colors, edges, edge_idx, directed, multigraph):
    """(u, v, color id) triples, the sorted palette of color tokens and the
    value of each id, or (None, None, None) for a plain graph."""
    if edge_colors is None and not multigraph:
        return None, None, None
    if edge_colors is None:
        # Multiplicity of each pair, counting (u, v) and (v, u) together
        # unless directed.
        counts = {}
        for u, v in edge_idx:
            key = (u, v) if directed or u <= v else (v, u)
            counts[key] = counts.get(key, 0) + 1
        pairs = list(counts)
        raw_values = [counts[pair] for pair in pairs]
    else:
        pairs = edge_idx
        if hasattr(edge_colors, "get"):
            raw_values = []
            for u, v in edges:
                value = edge_colors.get((u, v), _UNCOLORED)
                if value is _UNCOLORED and not directed:
                    value = edge_colors.get((v, u), _UNCOLORED)
                raw_values.append(value)
        else:
            raw_values = list(edge_colors)
            if len(raw_values) != len(edges):
                raise ValueError(
                    f"edge_colors has length {len(raw_values)} but there are "
                    f"{len(edges)} edges"
                )
    tokens = {}
    for value in raw_values:
        if value not in tokens:
            tokens[value] = _encode_color(value)
    palette = sorted(set(tokens.values()))
    ids = {token: index for index, token in enumerate(palette)}
    values = [None] * len(palette)
    for value, token in tokens.items():
        values[ids[token]] = None if value is _UNCOLORED else value
    triples = [(u, v, ids[tokens[value]]) for (u, v), value in zip(pairs, raw_values)]
    return triples, palette, values


def _prepare(edges, nodes, colors, directed, edge_colors=None):
    """Resolve a graph and its colorings to integer vertices for the raw API."""
    multigraph = False
    like = _graph_like(edges)
    if like is not None:
        edges, inferred_nodes, inferred_directed, multigraph = like
        if nodes is None:
            nodes = inferred_nodes
        if inferred_directed is not None:
            directed = inferred_directed
    edges = list(edges)
    prepared = _Prepared()
    prepared.node_list = _resolve_nodes(edges, nodes)
    index_of = {node: i for i, node in enumerate(prepared.node_list)}
    prepared.edge_idx = [(index_of[u], index_of[v]) for u, v in edges]
    prepared.color_idx, prepared.color_palette = _resolve_colors(colors, prepared.node_list)
    prepared.directed = directed
    (
        prepared.colored_edges,
        prepared.edge_palette,
        prepared.edge_values,
    ) = _resolve_edge_colors(edge_colors, edges, prepared.edge_idx, directed, multigraph)
    return prepared


class CanonResult:
    """Ergonomic wrapper around the raw extension's ``CanonResult``.

    Attributes
    ----------
    labeling : list
        Original nodes in canonical order: ``labeling[i]`` is the node placed
        at canonical position ``i``.
    orbits : list[list]
        Automorphism-group orbits, as groups of original nodes: nodes that
        some automorphism maps onto each other share a group.
    canonical_edges : list[tuple[int, int]]
        Edges of the canonical form, on canonical positions ``0..n-1``. They
        do not depend on your node labels.
    canonical_edge_colors : list or None
        For edge-colored graphs and multigraphs, the color (or multiplicity)
        of each edge in ``canonical_edges``; otherwise ``None``.
    group_size1, group_size2 : float, int
        ``|Aut(G)| ~= group_size1 * 10**group_size2``.
    num_generators, num_orbits : int
    generators : list[dict]
        Automorphism generators as ``{node: image_node}`` maps (populated
        only when ``canonize(..., generators=True)``).
    """

    # The attributes are converted from the raw result on first access and
    # cached, so results whose only use is canonical_bytes() stay cheap.
    __slots__ = (
        "_raw",
        "_node_list",
        "_color_palette",
        "_edge_palette",
        "_edge_values",
        "_labeling",
        "_orbits",
        "_canonical_edges",
        "_canonical_edge_colors",
        "_generators",
    )

    def __init__(
        self,
        raw_result: _RawCanonResult,
        node_list: list,
        color_palette=None,
        edge_palette=None,
        edge_values=None,
    ):
        self._raw = raw_result
        self._node_list = node_list
        self._color_palette = color_palette
        self._edge_palette = edge_palette
        self._edge_values = edge_values
        self._labeling = self._orbits = self._canonical_edges = None
        self._canonical_edge_colors = self._generators = None

    @property
    def labeling(self) -> list:
        if self._labeling is None:
            node_list = self._node_list
            self._labeling = [node_list[vertex] for vertex in self._raw.labeling]
        return self._labeling

    @property
    def orbits(self) -> list:
        if self._orbits is None:
            # PyO3 Vec getters copy the list; fetch once to stay linear.
            raw_orbits = self._raw.orbits
            groups: dict = {}
            for v, node in enumerate(self._node_list):
                groups.setdefault(raw_orbits[v], []).append(node)
            self._orbits = list(groups.values())
        return self._orbits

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
            values = self._edge_values
            self._canonical_edge_colors = [values[color] for color in raw_edge_colors]
        return self._canonical_edge_colors

    @property
    def group_size1(self) -> float:
        return self._raw.group_size1

    @property
    def group_size2(self) -> int:
        return self._raw.group_size2

    @property
    def num_generators(self) -> int:
        return self._raw.num_generators

    @property
    def num_orbits(self) -> int:
        return self._raw.num_orbits

    @property
    def generators(self) -> list:
        if self._generators is None:
            node_list = self._node_list
            n = len(node_list)
            self._generators = [
                {node_list[v]: node_list[perm[v]] for v in range(n)}
                for perm in self._raw.generators
            ]
        return self._generators

    def canonical_bytes(self) -> bytes:
        """Hashable canonical key: equal iff the two graphs are isomorphic."""
        key = self._raw.canonical_bytes()
        if self._color_palette is not None:
            key += _pack_color_parts(b"COL\x01", self._color_palette)
        if self._edge_palette is not None:
            key += _pack_color_parts(b"ECOL\x01", self._edge_palette)
        return key

    def __repr__(self) -> str:
        return (
            f"CanonResult(num_orbits={self.num_orbits}, "
            f"|Aut|~={self.group_size1:.4g}e{self.group_size2}, "
            f"generators={len(self.generators)})"
        )


def canonize(
    edges, *, nodes=None, colors=None, edge_colors=None, directed=False, generators=False
):
    """
    Compute the canonical form of a graph with arbitrary hashable node labels.

    Parameters
    ----------
    edges : iterable of (node, node) pairs, or a graph-like object
        Edge list, or any object exposing ``.edges()``/``.nodes()`` (e.g. a
        ``networkx.Graph``/``DiGraph``). Nodes can be any hashable value.
        Multigraph objects (``networkx.MultiGraph``) are canonized with each
        edge's multiplicity as its color.
    nodes : iterable, optional
        All nodes, in the order you want them considered. Only needed to
        include isolated vertices or to fix the order.
    colors : dict or sequence, optional
        Vertex coloring (partition). As a dict ``{node: color}``, nodes not
        present get an implicit shared color distinct from any color you
        supplied. As a sequence: one color per node, aligned with the
        resolved node order (see `nodes`). Colors may be numbers, strings,
        bytes, None, or tuples/frozensets of these;
        color values are fixed labels across graphs. Vertices with different
        colors are never mapped onto each other by any automorphism, and the
        canonical form respects the coloring.
    edge_colors : dict or sequence, optional
        Edge colors, such as bond orders. As a dict ``{(u, v): color}``
        (either orientation for undirected graphs), edges not present get an
        implicit shared color. As a sequence: one color per edge, aligned
        with `edges`. Colors take the same values as vertex colors and are
        fixed labels across graphs. Automorphisms and isomorphisms preserve
        edge colors; ``canonical_edge_colors`` lists them for the canonical
        form. Uses nauty's layering method on the sparse backend, so the
        canonical form differs from the plain one even with a single color.
    directed : bool, optional
        Treat edges as one-directional. Overridden if `edges` is a
        graph-like object exposing ``.is_directed()``.
    generators : bool, optional
        Also collect automorphism generators. Slightly slower.

    Returns
    -------
    CanonResult

    Examples
    --------
    >>> import canonaut
    >>> r = canonaut.canonize([("a","b"),("b","c"),("c","d"),("d","a")])
    >>> r.num_orbits
    1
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
    p = _prepare(edges, nodes, colors, directed, edge_colors)
    n = len(p.node_list)
    if p.colored_edges is not None:
        raw_result = raw.canonize_edge_colored(
            n, p.colored_edges, directed=p.directed, generators=generators, colors=p.color_idx
        )
    else:
        raw_result = raw.canonize(
            n, p.edge_idx, directed=p.directed, generators=generators, colors=p.color_idx
        )
    return CanonResult(raw_result, p.node_list, p.color_palette, p.edge_palette, p.edge_values)


def canonize_many(graphs, *, nodes=None, directed=False, generators=False, threads=None):
    """
    Canonize many graphs at once, on several threads.

    Each graph is an edge list or a graph-like object, as for `canonize`. The
    graphs are translated to integer vertices here, then canonized in Rust
    without holding the GIL, one manager per thread. The results are the
    same as calling `canonize` on each graph, in the same order.

    Vertex colors, edge colors and multigraphs are not supported here; use
    `canonize` for those.

    Parameters
    ----------
    graphs : iterable
    nodes : list, optional
        One node list (or ``None``) per graph, as `canonize`'s ``nodes``.
    directed : bool, optional
        Applied to every graph, unless a graph-like object says otherwise;
        all graphs must then agree.
    generators : bool, optional
    threads : int, optional
        Worker threads; ``None`` uses one per core.

    Returns
    -------
    list[CanonResult]

    Examples
    --------
    >>> import canonaut
    >>> results = canonaut.canonize_many([[(0, 1), (1, 2)], [("a", "b"), ("b", "c")]])
    >>> results[0].canonical_bytes() == results[1].canonical_bytes()
    True
    """
    graphs = list(graphs)
    node_lists = [None] * len(graphs) if nodes is None else list(nodes)
    if len(node_lists) != len(graphs):
        raise ValueError(f"nodes has length {len(node_lists)} but there are {len(graphs)} graphs")
    # Building many small containers would otherwise trigger collections
    # that rescan everything built so far, which costs more than the
    # canonization itself on small graphs.
    collecting = gc.isenabled()
    gc.disable()
    try:
        prepared = []
        for graph, graph_nodes in zip(graphs, node_lists):
            p = _prepare(graph, graph_nodes, None, directed)
            if p.colored_edges is not None:
                raise ValueError("canonize_many does not support multigraphs; use canonize")
            prepared.append(p)
        directions = {p.directed for p in prepared}
        if len(directions) > 1:
            raise ValueError("canonize_many needs all graphs directed or all undirected")
        is_directed = directions.pop() if directions else directed
        raw_results = raw.canonize_many(
            [(len(p.node_list), p.edge_idx) for p in prepared],
            directed=is_directed,
            generators=generators,
            threads=threads,
        )
        return [CanonResult(r, p.node_list) for r, p in zip(raw_results, prepared)]
    finally:
        if collecting:
            gc.enable()


def are_isomorphic(
    edges1,
    edges2,
    *,
    nodes1=None,
    nodes2=None,
    directed=False,
    edge_colors1=None,
    edge_colors2=None,
):
    """
    Test whether two graphs (arbitrary hashable node labels) are isomorphic.

    Parameters
    ----------
    edges1, edges2 : iterable of (node, node) pairs, or graph-like objects
        Multigraph objects compare edge multiplicities.
    nodes1, nodes2 : iterable, optional
        Full node sets, only needed for isolated vertices or an explicit order.
    directed : bool, optional
        Overridden per-graph if that graph is a graph-like object exposing
        ``.is_directed()``.
    edge_colors1, edge_colors2 : dict or sequence, optional
        Edge colors of each graph, as for `canonize`; isomorphisms must
        preserve them.

    Returns
    -------
    bool
    """
    if (
        edge_colors1 is not None
        or edge_colors2 is not None
        or _is_multigraph(edges1)
        or _is_multigraph(edges2)
    ):
        first = canonize(edges1, nodes=nodes1, edge_colors=edge_colors1, directed=directed)
        second = canonize(edges2, nodes=nodes2, edge_colors=edge_colors2, directed=directed)
        return first.canonical_bytes() == second.canonical_bytes()

    directed1 = directed2 = directed
    like1 = _graph_like(edges1)
    if like1 is not None:
        edges1, inferred_nodes1, inferred_directed1, _ = like1
        if nodes1 is None:
            nodes1 = inferred_nodes1
        if inferred_directed1 is not None:
            directed1 = inferred_directed1

    like2 = _graph_like(edges2)
    if like2 is not None:
        edges2, inferred_nodes2, inferred_directed2, _ = like2
        if nodes2 is None:
            nodes2 = inferred_nodes2
        if inferred_directed2 is not None:
            directed2 = inferred_directed2

    if directed1 != directed2:
        return False

    edges1 = list(edges1)
    edges2 = list(edges2)
    node_list1 = _resolve_nodes(edges1, nodes1)
    node_list2 = _resolve_nodes(edges2, nodes2)

    if len(node_list1) != len(node_list2):
        return False

    index_of1 = {node: i for i, node in enumerate(node_list1)}
    index_of2 = {node: i for i, node in enumerate(node_list2)}
    edge_idx1 = [(index_of1[u], index_of1[v]) for u, v in edges1]
    edge_idx2 = [(index_of2[u], index_of2[v]) for u, v in edges2]

    return raw.are_isomorphic(
        len(node_list1), edge_idx1, len(node_list2), edge_idx2, directed=directed1
    )


def _is_multigraph(g):
    like = _graph_like(g)
    return like is not None and like[3]


def automorphism_group_order(edges, *, nodes=None, colors=None, edge_colors=None, directed=False):
    """
    Exact order of the automorphism group, as a Python ``int``.

    Takes the same graph, ``nodes``, ``colors``, ``edge_colors`` and
    ``directed`` arguments as `canonize`; with colors, only color-preserving
    automorphisms count.
    Returns ``None`` if the order exceeds ``2**128 - 1``; `canonize` still
    reports the estimate ``group_size1 * 10**group_size2``.

    Examples
    --------
    >>> import canonaut
    >>> canonaut.automorphism_group_order([(0, 1), (1, 2), (2, 3), (3, 0)])
    8
    """
    p = _prepare(edges, nodes, colors, directed, edge_colors)
    if p.colored_edges is not None:
        return raw.automorphism_group_order_edge_colored(
            len(p.node_list), p.colored_edges, directed=p.directed, colors=p.color_idx
        )
    return raw.automorphism_group_order(
        len(p.node_list), p.edge_idx, directed=p.directed, colors=p.color_idx
    )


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
    """
    return raw.enumerate_graphs(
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
