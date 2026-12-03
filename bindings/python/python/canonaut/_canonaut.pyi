"""Type stubs for the compiled extension (`canonaut.raw`)."""

from typing import Iterator, Optional, Union

Edge = tuple[int, int]
ColoredEdge = tuple[int, int, int]

class CanonResult:
    labeling: list[int]
    orbits: list[int]
    canonical_edges: list[Edge]
    canonical_edge_colors: Optional[list[int]]
    group_size1: float
    group_size2: int
    num_generators: int
    num_orbits: int
    generators: list[list[int]]
    def canonical_bytes(self) -> bytes: ...

class GraphIter(Iterator[Union[list[Edge], bytes]]):
    def __iter__(self) -> "GraphIter": ...
    def __next__(self) -> Union[list[Edge], bytes]: ...

def canonize(
    n: int,
    edges: list[Edge],
    *,
    directed: bool = ...,
    generators: bool = ...,
    colors: Optional[list[int]] = ...,
) -> CanonResult: ...
def canonize_many(
    graphs: list[tuple[int, list[Edge]]],
    *,
    directed: bool = ...,
    generators: bool = ...,
    threads: Optional[int] = ...,
) -> list[CanonResult]: ...
def canonize_edge_colored(
    n: int,
    edges: list[ColoredEdge],
    *,
    directed: bool = ...,
    generators: bool = ...,
    colors: Optional[list[int]] = ...,
) -> CanonResult: ...
def automorphism_group_order_edge_colored(
    n: int,
    edges: list[ColoredEdge],
    *,
    directed: bool = ...,
    colors: Optional[list[int]] = ...,
) -> Optional[int]: ...
def are_isomorphic(
    n1: int, edges1: list[Edge], n2: int, edges2: list[Edge], *, directed: bool = ...
) -> bool: ...
def automorphism_group_order(
    n: int, edges: list[Edge], *, directed: bool = ..., colors: Optional[list[int]] = ...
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
) -> GraphIter: ...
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
def parse_graph6_lines(data: bytes) -> list[tuple[int, list[Edge]]]: ...
def to_graph6(n: int, edges: list[Edge]) -> bytes: ...
