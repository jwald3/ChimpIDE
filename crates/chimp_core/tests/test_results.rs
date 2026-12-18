#![allow(clippy::expect_used)]
//! Test result and build output parsing (FR-005): TRX from `dotnet test`, `JUnit` XML from JS
//! test runners, compiler error lines, and source locations for click-through.

use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime};

use chimp_core::test_results::{
    BuildProblem, Outcome, Severity, SourceLocation, TestSummary, find_result_files,
    parse_build_line, parse_results, stack_location, summarize,
};

const TRX: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<TestRun id="1" xmlns="http://microsoft.com/schemas/VisualStudio/TeamTest/2010">
  <Results>
    <UnitTestResult testName="Sample.Tests.LoaderTests.Loads" outcome="Passed" duration="00:00:00.0123000" />
    <UnitTestResult testName="Sample.Tests.LoaderTests.Fails" outcome="Failed" duration="00:00:01.5000000">
      <Output>
        <ErrorInfo>
          <Message>Assert.Equal() Failure&#xD;&#xA;Expected: 1&#xD;&#xA;Actual:   2</Message>
          <StackTrace>   at Sample.Tests.LoaderTests.Fails() in C:\repo\tests\LoaderTests.cs:line 27
   at System.RuntimeMethodHandle.InvokeMethod(Object target)</StackTrace>
        </ErrorInfo>
      </Output>
    </UnitTestResult>
    <UnitTestResult testName="Sample.Tests.LoaderTests.Later" outcome="NotExecuted" />
  </Results>
</TestRun>"#;

const JUNIT: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<testsuites name="jest tests" tests="3" failures="1">
  <testsuite name="math" tests="3">
    <testcase classname="math adds" name="adds" time="0.004"/>
    <testcase classname="math divides" name="divides" time="0.010">
      <failure message="expected 2 to be 3">Error: expected 2 to be 3
    at Object.&lt;anonymous&gt; (C:\repo\node_modules\expect\build\index.js:10:5)
    at Object.&lt;anonymous&gt; (C:\repo\src\math.test.ts:12:21)</failure>
    </testcase>
    <testcase classname="math skips" name="skips"><skipped/></testcase>
  </testsuite>
</testsuites>"#;

#[test]
fn trx_results() {
    let cases = parse_results(TRX, Path::new(r"C:\repo")).expect("trx");
    assert_eq!(cases.len(), 3);
    assert_eq!(cases[0].name, "Sample.Tests.LoaderTests.Loads");
    assert_eq!(cases[0].outcome, Outcome::Passed);
    assert_eq!(cases[0].duration_ms, Some(12));

    let failed = &cases[1];
    assert_eq!(failed.outcome, Outcome::Failed);
    assert_eq!(failed.duration_ms, Some(1500));
    assert!(
        failed
            .message
            .as_deref()
            .expect("message")
            .starts_with("Assert.Equal() Failure")
    );
    assert_eq!(
        failed.location,
        Some(SourceLocation {
            path: r"C:\repo\tests\LoaderTests.cs".into(),
            line: 27,
            column: None,
        })
    );
    assert_eq!(cases[2].outcome, Outcome::Skipped);
    assert_eq!(
        summarize(&cases),
        TestSummary {
            passed: 1,
            failed: 1,
            skipped: 1
        }
    );
    assert_eq!(
        summarize(&cases).to_string(),
        "1 passed, 1 failed, 1 skipped"
    );
}

#[test]
fn junit_results_point_at_the_first_frame_outside_dependencies() {
    let cases = parse_results(JUNIT, Path::new(r"C:\repo")).expect("junit");
    let names: Vec<_> = cases.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["math adds", "math divides", "math skips"]);
    assert_eq!(cases[1].outcome, Outcome::Failed);
    assert_eq!(cases[1].duration_ms, Some(10));
    assert_eq!(cases[1].message.as_deref(), Some("expected 2 to be 3"));
    assert_eq!(
        cases[1].location,
        Some(SourceLocation {
            path: r"C:\repo\src\math.test.ts".into(),
            line: 12,
            column: Some(21),
        })
    );
    assert_eq!(cases[2].outcome, Outcome::Skipped);
}

#[test]
fn junit_file_and_line_attributes_win_and_relative_paths_join_the_root() {
    let xml = r#"<testsuite><testcase name="t" file="src/a.test.ts" line="4"><error message="boom"/></testcase></testsuite>"#;
    let cases = parse_results(xml, Path::new(r"C:\repo")).expect("junit");
    assert_eq!(
        cases[0].outcome,
        Outcome::Failed,
        "errors count as failures"
    );
    assert_eq!(
        cases[0].location,
        Some(SourceLocation {
            path: Path::new(r"C:\repo").join("src/a.test.ts"),
            line: 4,
            column: None,
        })
    );
}

#[test]
fn unreadable_results_are_errors() {
    assert!(parse_results("<html/>", Path::new(".")).is_err());
    assert!(parse_results("<TestRun><Results><UnitTestResult", Path::new(".")).is_err());
}

#[test]
fn stack_locations() {
    let root = Path::new(r"C:\repo");
    assert_eq!(
        stack_location("   at A.B() in /src/x/File.cs:line 9", root).map(|l| l.line),
        Some(9)
    );
    assert_eq!(
        stack_location("    at run (src/app.ts:3:7)", root),
        Some(SourceLocation {
            path: root.join("src/app.ts"),
            line: 3,
            column: Some(7),
        })
    );
    assert_eq!(
        stack_location("    at node:internal/process/task_queues:95:5", root),
        None
    );
    assert_eq!(stack_location("no frames here", root), None);
}

#[test]
fn build_lines() {
    let root = Path::new(r"C:\repo");
    let msbuild = r"C:\repo\src\Sample\Loader.cs(14,9): error CS0103: The name 'x' does not exist in the current context [C:\repo\src\Sample\Sample.csproj]";
    assert_eq!(
        parse_build_line(msbuild, root),
        Some(BuildProblem {
            location: SourceLocation {
                path: r"C:\repo\src\Sample\Loader.cs".into(),
                line: 14,
                column: Some(9),
            },
            severity: Severity::Error,
            code: Some("CS0103".into()),
            message: "The name 'x' does not exist in the current context".into(),
        })
    );

    let warning = parse_build_line(
        r"src\Program.cs(3,1,3,9): warning CS8618: Non-nullable property",
        root,
    )
    .expect("warning");
    assert_eq!(warning.severity, Severity::Warning);
    assert_eq!(warning.location.path, root.join(r"src\Program.cs"));

    let tsc = parse_build_line("src/app.ts(3,7): error TS2304: Cannot find name 'y'.", root)
        .expect("tsc");
    assert_eq!(tsc.code.as_deref(), Some("TS2304"));
    let pretty = parse_build_line("src/app.ts:3:7 - error TS2304: Cannot find name 'y'.", root)
        .expect("tsc pretty");
    assert_eq!(pretty.location, tsc.location);

    for noise in [
        "Build succeeded.",
        "    0 Warning(s)",
        "  Determining projects to restore...",
        "",
    ] {
        assert_eq!(parse_build_line(noise, root), None, "{noise}");
    }
}

#[test]
fn result_files_from_this_run_only() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path();
    let results = root.join("tests/Sample.Tests/TestResults");
    fs::create_dir_all(&results).expect("dir");
    fs::create_dir_all(root.join("node_modules/x/TestResults")).expect("nm");
    let old = results.join("old.trx");
    fs::write(&old, TRX).expect("old");
    let before = SystemTime::now() - Duration::from_secs(60);
    let after_old = SystemTime::now() + Duration::from_millis(1);
    std::thread::sleep(Duration::from_millis(20));
    let new = results.join("new.trx");
    fs::write(&new, TRX).expect("new");
    fs::write(root.join("node_modules/x/TestResults/dep.trx"), TRX).expect("dep");
    fs::write(results.join("notes.txt"), "").expect("txt");

    let glob = "**/TestResults/*.trx";
    assert_eq!(
        find_result_files(root, glob, after_old),
        std::slice::from_ref(&new)
    );
    let mut all = find_result_files(root, glob, before);
    all.sort();
    assert_eq!(all, [new, old], "node_modules is never searched");
}
