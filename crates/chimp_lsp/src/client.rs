//! One running language server: request/response correlation, notifications, lifecycle.

use std::collections::HashMap;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use lsp_types::notification::{
    DidChangeTextDocument, DidCloseTextDocument, DidOpenTextDocument, Exit, Initialized,
    Notification, PublishDiagnostics,
};
use lsp_types::request::{
    Completion, DocumentDiagnosticRequest, GotoDefinition, HoverRequest, Initialize, References,
    Rename, Request, Shutdown, WorkspaceSymbolRequest,
};
use lsp_types::{
    ClientCapabilities, ClientInfo, CompletionClientCapabilities, CompletionParams,
    CompletionResponse, Diagnostic, DiagnosticClientCapabilities, DidChangeTextDocumentParams,
    DidCloseTextDocumentParams, DidOpenTextDocumentParams, DocumentDiagnosticParams,
    DocumentDiagnosticReport, DocumentDiagnosticReportResult, GotoDefinitionParams,
    GotoDefinitionResponse, Hover, HoverClientCapabilities, HoverParams, InitializeParams,
    InitializedParams, Location, MarkupKind, PartialResultParams, Position,
    PublishDiagnosticsClientCapabilities, PublishDiagnosticsParams, ReferenceContext,
    ReferenceParams, RenameParams, ServerCapabilities, ServerInfo, SymbolInformation,
    TextDocumentClientCapabilities, TextDocumentContentChangeEvent, TextDocumentIdentifier,
    TextDocumentItem, TextDocumentPositionParams, VersionedTextDocumentIdentifier,
    WorkDoneProgressParams, WorkspaceEdit, WorkspaceFolder, WorkspaceSymbolParams,
    WorkspaceSymbolResponse,
};
use serde_json::{Value, json};

use crate::{Error, Result, path_to_uri, transport};

const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const SHUTDOWN_GRACE: Duration = Duration::from_secs(2);

/// How to start a server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerSpec {
    /// Executable.
    pub program: PathBuf,
    /// Arguments.
    pub args: Vec<String>,
    /// Extra environment variables.
    pub env: Vec<(String, String)>,
}

type Pending = Mutex<HashMap<i64, Sender<Result<Value>>>>;

struct Shared {
    stdin: Mutex<ChildStdin>,
    pending: Pending,
    alive: AtomicBool,
}

/// A started, initialized language server.
pub struct LspClient {
    shared: Arc<Shared>,
    child: Mutex<Child>,
    next_id: AtomicI64,
    request_timeout: Duration,
    capabilities: ServerCapabilities,
    server_info: Option<ServerInfo>,
    diagnostics: Mutex<Option<Receiver<PublishDiagnosticsParams>>>,
    pid: u32,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // A panic while holding these locks leaves plain data behind; keep going.
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl LspClient {
    /// Starts the server in `root` and completes the `initialize` handshake.
    ///
    /// # Errors
    /// The executable is missing, or the server does not complete the handshake.
    pub fn start(spec: &ServerSpec, root: &Path) -> Result<Self> {
        let mut cmd = Command::new(launchable(&spec.program));
        cmd.args(&spec.args)
            .envs(spec.env.iter().map(|(k, v)| (k, v)))
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        hide_console(&mut cmd);
        let mut child = cmd.spawn().map_err(|source| Error::Spawn {
            program: spec.program.display().to_string(),
            source,
        })?;
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(Error::Protocol("server pipes unavailable".into()));
        };

        let shared = Arc::new(Shared {
            stdin: Mutex::new(stdin),
            pending: Mutex::new(HashMap::new()),
            alive: AtomicBool::new(true),
        });
        let (diag_tx, diagnostics) = mpsc::channel();
        let reader_shared = Arc::clone(&shared);
        thread::spawn(move || read_loop(&reader_shared, BufReader::new(stdout), &diag_tx));

        let mut client = Self {
            pid: child.id(),
            shared,
            child: Mutex::new(child),
            next_id: AtomicI64::new(1),
            request_timeout: DEFAULT_REQUEST_TIMEOUT,
            capabilities: ServerCapabilities::default(),
            server_info: None,
            diagnostics: Mutex::new(Some(diagnostics)),
        };
        let init = client.request::<Initialize>(initialize_params(root))?;
        client.capabilities = init.capabilities;
        client.server_info = init.server_info;
        client.notify::<Initialized>(InitializedParams {})?;
        Ok(client)
    }

    /// Replaces the per-request timeout (default 10 s).
    #[must_use]
    pub fn with_request_timeout(mut self, timeout: Duration) -> Self {
        self.request_timeout = timeout;
        self
    }

    /// What the server said it supports.
    #[must_use]
    pub fn capabilities(&self) -> &ServerCapabilities {
        &self.capabilities
    }

    /// Name and version the server reported.
    #[must_use]
    pub fn server_info(&self) -> Option<&ServerInfo> {
        self.server_info.as_ref()
    }

    /// Process id (for the status bar's memory display).
    #[must_use]
    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// Whether the server process is still running.
    #[must_use]
    pub fn is_running(&self) -> bool {
        self.shared.alive.load(Ordering::SeqCst) && matches!(lock(&self.child).try_wait(), Ok(None))
    }

    /// Diagnostics pushed by the server. The receiver can be taken once (by the code that
    /// routes diagnostics to editors); later calls return `None`.
    #[must_use]
    pub fn take_diagnostics(&self) -> Option<Receiver<PublishDiagnosticsParams>> {
        lock(&self.diagnostics).take()
    }

    /// Sends a request and waits for its result; on timeout the request is cancelled.
    ///
    /// # Errors
    /// Timeout, server exit, a JSON-RPC error, or an unexpected result shape.
    pub fn request<R: Request>(&self, params: R::Params) -> Result<R::Result> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = mpsc::channel();
        lock(&self.shared.pending).insert(id, tx);
        let mut msg = json!({"jsonrpc": "2.0", "id": id, "method": R::METHOD});
        let params = serde_json::to_value(params)?;
        if !params.is_null() {
            msg["params"] = params;
        }
        if let Err(e) = self.send(&msg) {
            lock(&self.shared.pending).remove(&id);
            return Err(e);
        }
        match rx.recv_timeout(self.request_timeout) {
            Ok(result) => Ok(serde_json::from_value(result?)?),
            Err(RecvTimeoutError::Timeout) => {
                lock(&self.shared.pending).remove(&id);
                // Best effort: the server may already be gone.
                let _ = self.send(
                    &json!({"jsonrpc": "2.0", "method": "$/cancelRequest", "params": {"id": id}}),
                );
                Err(Error::Timeout {
                    method: R::METHOD.into(),
                })
            }
            Err(RecvTimeoutError::Disconnected) => Err(Error::ServerExited),
        }
    }

    /// Sends a notification.
    ///
    /// # Errors
    /// The server has exited or the pipe failed.
    pub fn notify<N: Notification>(&self, params: N::Params) -> Result<()> {
        let mut msg = json!({"jsonrpc": "2.0", "method": N::METHOD});
        let params = serde_json::to_value(params)?;
        if !params.is_null() {
            msg["params"] = params;
        }
        self.send(&msg)
    }

    /// `textDocument/didOpen`.
    ///
    /// # Errors
    /// See [`Self::notify`].
    pub fn did_open(&self, path: &Path, language_id: &str, version: i32, text: &str) -> Result<()> {
        self.notify::<DidOpenTextDocument>(DidOpenTextDocumentParams {
            text_document: TextDocumentItem {
                uri: path_to_uri(path),
                language_id: language_id.into(),
                version,
                text: text.into(),
            },
        })
    }

    /// `textDocument/didChange` with the whole new text (valid for every sync kind).
    ///
    /// # Errors
    /// See [`Self::notify`].
    pub fn did_change(&self, path: &Path, version: i32, text: &str) -> Result<()> {
        self.notify::<DidChangeTextDocument>(DidChangeTextDocumentParams {
            text_document: VersionedTextDocumentIdentifier {
                uri: path_to_uri(path),
                version,
            },
            content_changes: vec![TextDocumentContentChangeEvent {
                range: None,
                range_length: None,
                text: text.into(),
            }],
        })
    }

    /// `textDocument/didClose`.
    ///
    /// # Errors
    /// See [`Self::notify`].
    pub fn did_close(&self, path: &Path) -> Result<()> {
        self.notify::<DidCloseTextDocument>(DidCloseTextDocumentParams {
            text_document: TextDocumentIdentifier {
                uri: path_to_uri(path),
            },
        })
    }

    /// `textDocument/diagnostic` (pull diagnostics); `None` when the server only publishes them.
    ///
    /// # Errors
    /// See [`Self::request`].
    pub fn pull_diagnostics(&self, path: &Path) -> Result<Option<Vec<Diagnostic>>> {
        if self.capabilities.diagnostic_provider.is_none() {
            return Ok(None);
        }
        let report = self.request::<DocumentDiagnosticRequest>(DocumentDiagnosticParams {
            text_document: TextDocumentIdentifier {
                uri: path_to_uri(path),
            },
            identifier: None,
            previous_result_id: None,
            work_done_progress_params: WorkDoneProgressParams::default(),
            partial_result_params: PartialResultParams::default(),
        })?;
        Ok(Some(match report {
            DocumentDiagnosticReportResult::Report(DocumentDiagnosticReport::Full(full)) => {
                full.full_document_diagnostic_report.items
            }
            // Only sent in reply to a previous result id or a partial-result token, and this
            // client sends neither.
            _ => Vec::new(),
        }))
    }

    /// `textDocument/completion`; a server answering `null` yields an empty list.
    ///
    /// # Errors
    /// See [`Self::request`].
    pub fn completion(&self, path: &Path, position: Position) -> Result<CompletionResponse> {
        Ok(self
            .request::<Completion>(CompletionParams {
                text_document_position: position_params(path, position),
                work_done_progress_params: WorkDoneProgressParams::default(),
                partial_result_params: PartialResultParams::default(),
                context: None,
            })?
            .unwrap_or(CompletionResponse::Array(Vec::new())))
    }

    /// `textDocument/hover`.
    ///
    /// # Errors
    /// See [`Self::request`].
    pub fn hover(&self, path: &Path, position: Position) -> Result<Option<Hover>> {
        self.request::<HoverRequest>(HoverParams {
            text_document_position_params: position_params(path, position),
            work_done_progress_params: WorkDoneProgressParams::default(),
        })
    }

    /// `textDocument/definition`, normalized to plain locations.
    ///
    /// # Errors
    /// See [`Self::request`].
    pub fn definition(&self, path: &Path, position: Position) -> Result<Vec<Location>> {
        let response = self.request::<GotoDefinition>(GotoDefinitionParams {
            text_document_position_params: position_params(path, position),
            work_done_progress_params: WorkDoneProgressParams::default(),
            partial_result_params: PartialResultParams::default(),
        })?;
        Ok(match response {
            None => Vec::new(),
            Some(GotoDefinitionResponse::Scalar(location)) => vec![location],
            Some(GotoDefinitionResponse::Array(locations)) => locations,
            Some(GotoDefinitionResponse::Link(links)) => links
                .into_iter()
                .map(|l| Location {
                    uri: l.target_uri,
                    range: l.target_selection_range,
                })
                .collect(),
        })
    }

    /// `textDocument/references` (Find Usages, FR-003).
    ///
    /// # Errors
    /// See [`Self::request`].
    pub fn references(
        &self,
        path: &Path,
        position: Position,
        include_declaration: bool,
    ) -> Result<Vec<Location>> {
        Ok(self
            .request::<References>(ReferenceParams {
                text_document_position: position_params(path, position),
                work_done_progress_params: WorkDoneProgressParams::default(),
                partial_result_params: PartialResultParams::default(),
                context: ReferenceContext {
                    include_declaration,
                },
            })?
            .unwrap_or_default())
    }

    /// `textDocument/rename` (Rename Symbol, FR-003).
    ///
    /// # Errors
    /// See [`Self::request`].
    pub fn rename(
        &self,
        path: &Path,
        position: Position,
        new_name: impl Into<String>,
    ) -> Result<Option<WorkspaceEdit>> {
        self.request::<Rename>(RenameParams {
            text_document_position: position_params(path, position),
            new_name: new_name.into(),
            work_done_progress_params: WorkDoneProgressParams::default(),
        })
    }

    /// `workspace/symbol` (Search Everywhere symbols tab, FR-002).
    ///
    /// # Errors
    /// See [`Self::request`].
    #[allow(deprecated)]
    pub fn workspace_symbols(&self, query: &str) -> Result<Vec<SymbolInformation>> {
        let response = self.request::<WorkspaceSymbolRequest>(WorkspaceSymbolParams {
            query: query.to_owned(),
            work_done_progress_params: WorkDoneProgressParams::default(),
            partial_result_params: PartialResultParams::default(),
        })?;
        Ok(match response {
            None => Vec::new(),
            Some(WorkspaceSymbolResponse::Flat(symbols)) => symbols,
            Some(WorkspaceSymbolResponse::Nested(symbols)) => symbols
                .into_iter()
                .filter_map(|sym| {
                    let location = match sym.location {
                        lsp_types::OneOf::Left(loc) => loc,
                        lsp_types::OneOf::Right(ws_loc) => Location {
                            uri: ws_loc.uri,
                            range: lsp_types::Range::default(),
                        },
                    };
                    Some(SymbolInformation {
                        name: sym.name,
                        kind: sym.kind,
                        tags: sym.tags,
                        deprecated: None,
                        location,
                        container_name: sym.container_name,
                    })
                })
                .collect(),
        })
    }

    /// `shutdown`, then ends the server together with every process it started (Roslyn's
    /// `BuildHost`, `MSBuild` nodes): those would otherwise outlive it, holding memory and pipes.
    /// On Windows the tree is killed while the server is still alive, because orphaned
    /// children can no longer be found from its pid; elsewhere `exit` is sent.
    ///
    /// # Errors
    /// Only if the process cannot be waited on.
    pub fn shutdown(&self) -> Result<()> {
        if self.shared.alive.load(Ordering::SeqCst) {
            // A server that ignores shutdown is killed below.
            let _ = self.request::<Shutdown>(());
            if cfg!(windows) {
                kill_tree(self.pid);
            } else {
                let _ = self.notify::<Exit>(());
            }
        }
        let deadline = Instant::now() + SHUTDOWN_GRACE;
        let mut child = lock(&self.child);
        while Instant::now() < deadline {
            if child.try_wait()?.is_some() {
                self.shared.alive.store(false, Ordering::SeqCst);
                return Ok(());
            }
            thread::sleep(Duration::from_millis(10));
        }
        let _ = child.kill();
        child.wait()?;
        self.shared.alive.store(false, Ordering::SeqCst);
        Ok(())
    }

    fn send(&self, msg: &Value) -> Result<()> {
        if !self.shared.alive.load(Ordering::SeqCst) {
            return Err(Error::ServerExited);
        }
        transport::write_message(&mut *lock(&self.shared.stdin), msg).map_err(|e| match e {
            Error::Io(_) => Error::ServerExited,
            other => other,
        })
    }
}

impl Drop for LspClient {
    fn drop(&mut self) {
        let mut child = lock(&self.child);
        if matches!(child.try_wait(), Ok(None)) {
            // Never leave an orphaned server (or its children) behind.
            kill_tree(self.pid);
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn read_loop(
    shared: &Shared,
    mut stdout: BufReader<std::process::ChildStdout>,
    diagnostics: &Sender<PublishDiagnosticsParams>,
) {
    while let Ok(Some(msg)) = transport::read_message(&mut stdout) {
        let method = msg.get("method").and_then(Value::as_str);
        let id = msg.get("id").and_then(Value::as_i64);
        match (method, id) {
            // Response to one of our requests.
            (None, Some(id)) => {
                if let Some(tx) = lock(&shared.pending).remove(&id) {
                    let _ = tx.send(response_result(&msg));
                }
            }
            // Server-to-client request: answer so the server is never blocked on us.
            (Some(method), _) if msg.get("id").is_some() => {
                let result = match method {
                    "workspace/configuration" => {
                        let n = msg["params"]["items"].as_array().map_or(0, Vec::len);
                        Value::Array(vec![Value::Null; n])
                    }
                    _ => Value::Null,
                };
                let reply = json!({"jsonrpc": "2.0", "id": msg["id"], "result": result});
                let _ = transport::write_message(&mut *lock(&shared.stdin), &reply);
            }
            (Some(PublishDiagnostics::METHOD), None) => {
                if let Ok(params) = serde_json::from_value(msg["params"].clone()) {
                    let _ = diagnostics.send(params);
                }
            }
            _ => {}
        }
    }
    shared.alive.store(false, Ordering::SeqCst);
    // Dropping the senders fails every waiting request with `ServerExited`.
    lock(&shared.pending).clear();
}

fn response_result(msg: &Value) -> Result<Value> {
    if let Some(err) = msg.get("error") {
        return Err(Error::Server {
            code: err["code"].as_i64().unwrap_or(0),
            message: err["message"].as_str().unwrap_or_default().to_owned(),
        });
    }
    Ok(msg.get("result").cloned().unwrap_or(Value::Null))
}

fn position_params(path: &Path, position: Position) -> TextDocumentPositionParams {
    TextDocumentPositionParams {
        text_document: TextDocumentIdentifier {
            uri: path_to_uri(path),
        },
        position,
    }
}

#[allow(deprecated)] // root_uri is deprecated but still read by some servers
fn initialize_params(root: &Path) -> InitializeParams {
    let uri = path_to_uri(root);
    InitializeParams {
        process_id: Some(std::process::id()),
        root_uri: Some(uri.clone()),
        workspace_folders: Some(vec![WorkspaceFolder {
            uri,
            name: root
                .file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
        }]),
        capabilities: ClientCapabilities {
            text_document: Some(TextDocumentClientCapabilities {
                hover: Some(HoverClientCapabilities {
                    dynamic_registration: Some(false),
                    content_format: Some(vec![MarkupKind::Markdown, MarkupKind::PlainText]),
                }),
                // Plain-text items only: no snippet support is advertised.
                completion: Some(CompletionClientCapabilities::default()),
                publish_diagnostics: Some(PublishDiagnosticsClientCapabilities {
                    version_support: Some(true),
                    ..PublishDiagnosticsClientCapabilities::default()
                }),
                diagnostic: Some(DiagnosticClientCapabilities {
                    dynamic_registration: Some(false),
                    related_document_support: Some(false),
                }),
                ..TextDocumentClientCapabilities::default()
            }),
            ..ClientCapabilities::default()
        },
        client_info: Some(ClientInfo {
            name: "ChimpIDE".into(),
            version: None,
        }),
        ..InitializeParams::default()
    }
}

/// Windows cannot start a program whose path is 260 characters or longer (the dotnet tool store
/// nests deeply); such paths are started through their short (8.3) form when one exists.
#[cfg(windows)]
fn launchable(program: &Path) -> PathBuf {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};

    use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;

    const MAX_PATH: usize = 260;
    if program.as_os_str().len() < MAX_PATH || !program.is_absolute() {
        return program.to_path_buf();
    }
    let long: Vec<u16> = std::ffi::OsStr::new(r"\\?\")
        .encode_wide()
        .chain(program.as_os_str().encode_wide())
        .chain(std::iter::once(0))
        .collect();
    let mut short = vec![0u16; long.len()];
    // SAFETY: `long` is NUL-terminated and `short` is writable for the length passed.
    #[allow(unsafe_code)]
    let n = unsafe {
        GetShortPathNameW(
            long.as_ptr(),
            short.as_mut_ptr(),
            u32::try_from(short.len()).unwrap_or(u32::MAX),
        )
    };
    let n = usize::try_from(n).unwrap_or(0);
    if n == 0 || n >= short.len() {
        // No short name (8.3 names disabled on the volume): try the long path anyway.
        return program.to_path_buf();
    }
    // CreateProcess does not take `\\?\` paths.
    let short = std::ffi::OsString::from_wide(&short[..n]);
    let text = short.to_string_lossy();
    PathBuf::from(text.strip_prefix(r"\\?\").unwrap_or(&text))
}

#[cfg(not(windows))]
fn launchable(program: &Path) -> PathBuf {
    program.to_path_buf()
}

/// Kills `pid` and all of its descendants (best effort; failures leave `Child::kill` as backstop).
#[cfg(windows)]
fn kill_tree(pid: u32) {
    let mut cmd = Command::new("taskkill");
    cmd.args(["/PID", &pid.to_string(), "/T", "/F"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    hide_console(&mut cmd);
    let _ = cmd.status();
}

#[cfg(not(windows))]
fn kill_tree(_pid: u32) {}

#[cfg(windows)]
fn hide_console(cmd: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
fn hide_console(_cmd: &mut Command) {}
