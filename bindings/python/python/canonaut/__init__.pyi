"""Type stubs for the high-level canonaut API."""

from typing import Any, Hashable, Iterable, Iterator, Mapping, Optional, Sequence, Union

from . import _canonaut as raw

Node = Hashable
GraphLike = Any  # anything with .edges() and .nodes(), e.g. networkx.Graph
Edges = Union[Iterable[tuple[Node, Node]], GraphLike]
Colors = Union[Mapping[Node, Any], Sequence[Any]]
EdgeColors = Union[Mapping[tuple[Node, Node], Any], Sequence[Any]]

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

class CanonResult:
    labeling: list[Node]
    orbits: list[list[Node]]
    canonical_edges: list[tuple[int, int]]
    canonical_edge_colors: Optional[list[Any]]
    group_size1: float
    group_size2: int
    num_generators: int
    num_orbits: int
    generators: list[dict[Node, Node]]
    def canonical_bytes(self) -> bytes: ...

def canonize(
    edges: Edges,
    *,
    nodes: Optional[Iterable[Node]] = ...,
    colors: Optional[Colors] = ...,
    edge_colors: Optional[EdgeColors] = ...,
    directed: bool = ...,
    generators: bool = ...,
) -> CanonResult: ...
def canonize_many(
    graphs: Iterable[Edges],
    *,
    nodes: Optional[Sequence[Optional[Iterable[Node]]]] = ...,
    directed: bool = ...,
    generators: bool = ...,
    threads: Optional[int] = ...,
) -> list[CanonResult]: ...
def are_isomorphic(
    edges1: Edges,
    edges2: Edges,
    *,
    nodes1: Optional[Iterable[Node]] = ...,
    nodes2: Optional[Iterable[Node]] = ...,
    directed: bool = ...,
    edge_colors1: Optional[EdgeColors] = ...,
    edge_colors2: Optional[EdgeColors] = ...,
) -> bool: ...
def automorphism_group_order(
    edges: Edges,
    *,
    nodes: Optional[Iterable[Node]] = ...,
    colors: Optional[Colors] = ...,
    edge_colors: Optional[EdgeColors] = ...,
    directed: bool = ...,
) -> Optional[int]: ...
def enumerate_graphs(
    n: int,
    *,
    connected: bool = ...,
    min_edges: int = ...,
    max_edges: Optional[int] = ...,
    min_degree: int = ...,
    max_degree: Optional[int] = ...,
    triangle_free: bool = ...,
    square_free: bool = ...,
    bipartite: bool = ...,
    canonical: bool = ...,
    graph6: bool = ...,
    res: int = ...,
    modulus: int = ...,
) -> Iterator[Union[list[tuple[int, int]], bytes]]: ...
def count_graphs(
    n: int,
    *,
    connected: bool = ...,
    min_edges: int = ...,
    max_edges: Optional[int] = ...,
    min_degree: int = ...,
    max_degree: Optional[int] = ...,
    triangle_free: bool = ...,
    square_free: bool = ...,
    bipartite: bool = ...,
    res: int = ...,
    modulus: int = ...,
) -> tuple[int, list[int]]: ...
def from_graph6(data: Union[bytes, str]) -> list[tuple[int, list[tuple[int, int]]]]: ...
def to_graph6(edges: Edges, *, nodes: Optional[Iterable[Node]] = ...) -> bytes: ...
