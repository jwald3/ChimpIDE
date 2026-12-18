//! Active task session and visible AI context items (data-model.md `TaskSession`, FR-011, FR-013).

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use ulid::Ulid;

use crate::config::AiConfig;

/// Lightweight reference to an Azure DevOps work item attached to a session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkItemRef {
    /// Numeric work item id.
    pub id: u64,
    /// Work item type (e.g. `"User Story"`, `"Bug"`).
    pub work_item_type: String,
    /// Title.
    pub title: String,
    /// Azure DevOps organization.
    pub organization: String,
    /// Azure DevOps project.
    pub project: String,
}

/// Lightweight reference to a Pull Request attached to a session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullRequestRef {
    /// Numeric PR id.
    pub id: u64,
    /// PR title.
    pub title: String,
    /// Web URL for quick opening.
    pub url: String,
}

/// Read-only sibling repository attached for cross-repo reference (e.g. copying styling or patterns).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReferenceRepo {
    /// Display name (folder name, e.g. `LabAnalysisMono`).
    pub name: String,
    /// Canonical absolute path to the repository root.
    pub root_path: PathBuf,
}

/// What kind of item is pinned in the AI's context (FR-011).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContextItemKind {
    /// Whole project file.
    File,
    /// Editor text selection (`path:start-end`).
    Selection,
    /// Azure DevOps work item.
    WorkItem,
    /// Azure DevOps PR comment thread.
    PrThread,
    /// Failed Azure Pipelines step/log.
    PipelineFailure,
    /// Local failing test.
    TestFailure,
    /// Compiler or LSP diagnostic error.
    Error,
    /// Read-only sibling reference repository.
    ReferenceRepo,
    /// In-app user feedback item from an application's feedback API.
    Feedback,
}

/// One visible, editable context chip in the AI panel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextItem {
    /// Kind of context.
    pub kind: ContextItemKind,
    /// Reference identifier (relative path, work item id, etc.).
    pub reference: String,
    /// Human-readable label shown in the UI chip.
    pub label: String,
    /// Pre-rendered content snippet (used for selections, errors, work items, PR threads).
    #[serde(default)]
    pub content: Option<String>,
    /// Whether this item stays pinned across turns.
    pub pinned: bool,
}

/// Session lifecycle (data-model.md `TaskSession.status`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskSessionStatus {
    /// Created before branch checkout.
    Created,
    /// Active development on a branch.
    Active,
    /// Pull request created and open for review.
    InReview,
    /// Pull request completed.
    Done,
    /// Developer abandoned the session (branch kept).
    Abandoned,
}

/// Error returned when a context item cannot be added.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ContextError {
    /// Path matches an AI exclusion / secrets pattern (FR-013).
    #[error("path `{0}` is excluded from AI context by secrets/exclusion rules")]
    ExcludedPath(String),
}

/// The developer's active unit of work in one project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskSession {
    /// Unique ULID.
    pub id: String,
    /// Project root folder.
    pub project_root: PathBuf,
    /// Linked work item, if started from Azure DevOps.
    pub work_item: Option<WorkItemRef>,
    /// Developer's Git branch for this session.
    pub branch: String,
    /// Visible, developer-editable AI context items.
    pub context_items: Vec<ContextItem>,
    /// IDs of AI runs launched in this session.
    pub runs: Vec<String>,
    /// Commit SHAs made in this session.
    pub commits: Vec<String>,
    /// Linked pull request once created.
    pub pull_request: Option<PullRequestRef>,
    /// Current session state.
    pub status: TaskSessionStatus,
    /// Append-only JSONL history file path (FR-014).
    pub history_file: PathBuf,
}

impl TaskSession {
    /// Creates an ad-hoc session for the current branch.
    #[must_use]
    pub fn new(
        project_root: PathBuf,
        branch: impl Into<String>,
        sessions_dir: &std::path::Path,
    ) -> Self {
        let id = Ulid::new().to_string();
        let history_file = sessions_dir.join(format!("{id}.jsonl"));
        Self {
            id,
            project_root,
            work_item: None,
            branch: branch.into(),
            context_items: Vec::new(),
            runs: Vec::new(),
            commits: Vec::new(),
            pull_request: None,
            status: TaskSessionStatus::Active,
            history_file,
        }
    }

    /// Creates a session tied to a work item in [`TaskSessionStatus::Created`].
    #[must_use]
    pub fn for_work_item(
        project_root: PathBuf,
        work_item: WorkItemRef,
        branch: impl Into<String>,
        sessions_dir: &std::path::Path,
    ) -> Self {
        let mut session = Self::new(project_root, branch, sessions_dir);
        session.work_item = Some(work_item);
        session.status = TaskSessionStatus::Created;
        session
    }

    /// Adds a context item after checking [`AiConfig::is_excluded`] for file/selection items.
    pub fn add_context(
        &mut self,
        item: ContextItem,
        ai_config: &AiConfig,
    ) -> Result<(), ContextError> {
        if matches!(item.kind, ContextItemKind::File | ContextItemKind::Selection) {
            let path_part = item
                .reference
                .split(':')
                .next()
                .unwrap_or(&item.reference);
            if ai_config.is_excluded(path_part) {
                return Err(ContextError::ExcludedPath(path_part.to_owned()));
            }
        }
        if !self
            .context_items
            .iter()
            .any(|existing| existing.kind == item.kind && existing.reference == item.reference)
        {
            self.context_items.push(item);
        }
        Ok(())
    }

    /// Removes a context item by kind and reference.
    pub fn remove_context(&mut self, kind: ContextItemKind, reference: &str) {
        self.context_items
            .retain(|item| !(item.kind == kind && item.reference == reference));
    }

    /// `Created` → `Active` (work started).
    pub fn activate(&mut self) {
        if matches!(
            self.status,
            TaskSessionStatus::Created | TaskSessionStatus::InReview
        ) {
            self.status = TaskSessionStatus::Active;
        }
    }

    /// `Active` → `InReview` (PR created).
    pub fn attach_pull_request(&mut self, pr: PullRequestRef) {
        self.pull_request = Some(pr);
        self.status = TaskSessionStatus::InReview;
    }

    /// `InReview` → `Done` (PR completed).
    pub fn complete(&mut self) {
        self.status = TaskSessionStatus::Done;
    }

    /// Marks the session abandoned (branch is kept).
    pub fn abandon(&mut self) {
        self.status = TaskSessionStatus::Abandoned;
    }
}
