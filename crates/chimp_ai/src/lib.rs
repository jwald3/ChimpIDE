//! `chimp_ai` — Claude Messages SSE client, agent tools, permission policy, autonomous run engine,
//! drafting helpers, and crash recovery.

pub mod claude;
pub mod claude_code;
pub mod drafting;
pub mod engine;
pub mod policy;
pub mod prompt;
pub mod recovery;
pub mod tools;

/// Errors produced by this crate.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// No Claude API key or OAuth access token configured.
    #[error("Claude credentials not configured (set API key in Settings -> AI or ANTHROPIC_API_KEY)")]
    MissingCredentials,
    /// Local Claude Code CLI executable (`claude`) was not found.
    #[error("Claude Code CLI (`claude`) was not found on PATH or standard install locations")]
    ClaudeCodeNotFound,
    /// HTTP transport failure.
    #[error("Claude HTTP error: {0}")]
    Http(String),
    /// Non-success HTTP status from Anthropic API.
    #[error("Claude API error ({status}): {message}")]
    Api {
        /// HTTP status code.
        status: u16,
        /// Error body.
        message: String,
    },
    /// SSE or JSON protocol parse error.
    #[error("Claude protocol error: {0}")]
    Protocol(String),
    /// Git worktree / diff error.
    #[error(transparent)]
    Git(#[from] chimp_git::Error),
    /// Core error.
    #[error(transparent)]
    Core(#[from] chimp_core::Error),
}

/// Result alias for this crate.
pub type Result<T> = std::result::Result<T, Error>;
