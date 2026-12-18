//! `chimp_core` — domain types, project config, settings, redaction, history and secrets.
//! See specs/001-ai-first-ide/plan.md (Project Structure).

pub mod commands;
pub mod config;
pub mod history;
pub mod plan;
pub mod project;
pub mod redact;
pub mod refname;
pub mod review;
pub mod run;
pub mod search;
pub mod secrets;
pub mod session;
pub mod settings;
pub mod test_results;

/// Errors produced by this crate.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// File system failure.
    #[error(transparent)]
    Io(#[from] std::io::Error),
    /// A record could not be serialized.
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    /// Settings could not be serialized.
    #[error(transparent)]
    TomlSer(#[from] toml::ser::Error),
    /// Windows Credential Manager failure.
    #[error("credential store: {0}")]
    Secret(#[from] keyring::Error),
}

/// Result alias for this crate.
pub type Result<T> = std::result::Result<T, Error>;
