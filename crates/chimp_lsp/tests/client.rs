#![allow(clippy::expect_used)]
//! LSP client and registry against a scripted stub server (tests/stub/main.rs).

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use chimp_lsp::{
    Error, Language, LspClient, ManualClock, Registry, ServerSpec, language_for_path, path_to_uri,
    transport, uri_to_path,
};
use lsp_types::{CompletionResponse, HoverContents, MarkupContent, Position};

fn stub(mode: &str) -> ServerSpec {
    ServerSpec {
        program: env!("CARGO_BIN_EXE_chimp-lsp-stub").into(),
        args: vec![],
        env: vec![("STUB_MODE".into(), mode.into())],
    }
}

fn start(mode: &str) -> (tempfile::TempDir, LspClient) {
    let tmp = tempfile::tempdir().expect("tempdir");
    let client = LspClient::start(&stub(mode), tmp.path()).expect("start");
    (tmp, client)
}

#[test]
fn uri_conversion() {
    assert_eq!(
        path_to_uri(Path::new(r"C:\Repos\a b\c#.cs")).as_str(),
        "file:///C:/Repos/a%20b/c%23.cs"
    );
    assert_eq!(
        path_to_uri(Path::new("/home/x/y.ts")).as_str(),
        "file:///home/x/y.ts"
    );
}

#[test]
fn framing_round_trip_and_errors() {
    let mut buf = Vec::new();
    transport::write_message(&mut buf, &serde_json::json!({"a": "ü"})).expect("write");
    let text = String::from_utf8(buf.clone()).expect("utf8");
    assert!(text.starts_with("Content-Length: 10\r\n\r\n"), "{text}");

    let mut with_extra = b"Content-Type: application/vscode-jsonrpc; charset=utf-8\r\n".to_vec();
    with_extra.extend_from_slice(&buf);
    let msg = transport::read_message(&mut with_extra.as_slice())
        .expect("read")
        .expect("some");
    assert_eq!(msg["a"], "ü");

    assert!(
        transport::read_message(&mut &b""[..])
            .expect("eof")
            .is_none()
    );
    assert!(transport::read_message(&mut &b"X-Nope: 1\r\n\r\n{}"[..]).is_err());
}

#[test]
fn initialize_hover_definition_shutdown() {
    let (tmp, client) = start("normal");
    let caps = client.capabilities();
    assert!(caps.hover_provider.is_some());
    assert!(caps.definition_provider.is_some());

    let file = tmp.path().join("A.cs");
    let hover = client
        .hover(&file, Position::new(3, 7))
        .expect("hover")
        .expect("some");
    match hover.contents {
        HoverContents::Markup(MarkupContent { value, .. }) => {
            assert_eq!(value, "stub hover at 3:7");
        }
        other => panic!("{other:?}"),
    }

    let def = client
        .definition(&file, Position::new(3, 7))
        .expect("definition");
    assert_eq!(def.len(), 1);
    assert_eq!(def[0].uri, path_to_uri(&file));
    assert_eq!(def[0].range.start, Position::new(4, 2));

    client.shutdown().expect("shutdown");
    assert!(!client.is_running());
}

#[test]
fn diagnostics_are_published_after_did_open_and_did_change() {
    let (tmp, client) = start("normal");
    let file = tmp.path().join("A.cs");
    client
        .did_open(&file, "csharp", 1, "class A { bad }")
        .expect("did_open");
    let rx = client.take_diagnostics().expect("receiver");
    assert!(client.take_diagnostics().is_none(), "taken once");
    let diag = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("diagnostics");
    assert_eq!(diag.uri, path_to_uri(&file));
    assert_eq!(diag.diagnostics.len(), 1);
    assert_eq!(diag.diagnostics[0].message, "stub error");
    assert_eq!(diag.diagnostics[0].range.start, Position::new(0, 10));

    client
        .did_change(&file, 2, "class A {}\nbad\nbad")
        .expect("did_change");
    let diag = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("diagnostics");
    assert_eq!(diag.version, Some(2));
    let lines: Vec<u32> = diag
        .diagnostics
        .iter()
        .map(|d| d.range.start.line)
        .collect();
    assert_eq!(lines, [1, 2]);

    client.did_close(&file).expect("did_close");
    let diag = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("diagnostics");
    assert!(diag.diagnostics.is_empty(), "closing clears diagnostics");
    client.shutdown().expect("shutdown");
}

#[test]
fn pull_diagnostics_when_the_server_offers_them() {
    let (tmp, client) = start("normal");
    let file = tmp.path().join("A.cs");
    assert!(
        client.pull_diagnostics(&file).expect("pull").is_none(),
        "push-only server"
    );
    client.shutdown().expect("shutdown");

    let (tmp, client) = start("pull");
    let file = tmp.path().join("A.cs");
    client
        .did_open(&file, "csharp", 1, "ok\nbad")
        .expect("did_open");
    let items = client.pull_diagnostics(&file).expect("pull").expect("some");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].range.start, Position::new(1, 0));
    client.shutdown().expect("shutdown");
}

#[test]
fn completion_items() {
    let (tmp, client) = start("normal");
    let file = tmp.path().join("A.cs");
    let items = match client
        .completion(&file, Position::new(2, 5))
        .expect("completion")
    {
        CompletionResponse::Array(items) => items,
        CompletionResponse::List(list) => list.items,
    };
    let labels: Vec<_> = items.iter().map(|i| i.label.as_str()).collect();
    assert_eq!(labels, ["StubItem", "at 2:5"]);
    client.shutdown().expect("shutdown");
}

#[test]
fn uri_back_to_path() {
    for path in [r"C:\Repos\a b\c#.cs", r"C:\x\Ünï.ts"] {
        let uri = path_to_uri(Path::new(path));
        assert_eq!(uri_to_path(&uri).expect("path"), Path::new(path), "{uri:?}");
    }
    let lower: lsp_types::Uri = "file:///c%3A/Repos/A.cs".parse().expect("uri");
    assert_eq!(
        uri_to_path(&lower).expect("path"),
        Path::new(r"c:\Repos\A.cs")
    );
    let other: lsp_types::Uri = "https://example.com/a".parse().expect("uri");
    assert!(uri_to_path(&other).is_none());
}

#[test]
fn request_times_out() {
    let (tmp, client) = start("hang_hover");
    let client = client.with_request_timeout(Duration::from_millis(300));
    let started = std::time::Instant::now();
    let err = client
        .hover(&tmp.path().join("A.cs"), Position::new(0, 0))
        .expect_err("timeout");
    assert!(matches!(err, Error::Timeout { .. }), "{err:?}");
    assert!(started.elapsed() < Duration::from_secs(3));
    client.shutdown().expect("shutdown still works");
}

#[test]
fn server_crash_fails_pending_request() {
    let (tmp, client) = start("crash_on_hover");
    let err = client
        .hover(&tmp.path().join("A.cs"), Position::new(0, 0))
        .expect_err("crash");
    assert!(matches!(err, Error::ServerExited), "{err:?}");
    assert!(!client.is_running());
}

#[test]
fn starts_a_server_whose_path_is_longer_than_max_path() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let mut dir = tmp.path().to_path_buf();
    while dir.as_os_str().len() < 280 {
        dir.push("a-rather-long-folder-name-like-the-dotnet-tool-store");
    }
    std::fs::create_dir_all(&dir).expect("deep dir");
    let program = dir.join("Microsoft.CodeAnalysis.LanguageServer.exe");
    std::fs::copy(env!("CARGO_BIN_EXE_chimp-lsp-stub"), &program).expect("copy stub");
    let spec = ServerSpec {
        program,
        ..stub("normal")
    };
    let client = LspClient::start(&spec, tmp.path()).expect("start");
    assert!(client.is_running());
    client.shutdown().expect("shutdown");
}

#[test]
fn missing_server_binary_is_reported() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let spec = ServerSpec {
        program: tmp.path().join("nope.exe"),
        args: vec![],
        env: vec![],
    };
    assert!(matches!(
        LspClient::start(&spec, tmp.path()),
        Err(Error::Spawn { .. })
    ));
}

#[test]
fn languages_by_extension() {
    assert_eq!(
        language_for_path(Path::new("a/B.cs")),
        Some(Language::CSharp)
    );
    assert_eq!(
        language_for_path(Path::new("x.CSX")),
        Some(Language::CSharp)
    );
    for ts in ["a.ts", "a.tsx", "a.js", "a.jsx", "a.mjs", "a.cts"] {
        assert_eq!(
            language_for_path(Path::new(ts)),
            Some(Language::TypeScript),
            "{ts}"
        );
    }
    assert_eq!(language_for_path(Path::new("README.md")), None);
}

fn registry(clock: &Arc<ManualClock>) -> (tempfile::TempDir, Registry) {
    let tmp = tempfile::tempdir().expect("tempdir");
    let mut reg = Registry::new(tmp.path(), Duration::from_secs(600), clock.clone());
    reg.register(Language::CSharp, stub("normal"));
    reg.register(Language::TypeScript, stub("normal"));
    (tmp, reg)
}

#[test]
fn registry_starts_lazily_one_server_per_language() {
    let clock = Arc::new(ManualClock::default());
    let (_tmp, mut reg) = registry(&clock);
    assert_eq!(
        reg.running(),
        vec![],
        "nothing starts until a file needs it"
    );

    let a = reg.client(Language::CSharp).expect("start cs");
    let b = reg.client(Language::CSharp).expect("reuse cs");
    assert_eq!(a.pid(), b.pid());
    let ts = reg.client(Language::TypeScript).expect("start ts");
    assert_ne!(a.pid(), ts.pid());
    assert_eq!(reg.running().len(), 2);
    reg.shutdown_all();
    assert_eq!(reg.running(), vec![]);
}

#[test]
fn registry_stops_idle_servers_and_restarts_on_demand() {
    let clock = Arc::new(ManualClock::default());
    let (_tmp, mut reg) = registry(&clock);
    let first = reg.client(Language::CSharp).expect("start").pid();

    clock.advance(Duration::from_mins(9));
    assert_eq!(reg.stop_idle(), vec![]);
    reg.client(Language::CSharp).expect("touch");
    clock.advance(Duration::from_mins(9));
    assert_eq!(reg.stop_idle(), vec![], "use resets the idle timer");

    clock.advance(Duration::from_mins(2));
    assert_eq!(reg.stop_idle(), vec![Language::CSharp]);
    assert_eq!(reg.running(), vec![]);

    let second = reg.client(Language::CSharp).expect("restart").pid();
    assert_ne!(first, second);
    reg.shutdown_all();
}

#[test]
fn unregistered_language_is_an_error() {
    let clock = Arc::new(ManualClock::default());
    let tmp = tempfile::tempdir().expect("tempdir");
    let mut reg = Registry::new(tmp.path(), Duration::from_secs(600), clock);
    assert!(matches!(
        reg.client(Language::CSharp),
        Err(Error::NoServer(Language::CSharp))
    ));
}

fn process_exists(pid: u32) -> bool {
    let out = std::process::Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"])
        .output()
        .expect("tasklist");
    String::from_utf8_lossy(&out.stdout).contains(&format!("\"{pid}\""))
}

#[test]
fn shutdown_kills_processes_the_server_started() {
    let (_tmp, client) = start("spawn_child");
    let child: u32 = client
        .server_info()
        .and_then(|i| i.version.as_deref())
        .and_then(|v| v.parse().ok())
        .expect("child pid");
    assert!(process_exists(child), "child should be running");
    client.shutdown().expect("shutdown");
    std::thread::sleep(Duration::from_millis(300));
    assert!(!process_exists(child), "server's child {child} outlived it");
}

#[test]
fn dropping_a_client_kills_processes_the_server_started() {
    let (_tmp, client) = start("spawn_child");
    let child: u32 = client
        .server_info()
        .and_then(|i| i.version.as_deref())
        .and_then(|v| v.parse().ok())
        .expect("child pid");
    drop(client);
    std::thread::sleep(Duration::from_millis(300));
    assert!(!process_exists(child), "server's child {child} outlived it");
}
