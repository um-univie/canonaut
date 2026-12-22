use std::io::Write;
use std::process::{Command, Output, Stdio};

/// Runs `canonaut enum ARGS`.
fn run(args: &[&str]) -> Output {
    canonaut(&[&["enum"], args].concat(), b"")
}

/// Runs `canonaut ARGS` with `input` on standard input.
fn canonaut(args: &[&str], input: &[u8]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_canonaut"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // Write from another thread: a child that fills its stdout pipe before
    // reading all of its input would otherwise wait on us forever.
    let mut stdin = child.stdin.take().unwrap();
    let input = input.to_vec();
    let writer = std::thread::spawn(move || {
        // The child may exit early (on an error) without reading everything.
        let _ = stdin.write_all(&input);
    });
    let output = child.wait_with_output().unwrap();
    writer.join().unwrap();
    output
}

fn stdout(output: Output) -> String {
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap()
}
#[test]
fn graph6_count_and_filters() {
    let output = run(&["-q", "4"]);
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    assert_eq!(
        run(&["-q", "4", "2:0"]).stdout,
        run(&["-q", "4", "2:6"]).stdout
    );
    assert_eq!(run(&["-q", "4", "0:0"]).stdout, b"C?\n");
    assert_eq!(
        output
            .stdout
            .split(|&b| b == b'\n')
            .filter(|s| !s.is_empty())
            .count(),
        11
    );
    let output = run(&["-clq", "-d2", "-D2", "4", "4:4"]);
    assert!(output.status.success());
    assert_eq!(output.stdout, b"Cr\n");
    let output = run(&["-u", "5"]);
    assert!(output.status.success());
    assert!(output.stdout.is_empty());
    assert!(
        String::from_utf8(output.stderr)
            .unwrap()
            .contains("34 graphs generated")
    );
    let output = run(&["-qu", "5"]);
    assert!(output.status.success());
    assert!(output.stdout.is_empty());
    assert!(output.stderr.is_empty());
}
#[test]
fn headers_help_and_errors() {
    assert_eq!(run(&["-hq", "1"]).stdout, b">>graph6<<@\n");
    assert!(run(&["--help"]).status.success());
    for args in [
        &["0"][..],
        &["-s", "4"],
        &["-D", "4"],
        &["4", "5:3"],
        &["-d4", "-D2", "4"],
        &["--table-memory-mib=0", "8"],
        &["5", "1/1"],
        &["5", "0/0"],
        &["5", "0/1", "-", "extra"],
        &["-D999999999999999999999999999999", "4"],
    ] {
        let output = run(args);
        assert!(!output.status.success(), "{args:?}");
        assert!(output.stdout.is_empty());
        assert!(!output.stderr.is_empty());
    }
}

#[test]
fn restricted_class_flags() {
    for (flags, count) in [("-ut", 410), ("-uf", 351), ("-ub", 303), ("-uctfb", 30)] {
        let output = run(&[flags, "8"]);
        assert!(output.status.success());
        let summary = String::from_utf8(output.stderr).unwrap();
        assert!(
            summary.contains(&format!("{count} graphs generated")),
            "{flags}: {summary}"
        );
    }
}

#[test]
fn res_mod_parts_concatenate_to_the_whole_output() {
    let lines = |output: Output| -> Vec<Vec<u8>> {
        assert!(output.status.success(), "{output:?}");
        output
            .stdout
            .split(|&b| b == b'\n')
            .filter(|s| !s.is_empty())
            .map(<[u8]>::to_vec)
            .collect()
    };
    let mut whole = lines(run(&["-ql", "7"]));
    let mut parts: Vec<_> = (0..3)
        .flat_map(|res| lines(run(&["-ql", "7", &format!("{res}/3")])))
        .collect();
    whole.sort();
    parts.sort();
    assert_eq!(parts, whole);
    assert_eq!(lines(run(&["-ql", "7", "0:21", "0/1"])).len(), 1044);
    assert!(!run(&["-q", "7", "3/3"]).status.success());
}

#[test]
fn top_level_help_version_and_errors() {
    assert!(stdout(canonaut(&["--help"], b"")).contains("Commands:"));
    assert!(stdout(canonaut(&["--version"], b"")).starts_with("canonaut "));
    for command in ["canon", "aut", "iso", "classes", "enum", "gen"] {
        assert!(stdout(canonaut(&[command, "--help"], b"")).starts_with("Usage: canonaut"));
    }
    for args in [
        &[][..],
        &["nope"],
        &["aut", "-x"],
        &["canon", "--nope"],
        &["gen", "paley", "9"],
    ] {
        let output = canonaut(args, b"");
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(output.stdout.is_empty());
    }
}

#[test]
fn canon_gives_equal_forms_for_isomorphic_graphs() {
    // Three labelings of the 4-cycle, then a star.
    let input = b"Cr\nCl\nC]\nCs\n";
    for backend in [&[][..], &["-s"]] {
        let forms = stdout(canonaut(&[&["canon"], backend].concat(), input));
        let forms: Vec<&str> = forms.lines().collect();
        assert_eq!(forms.len(), 4);
        assert_eq!(forms[0], forms[1]);
        assert_eq!(forms[0], forms[2]);
        assert_ne!(forms[0], forms[3]);
    }
    let labeled = stdout(canonaut(&["canon", "-l"], b"Cr\n"));
    let (form, labeling) = labeled.trim_end().split_once('\t').unwrap();
    assert_eq!(form, stdout(canonaut(&["canon"], b"Cr\n")).trim_end());
    let mut labeling: Vec<u32> = labeling.split(' ').map(|v| v.parse().unwrap()).collect();
    labeling.sort();
    assert_eq!(labeling, [0, 1, 2, 3]);
    let error = canonaut(&["canon", "--colors=0,1"], b"Cr\n");
    assert_eq!(error.status.code(), Some(2));
}

#[test]
fn aut_reports_orders_orbits_and_generators() {
    let cycle = stdout(canonaut(&["gen", "cycle", "6"], b""));
    for backend in [&[][..], &["-s"]] {
        let output = stdout(canonaut(
            &[&["aut", "-go"], backend].concat(),
            cycle.as_bytes(),
        ));
        let lines: Vec<&str> = output.lines().collect();
        assert_eq!(lines[0], "order=12 orbits=1 generators=2");
        assert!(lines[1..3].iter().all(|line| line.starts_with('(')));
        assert_eq!(lines[3], "0 0 0 0 0 0");
    }
    let complete = stdout(canonaut(&["gen", "complete", "40"], b""));
    assert_eq!(
        stdout(canonaut(&["aut"], complete.as_bytes())),
        "order=815915283247897734345611269596115894272000000000 orbits=1 generators=39\n"
    );
    let empty = stdout(canonaut(&["gen", "empty", "3"], b""));
    assert_eq!(
        stdout(canonaut(&["aut", "--colors=0,0,1"], empty.as_bytes())),
        "order=2 orbits=2 generators=1\n"
    );
}

#[test]
fn gen_families() {
    let order = |family: &[&str]| {
        let graph = stdout(canonaut(&[&["gen"], family].concat(), b""));
        stdout(canonaut(&["aut"], graph.as_bytes()))
    };
    assert!(order(&["paley", "13"]).starts_with("order=78 "));
    assert!(order(&["hadamard", "4"]).starts_with("order=12 "));
    assert!(order(&["cfi", "4", "twisted"]).starts_with("order=192 "));
    assert!(order(&["star", "4"]).starts_with("order=6 "));
    assert!(order(&["path", "5"]).starts_with("order=2 "));
    assert_eq!(
        stdout(canonaut(&["gen", "random", "30", "0.5", "7"], b"")),
        stdout(canonaut(&["gen", "random", "30", "0.5", "7"], b""))
    );
    for args in [
        &["cfi", "5"][..],
        &["hadamard", "6"],
        &["random", "5", "2", "1"],
        &["cycle"],
    ] {
        assert_eq!(
            canonaut(&[&["gen"], args].concat(), b"").status.code(),
            Some(2),
            "{args:?}"
        );
    }
}

#[test]
fn classes_and_iso_agree_with_enumeration() {
    let graphs = stdout(run(&["-q", "5"]));
    let canonical = stdout(canonaut(&["canon"], graphs.as_bytes()));
    let input = format!("{graphs}{canonical}");
    for backend in [&[][..], &["-s"]] {
        let classes = stdout(canonaut(
            &[&["classes", "-cq"], backend].concat(),
            input.as_bytes(),
        ));
        assert_eq!(classes.lines().count(), 34);
        assert!(classes.lines().all(|line| line.starts_with("2\t")));
    }
    let output = canonaut(&["classes"], graphs.as_bytes());
    assert!(
        String::from_utf8(output.stderr)
            .unwrap()
            .contains("34 graphs read, 34 classes")
    );

    let directory = std::env::temp_dir().join(format!("canonaut-cli-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let file = directory.join("first.g6");
    std::fs::write(&file, b"Cr\nCr\n").unwrap();
    let path = file.to_str().unwrap();
    let output = canonaut(&["iso", path, "-"], b"Cl\nCs\n");
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(output.stdout, b"yes\nno\n");
    assert_eq!(
        canonaut(&["iso", path, "-"], b"C]\nCl\n").status.code(),
        Some(0)
    );
    assert_eq!(
        canonaut(&["iso", path, "-"], b"C]\n").status.code(),
        Some(2)
    );
    std::fs::remove_dir_all(&directory).unwrap();
}

#[test]
fn sparse6_and_digraph6_input_and_output() {
    // The path 0-1-2-3 in each format, and the same path relabeled.
    let graph6 = b"Ch\n";
    let sparse6 = stdout(canonaut(&["convert", "--output=sparse6"], graph6));
    assert_eq!(sparse6, ":Cdv\n");
    let digraph6 = stdout(canonaut(&["convert", "--output=digraph6"], graph6));
    assert_eq!(
        stdout(canonaut(
            &["convert", "--output=graph6"],
            digraph6.as_bytes()
        )),
        "Ch\n"
    );
    assert_eq!(
        stdout(canonaut(
            &["convert", "--output=sparse6"],
            sparse6.as_bytes()
        )),
        sparse6
    );

    // canon writes in the input's format unless told otherwise.
    for backend in [&[][..], &["-s"]] {
        let canon = |input: &[u8], extra: &[&str]| {
            stdout(canonaut(&[&["canon"], backend, extra].concat(), input))
        };
        let from_sparse6 = canon(sparse6.as_bytes(), &[]);
        assert!(from_sparse6.starts_with(':'));
        assert_eq!(
            canon(sparse6.as_bytes(), &["--output=graph6"]),
            canon(graph6, &[])
        );
        assert!(canon(digraph6.as_bytes(), &[]).starts_with('&'));
    }

    // Mixed formats fall into the same classes and compare as isomorphic.
    let mixed = format!("Ch\n{sparse6}CF\n");
    let classes = stdout(canonaut(&["classes", "-cq"], mixed.as_bytes()));
    assert_eq!(classes, "2\tCh\n1\tCF\n");
    let directory = std::env::temp_dir().join(format!("canonaut-formats-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let file = directory.join("path.s6");
    std::fs::write(&file, &sparse6).unwrap();
    // CY is the path 0-2-1-3.
    let output = canonaut(&["iso", file.to_str().unwrap(), "-"], b"CY\n");
    assert_eq!(output.stdout, b"yes\n");
    std::fs::remove_dir_all(&directory).unwrap();

    // Directed graphs: arcs 0->1 and 1->0 are not the same digraph as 0->1.
    let arcs = stdout(canonaut(&["aut"], b"&AO\n&AW\n"));
    assert_eq!(
        arcs,
        "order=1 orbits=2 generators=0\norder=2 orbits=1 generators=1\n"
    );

    // What a format cannot hold is an error, not a silent change.
    for (args, input) in [
        (&["convert", "--output=graph6"][..], &b"&AO\n"[..]),
        (&["convert", "--output=sparse6"], b"&AO\n"),
        (&["convert", "--output=graph6"], b":@^\n"),
        (&["convert"], b"Ch\n"),
        (&["canon", "--output=nope"], b"Ch\n"),
    ] {
        assert_eq!(canonaut(args, input).status.code(), Some(2), "{args:?}");
    }
    assert_eq!(
        stdout(canonaut(&["gen", "--output=sparse6", "path", "4"], b"")),
        ":Cdv\n"
    );
}

#[test]
fn jobs_do_not_change_the_output() {
    // 12,346 graphs: several batches for two and three workers.
    let graphs = stdout(run(&["-q", "8"]));
    for command in [
        &["canon"][..],
        &["canon", "-s", "-l"],
        &["aut", "-go"],
        &["classes", "-cq"],
    ] {
        let single = stdout(canonaut(command, graphs.as_bytes()));
        for jobs in ["-j2", "-j3", "--jobs=0"] {
            let parallel = stdout(canonaut(&[command, &[jobs]].concat(), graphs.as_bytes()));
            assert!(parallel == single, "{command:?} {jobs}");
        }
    }
    // An invalid record stops the output at the same place.
    let mut input = graphs.clone();
    input.insert_str(graphs.len() / 2, "C~~\n");
    let single = canonaut(&["canon"], input.as_bytes());
    let parallel = canonaut(&["canon", "-j3"], input.as_bytes());
    assert_eq!(single.status.code(), Some(2));
    assert_eq!(parallel.status.code(), Some(2));
    assert_eq!(single.stdout, parallel.stdout);
    assert_eq!(single.stderr, parallel.stderr);
    assert_eq!(
        canonaut(&["gen", "-j2", "path", "3"], b"").status.code(),
        Some(2)
    );
}

#[test]
fn short_records_with_huge_orders_are_errors() {
    for args in [
        &["canon"][..],
        &["canon", "-s"],
        &["aut"],
        &["convert", "--output=sparse6"],
    ] {
        let output = canonaut(args, b"Bw\n:~~@?????\n");
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        let message = String::from_utf8(output.stderr).unwrap();
        assert!(message.contains("line 2"), "{message}");
    }
}

#[test]
fn the_empty_graph_after_another_has_order_one() {
    for args in [&["aut"][..], &["aut", "-s"]] {
        assert_eq!(
            stdout(canonaut(args, b"C~\n?\n")),
            "order=24 orbits=1 generators=3\norder=1 orbits=0 generators=0\n"
        );
    }
}
