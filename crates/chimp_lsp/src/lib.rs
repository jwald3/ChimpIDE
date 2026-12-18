//! `chimp_lsp` — in-house LSP client (research R5): JSON-RPC over stdio, one server per language
//! per project, started lazily and stopped when idle.

mod client;
mod registry;
pub mod servers;
pub mod transport;
mod uri;

use std::path::Path;

pub use client::{LspClient, ServerSpec};
pub use registry::{Clock, ManualClock, Registry, SystemClock};
pub use uri::{path_to_uri, uri_to_path};

/// Languages with a language server (FR-001).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Language {
    /// C# (Roslyn language server).
    CSharp,
    /// TypeScript and JavaScript (one server handles both).
    TypeScript,
}

/// The language server responsible for a file, by extension.
#[must_use]
pub fn language_for_path(path: &Path) -> Option<Language> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "cs" | "csx" => Some(Language::CSharp),
        "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "mts" | "cts" => Some(Language::TypeScript),
        _ => None,
    }
}

/// Errors produced by this crate.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The server executable could not be started.
    #[error("could not start language server {program}: {source}")]
    Spawn {
        /// Executable path.
        program: String,
        /// Underlying failure.
        source: std::io::Error,
    },
    /// Pipe failure.
    #[error(transparent)]
    Io(#[from] std::io::Error),
    /// Malformed JSON.
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    /// Malformed message framing or an unexpected message shape.
    #[error("language server protocol error: {0}")]
    Protocol(String),
    /// No response within the request timeout (the request was cancelled).
    #[error("language server did not answer {method} in time")]
    Timeout {
        /// LSP method name.
        method: String,
    },
    /// The server process exited.
    #[error("language server exited")]
    ServerExited,
    /// The server answered with a JSON-RPC error.
    #[error("language server error {code}: {message}")]
    Server {
        /// JSON-RPC error code.
        code: i64,
        /// Error message.
        message: String,
    },
    /// No server is registered for the language.
    #[error("no language server configured for {0:?}")]
    NoServer(Language),
}

/// Result alias for this crate.
pub type Result<T> = std::result::Result<T, Error>;
