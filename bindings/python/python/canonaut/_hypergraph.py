"""Hypergraphs, canonized through their incidence graphs.

A hypergraph on vertices V with hyperedges E becomes the bipartite graph on
V and E that joins each hyperedge to its vertices. The two sides get
different vertex colors, so every automorphism of this incidence graph maps
vertices to vertices and hyperedges to hyperedges, and two hypergraphs are
isomorphic exactly when their incidence graphs are.
"""

import hashlib
import itertools
import math

from . import _canonaut as raw
from ._group import AutomorphismGroup

# Side tags inside the incidence graph's vertex colors.
_VERTEX, _EDGE = "v", "e"


def _python_values(values):
    tolist = getattr(values, "tolist", None)
    if callable(tolist) and not isinstance(values, (list, tuple)):
        return tolist()
    return values


class HypergraphResult:
    """The canonical form of a hypergraph, with its automorphism group's
    orbits on vertices and on hyperedges.

    Two results compare (and hash) equal exactly when their hypergraphs are
    isomorphic, colors included.

    Attributes
    ----------
    labeling : list
        Vertices in canonical order.
    positions : dict
        ``positions[vertex]`` is the canonical position of `vertex`.
    canonical_hyperedges : list[tuple[int, ...]]
        The hyperedges on canonical positions, each a sorted tuple, in
        canonical order. Isomorphic hypergraphs give equal lists.
    canonical_edge_colors : list or None
        The color of each hyperedge of ``canonical_hyperedges``.
    edge_labeling : list
        Hyperedge ids (indices into the input, or its keys for a mapping) in
        canonical order.
    orbits : list[list]
        Orbits of the automorphism group on the vertices.
    edge_orbits : list[list]
        Orbits on the hyperedges, as groups of hyperedge ids. Identical
        hyperedges always share an orbit.
    group_order : int
        Exact order of the automorphism group, as permutations of the
        vertices that preserve the hyperedges with their multiplicities.
    generators : list[dict]
        Generators of that group as ``{vertex: image}`` maps.
    backend : str
        The backend that canonized the incidence graph.
    """

    __slots__ = ("_result", "_nodes", "_edge_ids", "_edge_colors", "_kernel")

    def __init__(self, result, nodes, edge_ids, edge_colors, kernel):
        self._result = result
        self._nodes = nodes
        self._edge_ids = edge_ids
        self._edge_colors = edge_colors
        self._kernel = kernel

    def __reduce__(self):
        return (
            HypergraphResult,
            (self._result, self._nodes, self._edge_ids, self._edge_colors, self._kernel),
        )

    def _sides(self):
        """Incidence vertices in canonical order, split into vertex and
        hyperedge indices."""
        count = len(self._nodes)
        order = self._result.labeling
        return [i for i in order if i < count], [i - count for i in order if i >= count]

    @property
    def labeling(self) -> list:
        nodes = self._nodes
        return [nodes[i] for i in self._sides()[0]]

    @property
    def positions(self) -> dict:
        return {node: position for position, node in enumerate(self.labeling)}

    @property
    def edge_labeling(self) -> list:
        ids = self._edge_ids
        return [ids[k] for k in self._sides()[1]]

    @property
    def canonical_hyperedges(self) -> list:
        count = len(self._nodes)
        result = self._result
        # Canonical incidence position -> position within its side.
        side_position = {}
        vertex_rank = edge_rank = 0
        for position, i in enumerate(result.labeling):
            if i < count:
                side_position[position] = (True, vertex_rank)
                vertex_rank += 1
            else:
                side_position[position] = (False, edge_rank)
                edge_rank += 1
        members: list[list[int]] = [[] for _ in range(edge_rank)]
        for a, b in result.canonical_edges:
            a_vertex, a_rank = side_position[a]
            b_vertex, b_rank = side_position[b]
            if a_vertex and not b_vertex:
                members[b_rank].append(a_rank)
        return [tuple(sorted(m)) for m in members]

    @property
    def canonical_edge_colors(self):
        if self._edge_colors is None:
            return None
        colors = self._edge_colors
        return [colors[k] for k in self._sides()[1]]

    @property
    def orbits(self) -> list:
        nodes = self._nodes
        return [
            [nodes[i] for i in orbit]
            for orbit in self._result.orbits
            if orbit[0] < len(nodes)
        ]

    @property
    def edge_orbits(self) -> list:
        count = len(self._nodes)
        ids = self._edge_ids
        return [
            [ids[i - count] for i in orbit]
            for orbit in self._result.orbits
            if orbit[0] >= count
        ]

    @property
    def num_orbits(self) -> int:
        return len(self.orbits)

    @property
    def num_edge_orbits(self) -> int:
        return len(self.edge_orbits)

    @property
    def group_order(self) -> int:
        # Swapping identical hyperedges fixes every vertex: those
        # automorphisms of the incidence graph are not hypergraph ones.
        return self._result.group_order // self._kernel

    def _vertex_permutations(self):
        count = len(self._nodes)
        identity = tuple(range(count))
        seen = set()
        for generator in self._result.generators:
            permutation = tuple(generator[i] for i in range(count))
            if permutation != identity and permutation not in seen:
                seen.add(permutation)
                yield list(permutation)

    @property
    def generators(self) -> list:
        nodes = self._nodes
        return [
            {node: nodes[image] for node, image in zip(nodes, permutation)}
            for permutation in self._vertex_permutations()
        ]

    def automorphism_group(self) -> AutomorphismGroup:
        """The automorphism group, acting on the vertices."""
        group = raw.PermutationGroup(len(self._nodes), list(self._vertex_permutations()))
        return AutomorphismGroup(group, self._nodes)

    @property
    def backend(self) -> str:
        return self._result.backend

    def canonical_bytes(self) -> bytes:
        """Hashable canonical key: equal iff the hypergraphs are isomorphic."""
        return b"HYP\x01" + self._result.canonical_bytes()

    def canonical_hash(self) -> str:
        """A SHA-256 hex digest of `canonical_bytes`."""
        return hashlib.sha256(self.canonical_bytes()).hexdigest()

    def __eq__(self, other):
        if not isinstance(other, HypergraphResult):
            return NotImplemented
        return self.canonical_bytes() == other.canonical_bytes()

    def __hash__(self):
        return hash(self.canonical_bytes())

    def __repr__(self):
        return (
            f"HypergraphResult(vertices={len(self._nodes)}, "
            f"hyperedges={len(self._edge_ids)}, group_order={self.group_order})"
        )


def canonize_hypergraph(
    hyperedges, *, nodes=None, colors=None, edge_colors=None, backend="auto"
):
    """
    Compute the canonical form of a hypergraph.

    Parameters
    ----------
    hyperedges : iterable of iterables of nodes, or a mapping
        Each hyperedge is a collection of nodes (any hashable values);
        repeated nodes within one count once. Hyperedges may repeat, and the
        multiplicity is kept. A mapping ``{edge_id: nodes}`` names the
        hyperedges; otherwise they are named by their index.
    nodes : iterable, optional
        All vertices, in order; only needed for isolated vertices or to fix
        the order. Further vertices are taken from the hyperedges.
    colors : dict or sequence, optional
        Vertex colors, as for `canonize`.
    edge_colors : dict or sequence, optional
        Hyperedge colors: a sequence aligned with the hyperedges, or a dict
        keyed by hyperedge id.
    backend : {"auto", "dense", "sparse"}, optional
        Backend for the incidence graph, as for `canonize`.

    Returns
    -------
    HypergraphResult

    Examples
    --------
    >>> import canonaut
    >>> fano = [(1, 2, 3), (1, 4, 5), (1, 6, 7), (2, 4, 6), (2, 5, 7), (3, 4, 7), (3, 5, 6)]
    >>> r = canonaut.canonize_hypergraph(fano)
    >>> r.group_order, r.num_orbits, r.num_edge_orbits
    (168, 1, 1)
    """
    from . import canonize

    if hasattr(hyperedges, "items"):
        edge_ids, members = zip(*hyperedges.items()) if hyperedges else ((), ())
        edge_ids, members = list(edge_ids), list(members)
    else:
        members = list(hyperedges)
        edge_ids = list(range(len(members)))
    members = [list(dict.fromkeys(_python_values(m))) for m in members]

    node_list = list(
        dict.fromkeys(itertools.chain(nodes if nodes is not None else (), *members))
    )
    index = {node: i for i, node in enumerate(node_list)}
    count = len(node_list)

    if edge_colors is None:
        edge_values = None
    elif hasattr(edge_colors, "get"):
        edge_values = [edge_colors.get(edge_id) for edge_id in edge_ids]
    else:
        edge_values = list(_python_values(edge_colors))
        if len(edge_values) != len(members):
            raise ValueError(
                f"edge_colors has length {len(edge_values)} but there are "
                f"{len(members)} hyperedges"
            )

    if colors is None:
        vertex_values = [None] * count
    elif hasattr(colors, "get"):
        vertex_values = [colors.get(node) for node in node_list]
    else:
        vertex_values = list(_python_values(colors))
        if len(vertex_values) != count:
            raise ValueError(
                f"colors has length {len(vertex_values)} but there are {count} vertices"
            )
    incidence_colors = [(_VERTEX, value) for value in vertex_values] + [
        (_EDGE, None if edge_values is None else value)
        for value in (edge_values or [None] * len(members))
    ]
    incidence = [
        (index[node], count + k) for k, edge in enumerate(members) for node in edge
    ]
    result = canonize(
        incidence,
        nodes=range(count + len(members)),
        colors=incidence_colors,
        backend=backend,
    )

    # Identical hyperedges (same vertices and color) can be permuted among
    # themselves without moving a vertex.
    from . import _encode_color

    multiplicity = {}
    for k, edge in enumerate(members):
        key = (
            frozenset(index[node] for node in edge),
            _encode_color(None if edge_values is None else edge_values[k]),
        )
        multiplicity[key] = multiplicity.get(key, 0) + 1
    kernel = math.prod(math.factorial(m) for m in multiplicity.values())
    return HypergraphResult(result, node_list, edge_ids, edge_values, kernel)
