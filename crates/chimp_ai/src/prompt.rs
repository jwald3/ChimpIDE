//! Stable system-prompt builder and volatile context renderer with large-context guard
//! (contracts/agent-tools.md §1, FR-015).

use std::fmt::Write;
use std::fs;
use std::path::Path;

use chimp_core::config::AiConfig;
use chimp_core::session::{ContextItem, ContextItemKind, ReferenceRepo};

/// Maximum total bytes of attached context included in the first user message.
const MAX_CONTEXT_BYTES: usize = 120_000;
/// Maximum bytes per single attached file before truncating with a note.
const MAX_SINGLE_FILE_BYTES: usize = 32_000;

/// Builds the stable system prompt (no timestamps, IDs, or volatile data so prompt caching hits).
#[must_use]
pub fn build_system_prompt(project_instructions: Option<&str>) -> String {
    let mut prompt = String::from(
        "You are ChimpIDE's autonomous software engineering assistant.\n\
         \n\
         Core rules:\n\
         - You are working inside an isolated Git worktree of the developer's repository.\n\
         - Before making code edits, inspect the relevant code and call `report_plan` with your ordered steps, intended files, and mapped acceptance criteria.\n\
         - If a work item has no description or acceptance criteria and the request is ambiguous, ask clarifying questions instead of guessing.\n\
         - All file paths are relative to the worktree root. Never attempt to read or modify files outside the project or secret files.\n\
         - When read-only reference repositories are attached, you may inspect their code, styles, and patterns via `list_reference_files`, `search_reference_code`, and `read_reference_file`.\n\
         - Prefer `edit_file` over `write_file` for targeted modifications to existing files.\n\
         - Run the project's build and tests via `run_command` and fix any failures before calling `finish_run`.\n\
         - Never attempt to push, commit, or mutate Azure DevOps directly; the developer reviews and applies your diff in one step.\n\
         - When done, call `finish_run` with a concise Markdown summary of what changed and how it was verified.\n",
    );

    if let Some(instructions) = project_instructions.filter(|s| !s.trim().is_empty()) {
        prompt.push_str("\n## Project Instructions\n\n");
        prompt.push_str(instructions.trim());
        prompt.push('\n');
    }

    prompt
}

/// Output of rendering the first user message with attached context.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedContext {
    /// Complete first user message text.
    pub message: String,
    /// Items that were skipped or truncated due to the context budget (edge case: large repos).
    pub unread_items: Vec<String>,
}

/// Renders the developer's prompt plus pinned context items and attached reference repos under [`MAX_CONTEXT_BYTES`].
#[must_use]
pub fn build_initial_user_message(
    user_prompt: &str,
    context_items: &[ContextItem],
    reference_repos: &[ReferenceRepo],
    project_root: &Path,
    ai_config: &AiConfig,
) -> RenderedContext {
    let mut out = String::new();
    let mut unread_items = Vec::new();
    let mut used_bytes = 0usize;

    if !reference_repos.is_empty() {
        out.push_str("## Read-Only Reference Repositories\n\n");
        out.push_str("You have read-only access to the following sibling repositories via `list_reference_files`, `search_reference_code`, and `read_reference_file` (pass `repo` by exact name):\n");
        for repo in reference_repos {
            let _ = writeln!(out, "- `{}`", repo.name);
        }
        out.push('\n');
    }

    if !context_items.is_empty() {
        out.push_str("## Attached Context\n\n");
        for item in context_items {
            if matches!(item.kind, ContextItemKind::File | ContextItemKind::Selection) {
                let path_part = item.reference.split(':').next().unwrap_or(&item.reference);
                if ai_config.is_excluded(path_part) {
                    unread_items.push(format!("{} (excluded by secrets/exclusions)", item.label));
                    continue;
                }
            }

            let body = if let Some(inline) = &item.content {
                Some(inline.clone())
            } else if item.kind == ContextItemKind::File {
                fs::read_to_string(project_root.join(&item.reference)).ok()
            } else {
                None
            };

            let Some(mut text) = body else {
                unread_items.push(format!("{} (unreadable)", item.label));
                continue;
            };

            if text.len() > MAX_SINGLE_FILE_BYTES {
                let mut end = MAX_SINGLE_FILE_BYTES;
                while !text.is_char_boundary(end) {
                    end -= 1;
                }
                text.truncate(end);
                text.push_str("\n... [truncated; use read_file with line ranges for more]\n");
                unread_items.push(format!("{} (truncated to 32 KB)", item.label));
            }

            if used_bytes + text.len() > MAX_CONTEXT_BYTES {
                unread_items.push(format!("{} (skipped: context budget reached)", item.label));
                continue;
            }

            used_bytes += text.len();
            let kind_label = match item.kind {
                ContextItemKind::File => "File",
                ContextItemKind::Selection => "Selection",
                ContextItemKind::WorkItem => "Azure DevOps Work Item",
                ContextItemKind::PrThread => "PR Comment Thread",
                ContextItemKind::PipelineFailure => "Pipeline Failure",
                ContextItemKind::TestFailure => "Test Failure",
                ContextItemKind::Error => "Diagnostic Error",
                ContextItemKind::ReferenceRepo => "Reference Repository",
                ContextItemKind::Feedback => "User Feedback",
            };
            let _ = writeln!(out, "### {kind_label}: {}\n```\n{text}\n```\n", item.label);
        }

        if !unread_items.is_empty() {
            out.push_str("Note: Some attached items were truncated or omitted to stay within context limits:\n");
            for note in &unread_items {
                let _ = writeln!(out, "- {note}");
            }
            out.push('\n');
        }
    }

    out.push_str("## Developer Request\n\n");
    out.push_str(user_prompt.trim());
    out.push('\n');

    RenderedContext {
        message: out,
        unread_items,
    }
}
