//! The `canonaut` command-line tool: canonical forms, automorphism groups,
//! isomorphism tests, isomorphism classes, graph enumeration and standard
//! graph families, reading and writing graph6, sparse6 and digraph6. See
//! `canonaut --help`.
mod enumerate;

use canonaut::generators;
use canonaut::graph6::{
    Record, UNTRUSTED_ORDER_LIMIT, parse_record_limited, write_digraph6, write_graph6,
    write_sparse6,
};
use canonaut::structs::{CanonautManager, DenseGraph, SparseCanonautManager, SparseGraph};
use canonaut::utilities::words_needed;
use enumerate::number;
use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufRead, BufReader, BufWriter, Write};
use std::process::ExitCode;
use std::time::Instant;

type Error = Box<dyn std::error::Error>;

const HELP: &str = "Usage: canonaut COMMAND [OPTIONS] [ARGS]
Canonical labeling, automorphism groups and enumeration of graphs.

Commands:
  canon    write the canonical form of each graph
  aut      write the automorphism group of each graph
  iso      test pairs of graphs for isomorphism
  classes  keep one graph from each isomorphism class
  convert  rewrite graphs in another format
  enum     generate all graphs on n vertices up to isomorphism
  gen      write a graph from a standard family

Graphs are read in graph6, sparse6 or digraph6, one per line, and written in
the format they were read in unless --output=FORMAT says otherwise. Input
files default to standard input, and '-' also means standard input.
'canonaut COMMAND --help' lists the options of a command.
";

const CANON_HELP: &str = "Usage: canonaut canon [-ls] [--colors=LIST] [--output=FORMAT] [file ...]
Write the canonical form of each input graph, in input order. Two graphs are
isomorphic exactly when their canonical forms are equal.
  -l, --labeling   follow each graph with a tab and the canonical labeling:
                   the input vertex placed at each position of the canonical form
  -s, --sparse     use the sparse backend, which is faster on large sparse
                   graphs; its canonical forms differ from the default ones,
                   so compare only forms made with the same backend. They
                   equal nauty's labelg -S except for directed graphs, where
                   canonaut uses nauty's digraph invariant
  --colors=LIST    vertex colors, one per vertex, separated by commas (as in
                   0,0,1,1); the labeling only swaps vertices of equal color
                   and orders the colors by value
  --output=FORMAT  graph6, sparse6 or digraph6 (default: the input's format)
  -jN, --jobs=N    run N worker threads (0: one per core); the output is
                   the same for every N
";

const AUT_HELP: &str = "Usage: canonaut aut [-gos] [--colors=LIST] [file ...]
For each input graph write a line with the exact order of its automorphism group,
its number of vertex orbits and the number of generators found.
  -g, --generators  follow it with the generators, one per line, in cycle
                    notation
  -o, --orbits      follow it with the orbit of each vertex, given by the
                    smallest vertex in that orbit
  -s, --sparse      use the sparse backend
  --colors=LIST     vertex colors; automorphisms preserve them
  -jN, --jobs=N    run N worker threads (0: one per core); the output is
                   the same for every N
";

const ISO_HELP: &str = "Usage: canonaut iso [-s] [--colors=LIST] FILE1 FILE2
Compare the i-th graph of FILE1 with the i-th graph of FILE2 and write 'yes'
or 'no' for each pair. The files must hold the same number of graphs.
Exit status: 0 if all pairs are isomorphic, 1 if some are not, 2 on error.
  -s, --sparse     use the sparse backend
  --colors=LIST    vertex colors; isomorphisms must preserve them
  -jN, --jobs=N    run N worker threads (0: one per core); the output is
                   the same for every N
";

const CLASSES_HELP: &str =
    "Usage: canonaut classes [-ckqs] [--colors=LIST] [--output=FORMAT] [file ...]
Write the first graph of each isomorphism class in the input, in order of
first appearance, and a summary on standard error.
  -c, --count      prefix each graph with the number of input graphs in its
                   class and a tab
  -k, --canonical  write the canonical form instead of the first graph seen
  -q, --quiet      suppress the summary
  -s, --sparse     use the sparse backend
  --colors=LIST    vertex colors; isomorphisms must preserve them
  --output=FORMAT  graph6, sparse6 or digraph6 (default: the input's format)
  -jN, --jobs=N    run N worker threads (0: one per core); the output is
                   the same for every N
";

const CONVERT_HELP: &str = "Usage: canonaut convert --output=FORMAT [file ...]
Write each input graph in FORMAT: graph6, sparse6 or digraph6. The graph and
its vertex numbering are unchanged. graph6 cannot hold directed graphs or
loops, and sparse6 cannot hold directed graphs.
";

const GEN_HELP: &str = "Usage: canonaut gen [--output=FORMAT] FAMILY ARGS
Write one graph from a standard family, as graph6 unless --output gives
sparse6 or digraph6.
  empty N            N vertices and no edges
  complete N         complete graph
  path N             path 0 - 1 - ... - N-1
  cycle N            cycle 0 - 1 - ... - N-1 - 0
  star N             vertex 0 joined to vertices 1 to N-1
  random N P SEED    each edge present with probability P; a given SEED gives
                     the same graph on every platform
  cfi K [twisted]    Cai-Furer-Immerman graph on 10K vertices over the cubic
                     circulant on K vertices (K even, at least 4)
  hadamard N         bipartite graph of the Sylvester Hadamard matrix of order
                     N (a power of two, at least 2), on 2N vertices
  paley P            Paley graph, for a prime P with P mod 4 = 1
";

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let Some(command) = args.next() else {
        eprint!("{HELP}");
        return ExitCode::from(2);
    };
    let result = match command.as_str() {
        "canon" => canon(args),
        "aut" => aut(args),
        "iso" => iso(args),
        "classes" => classes(args),
        "convert" => convert(args),
        "enum" => enumerate::run(args).map(|()| ExitCode::SUCCESS),
        "gen" => generate(args),
        "--help" | "-h" | "help" => {
            print!("{HELP}");
            Ok(ExitCode::SUCCESS)
        }
        "--version" | "-V" => {
            println!("canonaut {}", env!("CARGO_PKG_VERSION"));
            Ok(ExitCode::SUCCESS)
        }
        other => Err(format!("unknown command {other:?} (see canonaut --help)").into()),
    };
    match result {
        Ok(code) => code,
        Err(error) => {
            // Exit quietly when the reader of our output has gone away
            // (`canonaut enum 10 | head`).
            if error
                .downcast_ref::<io::Error>()
                .is_some_and(|error| error.kind() == io::ErrorKind::BrokenPipe)
            {
                return ExitCode::SUCCESS;
            }
            eprintln!(">E canonaut {command}: {error}");
            ExitCode::from(2)
        }
    }
}

/// Options shared by the commands that read graphs.
struct Options {
    flags: Vec<char>,
    sparse: bool,
    colors: Option<Vec<u32>>,
    output: Option<Format>,
    jobs: usize,
    files: Vec<String>,
}

/// The three nauty text formats.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Format {
    Graph6,
    Sparse6,
    Digraph6,
}

impl Format {
    fn parse(name: &str) -> Result<Self, Error> {
        match name {
            "graph6" => Ok(Self::Graph6),
            "sparse6" => Ok(Self::Sparse6),
            "digraph6" => Ok(Self::Digraph6),
            _ => Err(format!("unknown format {name:?} (graph6, sparse6 or digraph6)").into()),
        }
    }

    fn of(record: &Record) -> Self {
        match record {
            Record::Sparse6(_) => Self::Sparse6,
            Record::Digraph6(_) => Self::Digraph6,
            _ => Self::Graph6,
        }
    }
}

/// Parses `-abc`, `--long`, `--colors=LIST` and, where `output` allows it,
/// `--output=FORMAT`. `long` maps long names to their short flags; `allowed`
/// lists the short flags the command accepts. Returns `None` for `--help`.
fn parse_options(
    args: impl Iterator<Item = String>,
    allowed: &str,
    long: &[(&str, char)],
    output: bool,
) -> Result<Option<Options>, Error> {
    let mut options = Options {
        flags: Vec::new(),
        sparse: false,
        colors: None,
        output: None,
        jobs: 1,
        files: Vec::new(),
    };
    let mut literal = false;
    for arg in args {
        if literal || arg == "-" || !arg.starts_with('-') {
            options.files.push(arg);
        } else if arg == "--" {
            literal = true;
        } else if arg == "--help" || arg == "-h" {
            return Ok(None);
        } else if let Some(list) = arg.strip_prefix("--colors=") {
            options.colors = Some(parse_colors(list)?);
        } else if let Some(name) = arg.strip_prefix("--output=").filter(|_| output) {
            options.output = Some(Format::parse(name)?);
        } else if let Some(count) = arg
            .strip_prefix("--jobs=")
            .or_else(|| arg.strip_prefix("-j"))
            .filter(|_| allowed.contains('j'))
        {
            options.jobs = match number(count)? {
                0 => std::thread::available_parallelism().map_or(1, usize::from),
                jobs => jobs,
            };
        } else if let Some(name) = arg.strip_prefix("--") {
            let flag = long
                .iter()
                .chain(&[("sparse", 's')])
                .find(|(long, _)| *long == name)
                .map(|&(_, flag)| flag)
                .ok_or_else(|| format!("unknown option --{name}"))?;
            options.flags.push(flag);
        } else {
            for flag in arg[1..].chars() {
                if flag != 's' && !allowed.contains(flag) {
                    return Err(format!("unknown option -{flag}").into());
                }
                options.flags.push(flag);
            }
        }
    }
    options.sparse = options.flags.contains(&'s');
    Ok(Some(options))
}

impl Options {
    fn has(&self, flag: char) -> bool {
        self.flags.contains(&flag)
    }
}

fn parse_colors(list: &str) -> Result<Vec<u32>, Error> {
    if list.is_empty() {
        return Ok(Vec::new());
    }
    list.split(',')
        .map(|color| {
            let color = number(color.trim())?;
            u32::try_from(color).map_err(|_| format!("color out of range: {color}").into())
        })
        .collect()
}

fn open(file: &str) -> Result<Box<dyn BufRead>, Error> {
    Ok(if file == "-" {
        Box::new(io::stdin().lock())
    } else {
        Box::new(BufReader::new(
            File::open(file).map_err(|error| format!("{file}: {error}"))?,
        ))
    })
}

fn source_name(file: &str) -> &str {
    if file == "-" { "standard input" } else { file }
}

/// Where a line sits in a batch's text buffer, and where it came from.
#[derive(Clone, Copy)]
struct LineRef {
    start: usize,
    end: usize,
    number: usize,
    file: usize,
}

impl LineRef {
    /// Parses the line; `names` are the input names by file index.
    fn parse(self, text: &[u8], names: &[String]) -> Result<Record, String> {
        parse_record_limited(&text[self.start..self.end], UNTRUSTED_ORDER_LIMIT).map_err(|error| {
            format!(
                "{}: graph6 line {}: {error}",
                source_name(&names[self.file]),
                self.number
            )
        })
    }
}

/// Input names, standard input if none.
fn input_names(files: &[String]) -> Vec<String> {
    if files.is_empty() {
        vec!["-".to_owned()]
    } else {
        files.to_vec()
    }
}

/// Reads the non-blank lines of several inputs in turn, appending each to
/// a caller's buffer so that a batch of lines needs no allocation per line.
struct LineSource {
    names: Vec<String>,
    /// File index of `names[0]` in the caller's list of names.
    first_index: usize,
    next_file: usize,
    input: Option<Box<dyn BufRead>>,
    number: usize,
    failed: bool,
}

impl LineSource {
    fn new(names: &[String], first_index: usize) -> Self {
        Self {
            names: names.to_vec(),
            first_index,
            next_file: 0,
            input: None,
            number: 0,
            failed: false,
        }
    }

    /// Appends the next non-blank line, without its newline, to `text`.
    fn next(&mut self, text: &mut Vec<u8>) -> Option<Result<LineRef, Error>> {
        while !self.failed {
            let Some(input) = self.input.as_mut() else {
                let name = self.names.get(self.next_file)?;
                match open(name) {
                    Ok(input) => self.input = Some(input),
                    Err(error) => {
                        self.failed = true;
                        return Some(Err(error));
                    }
                }
                self.next_file += 1;
                self.number = 0;
                continue;
            };
            let start = text.len();
            match input.read_until(b'\n', text) {
                Ok(0) => {
                    self.input = None;
                    continue;
                }
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                    text.truncate(start);
                    continue;
                }
                Err(error) => {
                    self.failed = true;
                    let name = source_name(&self.names[self.next_file - 1]);
                    return Some(Err(format!("{name}: reading graph6 input: {error}").into()));
                }
            }
            self.number += 1;
            if text.last() == Some(&b'\n') {
                text.pop();
            }
            if text.len() == start || text[start..] == *b"\r" {
                text.truncate(start);
                continue;
            }
            return Some(Ok(LineRef {
                start,
                end: text.len(),
                number: self.number,
                file: self.first_index + self.next_file - 1,
            }));
        }
        None
    }
}

/// The records of every input in turn, parsed on this thread.
fn records(files: &[String]) -> impl Iterator<Item = Result<Record, Error>> {
    let names = input_names(files);
    let mut source = LineSource::new(&names, 0);
    let mut text = Vec::new();
    std::iter::from_fn(move || {
        text.clear();
        let line = source.next(&mut text)?;
        Some(line.and_then(|line| Ok(line.parse(&text, &names)?)))
    })
}

/// Items per worker in each batch.
const BATCH_PER_JOB: usize = 1024;

/// Runs `work` on every item with one backend per job. Items are read in
/// batches on this thread by `next`, which appends their text to a shared
/// buffer; each worker takes a contiguous slice of the batch and appends
/// its output to its own buffer. The buffers are written to `output`, and
/// the other results passed to `sink`, in input order, so the output does
/// not depend on the number of jobs. Nothing is allocated per item here,
/// and no buffer is freed on another thread than the one that made it,
/// which keeps the workers from contending in the allocator.
fn process<I: Copy + Send + Sync, T: Send>(
    mut next: impl FnMut(&mut Vec<u8>) -> Option<Result<I, Error>>,
    backends: &mut [Backend],
    work: impl Fn(&mut Backend, &[u8], I, &mut Vec<u8>) -> Result<T, String> + Sync,
    output: &mut impl Write,
    mut sink: impl FnMut(T) -> Result<(), Error>,
) -> Result<(), Error> {
    let jobs = backends.len().max(1);
    let mut text = Vec::new();
    let mut items = Vec::new();
    let mut outputs: Vec<Vec<u8>> = vec![Vec::new(); jobs];
    loop {
        text.clear();
        items.clear();
        let mut read_error = None;
        while items.len() < BATCH_PER_JOB * jobs {
            match next(&mut text) {
                None => break,
                Some(Ok(item)) => items.push(item),
                Some(Err(error)) => {
                    read_error = Some(error);
                    break;
                }
            }
        }
        if items.is_empty() && read_error.is_none() {
            return Ok(());
        }
        let slice = items.len().div_ceil(jobs).max(1);
        let run = |backend: &mut Backend, slice: &[I], out: &mut Vec<u8>| {
            out.clear();
            let mut results = Vec::with_capacity(slice.len());
            for &item in slice {
                let result = work(backend, &text, item, out);
                let failed = result.is_err();
                results.push(result);
                if failed {
                    break;
                }
            }
            results
        };
        let results: Vec<Vec<Result<T, String>>> = if jobs == 1 {
            vec![run(&mut backends[0], &items, &mut outputs[0])]
        } else {
            let run = &run;
            std::thread::scope(|scope| {
                let workers: Vec<_> = items
                    .chunks(slice)
                    .zip(backends.iter_mut().zip(outputs.iter_mut()))
                    .map(|(slice, (backend, out))| scope.spawn(move || run(backend, slice, out)))
                    .collect();
                workers
                    .into_iter()
                    .map(|worker| worker.join().expect("worker thread panicked"))
                    .collect()
            })
        };
        for (results, out) in results.into_iter().zip(&outputs) {
            output.write_all(out)?;
            for result in results {
                sink(result?)?;
            }
        }
        if let Some(error) = read_error {
            return Err(error);
        }
    }
}

/// `jobs` backends.
fn backends(options: &Options, canonical: bool) -> Vec<Backend> {
    (0..options.jobs.max(1))
        .map(|_| Backend::new(options, canonical))
        .collect()
}

/// A graph to write: a dense matrix, or adjacency lists with their
/// directedness.
#[derive(Clone, Copy)]
enum Form<'a> {
    Dense(&'a DenseGraph),
    Sparse(&'a SparseGraph, bool),
}

impl<'a> Form<'a> {
    fn of(record: &'a Record) -> Result<Self, Error> {
        match record {
            Record::Graph6(graph) | Record::Digraph6(graph) => Ok(Self::Dense(graph)),
            Record::Sparse6(graph) => Ok(Self::Sparse(graph, false)),
            _ => Err("unsupported record".into()),
        }
    }

    fn directed(self) -> bool {
        match self {
            Self::Dense(graph) => graph.is_directed(),
            Self::Sparse(_, directed) => directed,
        }
    }

    /// Writes the graph in `format`, including a newline.
    fn write(self, format: Format, output: &mut impl Write) -> Result<(), Error> {
        if self.directed() && format != Format::Digraph6 {
            // A digraph whose arcs all go both ways is an undirected graph.
            let dense = match self {
                Self::Dense(graph) => graph.clone(),
                Self::Sparse(graph, _) => dense_from_sparse(graph, true)?,
            };
            let n = dense.number_of_vertices();
            if (0..n).any(|u| (0..u).any(|v| dense.has_edge(u, v) != dense.has_edge(v, u))) {
                return Err(format!(
                    "a directed graph cannot be written as {}; use --output=digraph6",
                    if format == Format::Graph6 {
                        "graph6"
                    } else {
                        "sparse6"
                    }
                )
                .into());
            }
            let mut undirected = DenseGraph::new(n);
            undirected.adjacency = dense.adjacency;
            return Form::Dense(&undirected).write(format, output);
        }
        let result = match (self, format) {
            (Self::Dense(graph), Format::Graph6) => write_graph6(graph, output),
            (Self::Dense(graph), Format::Digraph6) => write_digraph6(graph, output),
            (Self::Dense(graph), Format::Sparse6) => {
                write_sparse6(&SparseGraph::from_dense(graph), output)
            }
            (Self::Sparse(graph, _), Format::Sparse6) => write_sparse6(graph, output),
            (Self::Sparse(graph, directed), Format::Digraph6) => {
                write_digraph6(&dense_from_sparse(graph, directed)?, output)
            }
            (Self::Sparse(graph, _), Format::Graph6) => {
                write_graph6(&dense_from_sparse(graph, false)?, output)
            }
        };
        result.map_err(|error| {
            if format == Format::Graph6 && error.kind() == io::ErrorKind::InvalidInput {
                "a graph with loops cannot be written as graph6; use --output=sparse6".into()
            } else {
                error.into()
            }
        })
    }
}

/// Adjacency matrices of one graph alive at a time in the dense backend: the
/// input, the manager's working copy and canonical graph, and the output.
const DENSE_MATRICES: usize = 4;

/// The adjacency matrix of `graph`, or an error if the matrices the dense
/// backend needs for it cannot be allocated. A sparse6 record can be short
/// and still name an order whose matrix does not fit in memory.
fn dense_from_sparse(graph: &SparseGraph, directed: bool) -> Result<DenseGraph, Error> {
    let n = graph.number_of_vertices as usize;
    let mut probe = Vec::<usize>::new();
    let fits = words_needed(n)
        .checked_mul(n)
        .and_then(|words| words.checked_mul(DENSE_MATRICES))
        .is_some_and(|words| probe.try_reserve_exact(words).is_ok());
    // Keeps the compiler from removing the unused allocation.
    std::hint::black_box(&probe);
    drop(probe);
    if !fits {
        return Err(format!(
            "an adjacency matrix for {n} vertices does not fit in memory; \
             use --sparse or --output=sparse6"
        )
        .into());
    }
    Ok(DenseGraph::from_sparse(graph, directed))
}

/// Fills `sparse` with the graph in `dense`, reusing its buffers. Rows are
/// scanned word by word, so neighbor lists come out sorted.
fn fill_sparse(dense: &DenseGraph, sparse: &mut SparseGraph) {
    let n = dense.number_of_vertices();
    let words = words_needed(n);
    let bits = usize::BITS as usize;
    sparse.number_of_vertices = n as u32;
    sparse.edge_indices.clear();
    sparse.vertex_out_degrees.clear();
    sparse.adjacency_list.clear();
    for v in 0..n {
        let start = sparse.adjacency_list.len();
        sparse.edge_indices.push(start);
        for (index, &word) in dense.adjacency[v * words..(v + 1) * words]
            .iter()
            .enumerate()
        {
            let mut word = word;
            while word != 0 {
                let offset = word.leading_zeros() as usize;
                sparse.adjacency_list.push((index * bits + offset) as u32);
                word &= !(1usize << (bits - 1 - offset));
            }
        }
        sparse
            .vertex_out_degrees
            .push((sparse.adjacency_list.len() - start) as u32);
    }
    sparse.number_of_directed_edges = sparse.adjacency_list.len();
}

/// What `aut` writes after the summary line.
#[derive(Clone, Copy)]
struct AutOutput {
    generators: bool,
    orbits: bool,
}

/// A byte string that is equal for two canonical forms exactly when they
/// are equal: graph6 where it fits, otherwise sparse6 (undirected, loops or
/// the sparse backend) or digraph6.
fn key_of(form: Form<'_>) -> Result<Vec<u8>, Error> {
    let mut key = Vec::new();
    let format = match form {
        _ if form.directed() => Format::Digraph6,
        Form::Dense(_) => Format::Graph6,
        Form::Sparse(..) => Format::Sparse6,
    };
    if form.write(format, &mut key).is_err() {
        // An undirected graph with loops.
        key.clear();
        form.write(Format::Sparse6, &mut key)?;
    }
    key.pop();
    Ok(key)
}

/// Runs the dense or the sparse backend with optional vertex colors.
struct Backend {
    sparse: bool,
    colors: Option<Vec<u32>>,
    dense: CanonautManager,
    sparse_manager: SparseCanonautManager,
    sparse_directed: SparseCanonautManager,
    /// Reused buffers: the sparse copy of a graph6 or digraph6 record, the
    /// dense copy of a sparse6 record, and the canonical forms.
    sparse_input: SparseGraph,
    dense_input: DenseGraph,
    form: DenseGraph,
    form_directed: DenseGraph,
    labeling: Vec<u32>,
    /// Generators of the last group, `n` entries each.
    generators: Vec<u32>,
}

/// The adjacency lists of a record and whether it is directed.
fn sparse_of<'a>(
    record: &'a Record,
    buffer: &'a mut SparseGraph,
) -> Result<(&'a SparseGraph, bool), Error> {
    match record {
        Record::Graph6(graph) | Record::Digraph6(graph) => {
            fill_sparse(graph, buffer);
            Ok((buffer, graph.is_directed()))
        }
        Record::Sparse6(graph) => Ok((graph, false)),
        _ => Err("unsupported record".into()),
    }
}

/// The adjacency matrix of a record, built in `buffer` for sparse6.
fn dense_of<'a>(
    record: &'a mut Record,
    buffer: &'a mut DenseGraph,
) -> Result<&'a mut DenseGraph, Error> {
    match record {
        Record::Graph6(graph) | Record::Digraph6(graph) => Ok(graph),
        Record::Sparse6(graph) => {
            *buffer = dense_from_sparse(graph, false)?;
            Ok(buffer)
        }
        _ => Err("unsupported record".into()),
    }
}

impl Backend {
    fn new(options: &Options, canonical: bool) -> Self {
        let mut dense = CanonautManager::new(0);
        let mut sparse_manager = SparseCanonautManager::new(0);
        let mut sparse_directed = SparseCanonautManager::new(0).with_digraph();
        if canonical {
            dense = dense.with_canonization();
            sparse_manager = sparse_manager.with_canonization();
            sparse_directed = sparse_directed.with_canonization();
        }
        Self {
            sparse: options.sparse,
            colors: options.colors.clone(),
            dense,
            sparse_manager,
            sparse_directed,
            sparse_input: SparseGraph::default(),
            dense_input: DenseGraph::new(0),
            form: DenseGraph::new(0),
            form_directed: DenseGraph::new_directed(0),
            labeling: Vec::new(),
            generators: Vec::new(),
        }
    }

    fn colors_for(colors: &Option<Vec<u32>>, n: usize) -> Result<Option<&[u32]>, Error> {
        match colors {
            Some(colors) if colors.len() != n => Err(format!(
                "--colors gives {} colors but a graph has {n} vertices",
                colors.len()
            )
            .into()),
            colors => Ok(colors.as_deref()),
        }
    }

    /// The canonical form and the canonical labeling.
    fn canonical(&mut self, record: &mut Record) -> Result<(Form<'_>, &[u32]), Error> {
        let n = record.number_of_vertices();
        let colors = Self::colors_for(&self.colors, n)?;
        if self.sparse {
            let (graph, directed) = sparse_of(record, &mut self.sparse_input)?;
            let manager = if directed {
                &mut self.sparse_directed
            } else {
                &mut self.sparse_manager
            };
            match colors {
                Some(colors) => manager.canonize_graph_with_colors(graph, colors),
                None => manager.canonize_graph(graph),
            }
            self.labeling.clear();
            self.labeling.extend_from_slice(&manager.labeling()[..n]);
            Ok((
                Form::Sparse(manager.canonical_graph(), directed),
                &self.labeling,
            ))
        } else {
            let graph = dense_of(record, &mut self.dense_input)?;
            match colors {
                Some(colors) => self.dense.canonize_graph_with_colors(graph, colors),
                None => self.dense.canonize_graph(graph),
            }
            let form = if graph.is_directed() {
                &mut self.form_directed
            } else {
                &mut self.form
            };
            let words = words_needed(n);
            form.number_of_vertices = n as u32;
            form.words_per_vertex = words as u32;
            form.adjacency.clear();
            form.adjacency
                .extend_from_slice(&self.dense.canonical_graph[..n * words]);
            Ok((Form::Dense(form), &self.dense.labeling()[..n]))
        }
    }

    /// A byte string that is equal for two records exactly when they are
    /// isomorphic: the canonical form in graph6 where it fits, otherwise in
    /// sparse6 (undirected, loops or the sparse backend) or digraph6.
    fn key(&mut self, record: &mut Record) -> Result<Vec<u8>, Error> {
        let (form, _) = self.canonical(record)?;
        key_of(form)
    }

    /// Writes the group order, orbit count and generator count of the
    /// record's automorphism group to `out`, then what `extra` asks for.
    /// Allocates nothing per graph beyond the record itself.
    fn automorphisms(
        &mut self,
        record: &mut Record,
        extra: AutOutput,
        out: &mut Vec<u8>,
    ) -> Result<(), Error> {
        let n = record.number_of_vertices();
        let colors = Self::colors_for(&self.colors, n)?;
        let generators = &mut self.generators;
        generators.clear();
        let mut collect = |generator: &[u32]| generators.extend_from_slice(&generator[..n]);
        let (statistics, orbits, order) = if self.sparse {
            let (graph, directed) = sparse_of(record, &mut self.sparse_input)?;
            let manager = if directed {
                &mut self.sparse_directed
            } else {
                &mut self.sparse_manager
            };
            manager.canonize_graph_with_generators(graph, colors, &mut collect);
            let order = decimal_product(manager.group_order_factors());
            (*manager.statistics(), &manager.orbits()[..n], order)
        } else {
            let graph = dense_of(record, &mut self.dense_input)?;
            if let Some(colors) = colors {
                graph.set_colors(colors.to_vec());
            }
            self.dense
                .canonize_graph_with_generators(graph, &mut collect);
            let order = decimal_product(self.dense.group_order_factors());
            (*self.dense.statistics(), &self.dense.orbits()[..n], order)
        };
        let count = self.generators.len().checked_div(n).unwrap_or(0);
        write!(out, "order={order}")?;
        writeln!(
            out,
            " orbits={} generators={count}",
            statistics.number_of_orbits
        )?;
        if extra.generators && n > 0 {
            for generator in self.generators.chunks_exact(n) {
                write_cycles(out, generator)?;
            }
        }
        if extra.orbits {
            write_list(out, orbits)?;
            writeln!(out)?;
        }
        Ok(())
    }
}

fn stdout() -> BufWriter<io::StdoutLock<'static>> {
    BufWriter::new(io::stdout().lock())
}

fn write_list(output: &mut impl Write, values: &[u32]) -> io::Result<()> {
    for (index, value) in values.iter().enumerate() {
        if index > 0 {
            output.write_all(b" ")?;
        }
        write!(output, "{value}")?;
    }
    Ok(())
}

fn write_cycles(output: &mut impl Write, permutation: &[u32]) -> io::Result<()> {
    let mut seen = vec![false; permutation.len()];
    for start in 0..permutation.len() {
        if seen[start] || permutation[start] as usize == start {
            continue;
        }
        output.write_all(b"(")?;
        let mut vertex = start;
        while !seen[vertex] {
            seen[vertex] = true;
            if vertex != start {
                output.write_all(b" ")?;
            }
            write!(output, "{vertex}")?;
            vertex = permutation[vertex] as usize;
        }
        output.write_all(b")")?;
    }
    writeln!(output)
}

fn canon(args: impl Iterator<Item = String>) -> Result<ExitCode, Error> {
    let Some(options) = parse_options(args, "lj", &[("labeling", 'l')], true)? else {
        print!("{CANON_HELP}");
        return Ok(ExitCode::SUCCESS);
    };
    let labeling = options.has('l');
    let names = input_names(&options.files);
    let mut source = LineSource::new(&names, 0);
    let mut output = stdout();
    process(
        |text| source.next(text),
        &mut backends(&options, true),
        |backend, text, line, out| {
            let mut record = line.parse(text, &names)?;
            let format = options.output.unwrap_or(Format::of(&record));
            let (form, lab) = backend.canonical(&mut record).map_err(|e| e.to_string())?;
            form.write(format, out).map_err(|e| e.to_string())?;
            if labeling {
                out.pop();
                out.push(b'\t');
                write_list(out, lab).map_err(|e| e.to_string())?;
                out.push(b'\n');
            }
            Ok(())
        },
        &mut output,
        |()| Ok(()),
    )?;
    output.flush()?;
    Ok(ExitCode::SUCCESS)
}

fn aut(args: impl Iterator<Item = String>) -> Result<ExitCode, Error> {
    let Some(options) = parse_options(args, "goj", &[("generators", 'g'), ("orbits", 'o')], false)?
    else {
        print!("{AUT_HELP}");
        return Ok(ExitCode::SUCCESS);
    };
    let extra = AutOutput {
        generators: options.has('g'),
        orbits: options.has('o'),
    };
    let names = input_names(&options.files);
    let mut source = LineSource::new(&names, 0);
    let mut output = stdout();
    process(
        |text| source.next(text),
        &mut backends(&options, false),
        |backend, text, line, out| {
            let mut record = line.parse(text, &names)?;
            backend
                .automorphisms(&mut record, extra, out)
                .map_err(|e| e.to_string())
        },
        &mut output,
        |()| Ok(()),
    )?;
    output.flush()?;
    Ok(ExitCode::SUCCESS)
}

fn iso(args: impl Iterator<Item = String>) -> Result<ExitCode, Error> {
    let Some(options) = parse_options(args, "j", &[], false)? else {
        print!("{ISO_HELP}");
        return Ok(ExitCode::SUCCESS);
    };
    let [first, second] = &options.files[..] else {
        return Err("expected two files (see canonaut iso --help)".into());
    };
    if first == "-" && second == "-" {
        return Err("only one of the files can be standard input".into());
    }
    let names = vec![first.clone(), second.clone()];
    let mut firsts = LineSource::new(&names[..1], 0);
    let mut seconds = LineSource::new(&names[1..], 1);
    let mut output = stdout();
    let mut all = true;
    process(
        |text| match (firsts.next(text), seconds.next(text)) {
            (None, None) => None,
            (Some(a), Some(b)) => Some(a.and_then(|a| Ok((a, b?)))),
            (Some(_), None) => Some(Err(
                format!("{} has fewer graphs", source_name(second)).into()
            )),
            (None, Some(_)) => Some(Err(
                format!("{} has fewer graphs", source_name(first)).into()
            )),
        },
        &mut backends(&options, true),
        |backend, text, (a, b), _| {
            let (mut a, mut b) = (a.parse(text, &names)?, b.parse(text, &names)?);
            let mut key = |record: &mut Record| backend.key(record).map_err(|e| e.to_string());
            Ok(a.number_of_vertices() == b.number_of_vertices() && key(&mut a)? == key(&mut b)?)
        },
        &mut io::sink(),
        |same| {
            all &= same;
            Ok(writeln!(output, "{}", if same { "yes" } else { "no" })?)
        },
    )?;
    output.flush()?;
    Ok(if all {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    })
}

fn classes(args: impl Iterator<Item = String>) -> Result<ExitCode, Error> {
    let Some(options) = parse_options(
        args,
        "ckqj",
        &[("count", 'c'), ("canonical", 'k'), ("quiet", 'q')],
        true,
    )?
    else {
        print!("{CLASSES_HELP}");
        return Ok(ExitCode::SUCCESS);
    };
    let started = Instant::now();
    // Canonical key -> index into `found`, which holds the graph to write
    // and the class size, in order of first appearance. Workers compute the
    // key and the line to show; the classes are formed here, in input order.
    let mut index: HashMap<Vec<u8>, usize> = HashMap::new();
    let mut found: Vec<(Vec<u8>, usize)> = Vec::new();
    let mut read = 0usize;
    let canonical = options.has('k');
    let names = input_names(&options.files);
    let mut source = LineSource::new(&names, 0);
    process(
        |text| source.next(text),
        &mut backends(&options, true),
        |backend, text, line, _| {
            let mut record = line.parse(text, &names)?;
            let format = options.output.unwrap_or(Format::of(&record));
            if canonical {
                // The key and the line shown come from one canonization.
                let (form, _) = backend.canonical(&mut record).map_err(|e| e.to_string())?;
                let key = key_of(form).map_err(|e| e.to_string())?;
                let mut shown = Vec::new();
                form.write(format, &mut shown).map_err(|e| e.to_string())?;
                Ok((key, shown))
            } else {
                // Encoded here rather than by the sink, which is serial.
                let key = backend.key(&mut record).map_err(|e| e.to_string())?;
                let mut shown = Vec::new();
                Form::of(&record)
                    .and_then(|form| form.write(format, &mut shown))
                    .map_err(|e| e.to_string())?;
                Ok((key, shown))
            }
        },
        &mut io::sink(),
        |(key, shown)| {
            read += 1;
            match index.get(&key) {
                Some(&class) => found[class].1 += 1,
                None => {
                    let mut line = shown;
                    line.pop();
                    index.insert(key, found.len());
                    found.push((line, 1));
                }
            }
            Ok(())
        },
    )?;
    let mut output = stdout();
    for (graph, count) in &found {
        if options.has('c') {
            write!(output, "{count}\t")?;
        }
        output.write_all(graph)?;
        output.write_all(b"\n")?;
    }
    output.flush()?;
    if !options.has('q') {
        eprintln!(
            ">Z {read} graphs read, {} classes, {:.3} sec",
            found.len(),
            started.elapsed().as_secs_f64()
        );
    }
    Ok(ExitCode::SUCCESS)
}

fn convert(args: impl Iterator<Item = String>) -> Result<ExitCode, Error> {
    let Some(options) = parse_options(args, "", &[], true)? else {
        print!("{CONVERT_HELP}");
        return Ok(ExitCode::SUCCESS);
    };
    let format = options
        .output
        .ok_or("missing --output=FORMAT (see canonaut convert --help)")?;
    let mut output = stdout();
    for record in records(&options.files) {
        Form::of(&record?)?.write(format, &mut output)?;
    }
    output.flush()?;
    Ok(ExitCode::SUCCESS)
}

fn is_prime(value: usize) -> bool {
    value >= 2 && (2..).take_while(|d| d * d <= value).all(|d| value % d != 0)
}

fn generate(arguments: impl Iterator<Item = String>) -> Result<ExitCode, Error> {
    let mut format = Format::Graph6;
    let mut args: Vec<String> = Vec::new();
    for arg in arguments {
        match arg.strip_prefix("--output=") {
            Some(name) => format = Format::parse(name)?,
            None => args.push(arg),
        }
    }
    let Some(family) = args.first().map(String::as_str) else {
        return Err("missing family (see canonaut gen --help)".into());
    };
    if family == "--help" || family == "-h" {
        print!("{GEN_HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    let rest = &args[1..];
    let expect = |count: usize| -> Result<(), Error> {
        if rest.len() == count {
            Ok(())
        } else {
            Err(format!("{family} takes {count} argument(s) (see canonaut gen --help)").into())
        }
    };
    let n = |index: usize| number(&rest[index]);
    let (vertices, adjacency) = match family {
        "empty" | "complete" | "path" | "cycle" | "star" => {
            expect(1)?;
            let n = n(0)?;
            let adjacency = match family {
                "empty" => generators::generate_empty_graph(n),
                "complete" => generators::generate_complete_graph(n),
                "path" => generators::generate_path_graph(n),
                "cycle" => generators::generate_cycle_graph(n),
                _ => generators::generate_star_graph(n),
            };
            (n, adjacency)
        }
        "random" => {
            expect(3)?;
            let probability: f64 = rest[1]
                .parse()
                .ok()
                .filter(|p| (0.0..=1.0).contains(p))
                .ok_or_else(|| format!("expected a probability from 0 to 1, got {:?}", rest[1]))?;
            let seed = rest[2]
                .parse()
                .map_err(|_| format!("expected a nonnegative integer seed, got {:?}", rest[2]))?;
            let n = n(0)?;
            (n, generators::generate_random_graph(n, probability, seed))
        }
        "cfi" => {
            let twisted = match rest.get(1).map(String::as_str) {
                None => false,
                Some("twisted") if rest.len() == 2 => true,
                _ => return Err("usage: canonaut gen cfi K [twisted]".into()),
            };
            let k = n(0)?;
            if k < 4 || k % 2 != 0 {
                return Err("cfi needs an even K of at least 4".into());
            }
            let n = k.checked_mul(10).ok_or("K is too large")?;
            (n, generators::generate_cfi_graph(k, twisted))
        }
        "hadamard" => {
            expect(1)?;
            let order = n(0)?;
            if order < 2 || !order.is_power_of_two() {
                return Err("hadamard needs a power of two of at least 2".into());
            }
            (2 * order, generators::generate_hadamard_graph(order))
        }
        "paley" => {
            expect(1)?;
            let p = n(0)?;
            if !is_prime(p) || p % 4 != 1 {
                return Err("paley needs a prime P with P mod 4 = 1".into());
            }
            (p, generators::generate_paley_graph(p))
        }
        other => return Err(format!("unknown family {other:?} (see canonaut gen --help)").into()),
    };
    let mut graph = DenseGraph::new(vertices);
    graph.adjacency = adjacency;
    let mut output = stdout();
    Form::Dense(&graph).write(format, &mut output)?;
    output.flush()?;
    Ok(ExitCode::SUCCESS)
}

/// The product of `factors` in decimal, exact at any size: the search
/// reports the group order as orbit lengths of successive stabilizers.
fn decimal_product(factors: &[u32]) -> String {
    // Little-endian limbs in base 10^9.
    const BASE: u64 = 1_000_000_000;
    let mut limbs: Vec<u64> = vec![1];
    for &factor in factors {
        let mut carry = 0u64;
        for limb in &mut limbs {
            let value = *limb * u64::from(factor) + carry;
            *limb = value % BASE;
            carry = value / BASE;
        }
        while carry > 0 {
            limbs.push(carry % BASE);
            carry /= BASE;
        }
    }
    let mut text = limbs.last().unwrap().to_string();
    for limb in limbs.iter().rev().skip(1) {
        text.push_str(&format!("{limb:09}"));
    }
    text
}
