//! Scripted LSP server used by `tests/client.rs`. Behaviour is selected with `STUB_MODE`:
//! `normal` (default), `hang_hover` (never answers hover), `crash_on_hover` (exits on hover),
//! `spawn_child` (starts a long-lived child and reports its pid as `serverInfo.version`, like
//! Roslyn's `BuildHost`), `sleep` (the child: does nothing for a minute), `pull` (offers pull
//! diagnostics instead of publishing them).
//!
//! Diagnostics: one "stub error" for every line containing `bad`, at that word.

use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Write};

use serde_json::{Value, json};

fn read_message(input: &mut impl BufRead) -> Option<Value> {
    let mut length = None;
    loop {
        let mut line = String::new();
        if input.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some(v) = line.strip_prefix("Content-Length: ") {
            length = v.parse::<usize>().ok();
        }
    }
    let mut body = vec![0; length?];
    input.read_exact(&mut body).ok()?;
    serde_json::from_slice(&body).ok()
}

fn send(out: &mut impl Write, msg: &Value) {
    let body = msg.to_string();
    let _ = write!(out, "Content-Length: {}\r\n\r\n{body}", body.len());
    let _ = out.flush();
}

fn diagnostics(text: &str) -> Vec<Value> {
    text.lines()
        .enumerate()
        .filter_map(|(line, s)| {
            let col = s.find("bad")?;
            Some(json!({
                "range": {"start": {"line": line, "character": col},
                          "end": {"line": line, "character": col + 3}},
                "severity": 1,
                "message": "stub error"
            }))
        })
        .collect()
}

fn publish(out: &mut impl Write, uri: &Value, version: &Value, items: &[Value]) {
    send(
        out,
        &json!({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {
            "uri": uri, "version": version, "diagnostics": items
        }}),
    );
}

/// Text synchronisation and pull diagnostics; `false` for any other method.
fn handle_document(
    method: &str,
    msg: &Value,
    pull: bool,
    texts: &mut HashMap<String, String>,
    out: &mut impl Write,
) -> bool {
    let id = msg.get("id").cloned();
    match method {
        "textDocument/didOpen" | "textDocument/didChange" => {
            let doc = &msg["params"]["textDocument"];
            let uri = doc["uri"].clone();
            let text = if method == "textDocument/didOpen" {
                doc["text"].as_str()
            } else {
                msg["params"]["contentChanges"][0]["text"].as_str()
            }
            .unwrap_or_default()
            .to_owned();
            if !pull {
                publish(out, &uri, &doc["version"], &diagnostics(&text));
            }
            texts.insert(uri.as_str().unwrap_or_default().to_owned(), text);
        }
        "textDocument/didClose" => {
            let uri = msg["params"]["textDocument"]["uri"].clone();
            texts.remove(uri.as_str().unwrap_or_default());
            publish(out, &uri, &Value::Null, &[]);
        }
        "textDocument/diagnostic" => {
            let uri = msg["params"]["textDocument"]["uri"]
                .as_str()
                .unwrap_or_default();
            let items = diagnostics(texts.get(uri).map_or("", String::as_str));
            send(
                out,
                &json!({"jsonrpc": "2.0", "id": id, "result": {"kind": "full", "items": items}}),
            );
        }
        _ => return false,
    }
    true
}

fn main() {
    let mode = std::env::var("STUB_MODE").unwrap_or_else(|_| "normal".into());
    if mode == "sleep" {
        std::thread::sleep(std::time::Duration::from_secs(60));
        return;
    }
    let child_pid = (mode == "spawn_child").then(|| {
        std::env::current_exe()
            .and_then(|exe| {
                std::process::Command::new(exe)
                    .env("STUB_MODE", "sleep")
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .spawn()
            })
            .map_or(0, |c| c.id())
    });
    let pull = mode == "pull";
    let mut texts = HashMap::<String, String>::new();
    let mut input = BufReader::new(io::stdin());
    let mut out = io::stdout();
    while let Some(msg) = read_message(&mut input) {
        let method = msg["method"].as_str().unwrap_or_default().to_owned();
        if handle_document(&method, &msg, pull, &mut texts, &mut out) {
            continue;
        }
        let id = msg.get("id").cloned();
        match method.as_str() {
            "initialize" => {
                let mut caps = json!({
                    "hoverProvider": true,
                    "definitionProvider": true,
                    "completionProvider": {"triggerCharacters": ["."]}
                });
                if pull {
                    caps["diagnosticProvider"] =
                        json!({"interFileDependencies": false, "workspaceDiagnostics": false});
                }
                send(
                    &mut out,
                    &json!({"jsonrpc": "2.0", "id": id, "result": {
                        "capabilities": caps,
                        "serverInfo": {"name": "stub", "version": child_pid.map(|p| p.to_string())}
                    }}),
                );
            }
            "textDocument/completion" => {
                let p = &msg["params"]["position"];
                let at = format!("at {}:{}", p["line"], p["character"]);
                send(
                    &mut out,
                    &json!({"jsonrpc": "2.0", "id": id, "result": [
                        {"label": "StubItem"}, {"label": at}
                    ]}),
                );
            }
            "textDocument/hover" => match mode.as_str() {
                "hang_hover" => {}
                "crash_on_hover" => std::process::exit(3),
                _ => {
                    let p = &msg["params"]["position"];
                    let text = format!("stub hover at {}:{}", p["line"], p["character"]);
                    send(
                        &mut out,
                        &json!({"jsonrpc": "2.0", "id": id, "result": {
                            "contents": {"kind": "markdown", "value": text}
                        }}),
                    );
                }
            },
            "textDocument/definition" => {
                let uri = msg["params"]["textDocument"]["uri"].clone();
                send(
                    &mut out,
                    &json!({"jsonrpc": "2.0", "id": id, "result": {
                        "uri": uri,
                        "range": {"start": {"line": 4, "character": 2}, "end": {"line": 4, "character": 9}}
                    }}),
                );
            }
            "shutdown" => send(
                &mut out,
                &json!({"jsonrpc": "2.0", "id": id, "result": null}),
            ),
            "exit" => std::process::exit(0),
            _ => {
                if id.is_some() {
                    send(
                        &mut out,
                        &json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "unknown"}}),
                    );
                }
            }
        }
    }
}
