//! `chimp_ado` — Azure DevOps REST client, Entra ID PKCE / PAT auth, work items, pull requests,
//! pipelines, and activity poller (contracts/azure-devops.md, FR-016 – FR-026).

pub mod auth;
pub mod builds;
pub mod client;
pub mod models;
pub mod poller;
pub mod pull_requests;
pub mod work_items;

/// Errors produced by this crate.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Authentication setup or token exchange failure.
    #[error("Azure DevOps auth failed: {0}")]
    Auth(String),
    /// HTTP 401 — token/PAT expired; developer must sign in again.
    #[error("Azure DevOps session expired (401): please sign in again")]
    Unauthorized,
    /// HTTP 409 or JSON Patch `test /rev` failure.
    #[error("work item changed on server (rev conflict): {0}")]
    RevConflict(String),
    /// HTTP 400 / 403 / 404 / 5xx with Azure DevOps message.
    #[error("Azure DevOps error ({status}): {message}")]
    Api {
        /// HTTP status code.
        status: u16,
        /// Server message.
        message: String,
    },
    /// Network connectivity error (triggers offline state without blocking local features).
    #[error("Azure DevOps unreachable: {0}")]
    Network(String),
    /// Unexpected JSON or protocol payload.
    #[error("Azure DevOps protocol error: {0}")]
    Protocol(String),
    /// Secret store / core error.
    #[error(transparent)]
    Core(#[from] chimp_core::Error),
}

/// Result alias for this crate.
pub type Result<T> = std::result::Result<T, Error>;
