//! Parsers and writers for nauty's graph6, sparse6 and digraph6 formats
//! (Brendan McKay, `formats.txt` in nauty).
//!
//! graph6 encodes undirected simple graphs, sparse6 undirected graphs as an
//! edge list (loops allowed), and digraph6 directed graphs as a full matrix.
//! All three start with the order `N(n)`; sparse6 records begin with `:` and
//! digraph6 records with `&`. graph6 encoding:
//!   - n ≤ 62:       1 byte  = n + 63
//!   - n ≤ 258047:   byte 126, then 3 bytes each = 6-bit chunk + 63
//!   - larger n:     bytes 126,126, then 6 bytes each = 6-bit chunk + 63
//!
//! Adjacency: upper triangle (j=1..n-1, i=0..j-1), LSB-right packed 6 bits/byte,
//! each byte stored as value + 63.

use crate::structs::graph::{DenseGraph, SparseGraph};
use crate::utilities::words_needed;

/// Why a graph6 record could not be decoded.
#[derive(Debug, PartialEq)]
pub enum Graph6Error {
    /// The record has no bytes.
    EmptyInput,
    /// The record is in another of the three formats than the parser
    /// expects (for example sparse6 given to [`parse_graph6`]), or is
    /// incremental sparse6, which is not supported.
    NotGraph6Format,
    /// A byte outside graph6's printable range `63..=126`.
    InvalidByte(u8),
    /// The record ends before its adjacency is complete.
    UnexpectedEnd,
    /// Bytes follow the adjacency.
    TrailingData,
    /// The unused bits of the last adjacency byte are not zero.
    InvalidPadding,
    /// The order exceeds nauty's limit of about 2^31 vertices, or the
    /// adjacency size overflows this target's `usize`.
    UnsupportedOrder,
}

impl std::fmt::Display for Graph6Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyInput => write!(f, "empty input"),
            Self::NotGraph6Format => write!(
                f,
                "not in the expected format (graph6, sparse6 and digraph6 records start differently)"
            ),
            Self::InvalidByte(b) => write!(f, "invalid graph6 byte: {b}"),
            Self::UnexpectedEnd => write!(f, "unexpected end of data"),
            Self::TrailingData => write!(f, "extra data after graph6 adjacency"),
            Self::InvalidPadding => write!(f, "nonzero graph6 padding bits"),
            Self::UnsupportedOrder => write!(f, "graph order exceeds the supported limit"),
        }
    }
}

impl std::error::Error for Graph6Error {}

/// Strips an optional header such as `>>graph6<<` and trailing CR/LF.
fn trim_record<'a>(input: &'a [u8], header: &[u8]) -> Result<&'a [u8], Graph6Error> {
    let input = input.strip_prefix(header).unwrap_or(input);
    match input
        .iter()
        .rposition(|&byte| byte != b'\n' && byte != b'\r')
    {
        Some(last) => Ok(&input[..=last]),
        None => Err(Graph6Error::EmptyInput),
    }
}

/// Reads the order `N(n)` that starts every graph6, sparse6 and digraph6
/// record and returns it with the bytes after it.
fn split_order(input: &[u8]) -> Result<(usize, &[u8]), Graph6Error> {
    let (size_start, size_end) = match input {
        [] => return Err(Graph6Error::UnexpectedEnd),
        [126, 126, ..] => (2, 8),
        [126, ..] => (1, 4),
        _ => (0, 1),
    };
    let size_bytes = input
        .get(size_start..size_end)
        .ok_or(Graph6Error::UnexpectedEnd)?;
    // An order field holds up to 36 bits, more than a 32-bit `usize`.
    let mut vertex_count = 0u64;
    for &byte in size_bytes {
        if !(63..=126).contains(&byte) {
            return Err(Graph6Error::InvalidByte(byte));
        }
        vertex_count = (vertex_count << 6) | u64::from(byte - 63);
    }
    if vertex_count > crate::consts::ALGORITHM_INFINITY as u64 - 2 {
        return Err(Graph6Error::UnsupportedOrder);
    }
    Ok((vertex_count as usize, &input[size_end..]))
}

/// Checks that `data` is exactly the `bits` bits of a record body, six to a
/// byte, with zero padding.
fn check_body(data: &[u8], bits: usize) -> Result<(), Graph6Error> {
    let required_bytes = bits.div_ceil(6);
    if data.len() < required_bytes {
        return Err(Graph6Error::UnexpectedEnd);
    }
    if data.len() > required_bytes {
        return Err(Graph6Error::TrailingData);
    }
    // Validate each byte once before allocating. Invalid or truncated input
    // cannot trigger large allocations.
    if let Some(&byte) = data.iter().find(|&&byte| !(63..=126).contains(&byte)) {
        return Err(Graph6Error::InvalidByte(byte));
    }
    let padding = (6 - bits % 6) % 6;
    if padding != 0 && (data[required_bytes - 1] - 63) & ((1 << padding) - 1) != 0 {
        return Err(Graph6Error::InvalidPadding);
    }
    Ok(())
}

/// An `n`-vertex adjacency matrix, or `UnsupportedOrder` if its size
/// overflows.
fn zeroed_matrix(vertex_count: usize) -> Result<(Vec<usize>, u32), Graph6Error> {
    let words_per_vertex = words_needed(vertex_count) as u32;
    let graph_words = vertex_count
        .checked_mul(words_per_vertex as usize)
        .filter(|&words| words <= isize::MAX as usize / size_of::<usize>())
        .ok_or(Graph6Error::UnsupportedOrder)?;
    Ok((vec![0usize; graph_words], words_per_vertex))
}

/// Parse one graph6 string (bytes, no trailing newline required) into a `DenseGraph`.
pub fn parse_graph6(input: &[u8]) -> Result<DenseGraph, Graph6Error> {
    let input = trim_record(input, b">>graph6<<")?;
    // sparse6 starts with ':', digraph6 with '&'.
    if matches!(input[0], b':' | b'&') {
        return Err(Graph6Error::NotGraph6Format);
    }
    let (vertex_count, adjacency_data) = split_order(input)?;
    let adjacency_bits = vertex_count
        .checked_mul(vertex_count.saturating_sub(1))
        .ok_or(Graph6Error::UnsupportedOrder)?
        / 2;
    check_body(adjacency_data, adjacency_bits)?;
    let (mut adjacency, words_per_vertex) = zeroed_matrix(vertex_count)?;
    let words = words_per_vertex as usize;
    let bits = usize::BITS as usize;
    let top = 1usize << (bits - 1);

    // Bits run down the columns of the upper triangle: (0,1), (0,2), (1,2),
    // (0,3), ... Walk them with a running (row, column) instead of deriving
    // both from a bit index.
    let (mut row, mut column) = (0usize, 1usize);
    'data: for &byte in adjacency_data {
        let sextet = byte - 63;
        for shift in (0..6).rev() {
            if column >= vertex_count {
                break 'data;
            }
            if (sextet >> shift) & 1 == 1 {
                adjacency[row * words + column / bits] |= top >> (column % bits);
                adjacency[column * words + row / bits] |= top >> (row % bits);
            }
            row += 1;
            if row == column {
                row = 0;
                column += 1;
            }
        }
    }

    Ok(DenseGraph {
        adjacency,
        number_of_vertices: vertex_count as u32,
        words_per_vertex,
        directed: false,
        colors: None,
    })
}

/// Parse all graphs from a graph6 file (one graph per line).
pub fn parse_graph6_file(contents: &[u8]) -> Vec<Result<DenseGraph, Graph6Error>> {
    contents
        .split(|&byte| byte == b'\n')
        .filter(|line| !line.is_empty() && *line != b"\r")
        .map(parse_graph6)
        .collect()
}

/// Parse one digraph6 record (`&` followed by the order and the full
/// adjacency matrix, row by row) into a directed `DenseGraph`. Loops are
/// allowed. An optional `>>digraph6<<` header is skipped.
///
/// ```
/// use canonaut::graph6::parse_digraph6;
/// let graph = parse_digraph6(b"&AO").unwrap(); // the arc 0 -> 1
/// assert!(graph.is_directed());
/// assert!(graph.has_edge(0, 1) && !graph.has_edge(1, 0));
/// ```
pub fn parse_digraph6(input: &[u8]) -> Result<DenseGraph, Graph6Error> {
    let input = trim_record(input, b">>digraph6<<")?;
    let input = input
        .strip_prefix(b"&")
        .ok_or(Graph6Error::NotGraph6Format)?;
    let (vertex_count, data) = split_order(input)?;
    let bits = vertex_count
        .checked_mul(vertex_count)
        .ok_or(Graph6Error::UnsupportedOrder)?;
    check_body(data, bits)?;
    let (mut adjacency, words_per_vertex) = zeroed_matrix(vertex_count)?;
    let words = words_per_vertex as usize;
    let word_bits = usize::BITS as usize;
    let top = 1usize << (word_bits - 1);
    let (mut row, mut column) = (0usize, 0usize);
    'data: for &byte in data {
        let sextet = byte - 63;
        for shift in (0..6).rev() {
            if row >= vertex_count {
                break 'data;
            }
            if (sextet >> shift) & 1 == 1 {
                adjacency[row * words + column / word_bits] |= top >> (column % word_bits);
            }
            column += 1;
            if column == vertex_count {
                column = 0;
                row += 1;
            }
        }
    }
    Ok(DenseGraph {
        adjacency,
        number_of_vertices: vertex_count as u32,
        words_per_vertex,
        directed: true,
        colors: None,
    })
}

/// Number of bits sparse6 uses for a vertex number: enough for `n - 1`.
fn sparse6_width(vertex_count: usize) -> u32 {
    usize::BITS - vertex_count.saturating_sub(1).leading_zeros()
}

/// Parse one sparse6 record (`:` followed by the order and an edge list)
/// into a `SparseGraph`, without building an adjacency matrix. Loops are
/// kept (enable digraph mode on the manager for them, which it does on its
/// own); parallel edges are merged. An optional `>>sparse6<<` header is
/// skipped. Incremental sparse6 (`;`) is not supported.
///
/// The record does not bound the order: `:~~@?????` asks for 2^30 vertices
/// and allocates two `n`-element vectors. Use [`parse_sparse6_limited`] for
/// untrusted input.
///
/// ```
/// use canonaut::graph6::parse_sparse6;
/// let graph = parse_sparse6(b":Bf").unwrap(); // the edge {0, 1}
/// assert_eq!(graph.neighbors(0), [1]);
/// assert_eq!(graph.neighbors(1), [0]);
/// ```
pub fn parse_sparse6(input: &[u8]) -> Result<SparseGraph, Graph6Error> {
    parse_sparse6_limited(input, usize::MAX)
}

/// An order limit for [`parse_sparse6_limited`] and [`parse_record_limited`]
/// that suits untrusted input: 2^20 vertices, about 12 MB per record on a
/// 64-bit target.
pub const UNTRUSTED_ORDER_LIMIT: usize = 1 << 20;

/// Like [`parse_sparse6`], but returns [`Graph6Error::UnsupportedOrder`]
/// before allocating if the order exceeds both `order_limit` and the number
/// of bits in the record's edge list. Memory is then linear in
/// `order_limit` plus the length of the record.
///
/// An edge takes more than one bit per endpoint, so a graph without isolated
/// vertices always has fewer vertices than bits and is accepted at any size.
///
/// ```
/// use canonaut::graph6::{Graph6Error, UNTRUSTED_ORDER_LIMIT, parse_sparse6_limited};
/// let record = b":~~@?????"; // 2^30 vertices, no edges
/// assert_eq!(
///     parse_sparse6_limited(record, UNTRUSTED_ORDER_LIMIT),
///     Err(Graph6Error::UnsupportedOrder)
/// );
/// ```
pub fn parse_sparse6_limited(input: &[u8], order_limit: usize) -> Result<SparseGraph, Graph6Error> {
    let input = trim_record(input, b">>sparse6<<")?;
    let input = input
        .strip_prefix(b":")
        .ok_or(Graph6Error::NotGraph6Format)?;
    let (vertex_count, data) = split_order(input)?;
    if let Some(&byte) = data.iter().find(|&&byte| !(63..=126).contains(&byte)) {
        return Err(Graph6Error::InvalidByte(byte));
    }
    let width = sparse6_width(vertex_count);
    let total_bits = data
        .len()
        .checked_mul(6)
        .ok_or(Graph6Error::UnsupportedOrder)?;
    if vertex_count > order_limit.max(total_bits) {
        return Err(Graph6Error::UnsupportedOrder);
    }
    let bit = |index: usize| ((data[index / 6] - 63) >> (5 - index % 6)) & 1;
    // As in nauty: each item is one bit b and a `width`-bit vertex x. b = 1
    // moves to the next vertex v; x > v jumps to x; otherwise {x, v} is an
    // edge. Items that would run past the data, and edges at v >= n, which
    // only padding produces, are ignored.
    let mut edges = Vec::new();
    let (mut position, mut v) = (0usize, 0usize);
    while position + 1 + width as usize <= total_bits {
        if bit(position) == 1 {
            v += 1;
        }
        let mut x = 0usize;
        for offset in 1..=width as usize {
            x = (x << 1) | bit(position + offset) as usize;
        }
        position += 1 + width as usize;
        if x > v {
            v = x;
        } else if v < vertex_count {
            edges.push((x, v));
        }
    }
    Ok(SparseGraph::from_edges(vertex_count, &edges))
}

/// Writes the order `N(n)` into `buffer` and returns the number of bytes.
fn encode_order(n: usize, buffer: &mut [u8; 8]) -> usize {
    if n <= 62 {
        buffer[0] = n as u8 + 63;
        1
    } else {
        let (start, chunks) = if n <= 258047 { (1, 3) } else { (2, 6) };
        buffer[..start].fill(126);
        for i in 0..chunks {
            buffer[start + i] = (((n as u64) >> (6 * (chunks - 1 - i))) & 63) as u8 + 63;
        }
        start + chunks
    }
}

/// Packs bits six to a byte and writes them through a small buffer.
struct SextetWriter<'a, W: std::io::Write> {
    writer: &'a mut W,
    buffer: [u8; 512],
    used: usize,
    byte: u8,
    bits: u32,
}

impl<'a, W: std::io::Write> SextetWriter<'a, W> {
    fn new(writer: &'a mut W, prefix: &[u8]) -> Self {
        let mut buffer = [0u8; 512];
        buffer[..prefix.len()].copy_from_slice(prefix);
        Self {
            writer,
            buffer,
            used: prefix.len(),
            byte: 0,
            bits: 0,
        }
    }

    fn push(&mut self, bit: bool) -> std::io::Result<()> {
        self.byte = (self.byte << 1) | bit as u8;
        self.bits += 1;
        if self.bits == 6 {
            self.buffer[self.used] = self.byte + 63;
            self.used += 1;
            if self.used == self.buffer.len() {
                self.writer.write_all(&self.buffer)?;
                self.used = 0;
            }
            self.bits = 0;
            self.byte = 0;
        }
        Ok(())
    }

    fn push_number(&mut self, value: usize, width: u32) -> std::io::Result<()> {
        for shift in (0..width).rev() {
            self.push((value >> shift) & 1 == 1)?;
        }
        Ok(())
    }

    /// Bits still missing from the current byte.
    fn missing(&self) -> u32 {
        if self.bits == 0 { 0 } else { 6 - self.bits }
    }

    fn finish(mut self) -> std::io::Result<()> {
        if self.bits != 0 {
            while self.bits != 0 {
                self.push(false)?;
            }
        }
        self.buffer[self.used] = b'\n';
        self.used += 1;
        self.writer.write_all(&self.buffer[..self.used])
    }
}

/// Write a graph or digraph as one digraph6 record, including a newline.
/// Every entry of the adjacency matrix is written, so an undirected graph
/// gives a symmetric matrix and loops are kept. Vertex colours are not
/// encoded.
pub fn write_digraph6(graph: &DenseGraph, writer: &mut impl std::io::Write) -> std::io::Result<()> {
    let n = graph.number_of_vertices as usize;
    let words = words_needed(n);
    if graph.words_per_vertex as usize != words
        || n.checked_mul(words) != Some(graph.adjacency.len())
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "digraph6 requires a valid adjacency matrix",
        ));
    }
    let mut prefix = [b'&'; 9];
    let mut order = [0u8; 8];
    let length = encode_order(n, &mut order);
    prefix[1..=length].copy_from_slice(&order[..length]);
    let mut out = SextetWriter::new(writer, &prefix[..=length]);
    let word_bits = usize::BITS as usize;
    for row in graph.adjacency.chunks_exact(words.max(1)).take(n) {
        for column in 0..n {
            out.push((row[column / word_bits] >> (word_bits - 1 - column % word_bits)) & 1 == 1)?;
        }
    }
    out.finish()
}

/// Write an undirected graph as one sparse6 record, including a newline,
/// with the same bytes as nauty's writer. Neighbor lists need not be
/// sorted, but must be symmetric; loops are written. Directed graphs have
/// no sparse6 form: use [`write_digraph6`] with
/// [`DenseGraph::from_sparse`](crate::structs::DenseGraph::from_sparse).
///
/// ```
/// use canonaut::graph6::{parse_sparse6, write_sparse6};
/// use canonaut::structs::SparseGraph;
/// let graph = SparseGraph::from_edges(4, &[(0, 1), (2, 3), (1, 2)]);
/// let mut record = Vec::new();
/// write_sparse6(&graph, &mut record).unwrap();
/// assert_eq!(parse_sparse6(&record).unwrap(), graph);
/// ```
pub fn write_sparse6(graph: &SparseGraph, writer: &mut impl std::io::Write) -> std::io::Result<()> {
    let n = graph.number_of_vertices as usize;
    let invalid =
        |message: &str| std::io::Error::new(std::io::ErrorKind::InvalidInput, message.to_owned());
    if graph.edge_indices.len() < n || graph.vertex_out_degrees.len() < n {
        return Err(invalid(
            "sparse vertex arrays are shorter than the vertex count",
        ));
    }
    // Rows as (start, end) ranges, checked before any are read.
    let mut rows = Vec::with_capacity(n);
    for v in 0..n {
        let degree = graph.vertex_out_degrees[v] as usize;
        let start = if degree == 0 {
            0
        } else {
            graph.edge_indices[v]
        };
        match start.checked_add(degree) {
            Some(end) if end <= graph.adjacency_list.len() => rows.push(start..end),
            _ => return Err(invalid("sparse row is outside adjacency storage")),
        }
    }
    // Each edge {i, j} with i <= j, from j's list and from i's, sorted.
    let mut upper = Vec::new();
    let mut lower = Vec::new();
    for (v, row) in rows.iter().enumerate() {
        for &w in &graph.adjacency_list[row.clone()] {
            let w = w as usize;
            if w >= n {
                return Err(invalid("sparse neighbor is outside the vertex range"));
            }
            if w <= v {
                upper.push((v, w));
            }
            if w >= v {
                lower.push((w, v));
            }
        }
    }
    upper.sort_unstable();
    upper.dedup();
    lower.sort_unstable();
    lower.dedup();
    if upper != lower {
        return Err(invalid("sparse6 requires symmetric neighbor lists"));
    }

    let mut prefix = [b':'; 9];
    let mut order = [0u8; 8];
    let length = encode_order(n, &mut order);
    prefix[1..=length].copy_from_slice(&order[..length]);
    let mut out = SextetWriter::new(writer, &prefix[..=length]);
    let width = sparse6_width(n);
    // nauty's encoding: edges by larger endpoint j, then smaller endpoint i.
    let mut last = 0usize;
    for &(j, i) in &upper {
        if j == last {
            out.push(false)?;
        } else {
            out.push(true)?;
            if j > last + 1 {
                out.push_number(j, width)?;
                out.push(false)?;
            }
            last = j;
        }
        out.push_number(i, width)?;
    }
    // Pad with 1 bits, which decode as moves past the last vertex. When a
    // padding item could decode as the loop {n-1, n-1} (n a power of two
    // below 64, the current vertex n-2), start the padding with a 0 bit.
    let missing = out.missing();
    if missing != 0 {
        let special = width < 6 && n == 1 << width && last + 2 == n && missing > width;
        for index in 0..missing {
            out.push(!(special && index == 0))?;
        }
    }
    out.finish()
}

/// One record of a graph6, sparse6 or digraph6 file.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Record {
    /// A graph6 record: an undirected graph without loops.
    Graph6(DenseGraph),
    /// A digraph6 record: a directed graph, possibly with loops.
    Digraph6(DenseGraph),
    /// A sparse6 record: an undirected graph, possibly with loops.
    Sparse6(SparseGraph),
}

impl Record {
    /// Number of vertices.
    pub fn number_of_vertices(&self) -> usize {
        match self {
            Self::Graph6(graph) | Self::Digraph6(graph) => graph.number_of_vertices(),
            Self::Sparse6(graph) => graph.number_of_vertices as usize,
        }
    }

    /// Writes the graph back in its own format, including a newline.
    pub fn write(&self, writer: &mut impl std::io::Write) -> std::io::Result<()> {
        match self {
            Self::Graph6(graph) => write_graph6(graph, writer),
            Self::Digraph6(graph) => write_digraph6(graph, writer),
            Self::Sparse6(graph) => write_sparse6(graph, writer),
        }
    }
}

/// Parse one record, choosing the format from its first byte (after an
/// optional `>>graph6<<`, `>>sparse6<<` or `>>digraph6<<` header): `:` is
/// sparse6, `&` is digraph6, anything else graph6.
///
/// ```
/// use canonaut::graph6::{parse_record, Record};
/// assert!(matches!(parse_record(b"Bw").unwrap(), Record::Graph6(_)));
/// assert!(matches!(parse_record(b":Bf").unwrap(), Record::Sparse6(_)));
/// assert!(matches!(parse_record(b"&BO?").unwrap(), Record::Digraph6(_)));
/// ```
pub fn parse_record(input: &[u8]) -> Result<Record, Graph6Error> {
    parse_record_limited(input, usize::MAX)
}

/// Like [`parse_record`], but parses sparse6 with
/// [`parse_sparse6_limited`], so that a short record cannot ask for a huge
/// allocation. graph6 and digraph6 records spell out the whole matrix and
/// need no limit.
pub fn parse_record_limited(input: &[u8], order_limit: usize) -> Result<Record, Graph6Error> {
    let mut body = input;
    for header in [&b">>graph6<<"[..], b">>sparse6<<", b">>digraph6<<"] {
        if let Some(rest) = input.strip_prefix(header) {
            body = rest;
        }
    }
    match body.first() {
        Some(b':') => parse_sparse6_limited(body, order_limit).map(Record::Sparse6),
        Some(b'&') => parse_digraph6(body).map(Record::Digraph6),
        _ => parse_graph6(body).map(Record::Graph6),
    }
}

/// Lines of a reader, without the newline, skipping blank lines.
struct Lines<R> {
    reader: R,
    line: Vec<u8>,
    line_number: usize,
    failed: bool,
}

impl<R: std::io::BufRead> Lines<R> {
    fn new(reader: R) -> Self {
        Self {
            reader,
            line: Vec::new(),
            line_number: 0,
            failed: false,
        }
    }

    /// The next non-blank line and its 1-based number.
    fn next_line(&mut self) -> Option<Result<(usize, &[u8]), Graph6ReadError>> {
        loop {
            if self.failed {
                return None;
            }
            self.line.clear();
            match self.reader.read_until(b'\n', &mut self.line) {
                Ok(0) => return None,
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => {
                    self.failed = true;
                    return Some(Err(Graph6ReadError::Io(error)));
                }
            }
            self.line_number += 1;
            let record = self.line.strip_suffix(b"\n").unwrap_or(&self.line);
            if !record.is_empty() && record != b"\r" {
                break;
            }
        }
        let record = self.line.strip_suffix(b"\n").unwrap_or(&self.line);
        Some(Ok((self.line_number, record)))
    }
}

/// Streams records from input in any mix of graph6, sparse6 and digraph6,
/// one per line, like [`Graph6Reader`] does for graph6.
///
/// ```
/// use canonaut::graph6::{Record, RecordReader};
/// let input = &b"Bw\n:Bf\n&BO?\n"[..];
/// let orders: Vec<usize> = RecordReader::new(input)
///     .map(|record| record.unwrap().number_of_vertices())
///     .collect();
/// assert_eq!(orders, [3, 3, 3]);
/// ```
pub struct RecordReader<R> {
    lines: Lines<R>,
}

impl<R: std::io::BufRead> RecordReader<R> {
    /// Wraps a buffered reader.
    pub fn new(reader: R) -> Self {
        Self {
            lines: Lines::new(reader),
        }
    }

    /// Returns the underlying reader.
    pub fn into_inner(self) -> R {
        self.lines.reader
    }
}

impl<R: std::io::BufRead> Iterator for RecordReader<R> {
    type Item = Result<Record, Graph6ReadError>;

    fn next(&mut self) -> Option<Self::Item> {
        Some(self.lines.next_line()?.and_then(|(line, record)| {
            parse_record(record).map_err(|error| Graph6ReadError::Parse { line, error })
        }))
    }
}

/// Why [`Graph6Reader`] could not produce the next graph.
#[derive(Debug)]
#[non_exhaustive]
pub enum Graph6ReadError {
    /// Reading from the underlying source failed.
    Io(std::io::Error),
    /// The record on `line` (1-based, counting every physical line) is invalid.
    Parse {
        /// 1-based line number.
        line: usize,
        /// What was wrong with the record.
        error: Graph6Error,
    },
}

impl std::fmt::Display for Graph6ReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => write!(f, "reading graph6 input: {error}"),
            Self::Parse { line, error } => write!(f, "graph6 line {line}: {error}"),
        }
    }
}

impl std::error::Error for Graph6ReadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Parse { error, .. } => Some(error),
        }
    }
}

/// Streams graphs from graph6 input, one record per line, without reading the
/// whole input into memory. Blank lines are skipped, as in
/// [`parse_graph6_file`]. An invalid record is reported with its line number
/// and reading continues with the next line; an I/O error is returned once,
/// after which the iterator ends.
///
/// ```
/// use canonaut::graph6::Graph6Reader;
/// let input = &b"A_\nBw\n\nCF\n"[..];
/// let orders: Vec<usize> = Graph6Reader::new(input)
///     .map(|graph| graph.unwrap().number_of_vertices())
///     .collect();
/// assert_eq!(orders, [2, 3, 4]);
/// ```
pub struct Graph6Reader<R> {
    lines: Lines<R>,
}

impl<R: std::io::BufRead> Graph6Reader<R> {
    /// Wraps a buffered reader, e.g. `BufReader::new(File::open(path)?)` or
    /// `std::io::stdin().lock()`.
    pub fn new(reader: R) -> Self {
        Self {
            lines: Lines::new(reader),
        }
    }

    /// Returns the underlying reader.
    pub fn into_inner(self) -> R {
        self.lines.reader
    }
}

impl<R: std::io::BufRead> Iterator for Graph6Reader<R> {
    type Item = Result<DenseGraph, Graph6ReadError>;

    fn next(&mut self) -> Option<Self::Item> {
        Some(self.lines.next_line()?.and_then(|(line, record)| {
            parse_graph6(record).map_err(|error| Graph6ReadError::Parse { line, error })
        }))
    }
}

/// Write a simple undirected graph as one graph6 record, including a newline.
/// Directed graphs and self-loops return `InvalidInput`. Vertex colours are
/// not encoded by graph6.
pub fn write_graph6(graph: &DenseGraph, writer: &mut impl std::io::Write) -> std::io::Result<()> {
    let n = graph.number_of_vertices as usize;
    let words = words_needed(n);
    let invalid = || {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "graph6 requires a valid simple undirected graph",
        )
    };
    if graph.directed
        || graph.words_per_vertex as usize != words
        || n.checked_mul(words) != Some(graph.adjacency.len())
    {
        return Err(invalid());
    }
    let used = n % usize::BITS as usize;
    if used != 0
        && graph
            .adjacency
            .chunks_exact(words)
            .any(|row| row[words - 1] & (usize::MAX >> used) != 0)
    {
        return Err(invalid());
    }
    if (0..n).any(|v| {
        graph.has_edge(v, v) || (0..v).any(|u| graph.has_edge(u, v) != graph.has_edge(v, u))
    }) {
        return Err(invalid());
    }
    write_graph6_adjacency(&graph.adjacency, n, writer)
}

pub(crate) fn write_graph6_adjacency(
    adjacency: &[usize],
    n: usize,
    writer: &mut impl std::io::Write,
) -> std::io::Result<()> {
    let mut buffer = [0u8; 512];
    let mut used = if n <= 62 {
        buffer[0] = n as u8 + 63;
        1
    } else {
        let (start, chunks) = if n <= 258047 { (1, 3) } else { (2, 6) };
        buffer[..start].fill(126);
        for i in 0..chunks {
            buffer[start + i] = (((n as u64) >> (6 * (chunks - 1 - i))) & 63) as u8 + 63;
        }
        start + chunks
    };
    let words = words_needed(n);
    let mut byte = 0u8;
    let mut bits = 0;
    for v in 1..n {
        for u in 0..v {
            byte = (byte << 1)
                | ((adjacency[u * words + v / usize::BITS as usize]
                    >> (usize::BITS as usize - 1 - v % usize::BITS as usize))
                    & 1) as u8;
            bits += 1;
            if bits == 6 {
                buffer[used] = byte + 63;
                used += 1;
                if used == buffer.len() {
                    writer.write_all(&buffer)?;
                    used = 0;
                }
                bits = 0;
                byte = 0;
            }
        }
    }
    if bits != 0 {
        buffer[used] = (byte << (6 - bits)) + 63;
        used += 1;
    }
    writer.write_all(&buffer[..used])?;
    writer.write_all(b"\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::structs::BitSetOpsMSB0;
    use crate::structs::graph::get_graph_row;

    fn edge(graph: &DenseGraph, row: usize, column: usize) -> bool {
        get_graph_row(&graph.adjacency, row, graph.words_per_vertex).is_bit_set(column)
    }

    fn edge_count(graph: &DenseGraph) -> usize {
        let vertex_count = graph.number_of_vertices as usize;
        (0..vertex_count)
            .flat_map(|row| (row + 1..vertex_count).map(move |column| (row, column)))
            .filter(|&(row, column)| edge(graph, row, column))
            .count()
    }

    // --- n encoding ---

    #[test]
    fn empty_graph_n0() {
        // '?' = 63 = n + 63 → n=0
        let graph = parse_graph6(b"?").unwrap();
        assert_eq!(graph.number_of_vertices, 0);
        assert!(graph.adjacency.is_empty());
    }

    #[test]
    fn single_vertex_n1() {
        // '@' = 64 → n=1, no adjacency bits
        let graph = parse_graph6(b"@").unwrap();
        assert_eq!(graph.number_of_vertices, 1);
        assert_eq!(edge_count(&graph), 0);
    }

    // --- small well-known graphs ---

    #[test]
    fn k2_complete() {
        // 'A' → n=2; '_' = 95, 95-63=32=0b100000, bit5=1 → edge(0,1)
        let graph = parse_graph6(b"A_").unwrap();
        assert_eq!(graph.number_of_vertices, 2);
        assert!(edge(&graph, 0, 1));
        assert!(edge(&graph, 1, 0));
        assert_eq!(edge_count(&graph), 1);
    }

    #[test]
    fn empty_n2() {
        // 'A' → n=2; '?' = 63, bits=0 → no edges
        let graph = parse_graph6(b"A?").unwrap();
        assert_eq!(graph.number_of_vertices, 2);
        assert!(!edge(&graph, 0, 1));
        assert_eq!(edge_count(&graph), 0);
    }

    #[test]
    fn k3_complete() {
        // 'B' → n=3; 'w' = 119, 119-63=56=0b111000 → all 3 edges set
        let graph = parse_graph6(b"Bw").unwrap();
        assert_eq!(graph.number_of_vertices, 3);
        assert!(edge(&graph, 0, 1));
        assert!(edge(&graph, 0, 2));
        assert!(edge(&graph, 1, 2));
        assert_eq!(edge_count(&graph), 3);
    }

    #[test]
    fn path_p3() {
        // 'B' → n=3; 'g' = 103, 103-63=40=0b101000 → edges (0,1) and (1,2)
        let graph = parse_graph6(b"Bg").unwrap();
        assert_eq!(graph.number_of_vertices, 3);
        assert!(edge(&graph, 0, 1));
        assert!(!edge(&graph, 0, 2));
        assert!(edge(&graph, 1, 2));
        assert_eq!(edge_count(&graph), 2);
    }

    #[test]
    fn k4_complete() {
        // 'C' → n=4; '~' = 126, 126-63=63=0b111111 → all 6 edges
        let graph = parse_graph6(b"C~").unwrap();
        assert_eq!(graph.number_of_vertices, 4);
        for row in 0..4 {
            for column in 0..4 {
                assert_eq!(
                    edge(&graph, row, column),
                    row != column,
                    "K4 edge({row},{column})"
                );
            }
        }
        assert_eq!(edge_count(&graph), 6);
    }

    #[test]
    fn cycle_c4() {
        // 'C' → n=4; 'l' = 108, 108-63=45=0b101101
        // bits: (0,1)=1, (0,2)=0, (1,2)=1, (0,3)=1, (1,3)=0, (2,3)=1
        // edges: 0-1, 1-2, 0-3, 2-3  → 4-cycle 0-1-2-3-0
        let graph = parse_graph6(b"Cl").unwrap();
        assert_eq!(graph.number_of_vertices, 4);
        assert!(edge(&graph, 0, 1));
        assert!(!edge(&graph, 0, 2));
        assert!(edge(&graph, 1, 2));
        assert!(edge(&graph, 0, 3));
        assert!(!edge(&graph, 1, 3));
        assert!(edge(&graph, 2, 3));
        assert_eq!(edge_count(&graph), 4);
    }

    #[test]
    fn undirected_symmetry() {
        // Every parsed graph must have a symmetric adjacency matrix
        for g6_string in [b"A_".as_ref(), b"Bw", b"Bg", b"C~", b"Cl"] {
            let graph = parse_graph6(g6_string).unwrap();
            let vertex_count = graph.number_of_vertices as usize;
            for row in 0..vertex_count {
                for column in 0..vertex_count {
                    assert_eq!(
                        edge(&graph, row, column),
                        edge(&graph, column, row),
                        "symmetry failed for {:?} at ({row},{column})",
                        std::str::from_utf8(g6_string)
                    );
                }
            }
        }
    }

    #[test]
    fn header_stripped() {
        let with_header = b">>graph6<<A_";
        let without = b"A_";
        let parsed_with_header = parse_graph6(with_header).unwrap();
        let parsed_without_header = parse_graph6(without).unwrap();
        assert_eq!(
            parsed_with_header.number_of_vertices,
            parsed_without_header.number_of_vertices
        );
        assert_eq!(
            parsed_with_header.adjacency,
            parsed_without_header.adjacency
        );
    }

    #[test]
    fn trailing_newline_stripped() {
        let with_newline = parse_graph6(b"Bw\n").unwrap();
        let without_newline = parse_graph6(b"Bw").unwrap();
        assert_eq!(with_newline.adjacency, without_newline.adjacency);
    }

    #[test]
    fn multiline_file() {
        // Three graphs: n=2 empty, K2, K3
        let file_contents = b"A?\nA_\nBw\n";
        let results = parse_graph6_file(file_contents);
        assert_eq!(results.len(), 3);
        assert_eq!(results[0].as_ref().unwrap().number_of_vertices, 2);
        assert_eq!(edge_count(results[0].as_ref().unwrap()), 0);
        assert_eq!(edge_count(results[1].as_ref().unwrap()), 1);
        assert_eq!(edge_count(results[2].as_ref().unwrap()), 3);
    }

    // --- error cases ---

    #[test]
    fn err_empty() {
        assert_eq!(parse_graph6(b""), Err(Graph6Error::EmptyInput));
        assert_eq!(parse_graph6(b"\n"), Err(Graph6Error::EmptyInput));
    }

    #[test]
    fn err_sparse6_prefix() {
        assert_eq!(parse_graph6(b":Bw"), Err(Graph6Error::NotGraph6Format));
    }

    #[test]
    fn err_digraph6_prefix() {
        assert_eq!(parse_graph6(b"&Bw"), Err(Graph6Error::NotGraph6Format));
    }

    #[test]
    fn err_invalid_byte() {
        // 'B' → n=3; space (0x20=32) is < 63 → invalid adjacency byte
        assert_eq!(parse_graph6(b"B\x20"), Err(Graph6Error::InvalidByte(0x20)));
    }

    #[test]
    fn reject_truncated_or_extra_adjacency() {
        for input in [b"A".as_slice(), b"D~", b"~??~"] {
            assert_eq!(parse_graph6(input), Err(Graph6Error::UnexpectedEnd));
        }
        for input in [b"A?trailing".as_slice(), b"??", b"@?"] {
            assert_eq!(parse_graph6(input), Err(Graph6Error::TrailingData));
        }
        assert_eq!(parse_graph6(b"A@"), Err(Graph6Error::InvalidPadding));
    }

    #[test]
    fn reject_invalid_order_bytes_without_arithmetic_overflow() {
        for byte in (0..=255u8).filter(|b| !(63..=126).contains(b)) {
            if byte != b'\n' && byte != b'\r' && byte != b':' && byte != b'&' {
                assert_eq!(parse_graph6(&[byte]), Err(Graph6Error::InvalidByte(byte)));
            }
            // A payload byte after the size keeps CR/LF size bytes from being
            // stripped as line terminators.
            for size in [
                vec![126, 63, 63, 126],
                vec![126, 126, 63, 63, 63, 63, 63, 126],
            ] {
                let start = if size.len() == 4 { 1 } else { 2 };
                for i in start..size.len() {
                    // A '~' second byte switches to the long encoding, but all
                    // invalid bytes in this test are outside the '~' range.
                    let mut input = size.clone();
                    input[i] = byte;
                    input.push(63);
                    assert_eq!(parse_graph6(&input), Err(Graph6Error::InvalidByte(byte)));
                }
            }
        }
        assert_eq!(parse_graph6(b"~?? "), Err(Graph6Error::InvalidByte(32)));
        assert_eq!(parse_graph6(b"~~????? "), Err(Graph6Error::InvalidByte(32)));
        assert_eq!(
            parse_graph6(b"~~~~~~~~"),
            Err(Graph6Error::UnsupportedOrder)
        );
    }

    #[test]
    fn valid_extended_order_and_zero_padding() {
        let mut input = b"~??~".to_vec(); // n=63
        input.resize(4 + (63usize * 62 / 2).div_ceil(6), b'?');
        let graph = parse_graph6(&input).unwrap();
        assert_eq!(graph.number_of_vertices(), 63);
        assert!(graph.adjacency.iter().all(|&word| word == 0));
        // A valid long order with no payload must fail before allocating.
        assert_eq!(parse_graph6(b"~~???~??"), Err(Graph6Error::UnexpectedEnd));
    }

    // Records checked against nauty 2.8.9's copyg and countg.
    #[test]
    fn sparse6_known_records() {
        let graph = parse_sparse6(b":Bf").unwrap();
        assert_eq!(graph.number_of_vertices, 3);
        assert_eq!(graph.neighbors(0), [1]);
        assert_eq!(graph.neighbors(2), [] as [u32; 0]);
        let path = SparseGraph::from_edges(4, &[(0, 1), (2, 3), (1, 2)]);
        let mut record = Vec::new();
        write_sparse6(&path, &mut record).unwrap();
        assert_eq!(record, b":Cdv\n");
        assert_eq!(parse_sparse6(b">>sparse6<<:Cdv\r\n").unwrap(), path);
        // n = 0 and n = 1, with and without the loop.
        for (n, edges, text) in [
            (0, &[][..], &b":?\n"[..]),
            (1, &[], b":@\n"),
            (1, &[(0, 0)], b":@^\n"),
        ] {
            let graph = SparseGraph::from_edges(n, edges);
            let mut record = Vec::new();
            write_sparse6(&graph, &mut record).unwrap();
            assert_eq!(record, text, "{n} {edges:?}");
            assert_eq!(parse_sparse6(&record).unwrap(), graph);
        }
    }

    #[test]
    fn sparse6_padding_never_adds_a_loop() {
        // n a power of two whose last edge ends at n - 2: padding with 1 bits
        // alone would decode as the loop {n-1, n-1}.
        for n in [2usize, 4, 8, 16, 32] {
            for edges in [vec![(0, n - 2)], vec![(n - 2, n - 2)], vec![]] {
                let graph = SparseGraph::from_edges(n, &edges);
                let mut record = Vec::new();
                write_sparse6(&graph, &mut record).unwrap();
                assert_eq!(parse_sparse6(&record).unwrap(), graph, "{n} {edges:?}");
            }
        }
    }

    #[test]
    fn sparse6_round_trips_and_merges_parallel_edges() {
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for n in [3usize, 5, 17, 64, 65, 200] {
            let edges: Vec<(usize, usize)> = (0..2 * n)
                .map(|_| ((next() % n as u64) as usize, (next() % n as u64) as usize))
                .collect();
            let graph = SparseGraph::from_edges(n, &edges);
            let mut record = Vec::new();
            write_sparse6(&graph, &mut record).unwrap();
            assert_eq!(parse_sparse6(&record).unwrap(), graph);
        }
    }

    #[test]
    fn sparse6_rejects_bad_input() {
        assert_eq!(parse_sparse6(b"Bw"), Err(Graph6Error::NotGraph6Format));
        assert_eq!(parse_sparse6(b";Bf"), Err(Graph6Error::NotGraph6Format));
        assert_eq!(parse_sparse6(b":B\x7f"), Err(Graph6Error::InvalidByte(127)));
        assert_eq!(parse_sparse6(b":"), Err(Graph6Error::UnexpectedEnd));
        assert_eq!(parse_sparse6(b""), Err(Graph6Error::EmptyInput));
        let asymmetric = SparseGraph {
            number_of_directed_edges: 1,
            edge_indices: vec![0, 1],
            number_of_vertices: 2,
            vertex_out_degrees: vec![1, 0],
            adjacency_list: vec![1],
            weights: None,
        };
        assert!(write_sparse6(&asymmetric, &mut Vec::new()).is_err());
    }

    #[test]
    fn digraph6_known_records() {
        let graph = parse_digraph6(b"&BO?").unwrap();
        assert!(graph.is_directed());
        assert!(graph.has_edge(0, 1) && !graph.has_edge(1, 0));
        let mut record = Vec::new();
        write_digraph6(&graph, &mut record).unwrap();
        assert_eq!(record, b"&BO?\n");
        // An undirected graph is written as a symmetric matrix.
        let mut undirected = DenseGraph::new(3);
        undirected.add_edge(0, 1);
        record.clear();
        write_digraph6(&undirected, &mut record).unwrap();
        assert_eq!(record, b"&BS?\n");
        // A loop, and the header.
        let mut looped = DenseGraph::new_directed(1);
        looped.add_arc(0, 0);
        record.clear();
        write_digraph6(&looped, &mut record).unwrap();
        assert_eq!(record, b"&@_\n");
        assert_eq!(parse_digraph6(b">>digraph6<<&@_").unwrap(), looped);
    }

    #[test]
    fn digraph6_rejects_bad_input() {
        assert_eq!(parse_digraph6(b"Bw"), Err(Graph6Error::NotGraph6Format));
        assert_eq!(parse_digraph6(b"&AP"), Err(Graph6Error::InvalidPadding));
        assert_eq!(parse_digraph6(b"&BO"), Err(Graph6Error::UnexpectedEnd));
        assert_eq!(parse_digraph6(b"&AO?"), Err(Graph6Error::TrailingData));
    }

    #[test]
    fn records_dispatch_on_the_first_byte() {
        let input = &b">>graph6<<Bw\n>>sparse6<<:Bf\n\n>>digraph6<<&BO?\nB\n"[..];
        let records: Vec<_> = RecordReader::new(input).collect();
        assert!(matches!(records[0], Ok(Record::Graph6(_))));
        assert!(matches!(records[1], Ok(Record::Sparse6(_))));
        assert!(matches!(records[2], Ok(Record::Digraph6(_))));
        assert!(matches!(
            records[3],
            Err(Graph6ReadError::Parse {
                line: 5,
                error: Graph6Error::UnexpectedEnd
            })
        ));
        for record in records.into_iter().take(3) {
            let record = record.unwrap();
            let mut text = Vec::new();
            record.write(&mut text).unwrap();
            assert_eq!(parse_record(&text).unwrap(), record);
        }
    }

    #[test]
    fn dense_and_sparse_conversions_round_trip() {
        let directed = parse_digraph6(b"&DOGC?_").unwrap();
        let sparse = SparseGraph::from_dense(&directed);
        assert_eq!(DenseGraph::from_sparse(&sparse, true), directed);
        let undirected = parse_graph6(b"Dhc").unwrap();
        let sparse = SparseGraph::from_dense(&undirected);
        assert_eq!(DenseGraph::from_sparse(&sparse, false), undirected);
        // An asymmetric list becomes symmetric in an undirected copy.
        let one_way = SparseGraph::from_arcs(3, &[(0, 2)]);
        let dense = DenseGraph::from_sparse(&one_way, false);
        assert!(dense.has_edge(0, 2) && dense.has_edge(2, 0));
    }

    #[test]
    fn oversized_orders_are_rejected() {
        // 2^32 vertices: must not wrap to 0 where usize has 32 bits.
        assert_eq!(
            parse_sparse6(b":~~C?????"),
            Err(Graph6Error::UnsupportedOrder)
        );
        assert_eq!(
            parse_graph6(b"~~C?????"),
            Err(Graph6Error::UnsupportedOrder)
        );
        // 2^30 vertices in nine bytes.
        let record = b":~~@?????";
        assert_eq!(
            parse_record_limited(record, UNTRUSTED_ORDER_LIMIT),
            Err(Graph6Error::UnsupportedOrder)
        );
        // The limit is inclusive.
        let empty = |n| {
            let mut record = Vec::new();
            write_sparse6(&SparseGraph::from_edges(n, &[]), &mut record).unwrap();
            record
        };
        assert!(parse_sparse6_limited(&empty(100), 100).is_ok());
        assert_eq!(
            parse_sparse6_limited(&empty(101), 100),
            Err(Graph6Error::UnsupportedOrder)
        );
    }

    /// The limit never rejects a graph without isolated vertices.
    #[test]
    fn covered_vertices_are_accepted_at_any_limit() {
        // Miri interprets every step, so it checks only the smaller orders.
        for n in 2..if cfg!(miri) { 12 } else { 300 } {
            let matching: Vec<_> = (0..n / 2).map(|i| (2 * i, 2 * i + 1)).collect();
            let far: Vec<_> = (0..n / 2).map(|i| (i, n - 1 - i)).collect();
            let star: Vec<_> = (1..n).map(|v| (0, v)).collect();
            for mut edges in [matching, far, star] {
                edges.push((0, n - 1));
                edges.push((n / 2, n - 1));
                let graph = SparseGraph::from_edges(n, &edges);
                let mut record = Vec::new();
                write_sparse6(&graph, &mut record).unwrap();
                assert_eq!(
                    parse_sparse6_limited(&record, 0).as_ref(),
                    Ok(&graph),
                    "{n}"
                );
            }
        }
    }
}
