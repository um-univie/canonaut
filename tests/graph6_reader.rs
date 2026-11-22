//! `Graph6Reader` streams the same graphs as `parse_graph6_file`.

use canonaut::graph6::{Graph6Error, Graph6ReadError, Graph6Reader, parse_graph6_file};
use std::io::{BufReader, Read};

#[test]
fn reader_matches_whole_file_parser_on_the_smoke_corpus() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("test_data/smoke");
    let mut files = 0;
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|ext| ext != "g6") {
            continue;
        }
        files += 1;
        let contents = std::fs::read(&path).unwrap();
        let expected: Vec<_> = parse_graph6_file(&contents)
            .into_iter()
            .map(Result::unwrap)
            .collect();
        // A tiny buffer forces records to span many refills.
        let streamed: Vec<_> = Graph6Reader::new(BufReader::with_capacity(7, &contents[..]))
            .map(Result::unwrap)
            .collect();
        assert_eq!(streamed.len(), expected.len(), "{}", path.display());
        for (a, b) in streamed.iter().zip(&expected) {
            assert_eq!(a.number_of_vertices(), b.number_of_vertices());
            for v in 0..a.number_of_vertices() {
                for w in 0..a.number_of_vertices() {
                    assert_eq!(a.has_edge(v, w), b.has_edge(v, w));
                }
            }
        }
    }
    assert!(files > 0, "smoke corpus not found");
}

#[test]
fn invalid_records_report_their_line_and_reading_continues() {
    let input = b">>graph6<<A_\r\n\nB?x\n:Fa@x^\nCF";
    let results: Vec<_> = Graph6Reader::new(&input[..]).collect();
    assert_eq!(results.len(), 4);
    assert_eq!(results[0].as_ref().unwrap().number_of_vertices(), 2);
    assert!(matches!(
        results[1],
        Err(Graph6ReadError::Parse {
            line: 3,
            error: Graph6Error::TrailingData
        })
    ));
    assert!(matches!(
        results[2],
        Err(Graph6ReadError::Parse {
            line: 4,
            error: Graph6Error::NotGraph6Format
        })
    ));
    // Final record without a trailing newline.
    assert_eq!(results[3].as_ref().unwrap().number_of_vertices(), 4);
    assert_eq!(
        results[1].as_ref().unwrap_err().to_string(),
        "graph6 line 3: extra data after graph6 adjacency"
    );
}

struct FailAfter<'a>(&'a [u8]);
impl Read for FailAfter<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        if self.0.is_empty() {
            return Err(std::io::Error::other("disk on fire"));
        }
        let n = buffer.len().min(self.0.len());
        buffer[..n].copy_from_slice(&self.0[..n]);
        self.0 = &self.0[n..];
        Ok(n)
    }
}

#[test]
fn io_errors_are_reported_once_and_end_the_stream() {
    let mut reader = Graph6Reader::new(BufReader::new(FailAfter(b"A_\nBw")));
    assert_eq!(reader.next().unwrap().unwrap().number_of_vertices(), 2);
    assert!(matches!(reader.next(), Some(Err(Graph6ReadError::Io(_)))));
    assert!(reader.next().is_none());
}
