"""Type stubs for the high-level canonaut API."""

from os import PathLike
from random import Random
from typing import (
    Any,
    BinaryIO,
    Hashable,
    Iterable,
    Iterator,
    Literal,
    Mapping,
    Optional,
    Sequence,
    TypeVar,
    Union,
)

from . import _canonaut as raw

Backend = Literal["auto", "dense", "sparse"]

Node = Hashable
GraphLike = Any  # networkx-like graph, (m, 2) NumPy array, or SciPy sparse matrix
Edges = Union[Iterable[tuple[Node, Node]], GraphLike]
Colors = Union[Mapping[Node, Any], Sequence[Any], str]  # str: attribute name
EdgeColors = Union[Mapping[tuple[Node, Node], Any], Sequence[Any], str]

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

Format = Literal["graph6", "sparse6", "digraph6"]
_G = TypeVar("_G")

class Graph:
    def __init__(
        self,
        n: int,
        edges: Iterable[tuple[int, int]] = ...,
        *,
        directed: bool = ...,
        colors: Optional[Sequence[Any]] = ...,
        edge_colors: Optional[Sequence[Any]] = ...,
    ) -> None: ...
    @property
    def n(self) -> int: ...
    @property
    def directed(self) -> bool: ...
    @property
    def colors(self) -> Optional[tuple[Any, ...]]: ...
    @property
    def edge_colors(self) -> Optional[tuple[Any, ...]]: ...
    def nodes(self) -> range: ...
    def edges(self) -> list[tuple[int, int]]: ...
    def is_directed(self) -> bool: ...
    def is_multigraph(self) -> bool: ...
    def number_of_nodes(self) -> int: ...
    def number_of_edges(self) -> int: ...
    def __len__(self) -> int: ...
    def __eq__(self, other: object) -> bool: ...
    def __hash__(self) -> int: ...
    def to_networkx(self, *, color_attr: str = ...) -> Any: ...

class AutomorphismGroup:
    def __init__(self, raw_group: raw.PermutationGroup, nodes: Iterable[Node]) -> None: ...
    raw: raw.PermutationGroup
    nodes: list[Node]
    @property
    def order(self) -> int: ...
    @property
    def generators(self) -> list[dict[Node, Node]]: ...
    @property
    def orbits(self) -> list[list[Node]]: ...
    def orbit(self, node: Node) -> list[Node]: ...
    def is_trivial(self) -> bool: ...
    def random(self, rng: Optional[Random] = ...) -> dict[Node, Node]: ...
    def __len__(self) -> int: ...
    def __contains__(self, mapping: object) -> bool: ...
    def __getitem__(self, index: int) -> dict[Node, Node]: ...
    def __iter__(self) -> Iterator[dict[Node, Node]]: ...

class CanonResult:
    def __init__(self, raw_result: raw.CanonResult, prepared: Any) -> None: ...
    @property
    def labeling(self) -> list[Node]: ...
    @property
    def positions(self) -> dict[Node, int]: ...
    @property
    def orbits(self) -> list[list[Node]]: ...
    @property
    def canonical_graph(self) -> Graph: ...
    @property
    def canonical_edges(self) -> list[tuple[int, int]]: ...
    @property
    def canonical_edge_colors(self) -> Optional[list[Any]]: ...
    @property
    def backend(self) -> Literal["dense", "sparse"]: ...
    @property
    def group_order(self) -> int: ...
    @property
    def group_size1(self) -> float: ...
    @property
    def group_size2(self) -> int: ...
    @property
    def num_generators(self) -> int: ...
    @property
    def num_orbits(self) -> int: ...
    @property
    def edge_orbits(self) -> list[list[tuple[Node, Node]]]: ...
    @property
    def num_edge_orbits(self) -> int: ...
    @property
    def generators(self) -> list[dict[Node, Node]]: ...
    def automorphism_group(self) -> AutomorphismGroup: ...
    def canonical_bytes(self) -> bytes: ...
    def canonical_hash(self) -> str: ...
    def __eq__(self, other: object) -> bool: ...
    def __hash__(self) -> int: ...

def canonize(
    edges: Edges,
    *,
    nodes: Optional[Iterable[Node]] = ...,
    colors: Optional[Colors] = ...,
    edge_colors: Optional[EdgeColors] = ...,
    directed: bool = ...,
    generators: bool = ...,
    backend: Backend = ...,
) -> CanonResult: ...
def canonize_many(
    graphs: Iterable[Edges],
    *,
    nodes: Optional[Sequence[Optional[Iterable[Node]]]] = ...,
    colors: Union[None, str, Sequence[Optional[Colors]]] = ...,
    edge_colors: Union[None, str, Sequence[Optional[EdgeColors]]] = ...,
    directed: bool = ...,
    generators: bool = ...,
    threads: Optional[int] = ...,
    backend: Backend = ...,
) -> list[CanonResult]: ...
def isomorphism_classes(
    graphs: Iterable[_G],
    *,
    nodes: Optional[Sequence[Optional[Iterable[Node]]]] = ...,
    colors: Union[None, str, Sequence[Optional[Colors]]] = ...,
    edge_colors: Union[None, str, Sequence[Optional[EdgeColors]]] = ...,
    directed: bool = ...,
    threads: Optional[int] = ...,
    backend: Backend = ...,
) -> list[list[_G]]: ...
def unique(
    graphs: Iterable[_G],
    *,
    nodes: Optional[Sequence[Optional[Iterable[Node]]]] = ...,
    colors: Union[None, str, Sequence[Optional[Colors]]] = ...,
    edge_colors: Union[None, str, Sequence[Optional[EdgeColors]]] = ...,
    directed: bool = ...,
    threads: Optional[int] = ...,
    backend: Backend = ...,
) -> list[_G]: ...
def isomorphism(
    graph1: Edges,
    graph2: Edges,
    *,
    nodes1: Optional[Iterable[Node]] = ...,
    nodes2: Optional[Iterable[Node]] = ...,
    colors1: Optional[Colors] = ...,
    colors2: Optional[Colors] = ...,
    edge_colors1: Optional[EdgeColors] = ...,
    edge_colors2: Optional[EdgeColors] = ...,
    directed: bool = ...,
) -> Optional[dict[Node, Node]]: ...
def are_isomorphic(
    edges1: Edges,
    edges2: Edges,
    *,
    nodes1: Optional[Iterable[Node]] = ...,
    nodes2: Optional[Iterable[Node]] = ...,
    colors1: Optional[Colors] = ...,
    colors2: Optional[Colors] = ...,
    edge_colors1: Optional[EdgeColors] = ...,
    edge_colors2: Optional[EdgeColors] = ...,
    directed: bool = ...,
) -> bool: ...
class HypergraphResult:
    def __init__(
        self,
        result: CanonResult,
        nodes: list[Node],
        edge_ids: list[Hashable],
        edge_colors: Optional[list[Any]],
        kernel: int,
    ) -> None: ...
    @property
    def labeling(self) -> list[Node]: ...
    @property
    def positions(self) -> dict[Node, int]: ...
    @property
    def edge_labeling(self) -> list[Hashable]: ...
    @property
    def canonical_hyperedges(self) -> list[tuple[int, ...]]: ...
    @property
    def canonical_edge_colors(self) -> Optional[list[Any]]: ...
    @property
    def orbits(self) -> list[list[Node]]: ...
    @property
    def edge_orbits(self) -> list[list[Hashable]]: ...
    @property
    def num_orbits(self) -> int: ...
    @property
    def num_edge_orbits(self) -> int: ...
    @property
    def group_order(self) -> int: ...
    @property
    def generators(self) -> list[dict[Node, Node]]: ...
    @property
    def backend(self) -> Literal["dense", "sparse"]: ...
    def automorphism_group(self) -> AutomorphismGroup: ...
    def canonical_bytes(self) -> bytes: ...
    def canonical_hash(self) -> str: ...
    def __eq__(self, other: object) -> bool: ...
    def __hash__(self) -> int: ...

def canonize_hypergraph(
    hyperedges: Union[Iterable[Iterable[Node]], Mapping[Hashable, Iterable[Node]]],
    *,
    nodes: Optional[Iterable[Node]] = ...,
    colors: Optional[Union[Mapping[Node, Any], Sequence[Any]]] = ...,
    edge_colors: Optional[Union[Mapping[Hashable, Any], Sequence[Any]]] = ...,
    backend: Backend = ...,
) -> HypergraphResult: ...
def automorphism_group(
    graph: Edges,
    *,
    nodes: Optional[Iterable[Node]] = ...,
    colors: Optional[Colors] = ...,
    edge_colors: Optional[EdgeColors] = ...,
    directed: bool = ...,
) -> AutomorphismGroup: ...
def automorphism_group_order(
    edges: Edges,
    *,
    nodes: Optional[Iterable[Node]] = ...,
    colors: Optional[Colors] = ...,
    edge_colors: Optional[EdgeColors] = ...,
    directed: bool = ...,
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
    as_graph: bool = ...,
    res: int = ...,
    modulus: int = ...,
) -> Iterator[Union[list[tuple[int, int]], bytes, Graph]]: ...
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
def read_graphs(source: Union[str, PathLike[str], bytes, Iterable[Union[bytes, str]]]) -> Iterator[Graph]: ...
def write_graphs(
    graphs: Iterable[Edges],
    destination: Union[str, PathLike[str], BinaryIO],
    format: Optional[Format] = ...,
    *,
    directed: bool = ...,
) -> int: ...
def decode(record: Union[bytes, str]) -> Graph: ...
def encode(
    graph: Edges,
    format: Optional[Format] = ...,
    *,
    nodes: Optional[Iterable[Node]] = ...,
    directed: bool = ...,
) -> bytes: ...
