"""The `Graph` value type and the graph6, sparse6 and digraph6 formats."""

import os

from . import _canonaut as raw

FORMATS = ("graph6", "sparse6", "digraph6")


class Graph:
    """An immutable graph on the vertices ``0..n-1``.

    It is what `read_graphs` and `decode` return and what
    ``CanonResult.canonical_graph`` gives, and every function that takes a
    graph accepts it. Vertex and edge colors stored on it are used unless
    the call passes its own.

    Parameters
    ----------
    n : int
        Number of vertices.
    edges : iterable of (int, int)
        Edges (or arcs, if `directed`); loops are allowed.
    directed : bool
    colors : sequence, optional
        One vertex color per vertex, ``None`` for uncolored.
    edge_colors : sequence, optional
        One color per edge, aligned with `edges`.

    ``==`` compares labeled graphs: the same edges on the same vertex
    numbers. Use `are_isomorphic` or ``canonize(g).canonical_bytes()`` to
    compare up to isomorphism.

    Examples
    --------
    >>> import canonaut
    >>> g = canonaut.Graph(4, [(0, 1), (1, 2)])
    >>> list(g.nodes())
    [0, 1, 2, 3]
    >>> canonaut.encode(g)
    b'Cg\\n'
    """

    __slots__ = ("_n", "_edges", "_directed", "_colors", "_edge_colors")

    def __init__(self, n, edges=(), *, directed=False, colors=None, edge_colors=None):
        n = int(n)
        if n < 0:
            raise ValueError("n must not be negative")
        edges = tuple((int(u), int(v)) for u, v in edges)
        for u, v in edges:
            if not (0 <= u < n and 0 <= v < n):
                raise ValueError(f"edge ({u}, {v}) has a vertex outside 0..{n}")
        if colors is not None:
            colors = tuple(colors)
            if len(colors) != n:
                raise ValueError(f"colors has length {len(colors)} but n={n}")
        if edge_colors is not None:
            edge_colors = tuple(edge_colors)
            if len(edge_colors) != len(edges):
                raise ValueError(
                    f"edge_colors has length {len(edge_colors)} but there are "
                    f"{len(edges)} edges"
                )
        self._n = n
        self._edges = edges
        self._directed = bool(directed)
        self._colors = colors
        self._edge_colors = edge_colors

    # The networkx-style interface, so a Graph works wherever a networkx
    # graph does.
    def nodes(self):
        """The vertices ``0..n-1``."""
        return range(self._n)

    def edges(self):
        """The edges, as a list of ``(u, v)`` pairs."""
        return list(self._edges)

    def is_directed(self):
        return self._directed

    def is_multigraph(self):
        return False

    def number_of_nodes(self):
        return self._n

    def number_of_edges(self):
        return len(self._edges)

    def __len__(self):
        return self._n

    @property
    def n(self):
        """Number of vertices."""
        return self._n

    @property
    def directed(self):
        return self._directed

    @property
    def colors(self):
        """Vertex colors as a tuple aligned with ``nodes()``, or ``None``."""
        return self._colors

    @property
    def edge_colors(self):
        """Edge colors as a tuple aligned with ``edges()``, or ``None``."""
        return self._edge_colors

    def _key(self):
        if self._directed:
            arcs = self._edges
        else:
            arcs = tuple((u, v) if u <= v else (v, u) for u, v in self._edges)
        if self._edge_colors is None:
            edges = frozenset(arcs)
        else:
            edges = frozenset(zip(arcs, self._edge_colors))
        return (self._n, self._directed, edges, self._colors)

    def __eq__(self, other):
        if not isinstance(other, Graph):
            return NotImplemented
        return self._key() == other._key()

    def __hash__(self):
        return hash(self._key())

    def __repr__(self):
        parts = [str(self._n)]
        if len(self._edges) <= 12:
            parts.append(repr(list(self._edges)))
        else:
            parts.append(f"<{len(self._edges)} edges>")
        if self._directed:
            parts.append("directed=True")
        if self._colors is not None:
            parts.append("colors=...")
        if self._edge_colors is not None:
            parts.append("edge_colors=...")
        return f"Graph({', '.join(parts)})"

    def to_networkx(self, *, color_attr="color"):
        """A ``networkx.Graph`` (or ``DiGraph``), with colors stored in the
        `color_attr` node and edge attribute."""
        import networkx

        graph = networkx.DiGraph() if self._directed else networkx.Graph()
        if self._colors is None:
            graph.add_nodes_from(range(self._n))
        else:
            graph.add_nodes_from(
                (v, {color_attr: color}) for v, color in enumerate(self._colors)
            )
        if self._edge_colors is None:
            graph.add_edges_from(self._edges)
        else:
            graph.add_edges_from(
                (u, v, {color_attr: color})
                for (u, v), color in zip(self._edges, self._edge_colors)
            )
        return graph


def _choose_format(directed, edges):
    if directed:
        return "digraph6"
    if any(u == v for u, v in edges):
        return "sparse6"
    return "graph6"


def _encode_prepared(n, edges, directed, format):
    if format is None:
        format = _choose_format(directed, edges)
    elif format not in FORMATS:
        raise ValueError(f"unknown format {format!r}; expected one of {', '.join(FORMATS)}")
    return raw.encode(n, edges, format, directed=directed)


def decode(record):
    """
    Parse one graph6, sparse6 or digraph6 record (``bytes`` or ``str``),
    choosing the format from its first character.

    Examples
    --------
    >>> import canonaut
    >>> canonaut.decode("Bw")
    Graph(3, [(0, 1), (0, 2), (1, 2)])
    >>> canonaut.decode(b"&AO").directed
    True
    """
    if isinstance(record, str):
        record = record.encode("ascii")
    n, edges, directed, _ = raw.parse_record(record)
    return Graph(n, edges, directed=directed)


def _lines(source):
    """Lines of a path, bytes, or binary or text file object."""
    if isinstance(source, (bytes, bytearray, memoryview)):
        yield from bytes(source).splitlines()
    elif isinstance(source, (str, os.PathLike)):
        with open(source, "rb") as file:
            yield from file
    else:
        for line in source:
            yield line.encode("ascii") if isinstance(line, str) else line


def read_graphs(source):
    """
    Iterate over the graphs in a graph6, sparse6 or digraph6 file, one per
    line; the format is detected per record, so a file may mix them.

    Parameters
    ----------
    source : path, bytes, or file object
        A ``str`` or ``os.PathLike`` is a path to open; ``bytes`` is the
        file contents; any other object is iterated for its lines (an open
        binary or text file, or a list of records).

    Yields
    ------
    Graph
        Directed for digraph6 records. Raises ``ValueError`` naming the line
        of the first invalid record. The file is read lazily, so a large
        file is never held in memory.

    Examples
    --------
    >>> import canonaut
    >>> [g.number_of_edges() for g in canonaut.read_graphs(b"Bw\\n:Bf\\n")]
    [3, 1]
    """
    for number, line in enumerate(_lines(source), 1):
        line = line.strip()
        if not line:
            continue
        try:
            n, edges, directed, _ = raw.parse_record(line)
        except ValueError as error:
            raise ValueError(f"line {number}: {error}") from None
        yield Graph(n, edges, directed=directed)
