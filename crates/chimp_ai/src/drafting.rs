//! Single-shot low-effort AI drafting helpers (Stories 3, 4, 5):
//! commit messages, PR title/description, PR review summary & risks, PR comment replies,
//! and pipeline failure explanations.

use std::path::{Path, PathBuf};

use chimp_core::config::{AiProvider, CommitLinkStyle};
use chimp_core::secrets::SecretStore;
use chimp_core::session::WorkItemRef;

use crate::Result;
use crate::claude::{
    ClaudeAuth, ClaudeClient, Effort, Message, MessagesRequest, default_max_tokens,
};
use crate::claude_code::{find_claude_cli, run_one_shot_prompt};

/// Execution backend for single-shot AI drafting helpers.
pub enum DraftBackend {
    /// Local Claude Code CLI (`claude -p`), using the developer's Claude subscription.
    ClaudeCode {
        /// Working directory for Claude Code.
        cwd: PathBuf,
    },
    /// Direct Anthropic Messages HTTP API.
    AnthropicApi {
        /// Configured HTTP client.
        client: ClaudeClient,
        /// Target model id.
        model: String,
    },
}

impl DraftBackend {
    /// Resolves the active drafting backend from project AI settings.
    /// When `ClaudeCode` is selected and `claude` is installed, uses it directly with no API key.
    pub fn resolve(provider: AiProvider, model: &str, cwd: &Path) -> Result<Self> {
        if provider == AiProvider::ClaudeCode && find_claude_cli().is_some() {
            return Ok(Self::ClaudeCode {
                cwd: cwd.to_path_buf(),
            });
        }
        let auth = ClaudeAuth::resolve(&SecretStore::default())?;
        let client = ClaudeClient::new(auth)?;
        Ok(Self::AnthropicApi {
            client,
            model: model.to_owned(),
        })
    }
}

/// Drafted pull request title and Markdown body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftedPr {
    /// Suggested PR title.
    pub title: String,
    /// Suggested PR Markdown description.
    pub description: String,
}

/// Drafts a concise commit message from a staged diff and optional linked work item (FR-020).
pub async fn draft_commit_message(
    backend: &DraftBackend,
    staged_diff: &str,
    work_item: Option<&WorkItemRef>,
    link_style: CommitLinkStyle,
) -> Result<String> {
    let mut prompt = String::from(
        "Write a concise, clear Git commit message (imperative subject <= 72 chars, optional short body) for the staged diff below. Return ONLY the commit message text with no markdown fences.\n",
    );
    if let Some(wi) = work_item {
        prompt.push_str(&format!("\nLinked Work Item: #{} - {} ({})\n", wi.id, wi.title, wi.work_item_type));
        if link_style == CommitLinkStyle::HashId {
            prompt.push_str(&format!("Include `#{}` in the commit message so Azure Repos links it.\n", wi.id));
        }
    }
    prompt.push_str("\nStaged diff:\n");
    prompt.push_str(truncate(staged_diff, 16_000));

    let mut text = single_shot(
        backend,
        "You draft crisp Git commit messages from diffs.",
        prompt,
    )
    .await?;

    if let Some(wi) = work_item
        && link_style == CommitLinkStyle::HashId
    {
        let tag = format!("#{}", wi.id);
        if !text.contains(&tag) {
            text.push_str(&format!("\n\nRefs {tag}"));
        }
    }
    Ok(text.trim().to_owned())
}

/// Drafts a pull request title and description (summary, changes, testing, linked work item).
pub async fn draft_pull_request(
    backend: &DraftBackend,
    commits: &str,
    diff: &str,
    work_item: Option<&WorkItemRef>,
) -> Result<DraftedPr> {
    let mut prompt = String::from(
        "Draft a Pull Request title on the first line (`TITLE: ...`), followed by a blank line and a Markdown description with sections: ## Summary, ## What Changed, ## How It Was Tested, ## Linked Work Item.\n",
    );
    if let Some(wi) = work_item {
        prompt.push_str(&format!("\nWork Item: #{} - {} ({})\n", wi.id, wi.title, wi.work_item_type));
    }
    prompt.push_str("\nCommits:\n");
    prompt.push_str(commits);
    prompt.push_str("\n\nDiff:\n");
    prompt.push_str(truncate(diff, 24_000));

    let raw = single_shot(
        backend,
        "You write clear, structured Azure DevOps pull request descriptions.",
        prompt,
    )
    .await?;

    let mut lines = raw.lines();
    let first = lines.next().unwrap_or("").trim();
    let title = first
        .strip_prefix("TITLE:")
        .or_else(|| first.strip_prefix("# "))
        .unwrap_or(first)
        .trim()
        .to_owned();
    let description = lines.collect::<Vec<_>>().join("\n").trim().to_owned();

    Ok(DraftedPr {
        title: if title.is_empty() {
            work_item.map_or_else(|| "Pull Request".into(), |w| format!("#{}: {}", w.id, w.title))
        } else {
            title
        },
        description: if description.is_empty() { raw } else { description },
    })
}

/// Drafts a reviewer summary for a teammate's PR (purpose, main changes by file, potential risks).
pub async fn draft_pr_review_summary(
    backend: &DraftBackend,
    pr_title: &str,
    pr_description: &str,
    diff: &str,
) -> Result<String> {
    let prompt = format!(
        "Summarize this pull request for a code reviewer.\n\
         Include three concise sections:\n\
         1. **Purpose**\n\
         2. **Main Changes by File**\n\
         3. **Potential Risks & Review Focus**\n\n\
         Title: {pr_title}\n\
         Description:\n{pr_description}\n\n\
         Diff:\n{}",
        truncate(diff, 28_000)
    );
    single_shot(
        backend,
        "You are a senior engineer summarizing pull requests and highlighting subtle risks.",
        prompt,
    )
    .await
}

/// Drafts a local reply to a PR comment thread (never auto-posted; developer edits and confirms).
pub async fn draft_pr_reply(
    backend: &DraftBackend,
    thread_text: &str,
    fix_summary: Option<&str>,
) -> Result<String> {
    let prompt = format!(
        "Draft a brief, polite reply to this pull request comment thread. Return only the reply text.\n\n\
         Thread:\n{thread_text}\n\n\
         Changes made (if any):\n{}",
        fix_summary.unwrap_or("(no code changes yet)")
    );
    single_shot(
        backend,
        "You draft concise, collaborative PR review replies.",
        prompt,
    )
    .await
}

/// Explains a failed Azure Pipelines job/step and proposes a likely cause and fix (FR-025).
pub async fn explain_pipeline_failure(
    backend: &DraftBackend,
    pipeline_name: &str,
    failed_step: &str,
    log_lines: &str,
) -> Result<String> {
    let prompt = format!(
        "Analyze this failed CI/CD pipeline step and propose the likely root cause and fix.\n\n\
         Pipeline: {pipeline_name}\n\
         Failed step: {failed_step}\n\n\
         Log excerpt:\n{}",
        truncate(log_lines, 20_000)
    );
    single_shot(
        backend,
        "You diagnose CI/CD build and test failures clearly and concisely.",
        prompt,
    )
    .await
}

async fn single_shot(backend: &DraftBackend, system: &str, user_prompt: String) -> Result<String> {
    match backend {
        DraftBackend::ClaudeCode { cwd } => run_one_shot_prompt(system, &user_prompt, cwd).await,
        DraftBackend::AnthropicApi { client, model } => {
            let req = MessagesRequest {
                model: model.clone(),
                system: system.to_owned(),
                tools: Vec::new(),
                messages: vec![Message::user_text(user_prompt)],
                effort: Effort::Low,
                task_budget_tokens: None,
                enable_compaction: false,
                max_tokens: default_max_tokens().min(8_192),
            };
            let turn = client.send_streaming(&req, |_| {}).await?;
            Ok(turn.text.trim().to_owned())
        }
    }
}

fn truncate(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}
