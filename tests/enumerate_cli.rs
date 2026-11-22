use std::process::{Command, Output};
fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_canonaut-enum"))
        .args(args)
        .output()
        .unwrap()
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
        &["5", "0/1", "extra"],
        &["5", "0/1"],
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
