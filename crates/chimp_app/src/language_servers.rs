//! Language servers for one project window (T029): servers start on first use, off the UI
//! thread, and documents are kept in sync with them. Everything here may block (process start,
//! pipe writes, waiting for replies), so callers run it on the background executor.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError};
use std::time::Duration;

use chimp_lsp::{Language, LspClient, Registry, ServerSpec, SystemClock};
use lsp_types::{Diagnostic, PublishDiagnosticsParams};

/// Finds (installing if needed) the server for a language.
pub type SpecProvider = dyn Fn(Language) -> chimp_lsp::Result<ServerSpec> + Send + Sync;

/// How a window gets its language servers.
#[derive(Clone)]
pub struct ServerSource {
    /// Server lookup.
    pub specs: Arc<SpecProvider>,
    /// Servers unused this long are stopped (settings: `language_server_idle_minutes`).
    pub idle_timeout: Duration,
}

impl std::fmt::Debug for ServerSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServerSource")
            .field("idle_timeout", &self.idle_timeout)
            .finish_non_exhaustive()
    }
}

/// Name shown in the status bar.
#[must_use]
pub fn display_name(language: Language) -> &'static str {
    match language {
        Language::CSharp => "C#",
        Language::TypeScript => "TypeScript",
    }
}

/// `languageId` sent in `didOpen`.
#[must_use]
pub fn language_id(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some("cs" | "csx") => "csharp",
        Some("tsx") => "typescriptreact",
        Some("jsx") => "javascriptreact",
        Some("js" | "mjs" | "cjs") => "javascript",
        _ => "typescript",
    }
}

/// Whether typing `new_text` should ask the server for completions.
#[must_use]
pub fn is_completion_trigger(new_text: &str) -> bool {
    new_text
        .chars()
        .last()
        .is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '.')
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Servers {
    registry: Registry,
    registered: HashSet<Language>,
    /// Install or lookup failures, kept so a missing server is not retried on every keystroke.
    unavailable: HashMap<Language, String>,
}

/// The language servers of one project.
pub struct LanguageServers {
    servers: Mutex<Servers>,
    specs: Arc<SpecProvider>,
    diagnostics: Mutex<Vec<Receiver<PublishDiagnosticsParams>>>,
}

impl LanguageServers {
    /// Servers for the project at `root`; none start until a document needs one.
    #[must_use]
    pub fn new(root: &Path, source: &ServerSource) -> Arc<Self> {
        Arc::new(Self {
            servers: Mutex::new(Servers {
                registry: Registry::new(root, source.idle_timeout, Arc::new(SystemClock)),
                registered: HashSet::new(),
                unavailable: HashMap::new(),
            }),
            specs: Arc::clone(&source.specs),
            diagnostics: Mutex::new(Vec::new()),
        })
    }

    /// The running server for `language`, starting (and on first use installing) it. Blocks.
    ///
    /// # Errors
    /// The server is unavailable or fails to start.
    pub fn client(&self, language: Language) -> chimp_lsp::Result<Arc<LspClient>> {
        let mut servers = lock(&self.servers);
        if let Some(message) = servers.unavailable.get(&language) {
            return Err(chimp_lsp::Error::Protocol(message.clone()));
        }
        if !servers.registered.contains(&language) {
            match (self.specs)(language) {
                Ok(spec) => {
                    servers.registry.register(language, spec);
                    servers.registered.insert(language);
                }
                Err(e) => {
                    servers.unavailable.insert(language, e.to_string());
                    return Err(e);
                }
            }
        }
        let client = servers.registry.client(language)?;
        // A newly started server hands over its diagnostics channel exactly once.
        if let Some(rx) = client.take_diagnostics() {
            lock(&self.diagnostics).push(rx);
        }
        Ok(client)
    }

    /// Running servers as `(language, pid)`; `None` while a server is starting (the UI must not
    /// wait for that).
    #[must_use]
    pub fn running(&self) -> Option<Vec<(Language, u32)>> {
        match self.servers.try_lock() {
            Ok(servers) => Some(servers.registry.running()),
            Err(TryLockError::Poisoned(p)) => Some(p.into_inner().registry.running()),
            Err(TryLockError::WouldBlock) => None,
        }
    }

    /// Already-running LSP clients (for workspace symbol queries without blocking startup).
    #[must_use]
    pub fn active_clients(&self) -> Vec<Arc<LspClient>> {
        match self.servers.try_lock() {
            Ok(servers) => servers.registry.running_clients(),
            Err(TryLockError::Poisoned(p)) => p.into_inner().registry.running_clients(),
            Err(TryLockError::WouldBlock) => Vec::new(),
        }
    }

    /// Stops servers that have been idle for the timeout. Blocks.
    pub fn stop_idle(&self) -> Vec<Language> {
        lock(&self.servers).registry.stop_idle()
    }

    /// Stops every server. Blocks.
    pub fn shutdown_all(&self) {
        lock(&self.servers).registry.shutdown_all();
    }

    /// Whether any server may still push diagnostics.
    #[must_use]
    pub fn has_diagnostic_channels(&self) -> bool {
        !lock(&self.diagnostics).is_empty()
    }

    /// Diagnostics pushed since the last call; channels of exited servers are dropped.
    #[must_use]
    pub fn take_pushed_diagnostics(&self) -> Vec<PublishDiagnosticsParams> {
        let mut out = Vec::new();
        lock(&self.diagnostics).retain(|rx| {
            loop {
                match rx.try_recv() {
                    Ok(params) => out.push(params),
                    Err(TryRecvError::Empty) => return true,
                    Err(TryRecvError::Disconnected) => return false,
                }
            }
        });
        out
    }
}

struct DocState {
    text: String,
    version: i32,
    /// `(server pid, version)` the server last received; a different pid means the server was
    /// restarted (idle stop, crash) and the document must be opened again.
    synced: Option<(u32, i32)>,
}

/// One open file as the language server sees it.
pub struct Document {
    path: PathBuf,
    language: Language,
    servers: Arc<LanguageServers>,
    state: Mutex<DocState>,
    /// Held while sending, so versions reach the server in order.
    send: Mutex<()>,
}

impl Document {
    /// A document for `path`, or `None` when no server handles its language.
    #[must_use]
    pub fn new(path: &Path, servers: &Arc<LanguageServers>) -> Option<Arc<Self>> {
        let language = chimp_lsp::language_for_path(path)?;
        Some(Arc::new(Self {
            path: path.to_path_buf(),
            language,
            servers: Arc::clone(servers),
            state: Mutex::new(DocState {
                text: String::new(),
                version: 0,
                synced: None,
            }),
            send: Mutex::new(()),
        }))
    }

    /// The file.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Version of the latest recorded text.
    #[must_use]
    pub fn version(&self) -> i32 {
        lock(&self.state).version
    }

    /// Records the current text (cheap; [`Self::sync`] sends it).
    pub fn set_text(&self, text: &str) {
        let mut state = lock(&self.state);
        if state.text != text {
            text.clone_into(&mut state.text);
            state.version += 1;
        }
    }

    /// Brings the server up to date with the latest text, starting it if needed. Blocks.
    ///
    /// # Errors
    /// The server is unavailable or the pipe failed.
    pub fn sync(&self) -> chimp_lsp::Result<Arc<LspClient>> {
        let client = self.servers.client(self.language)?;
        let _sending = lock(&self.send);
        let pid = client.pid();
        let (text, version, opened) = {
            let state = lock(&self.state);
            match state.synced {
                Some((p, v)) if p == pid && v == state.version => return Ok(client),
                Some((p, _)) => (state.text.clone(), state.version, p == pid),
                None => (state.text.clone(), state.version, false),
            }
        };
        if opened {
            client.did_change(&self.path, version, &text)?;
        } else {
            client.did_open(&self.path, language_id(&self.path), version, &text)?;
        }
        lock(&self.state).synced = Some((pid, version));
        Ok(client)
    }

    /// Syncs, then asks for diagnostics if the server answers such requests (`None` when it
    /// pushes them instead). Blocks.
    ///
    /// # Errors
    /// See [`Self::sync`].
    pub fn sync_and_pull(&self) -> chimp_lsp::Result<Option<Vec<Diagnostic>>> {
        let client = self.sync()?;
        client.pull_diagnostics(&self.path)
    }

    /// Tells the server the file was closed (best effort). Blocks.
    pub fn close(&self) {
        let _sending = lock(&self.send);
        let Some((pid, _)) = lock(&self.state).synced.take() else {
            return;
        };
        let running = self.servers.running().unwrap_or_default();
        if running
            .iter()
            .any(|(l, p)| *l == self.language && *p == pid)
            && let Ok(client) = self.servers.client(self.language)
        {
            let _ = client.did_close(&self.path);
        }
    }
}
