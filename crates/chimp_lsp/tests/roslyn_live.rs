#![allow(clippy::expect_used)]
//! Live check against the real Roslyn language server on fixtures/dotnet-sample (spike T010).
//! Ignored by default: it installs the pinned server into `%LOCALAPPDATA%\ChimpIDE\cache` on first
//! run and needs the .NET SDK. Run with `cargo test -p chimp_lsp --test roslyn_live -- --ignored`.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use chimp_lsp::servers::{self, SystemInstaller};
use chimp_lsp::{Language, LspClient};
use lsp_types::{HoverContents, Position};

#[test]
#[ignore = "installs and runs the real Roslyn server"]
fn roslyn_hover_and_definition_on_dotnet_sample() {
    let cache = PathBuf::from(std::env::var("LOCALAPPDATA").expect("LOCALAPPDATA"))
        .join("ChimpIDE")
        .join("cache");
    let spec = servers::ensure(&cache, Language::CSharp, &SystemInstaller).expect("install");

    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/dotnet-sample");
    let root = std::fs::canonicalize(root).expect("fixture");
    let root = PathBuf::from(root.to_string_lossy().trim_start_matches(r"\\?\"));
    let file = root.join("src/Sample/SampleLoader.cs");
    let text = std::fs::read_to_string(&file).expect("read");

    let started = Instant::now();
    let client = LspClient::start(&spec, &root)
        .expect("start")
        .with_request_timeout(Duration::from_secs(30));
    eprintln!("initialize: {:?} (pid {})", started.elapsed(), client.pid());
    client
        .did_open(&file, "csharp", 1, &text)
        .expect("did_open");

    // `source.FetchAsync` on line 9 (0-based 8), column 28. Roslyn answers empty until the
    // project has loaded, so poll.
    let at = Position::new(8, 28);
    let deadline = Instant::now() + Duration::from_secs(120);
    let hover = loop {
        if let Some(h) = client.hover(&file, at).expect("hover") {
            break h;
        }
        assert!(Instant::now() < deadline, "no hover within 120 s");
        std::thread::sleep(Duration::from_millis(500));
    };
    eprintln!("first hover: {:?}", started.elapsed());
    let shown = match hover.contents {
        HoverContents::Markup(m) => m.value,
        other => format!("{other:?}"),
    };
    assert!(shown.contains("FetchAsync"), "{shown}");

    let defs = client.definition(&file, at).expect("definition");
    assert!(defs.iter().any(|d| d.range.start.line == 14), "{defs:?}");

    // A broken edit must produce an error, whether Roslyn pushes or is asked (pull).
    eprintln!(
        "pull diagnostics offered: {}",
        client.capabilities().diagnostic_provider.is_some()
    );
    let pushed = client.take_diagnostics().expect("receiver");
    client
        .did_change(&file, 2, &text.replacen("FetchAsync", "FetchAsyncNope", 1))
        .expect("did_change");
    let deadline = Instant::now() + Duration::from_secs(60);
    let errors = loop {
        let mut found: Vec<lsp_types::Diagnostic> = client
            .pull_diagnostics(&file)
            .expect("pull")
            .unwrap_or_default();
        while let Ok(p) = pushed.try_recv() {
            found.extend(p.diagnostics);
        }
        let errors: Vec<_> = found
            .into_iter()
            .filter(|d| d.severity == Some(lsp_types::DiagnosticSeverity::ERROR))
            .collect();
        if !errors.is_empty() {
            break errors;
        }
        assert!(Instant::now() < deadline, "no error diagnostic within 60 s");
        std::thread::sleep(Duration::from_millis(500));
    };
    eprintln!(
        "diagnostics: {:?} -> {}",
        started.elapsed(),
        errors[0].message
    );

    let completions = match client.completion(&file, at).expect("completion") {
        lsp_types::CompletionResponse::Array(items) => items,
        lsp_types::CompletionResponse::List(list) => list.items,
    };
    eprintln!("completions: {}", completions.len());
    assert_ne!(completions.len(), 0, "no completions");
    client.shutdown().expect("shutdown");
}
