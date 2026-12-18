//! Agent tools exposed to Claude (contracts/agent-tools.md §2).

pub mod command;
pub mod control;
pub mod files;

use std::future::Future;
use std::pin::Pin;

use crate::claude::ToolDefinition;

/// Read-only Azure DevOps provider injected into the run engine for `get_work_item`,
/// `get_pr_threads`, and `get_pipeline_failure` tools.
pub trait AdoToolProvider: Send + Sync {
    /// Fetches a work item formatted as Markdown.
    fn get_work_item(&self, id: u64) -> Pin<Box<dyn Future<Output = Result<String, String>> + Send + '_>>;

    /// Fetches PR comment threads with file/line anchors.
    fn get_pr_threads(
        &self,
        pr_id: u64,
    ) -> Pin<Box<dyn Future<Output = Result<String, String>> + Send + '_>>;

    /// Fetches failed pipeline steps and error log lines.
    fn get_pipeline_failure(
        &self,
        build_id: u64,
    ) -> Pin<Box<dyn Future<Output = Result<String, String>> + Send + '_>>;
}

/// Returns all tool definitions sent to Claude (strict schemas + eager input streaming).
#[must_use]
pub fn all_tool_definitions(include_ado: bool, include_reference_repos: bool) -> Vec<ToolDefinition> {
    let mut defs = Vec::new();
    defs.extend(files::definitions());
    if include_reference_repos {
        defs.extend(files::reference_definitions());
    }
    defs.push(command::definition());
    defs.extend(control::definitions());
    if include_ado {
        defs.extend(control::ado_definitions());
    }
    defs
}
