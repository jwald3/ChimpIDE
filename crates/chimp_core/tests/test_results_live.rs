#![allow(clippy::expect_used)]
//! Live check of the FR-005 parsers against real `dotnet build` / `dotnet test` output on a copy
//! of fixtures/dotnet-sample. Ignored by default (needs the .NET SDK and `NuGet` access):
//! `cargo test -p chimp_core --test test_results_live -- --ignored`.

use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, SystemTime};

use chimp_core::test_results::{
    Outcome, Severity, find_result_files, parse_build_line, parse_results, summarize,
};

fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).expect("mkdir");
    for entry in fs::read_dir(from).expect("read_dir").flatten() {
        let name = entry.file_name();
        if name == "bin" || name == "obj" || name == "TestResults" {
            continue;
        }
        let target = to.join(&name);
        if entry.path().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), &target).expect("copy");
        }
    }
}

fn run(root: &Path, args: &[&str]) -> String {
    let out = Command::new("dotnet")
        .args(args)
        .current_dir(root)
        .env("DOTNET_CLI_UI_LANGUAGE", "en")
        .output()
        .expect("dotnet");
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

#[test]
#[ignore = "runs the real .NET SDK"]
fn real_dotnet_build_and_test_output() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path().join("sample");
    copy_dir(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/dotnet-sample"),
        &root,
    );

    // A compile error: line 9, column 16 of SampleLoader.cs.
    let loader = root.join("src/Sample/SampleLoader.cs");
    let good = fs::read_to_string(&loader).expect("read");
    fs::write(
        &loader,
        good.replacen("return await source", "return await sourceX", 1),
    )
    .expect("break");
    let output = run(&root, &["build"]);
    let problems: Vec<_> = output
        .lines()
        .filter_map(|l| parse_build_line(l, &root))
        .filter(|p| p.severity == Severity::Error)
        .collect();
    eprintln!("{problems:#?}");
    assert!(
        problems
            .iter()
            .any(|p| p.code.as_deref() == Some("CS0103")
                && p.location.path.ends_with("SampleLoader.cs")),
        "{output}"
    );

    // A failing test, run with the TRX logger as project.toml's default test_command does.
    fs::write(&loader, good).expect("fix");
    let tests = root.join("tests/Sample.Tests/SampleLoaderTests.cs");
    let text = fs::read_to_string(&tests).expect("read tests");
    fs::write(
        &tests,
        text.replacen("Assert.Equal(\"S-100\"", "Assert.Equal(\"S-999\"", 1),
    )
    .expect("break test");
    let started = SystemTime::now() - Duration::from_secs(2);
    let output = run(&root, &["test", "--logger", "trx"]);
    let files = find_result_files(&root, "**/TestResults/*.trx", started);
    assert_eq!(files.len(), 1, "{output}");
    let cases = parse_results(&fs::read_to_string(&files[0]).expect("trx"), &root).expect("parse");
    eprintln!("{cases:#?}");
    let summary = summarize(&cases);
    assert_eq!((summary.passed, summary.failed), (1, 1), "{summary}");
    let failed = cases
        .iter()
        .find(|c| c.outcome == Outcome::Failed)
        .expect("failed");
    let location = failed.location.as_ref().expect("location");
    assert!(
        location.path.ends_with("SampleLoaderTests.cs"),
        "{location:?}"
    );
    assert_eq!(location.line, 17, "the Assert.Equal line");
}
