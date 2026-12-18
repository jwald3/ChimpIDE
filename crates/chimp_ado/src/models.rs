//! Cached read models and local drafts for Azure DevOps entities (data-model.md).

use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

/// Authentication mechanism for an Azure DevOps connection (FR-016).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthKind {
    /// Entra ID Authorization Code + PKCE.
    Entra,
    /// Personal Access Token fallback.
    Pat,
}

/// Live connection status (drives the "Sign in again" / offline banners).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionStatus {
    /// Authenticated and reachable.
    Connected,
    /// Received HTTP 401; developer must sign in again.
    Expired,
    /// Network or 5xx error; local IDE features continue unaffected.
    Offline,
}

/// Signed-in or referenced Azure DevOps user identity.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Identity {
    /// Azure DevOps identity GUID/id.
    pub id: String,
    /// Display name.
    pub display_name: String,
    /// Optional email/unique name.
    pub unique_name: Option<String>,
}

/// Saved metadata for one connected Azure DevOps organization (secret stays in Credential Manager).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AzureDevOpsConnection {
    /// Organization slug (e.g. `contoso` for `https://dev.azure.com/contoso`).
    pub organization: String,
    /// Signed-in developer identity.
    pub identity: Identity,
    /// Auth mechanism.
    pub auth_kind: AuthKind,
    /// Key inside Windows Credential Manager (`ado:<org>`).
    pub credential_ref: String,
    /// Current connection status.
    pub status: ConnectionStatus,
}

/// Azure DevOps work item state category (data-model.md `WorkItem.state_category`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StateCategory {
    /// Not started (e.g. New, To Do).
    Proposed,
    /// Active work (e.g. Active, Doing, In Progress).
    InProgress,
    /// Resolved awaiting verification.
    Resolved,
    /// Done / Closed.
    Completed,
    /// Removed / Cut.
    Removed,
}

impl StateCategory {
    /// Parses Azure DevOps category names.
    #[must_use]
    pub fn from_ado(raw: &str) -> Self {
        match raw.to_ascii_lowercase().as_str() {
            "inprogress" | "in_progress" => Self::InProgress,
            "resolved" => Self::Resolved,
            "completed" => Self::Completed,
            "removed" => Self::Removed,
            _ => Self::Proposed,
        }
    }
}

/// One state available for a work item type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkItemTypeState {
    /// State name (e.g. `"Active"`).
    pub name: String,
    /// Category.
    pub category: StateCategory,
}

/// One comment on a work item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkItemComment {
    /// Comment id.
    pub id: u64,
    /// Author display name.
    pub author: String,
    /// ISO-8601 timestamp.
    pub created_date: String,
    /// Comment body (Markdown).
    pub text: String,
}

/// Relation link on a work item (parent, child, related, branch, PR, commit).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkItemLink {
    /// Link relation name/kind.
    pub kind: String,
    /// Target URL or artifact identifier.
    pub target: String,
    /// Optional friendly label.
    pub title: Option<String>,
}

/// Cached read model of an Azure DevOps work item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkItem {
    /// Numeric work item id.
    pub id: u64,
    /// Organization name.
    pub organization: String,
    /// Project name.
    pub project: String,
    /// Type (`User Story`, `Bug`, `Task`, etc.).
    pub work_item_type: String,
    /// Title.
    pub title: String,
    /// Raw state name.
    pub state: String,
    /// Mapped state category.
    pub state_category: StateCategory,
    /// Assignee, if any.
    pub assigned_to: Option<Identity>,
    /// Area path.
    pub area_path: String,
    /// Iteration path.
    pub iteration_path: String,
    /// Description converted from HTML to Markdown.
    pub description: String,
    /// Acceptance criteria converted from HTML to Markdown.
    pub acceptance_criteria: String,
    /// Comments.
    pub comments: Vec<WorkItemComment>,
    /// Relations and artifact links.
    pub links: Vec<WorkItemLink>,
    /// Revision number for optimistic concurrency (`test /rev`).
    pub rev: u64,
    /// Web UI URL.
    pub url: String,
}

impl WorkItem {
    /// Extracts individual acceptance criteria bullet/line items for plan-to-criteria mapping.
    #[must_use]
    pub fn acceptance_criteria_list(&self) -> Vec<String> {
        self.acceptance_criteria
            .lines()
            .map(|l| l.trim().trim_start_matches(['-', '*', '•']).trim())
            .filter(|l| !l.is_empty())
            .map(str::to_owned)
            .collect()
    }

    /// True if this work item is a bug (selects `bug_branch_naming`).
    #[must_use]
    pub fn is_bug(&self) -> bool {
        self.work_item_type.eq_ignore_ascii_case("bug")
    }

    /// Formats the work item as Markdown for AI context (FR-018, `get_work_item`).
    #[must_use]
    pub fn to_markdown(&self) -> String {
        let mut out = format!(
            "# [{} #{}] {}\n\n- **State**: {}\n- **Project**: {}\n- **Iteration**: {}\n",
            self.work_item_type, self.id, self.title, self.state, self.project, self.iteration_path
        );
        if !self.description.trim().is_empty() {
            out.push_str("\n## Description\n\n");
            out.push_str(self.description.trim());
            out.push('\n');
        }
        if !self.acceptance_criteria.trim().is_empty() {
            out.push_str("\n## Acceptance Criteria\n\n");
            out.push_str(self.acceptance_criteria.trim());
            out.push('\n');
        }
        if !self.comments.is_empty() {
            out.push_str("\n## Comments\n\n");
            for c in &self.comments {
                out.push_str(&format!("- **{}** ({}): {}\n", c.author, c.created_date, c.text));
            }
        }
        if !self.links.is_empty() {
            out.push_str("\n## Linked Items\n\n");
            for l in &self.links {
                let label = l.title.as_deref().unwrap_or(&l.target);
                out.push_str(&format!("- [{}] {label}\n", l.kind));
            }
        }
        out
    }
}

/// Azure DevOps Git repository metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdoRepository {
    /// Repository GUID.
    pub id: String,
    /// Repository name.
    pub name: String,
    /// Project GUID.
    pub project_id: String,
    /// Project name.
    pub project_name: String,
    /// Default branch (e.g. `refs/heads/main`).
    pub default_branch: Option<String>,
    /// Remote clone URL.
    pub remote_url: String,
}

/// Pull request status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PullRequestStatus {
    /// Open PR.
    Active,
    /// Merged / completed.
    Completed,
    /// Abandoned.
    Abandoned,
}

/// PR merge status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MergeStatus {
    /// Ready to merge cleanly.
    Succeeded,
    /// Merge conflicts with target branch.
    Conflicts,
    /// Queued / unknown.
    Queued,
    /// Other failure.
    Failure,
}

/// Reviewer vote value per Azure DevOps REST API (FR-024).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReviewerVote {
    /// 10
    Approved = 10,
    /// 5
    ApprovedWithSuggestions = 5,
    /// 0
    NoVote = 0,
    /// -5
    WaitingForAuthor = -5,
    /// -10
    Rejected = -10,
}

impl ReviewerVote {
    /// Maps integer vote from ADO REST JSON.
    #[must_use]
    pub const fn from_i32(v: i32) -> Self {
        match v {
            10 => Self::Approved,
            5 => Self::ApprovedWithSuggestions,
            -5 => Self::WaitingForAuthor,
            -10 => Self::Rejected,
            _ => Self::NoVote,
        }
    }

    /// Integer value for ADO REST API.
    #[must_use]
    pub const fn as_i32(self) -> i32 {
        self as i32
    }

    /// Human-readable label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Approved => "Approved",
            Self::ApprovedWithSuggestions => "Approved with suggestions",
            Self::NoVote => "No vote",
            Self::WaitingForAuthor => "Waiting for author",
            Self::Rejected => "Rejected",
        }
    }
}

/// One reviewer on a PR.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrReviewer {
    /// Reviewer identity.
    pub identity: Identity,
    /// Vote.
    pub vote: ReviewerVote,
    /// Required reviewer flag.
    pub is_required: bool,
}

/// Branch policy evaluation status on a PR.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PolicyStatus {
    /// Policy display name (e.g. `Build`, `Minimum number of reviewers`).
    pub name: String,
    /// Status (`approved`, `running`, `rejected`, `broken`, `queued`).
    pub status: String,
}

/// Status of a PR comment thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ThreadStatus {
    /// Unresolved active comment.
    Active,
    /// Resolved as fixed.
    Fixed,
    /// Resolved as won't fix.
    WontFix,
    /// Closed.
    Closed,
    /// Resolved as by design.
    ByDesign,
    /// Pending.
    Pending,
}

impl ThreadStatus {
    /// Parses ADO string or integer status.
    #[must_use]
    pub fn from_ado(raw: &str) -> Self {
        match raw.to_ascii_lowercase().as_str() {
            "fixed" | "2" => Self::Fixed,
            "wontfix" | "3" => Self::WontFix,
            "closed" | "4" => Self::Closed,
            "bydesign" | "5" => Self::ByDesign,
            "pending" | "6" => Self::Pending,
            _ => Self::Active,
        }
    }

    /// String expected by ADO PATCH thread endpoint.
    #[must_use]
    pub const fn as_ado(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Fixed => "fixed",
            Self::WontFix => "wontFix",
            Self::Closed => "closed",
            Self::ByDesign => "byDesign",
            Self::Pending => "pending",
        }
    }

    /// True if thread still needs attention.
    #[must_use]
    pub const fn is_unresolved(self) -> bool {
        matches!(self, Self::Active | Self::Pending)
    }
}

/// One comment inside a [`CommentThread`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrComment {
    /// Comment id.
    pub id: u64,
    /// Author display name.
    pub author: String,
    /// Comment Markdown text.
    pub text: String,
    /// ISO-8601 published timestamp.
    pub published_at: String,
}

/// A PR comment thread anchored to a file and right-side line range (or PR-level if `None`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommentThread {
    /// Thread id.
    pub id: u64,
    /// Repository-relative file path (leading `/` trimmed), or `None` for PR-level thread.
    pub file_path: Option<String>,
    /// Inclusive 1-based line range on the right (new) side of the diff.
    pub line_range: Option<(u32, u32)>,
    /// Resolution status.
    pub status: ThreadStatus,
    /// Comments in chronological order.
    pub comments: Vec<PrComment>,
}

/// Cached read model of an Azure DevOps Pull Request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullRequest {
    /// Numeric PR id.
    pub id: u64,
    /// Repository GUID or name.
    pub repository_id: String,
    /// Repository name.
    pub repository_name: String,
    /// Project name.
    pub project: String,
    /// Source branch short name (e.g. `feature/123-retry`).
    pub source_branch: String,
    /// Target branch short name (e.g. `main`).
    pub target_branch: String,
    /// Last merge source commit SHA (for polling change detection).
    pub last_merge_source_commit: Option<String>,
    /// Title.
    pub title: String,
    /// Markdown description.
    pub description: String,
    /// Draft PR flag.
    pub is_draft: bool,
    /// Status.
    pub status: PullRequestStatus,
    /// Creator identity.
    pub created_by: Identity,
    /// Reviewers and their votes.
    pub reviewers: Vec<PrReviewer>,
    /// Comment threads.
    pub threads: Vec<CommentThread>,
    /// Linked work item IDs.
    pub work_item_ids: Vec<u64>,
    /// Merge status (conflicts detection).
    pub merge_status: MergeStatus,
    /// Policy evaluation statuses.
    pub policy_status: Vec<PolicyStatus>,
    /// Web URL for opening in browser.
    pub url: String,
}

impl PullRequest {
    /// Count of active/unresolved threads.
    #[must_use]
    pub fn unresolved_thread_count(&self) -> usize {
        self.threads
            .iter()
            .filter(|t| t.status.is_unresolved() && !t.comments.is_empty())
            .count()
    }
}

/// Local draft held in the Create PR dialog before developer confirmation (Story 3, scenario 2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullRequestDraft {
    /// Source branch (short name, e.g. `feature/42-fix`).
    pub source_branch: String,
    /// Target branch (short name, e.g. `main`).
    pub target_branch: String,
    /// Editable title.
    pub title: String,
    /// Editable Markdown description.
    pub description: String,
    /// Reviewer identity IDs.
    pub reviewer_ids: Vec<String>,
    /// Create as draft PR.
    pub is_draft: bool,
    /// Linked work item IDs.
    pub work_item_ids: Vec<u64>,
}

/// One changed file in a PR iteration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrChangedFile {
    /// Relative path.
    pub path: String,
    /// Change type (`add`, `edit`, `delete`, `rename`).
    pub change_type: String,
}

/// One failed job/step inside a [`PipelineRun`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FailedStep {
    /// Job name.
    pub job: String,
    /// Failing step/task name.
    pub step: String,
    /// Log id on the build.
    pub log_id: Option<u64>,
    /// Extracted timeline issues and last log lines (up to 400 lines).
    pub error_lines: Vec<String>,
}

/// Cached read model of an Azure Pipelines build/validation run (FR-025).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PipelineRun {
    /// Build ID.
    pub id: u64,
    /// Pipeline definition name.
    pub definition_name: String,
    /// Pipeline definition id.
    pub definition_id: u64,
    /// Source branch (`refs/heads/...` or `refs/pull/.../merge`).
    pub source_branch: String,
    /// Status (`inProgress`, `completed`, `notStarted`, etc.).
    pub status: String,
    /// Result (`succeeded`, `failed`, `canceled`, `partiallySucceeded`, `none`).
    pub result: String,
    /// Failed steps and log excerpts.
    pub failed_steps: Vec<FailedStep>,
    /// Browser URL.
    pub url: String,
}

impl PipelineRun {
    /// True if this build failed.
    #[must_use]
    pub fn is_failed(&self) -> bool {
        self.result.eq_ignore_ascii_case("failed")
            || self.result.eq_ignore_ascii_case("partiallySucceeded")
    }
}

/// Converts Azure DevOps rich-text HTML fields (`System.Description`,
/// `Microsoft.VSTS.Common.AcceptanceCriteria`) into readable Markdown.
#[must_use]
pub fn html_to_markdown(html: &str) -> String {
    static BR_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)<br\s*/?>").unwrap_or_else(|_| unreachable!()));
    static LI_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)<li[^>]*>").unwrap_or_else(|_| unreachable!()));
    static BLOCK_END_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)</(p|div|li|h[1-6]|tr|ul|ol)>").unwrap_or_else(|_| unreachable!())
    });
    static TAG_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"<[^>]+>").unwrap_or_else(|_| unreachable!()));

    let s = BR_RE.replace_all(html, "\n");
    let s = LI_RE.replace_all(&s, "\n- ");
    let s = BLOCK_END_RE.replace_all(&s, "\n");
    let s = TAG_RE.replace_all(&s, "");
    let decoded = s
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'");

    decoded
        .lines()
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_owned()
}
