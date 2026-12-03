//! Enumerates nonisomorphic graphs with a subset of nauty geng's
//! command-line options; see --help.
use canonaut::enumerate::{EnumerateOptions, GraphEnumerator};
use std::{
    io::{self, Write},
    ops::ControlFlow,
    time::Instant,
};

const HELP: &str = "Usage: canonaut-enum [-cbtfghlqu] [-d#] [-D#] n [mine:maxe] [res/mod] [file]
Generate one representative of each simple undirected graph isomorphism class.
A port of nauty's geng; the options follow the C original.
  -c       connected graphs only
  -t       triangle-free graphs only
  -f       4-cycle-free graphs only
  -b       bipartite graphs only
  -d#      minimum degree (inclusive)
  -D#      maximum degree (inclusive)
  -g       graph6 output (default)
  -l       canonically label output graphs
  -u       count only; do not write graphs
  -q       suppress the summary on stderr
  -h       prepend a >>graph6<< header (as in the C original)
  --help   show this help
  --table-memory-mib=N  subset-table budget (default 256 MiB)
An edge argument E means exactly E edges; MIN:MAX is inclusive. MIN: and
MIN:0 (when MIN > 0) have no upper bound. res/mod generates part res of mod
disjoint parts whose union is the whole output (the parts differ from the C
original's). Output defaults to stdout; use '-' as the file for stdout.
Orders: 1 through the machine word size. Large subset tables are rejected
before allocation. Sparse6 and other restricted classes are unsupported.
";

struct Args {
    options: EnumerateOptions,
    count: bool,
    quiet: bool,
    header: bool,
    file: Option<String>,
}
fn number(value: &str) -> Result<usize, String> {
    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("expected a nonnegative integer, got {value:?}"));
    }
    value
        .parse()
        .map_err(|_| format!("integer out of range: {value}"))
}
fn parse(args: impl Iterator<Item = String>) -> Result<Option<Args>, String> {
    let mut result = Args {
        options: EnumerateOptions::new(0),
        count: false,
        quiet: false,
        header: false,
        file: None,
    };
    let mut positional = Vec::new();
    let mut literal = false;
    for arg in args {
        if !literal && (arg == "--help" || arg == "-help") {
            return Ok(None);
        }
        if !literal && arg == "--" {
            literal = true;
            continue;
        }
        if let Some(value) = arg.strip_prefix("--table-memory-mib=").filter(|_| !literal) {
            result.options.table_memory_limit = number(value)?
                .checked_mul(1024 * 1024)
                .ok_or("memory limit is too large")?;
        } else if !literal && arg.starts_with('-') && arg != "-" {
            let bytes = arg.as_bytes();
            let mut i = 1;
            while i < bytes.len() {
                match bytes[i] {
                    b'c' => result.options.connected = true,
                    b't' => result.options.triangle_free = true,
                    b'f' => result.options.square_free = true,
                    b'b' => result.options.bipartite = true,
                    b'l' => result.options.canonical = true,
                    b'u' => result.count = true,
                    b'q' => result.quiet = true,
                    b'h' => result.header = true,
                    b'g' => {}
                    b'd' | b'D' => {
                        let kind = bytes[i];
                        let start = i + 1;
                        i = start;
                        while i < bytes.len() && bytes[i].is_ascii_digit() {
                            i += 1;
                        }
                        let value = number(&arg[start..i])?;
                        if kind == b'd' {
                            result.options.min_degree = value;
                        } else {
                            result.options.max_degree = Some(value);
                        }
                        continue;
                    }
                    flag => {
                        return Err(format!(
                            "unsupported option: -{} (see --help)",
                            flag as char
                        ));
                    }
                }
                i += 1;
            }
        } else {
            positional.push(arg);
        }
    }
    if positional.is_empty() {
        return Err("missing order (see --help)".into());
    }
    result.options.order = number(&positional[0])?;
    let mut index = 1;
    if let Some(edges) = positional.get(index) {
        if edges.contains(':') || edges.bytes().all(|b| b.is_ascii_digit()) {
            if let Some((min, max)) = edges.split_once(':') {
                result.options.min_edges = number(min)?;
                result.options.max_edges = if max.is_empty() {
                    None
                } else {
                    let max = number(max)?;
                    if max == 0 && result.options.min_edges > 0 {
                        None
                    } else {
                        Some(max)
                    }
                };
            } else {
                let count = number(edges)?;
                result.options.min_edges = count;
                result.options.max_edges = Some(count);
            }
            index += 1;
        }
    }
    if let Some((res, modulus)) = positional.get(index).and_then(|s| {
        s.split_once('/').filter(|(a, b)| {
            !a.is_empty() && !b.is_empty() && a.bytes().chain(b.bytes()).all(|c| c.is_ascii_digit())
        })
    }) {
        result.options.res = number(res)? as u64;
        result.options.modulus = number(modulus)? as u64;
        index += 1;
    }
    result.file = positional.get(index).filter(|s| *s != "-").cloned();
    if positional.len() > index + 1 {
        return Err("too many positional arguments (see --help)".into());
    }
    Ok(Some(result))
}
fn run() -> Result<(), Box<dyn std::error::Error>> {
    let Some(args) = parse(std::env::args().skip(1))? else {
        print!("{HELP}");
        return Ok(());
    };
    // Validate options and allocate tables before opening/truncating an output file.
    let mut generator = GraphEnumerator::new(args.options)?;
    let started = Instant::now();
    let stats = if args.count {
        generator.count()?
    } else {
        let output: Box<dyn Write> = match args.file {
            Some(path) => Box::new(std::fs::File::create(path)?),
            None => Box::new(io::stdout().lock()),
        };
        let mut writer = io::BufWriter::new(output);
        if args.header {
            writer.write_all(b">>graph6<<")?;
        }
        let mut error = None;
        let stats = generator.generate(|graph| match graph.write_graph6(&mut writer) {
            Ok(()) => ControlFlow::Continue(()),
            Err(err) => {
                error = Some(err);
                ControlFlow::Break(())
            }
        })?;
        if let Some(err) = error {
            return Err(err.into());
        }
        writer.flush()?;
        stats
    };
    if !args.quiet {
        eprintln!(
            ">Z {} graphs generated in {:.3} sec",
            stats.graphs,
            started.elapsed().as_secs_f64()
        );
    }
    Ok(())
}
fn main() {
    if let Err(error) = run() {
        eprintln!(">E canonaut-enum: {error}");
        std::process::exit(1);
    }
}
