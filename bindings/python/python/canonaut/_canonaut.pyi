"""Type stubs for the compiled extension (`canonaut.raw`)."""

from typing import Any, Hashable, Iterable, Iterator, Literal, Optional, Union, final

Edge = tuple[int, int]
ColoredEdge = tuple[int, int, int]

@final
class IndexedEdges:
    def __new__(cls, edges: list[Edge]) -> "IndexedEdges": ...
    def __len__(self) -> int: ...
    def __iter__(self) -> Iterator[Edge]: ...
    def tolist(self) -> list[Edge]: ...

Edges = Union[list[Edge], IndexedEdges]

def index_edges(
    edges: Iterable[tuple[Hashable, Hashable]], nodes: Optional[Iterable[Hashable]] = ...
) -> tuple[list[Any], IndexedEdges]: ...
def index_edge_array(
    data: bytes, nodes: Optional[Iterable[Hashable]] = ...
) -> tuple[list[Any], IndexedEdges]: ...
def index_adjacency(
    adjacency: dict[Any, dict[Any, Any]], directed: bool, multigraph: bool
) -> tuple[list[Any], IndexedEdges]: ...

class CanonResult:
    labeling: list[int]
    orbits: list[int]
    canonical_edges: list[Edge]
    canonical_edge_colors: Optional[list[int]]
    group_size1: float
    group_size2: int
    group_order_factors: list[int]
    @property
    def backend(self) -> Literal["dense", "sparse"]: ...
    num_generators: int
    num_orbits: int
    generators: list[list[int]]
    def canonical_bytes(self) -> bytes: ...
    def edge_orbits(self) -> tuple[list[Edge], list[int]]: ...
    @staticmethod
    def _from_state(state: Any) -> "CanonResult": ...

@final
class PermutationGroup:
    def __new__(cls, degree: int, generators: list[list[int]]) -> "PermutationGroup": ...
    @property
    def degree(self) -> int: ...
    @property
    def generators(self) -> list[list[int]]: ...
    @property
    def base(self) -> list[int]: ...
    @property
    def orbit_lengths(self) -> list[int]: ...
    def orbits(self) -> list[int]: ...
    def contains(self, permutation: list[int]) -> bool: ...
    def element(self, index: int) -> Optional[list[int]]: ...

class GraphIter(Iterator[Union[list[Edge], bytes]]):
    def __iter__(self) -> "GraphIter": ...
    def __next__(self) -> Union[list[Edge], bytes]: ...

def canonize(
    n: int,
    edges: Edges,
    *,
    directed: bool = ...,
    generators: bool = ...,
    colors: Optional[list[int]] = ...,
    backend: Literal["auto", "dense", "sparse"] = ...,
) -> CanonResult: ...
def canonize_many(
    graphs: list[
        tuple[int, Edges, bool, Optional[list[int]], Optional[list[int]]]
    ],
    *,
    threads: Optional[int] = ...,
    backend: Literal["auto", "dense", "sparse"] = ...,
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
) -> int: ...
def are_isomorphic(
    n1: int, edges1: Edges, n2: int, edges2: Edges, *, directed: bool = ...
) -> bool: ...
def automorphism_group_order(
    n: int, edges: Edges, *, directed: bool = ..., colors: Optional[list[int]] = ...
) -> int: ...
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
def to_graph6(n: int, edges: Edges) -> bytes: ...
def parse_record(record: bytes) -> tuple[int, list[Edge], bool, str]: ...
def encode(n: int, edges: Edges, format: str, *, directed: bool = ...) -> bytes: ...
def automorphism_group(
    n: int, edges: Edges, *, directed: bool = ..., colors: Optional[list[int]] = ...
) -> PermutationGroup: ...
def automorphism_group_edge_colored(
    n: int,
    edges: list[ColoredEdge],
    *,
    directed: bool = ...,
    colors: Optional[list[int]] = ...,
) -> PermutationGroup: ...
