"""Automorphism groups with node labels."""

import math
import random as _random


class AutomorphismGroup:
    """The automorphism group of a graph, acting on its nodes.

    Elements are ``{node: image}`` dicts. The group is stored as a
    stabilizer chain, so its order, membership tests and indexing are cheap
    even when the group is far too large to list; iteration produces the
    elements one at a time.

    Attributes
    ----------
    order : int
        Exact group order.
    generators : list[dict]
        Generators, as ``{node: image}`` maps.
    orbits : list[list]
        Orbits of the nodes.
    raw : canonaut.raw.PermutationGroup
        The underlying group on ``0..n-1``; node ``nodes[i]`` is point ``i``.

    Examples
    --------
    >>> import canonaut
    >>> group = canonaut.automorphism_group([("a", "b"), ("b", "c"), ("c", "a")])
    >>> group.order
    6
    >>> {"a": "b", "b": "c", "c": "a"} in group
    True
    >>> len(list(group))
    6
    """

    __slots__ = ("raw", "nodes", "_index", "_order")

    def __init__(self, raw_group, nodes):
        self.raw = raw_group
        self.nodes = list(nodes)
        self._index = None
        self._order = None

    def __reduce__(self):
        return (AutomorphismGroup, (self.raw, self.nodes))

    @property
    def order(self):
        if self._order is None:
            self._order = math.prod(self.raw.orbit_lengths)
        return self._order

    def __len__(self):
        # Raises OverflowError beyond sys.maxsize; use .order there.
        return self.order

    def is_trivial(self):
        return self.order == 1

    def _as_dict(self, permutation):
        nodes = self.nodes
        return {node: nodes[image] for node, image in zip(nodes, permutation)}

    @property
    def generators(self):
        return [self._as_dict(p) for p in self.raw.generators]

    @property
    def orbits(self):
        groups = {}
        for node, representative in zip(self.nodes, self.raw.orbits()):
            groups.setdefault(representative, []).append(node)
        return list(groups.values())

    def orbit(self, node):
        """The nodes that automorphisms map `node` to."""
        index = self._index_of()[node]
        orbits = self.raw.orbits()
        return [other for other, rep in zip(self.nodes, orbits) if rep == orbits[index]]

    def _index_of(self):
        if self._index is None:
            self._index = {node: i for i, node in enumerate(self.nodes)}
        return self._index

    def _permutation(self, mapping):
        index = self._index_of()
        try:
            permutation = [index[mapping[node]] for node in self.nodes]
        except KeyError:
            return None
        if len(mapping) != len(self.nodes):
            return None
        return permutation

    def __contains__(self, mapping):
        """Whether the ``{node: image}`` dict is an automorphism. Nodes
        missing from the dict make it not one."""
        permutation = self._permutation(mapping)
        if permutation is None or len(set(permutation)) != len(permutation):
            return False
        return self.raw.contains(permutation)

    def __getitem__(self, index):
        """The element at `index` in a fixed order, the identity first;
        negative indices count from the end."""
        order = self.order
        if index < 0:
            index += order
        if not 0 <= index < order:
            raise IndexError("group index out of range")
        return self._as_dict(self.raw.element(index))

    def __iter__(self):
        for index in range(self.order):
            yield self._as_dict(self.raw.element(index))

    def random(self, rng=None):
        """A uniformly random element; `rng` is a ``random.Random``."""
        return self[(rng or _random).randrange(self.order)]

    def __repr__(self):
        return f"AutomorphismGroup(order={self.order}, degree={len(self.nodes)})"
