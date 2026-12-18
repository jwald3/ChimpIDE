//! Test results and build output (FR-005): TRX (`dotnet test --logger trx`) and `JUnit` XML
//! (`jest`, `vitest`, `mocha` reporters) become test cases; compiler lines (`MSBuild`, `tsc`) become
//! problems; both carry source locations so the Run window can open the failing line.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::SystemTime;

use globset::GlobBuilder;
use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};
use regex::Regex;

/// A file position (1-based line and column).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceLocation {
    /// Absolute path (relative paths are joined to the project root).
    pub path: PathBuf,
    /// 1-based line.
    pub line: u32,
    /// 1-based column, when known.
    pub column: Option<u32>,
}

/// How a test ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Passed.
    Passed,
    /// Failed, errored, timed out or aborted.
    Failed,
    /// Not run (skipped, ignored, inconclusive).
    Skipped,
}

/// One test.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestCase {
    /// Display name.
    pub name: String,
    /// Result.
    pub outcome: Outcome,
    /// Run time, when reported.
    pub duration_ms: Option<u64>,
    /// Failure message.
    pub message: Option<String>,
    /// Failure stack trace or details.
    pub stack_trace: Option<String>,
    /// Where it failed, when it can be told.
    pub location: Option<SourceLocation>,
}

/// Counts by outcome.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TestSummary {
    /// Passed tests.
    pub passed: usize,
    /// Failed tests.
    pub failed: usize,
    /// Skipped tests.
    pub skipped: usize,
}

impl fmt::Display for TestSummary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} passed, {} failed, {} skipped",
            self.passed, self.failed, self.skipped
        )
    }
}

/// Counts `cases` by outcome.
#[must_use]
pub fn summarize(cases: &[TestCase]) -> TestSummary {
    let mut s = TestSummary::default();
    for case in cases {
        match case.outcome {
            Outcome::Passed => s.passed += 1,
            Outcome::Failed => s.failed += 1,
            Outcome::Skipped => s.skipped += 1,
        }
    }
    s
}

/// A results file that could not be read.
#[derive(Debug, thiserror::Error)]
pub enum ResultsError {
    /// Not well-formed XML, or cut off.
    #[error("test results are not valid XML: {0}")]
    Xml(String),
    /// Neither TRX nor `JUnit`.
    #[error("not a TRX or JUnit results file")]
    UnknownFormat,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Format {
    Trx,
    JUnit,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Capture {
    Message,
    Stack,
}

#[derive(Default)]
struct Pending {
    name: String,
    outcome: Option<Outcome>,
    duration_ms: Option<u64>,
    message: Option<String>,
    stack: String,
    file: Option<String>,
    line: Option<u32>,
}

/// Parses a TRX or `JUnit` XML results file; relative paths are resolved against `root`.
///
/// # Errors
/// The text is not well-formed XML or is neither format.
pub fn parse_results(xml: &str, root: &Path) -> Result<Vec<TestCase>, ResultsError> {
    let mut reader = Reader::from_str(xml);
    let mut format = None;
    let mut cases = Vec::new();
    let mut current: Option<Pending> = None;
    let mut capture: Option<(Capture, String)> = None;
    loop {
        let event = reader
            .read_event()
            .map_err(|e| ResultsError::Xml(e.to_string()))?;
        match event {
            Event::Start(e) | Event::Empty(e) if format.is_none() => {
                format = Some(match e.local_name().as_ref() {
                    b"TestRun" => Format::Trx,
                    b"testsuites" | b"testsuite" => Format::JUnit,
                    _ => return Err(ResultsError::UnknownFormat),
                });
                // `<testsuite/>` alone: an empty run.
            }
            Event::Start(e) => {
                open(format, &e, &mut current, &mut capture)?;
            }
            Event::Empty(e) => {
                open(format, &e, &mut current, &mut capture)?;
                capture = None;
                if is_case(format, e.local_name().as_ref()) {
                    finish(&mut current, &mut cases, root);
                }
            }
            Event::Text(t) => {
                if let Some((_, text)) = &mut capture {
                    text.push_str(&t.xml10_content().map_err(xml_err)?);
                }
            }
            Event::CData(t) => {
                if let Some((_, text)) = &mut capture {
                    text.push_str(&t.decode().map_err(xml_err)?);
                }
            }
            Event::GeneralRef(r) => {
                if let Some((_, text)) = &mut capture {
                    if let Some(c) = r.resolve_char_ref().map_err(xml_err)? {
                        text.push(c);
                    } else {
                        let name = r.decode().map_err(xml_err)?;
                        let resolved = quick_xml::escape::resolve_predefined_entity(&name);
                        text.push_str(resolved.unwrap_or_default());
                    }
                }
            }
            Event::End(e) => {
                let name = e.local_name();
                if let (Some((what, text)), Some(case)) = (capture.take(), current.as_mut()) {
                    match what {
                        Capture::Message => case.message = Some(text),
                        Capture::Stack => case.stack.push_str(&text),
                    }
                }
                if is_case(format, name.as_ref()) {
                    finish(&mut current, &mut cases, root);
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if format.is_none() || current.is_some() {
        return Err(ResultsError::Xml("unexpected end of file".into()));
    }
    Ok(cases)
}

fn xml_err(e: impl fmt::Display) -> ResultsError {
    ResultsError::Xml(e.to_string())
}

fn is_case(format: Option<Format>, name: &[u8]) -> bool {
    matches!(
        (format, name),
        (Some(Format::Trx), b"UnitTestResult") | (Some(Format::JUnit), b"testcase")
    )
}

fn attr(e: &BytesStart<'_>, name: &str) -> Result<Option<String>, ResultsError> {
    for a in e.attributes() {
        let a = a.map_err(xml_err)?;
        if a.key.local_name().as_ref() == name.as_bytes() {
            return Ok(Some(
                a.normalized_value(quick_xml::XmlVersion::Implicit1_0)
                    .map_err(xml_err)?
                    .into_owned(),
            ));
        }
    }
    Ok(None)
}

fn open(
    format: Option<Format>,
    e: &BytesStart<'_>,
    current: &mut Option<Pending>,
    capture: &mut Option<(Capture, String)>,
) -> Result<(), ResultsError> {
    let name = e.local_name();
    match (format, name.as_ref()) {
        (Some(Format::Trx), b"UnitTestResult") => {
            *current = Some(Pending {
                name: attr(e, "testName")?.unwrap_or_default(),
                outcome: Some(trx_outcome(&attr(e, "outcome")?.unwrap_or_default())),
                duration_ms: attr(e, "duration")?.as_deref().and_then(trx_duration_ms),
                ..Pending::default()
            });
        }
        (Some(Format::Trx), b"Message") if current.is_some() => {
            *capture = Some((Capture::Message, String::new()));
        }
        (Some(Format::Trx), b"StackTrace") if current.is_some() => {
            *capture = Some((Capture::Stack, String::new()));
        }
        (Some(Format::JUnit), b"testcase") => {
            let test = attr(e, "name")?.unwrap_or_default();
            let class = attr(e, "classname")?.unwrap_or_default();
            let name = if class.is_empty() || class == test {
                test
            } else if class.ends_with(&test) {
                class
            } else {
                format!("{class} › {test}")
            };
            *current = Some(Pending {
                name,
                outcome: Some(Outcome::Passed),
                duration_ms: attr(e, "time")?
                    .and_then(|t| t.parse::<f64>().ok())
                    .filter(|t| t.is_finite() && *t >= 0.)
                    .map(seconds_to_ms),
                file: attr(e, "file")?,
                line: attr(e, "line")?.and_then(|l| l.parse().ok()),
                ..Pending::default()
            });
        }
        (Some(Format::JUnit), b"failure" | b"error") => {
            if let Some(case) = current.as_mut() {
                case.outcome = Some(Outcome::Failed);
                case.message = attr(e, "message")?.filter(|m| !m.is_empty());
                *capture = Some((Capture::Stack, String::new()));
            }
        }
        (Some(Format::JUnit), b"skipped") => {
            if let Some(case) = current.as_mut() {
                case.outcome = Some(Outcome::Skipped);
            }
        }
        _ => {}
    }
    Ok(())
}

fn finish(current: &mut Option<Pending>, cases: &mut Vec<TestCase>, root: &Path) {
    let Some(p) = current.take() else {
        return;
    };
    let stack = p.stack.replace("\r\n", "\n").trim().to_owned();
    let location = match (&p.file, p.line) {
        (Some(file), Some(line)) => Some(SourceLocation {
            path: resolve(root, file),
            line,
            column: None,
        }),
        _ => stack_location(&stack, root),
    };
    let message = p
        .message
        .map(|m| m.replace("\r\n", "\n").trim().to_owned())
        .or_else(|| stack.lines().next().map(str::to_owned))
        .filter(|m| !m.is_empty());
    cases.push(TestCase {
        name: p.name,
        outcome: p.outcome.unwrap_or(Outcome::Passed),
        duration_ms: p.duration_ms,
        message,
        stack_trace: (!stack.is_empty()).then_some(stack),
        location,
    });
}

fn trx_outcome(outcome: &str) -> Outcome {
    match outcome {
        "Passed" | "PassedButRunAborted" => Outcome::Passed,
        "Failed" | "Error" | "Timeout" | "Aborted" => Outcome::Failed,
        _ => Outcome::Skipped,
    }
}

/// `hh:mm:ss.fffffff`.
fn trx_duration_ms(text: &str) -> Option<u64> {
    let mut parts = text.split(':');
    let (h, m, s) = (parts.next()?, parts.next()?, parts.next()?);
    let seconds =
        h.parse::<f64>().ok()? * 3600. + m.parse::<f64>().ok()? * 60. + s.parse::<f64>().ok()?;
    (seconds.is_finite() && seconds >= 0.).then(|| seconds_to_ms(seconds))
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // checked finite, ≥ 0
fn seconds_to_ms(seconds: f64) -> u64 {
    (seconds * 1000.).round() as u64
}

fn resolve(root: &Path, path: &str) -> PathBuf {
    let p = Path::new(path);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        root.join(p)
    }
}

static DOTNET_FRAME: LazyLock<Regex> = LazyLock::new(|| {
    #[allow(clippy::expect_used)] // constant pattern
    Regex::new(r" in (?P<path>.+):line (?P<line>\d+)\s*$").expect("regex")
});
static JS_FRAME: LazyLock<Regex> = LazyLock::new(|| {
    #[allow(clippy::expect_used)] // constant pattern
    Regex::new(
        r"^\s*at (?:.*?\()?(?P<path>(?:[A-Za-z]:)?[^():]+):(?P<line>\d+):(?P<col>\d+)\)?\s*$",
    )
    .expect("regex")
});

/// The first stack frame that points into the project (not into `node_modules` or the runtime).
#[must_use]
pub fn stack_location(stack: &str, root: &Path) -> Option<SourceLocation> {
    stack.lines().find_map(|frame| {
        if let Some(c) = DOTNET_FRAME.captures(frame) {
            return Some(SourceLocation {
                path: resolve(root, c.name("path")?.as_str()),
                line: c.name("line")?.as_str().parse().ok()?,
                column: None,
            });
        }
        let c = JS_FRAME.captures(frame)?;
        let path = c.name("path")?.as_str();
        if path.contains("node_modules") || path.starts_with("node:") {
            return None;
        }
        Some(SourceLocation {
            path: resolve(root, path),
            line: c.name("line")?.as_str().parse().ok()?,
            column: c.name("col")?.as_str().parse().ok(),
        })
    })
}

/// Error or warning.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    /// Fails the build.
    Error,
    /// Reported only.
    Warning,
}

/// A compiler message with its location.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildProblem {
    /// Where.
    pub location: SourceLocation,
    /// Error or warning.
    pub severity: Severity,
    /// Compiler code (`CS0103`, `TS2304`).
    pub code: Option<String>,
    /// Text.
    pub message: String,
}

static PAREN_LINE: LazyLock<Regex> = LazyLock::new(|| {
    #[allow(clippy::expect_used)] // constant pattern
    Regex::new(
        r"^\s*(?P<path>(?:[A-Za-z]:)?[^:(]+?)\((?P<line>\d+),(?P<col>\d+)(?:,\d+,\d+)?\)\s*:\s*(?P<sev>error|warning)\s+(?P<code>[A-Za-z]+\d+)\s*:\s*(?P<msg>.*?)(?:\s+\[[^\]]+\])?\s*$",
    )
    .expect("regex")
});
static TSC_PRETTY_LINE: LazyLock<Regex> = LazyLock::new(|| {
    #[allow(clippy::expect_used)] // constant pattern
    Regex::new(
        r"^\s*(?P<path>(?:[A-Za-z]:)?[^:(]+?):(?P<line>\d+):(?P<col>\d+)\s+-\s+(?P<sev>error|warning)\s+(?P<code>TS\d+):\s*(?P<msg>.*?)\s*$",
    )
    .expect("regex")
});

/// Parses one line of `MSBuild` or `tsc` output; `None` for anything else.
#[must_use]
pub fn parse_build_line(line: &str, root: &Path) -> Option<BuildProblem> {
    let c = PAREN_LINE
        .captures(line)
        .or_else(|| TSC_PRETTY_LINE.captures(line))?;
    Some(BuildProblem {
        location: SourceLocation {
            path: resolve(root, c.name("path")?.as_str().trim()),
            line: c.name("line")?.as_str().parse().ok()?,
            column: c.name("col")?.as_str().parse().ok(),
        },
        severity: if &c["sev"] == "error" {
            Severity::Error
        } else {
            Severity::Warning
        },
        code: c.name("code").map(|m| m.as_str().to_owned()),
        message: c.name("msg")?.as_str().to_owned(),
    })
}

/// Result files under `root` matching `glob` (relative, `/`-separated) and modified at or after
/// `since` — the files the run just wrote. `.git` and `node_modules` are skipped.
#[must_use]
pub fn find_result_files(root: &Path, glob: &str, since: SystemTime) -> Vec<PathBuf> {
    let Ok(glob) = GlobBuilder::new(glob).literal_separator(true).build() else {
        return Vec::new();
    };
    let matcher = glob.compile_matcher();
    let mut found = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                let name = entry.file_name();
                if name != ".git" && name != "node_modules" {
                    stack.push(path);
                }
                continue;
            }
            let Ok(rel) = path.strip_prefix(root) else {
                continue;
            };
            let rel = rel.to_string_lossy().replace('\\', "/");
            let fresh = entry
                .metadata()
                .and_then(|m| m.modified())
                .is_ok_and(|t| t >= since);
            if fresh && matcher.is_match(&rel) {
                found.push(path);
            }
        }
    }
    found.sort();
    found
}
