//! Graph isomorphism, canonical labeling and automorphism groups.
//!
//! `canonaut` is a safe Rust port of the [nauty](https://pallini.di.uniroma1.it/)
//! algorithm (McKay 1981; McKay & Piperno 2014) for computing canonical labelings
//! and automorphism groups of graphs. Two graphs are isomorphic exactly when
//! their canonical forms are equal. Dense and sparse graphs, digraphs, vertex
//! colours, edge colours and multigraphs are supported, along with graph
//! enumeration, graph6/sparse6/digraph6 I/O and permutation groups. The same
//! crate installs the `canonaut` command-line tool, and `pip install canonaut`
//! gives the Python bindings.
//!
//! # Quick start
//!
//! ```rust
//! use canonaut::structs::{CanonautManager, DenseGraph};
//!
//! let vertex_count = 4;
//! let mut graph = DenseGraph::new(vertex_count);
//! graph.add_edge(0, 1);
//! graph.add_edge(1, 2);
//! graph.add_edge(2, 3);
//! graph.add_edge(3, 0);
//!
//! let mut manager = CanonautManager::new(vertex_count).with_canonization();
//! manager.canonize_graph(&graph);
//! assert_eq!(manager.statistics().number_of_orbits, 1); // 4-cycle is vertex-transitive
//! ```
//!
//! # Module overview
//!
//! | Module | Purpose |
//! |--------|---------|
//! | [`structs`] | Graphs and managers: [`structs::CanonautManager`], [`structs::SparseCanonautManager`], [`structs::DenseGraph`], [`structs::SparseGraph`], [`structs::ValidatedGraph`], [`structs::ValidatedSparseGraph`], [`structs::Statistics`] |
//! | [`edge_colored`] | Graphs with coloured edges and multigraphs, by nauty's layering method |
//! | [`enumerate`] | Streaming enumeration of nonisomorphic simple undirected graphs (a port of nauty's `geng`) |
//! | [`group`] | Permutation groups from generators: order, membership, element enumeration |
//! | [`graph6`] | graph6, sparse6 and digraph6 parsers, streaming readers and writers |
//! | [`generators`] | Deterministic test graphs: cycles, paths, random, CFI, Hadamard, Paley |
//! | [`utilities`] | Bit-matrix dimensions: [`utilities::words_needed`] |
//! | [`structs::bitset`] | [`structs::BitSetOpsMSB0`]: MSB-0 bitset operations on `[usize]` |
//! | [`io`] | Deprecated C stdio shims, to be removed in 2.0 |

// The core search routines mirror nauty's C entry points (`nauty()`,
// `refine()`, `targetcell()`, …) argument-for-argument so that the port can be
// diffed against the reference implementation; splitting those signatures into
// parameter structs would obscure that correspondence.  The dispatch vector is
// likewise a direct translation of nauty's `dispatchvec` function pointers.
#![allow(clippy::too_many_arguments, clippy::type_complexity)]

pub(crate) mod bit_ops;
pub(crate) mod consts;
pub mod edge_colored;
pub mod enumerate;
pub mod generators;
pub mod graph6;
pub mod group;
pub mod io;
pub(crate) mod refine;
pub(crate) mod rng;
pub(crate) mod search;
pub(crate) mod simd_ops;
pub(crate) mod sparse;
pub mod structs;
pub(crate) mod support;
pub mod utilities;

#[cfg(test)]
mod test_vectors;
#[cfg(test)]
mod tests;
