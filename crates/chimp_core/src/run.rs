//! Autonomous AI run state machine, step log, approvals, and UI event stream
//! (data-model.md `AiRun`, contracts/agent-tools.md §4).

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use ulid::Ulid;

use crate::config::{AiMode, RunBudget};
use crate::plan::AiPlan;

/// Live lifecycle status of an [`AiRun`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    /// Plan proposed; waiting to start.
    Planned,
    /// Actively executing model turns and tools in the worktree.
    Running,
    /// Paused on a pending [`ApprovalRequest`].
    AwaitingApproval,
    /// Model called `finish_run` or ended cleanly; ready for developer review.
    ReadyForReview,
    /// Halted by user, budget, no-progress, refusal, error, or IDE shutdown.
    Stopped,
    /// Review finished (accepted/rejected) and worktree removed.
    Closed,
}

/// Why an [`AiRun`] stopped or completed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    /// Run completed normally.
    Completed,
    /// Developer pressed Stop.
    StoppedByUser,
    /// Hit step, minute, or token limit.
    BudgetExceeded,
    /// Repeated identical failing tool calls or identical test failures.
    NoProgress,
    /// Model returned `stop_reason = refusal`.
    Refused,
    /// Fatal runtime/network error.
    Error,
    /// IDE closed while run was active; worktree kept 7 days for recovery.
    IdeClosed,
}

/// Live usage counters for a run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunUsage {
    /// Number of tool/model steps taken.
    pub steps: u64,
    /// Wall-clock seconds elapsed.
    pub elapsed_secs: u64,
    /// Input tokens billed.
    pub input_tokens: u64,
    /// Output tokens billed.
    pub output_tokens: u64,
    /// Prompt-cache read tokens.
    pub cache_read_tokens: u64,
}

impl RunUsage {
    /// Total tokens counted against `budget.max_tokens`.
    #[must_use]
    pub const fn total_tokens(&self) -> u64 {
        self.input_tokens + self.output_tokens
    }
}

/// Kind of step recorded in [`AiRun::steps`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStepKind {
    /// One model response turn.
    ModelTurn,
    /// One tool invocation.
    ToolCall,
    /// Approval prompt and resolution.
    Approval,
    /// 80% budget warning.
    BudgetWarning,
}

/// One entry in the live step log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunStep {
    /// 1-based step index.
    pub index: u64,
    /// Epoch milliseconds when recorded.
    pub at_ms: u64,
    /// Step category.
    pub kind: RunStepKind,
    /// Tool name when `kind == ToolCall`.
    pub tool: Option<String>,
    /// Compact human-readable input description.
    pub input_summary: String,
    /// Compact human-readable result description.
    pub result_summary: String,
    /// Whether this step failed.
    pub is_error: bool,
    /// Execution duration in milliseconds.
    pub duration_ms: u64,
}

/// Why an action paused for explicit developer approval.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalKind {
    /// Non-allow-listed command or command in strict mode.
    Command,
    /// File edit in `approve_everything` mode.
    FileEdit,
    /// Git push (always asks).
    Push,
    /// Write to Azure DevOps (always asks).
    AdoWrite,
    /// Destructive command pattern (red warning, never overridable).
    Destructive,
    /// Attempted read outside worktree root.
    OutOfProjectRead,
    /// Network tool command (`curl`, `git remote`, etc.).
    NetworkCommand,
}

/// Developer decision on an [`ApprovalRequest`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalDecision {
    /// Allow this single invocation.
    ApprovedOnce,
    /// Allow this program + args prefix for the rest of this run (not valid for destructive/push).
    ApprovedForRun,
    /// Deny and return an error tool result to the model.
    Denied,
}

/// Pending or resolved approval request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalRequest {
    /// Unique request id.
    pub id: String,
    /// Category of approval required.
    pub kind: ApprovalKind,
    /// Exact program, args, cwd, or file path.
    pub detail: String,
    /// Program name (for "Approve for this run" rule creation).
    pub program: Option<String>,
    /// Args prefix (for "Approve for this run" rule creation).
    #[serde(default)]
    pub args_prefix: Vec<String>,
    /// Working directory where the command would run.
    pub cwd: Option<String>,
    /// Whether "Approve for this run" is permitted for this request.
    pub can_approve_for_run: bool,
    /// Epoch milliseconds when requested.
    pub requested_at_ms: u64,
    /// Resolution once decided.
    pub decision: Option<ApprovalDecision>,
    /// Epoch milliseconds when decided.
    pub decided_at_ms: Option<u64>,
}

/// File change kind emitted during a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileChangeKind {
    /// Newly created file.
    Created,
    /// Modified existing file.
    Modified,
    /// Deleted file.
    Deleted,
}

/// Ordered events published by the run engine to the UI and session JSONL
/// (contracts/agent-tools.md §4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum RunEvent {
    /// Run entered the running state in its isolated worktree.
    RunStarted {
        /// Run ULID.
        run_id: String,
        /// Initial plan.
        plan: AiPlan,
        /// Effective budget.
        budget: RunBudget,
        /// Worktree directory.
        worktree_path: PathBuf,
        /// Run branch name.
        run_branch: String,
    },
    /// Streamed assistant text delta.
    ModelText {
        /// Run ULID.
        run_id: String,
        /// Markdown text chunk.
        delta: String,
    },
    /// Model proposed or updated a plan via `report_plan`.
    PlanProposed {
        /// Run ULID.
        run_id: String,
        /// Proposed plan.
        plan: AiPlan,
    },
    /// A tool invocation started.
    ToolCallStarted {
        /// Run ULID.
        run_id: String,
        /// Step index.
        step: u64,
        /// Tool name.
        tool: String,
        /// Summary of tool arguments.
        input_summary: String,
    },
    /// A tool invocation finished.
    ToolCallFinished {
        /// Run ULID.
        run_id: String,
        /// Step index.
        step: u64,
        /// Tool name.
        tool: String,
        /// Whether the tool returned an error.
        is_error: bool,
        /// Short summary of tool result.
        result_summary: String,
        /// Duration in milliseconds.
        duration_ms: u64,
    },
    /// A file inside the worktree was created, edited, or deleted.
    FileChanged {
        /// Run ULID.
        run_id: String,
        /// Worktree-relative path.
        path: String,
        /// Change kind.
        kind: FileChangeKind,
    },
    /// Run paused waiting for developer approval.
    ApprovalRequested {
        /// Run ULID.
        run_id: String,
        /// Approval details.
        request: ApprovalRequest,
    },
    /// Developer resolved the pending approval.
    ApprovalResolved {
        /// Run ULID.
        run_id: String,
        /// Request id.
        request_id: String,
        /// Decision taken.
        decision: ApprovalDecision,
    },
    /// Usage crossed 80% of one budget dimension.
    BudgetWarning {
        /// Run ULID.
        run_id: String,
        /// `"steps"`, `"minutes"`, or `"tokens"`.
        which: String,
        /// Percentage used (0..=100+).
        percent_used: u8,
    },
    /// Periodic usage update.
    UsageUpdated {
        /// Run ULID.
        run_id: String,
        /// Latest usage counters.
        usage: RunUsage,
    },
    /// Final event when a run stops before completion.
    RunStopped {
        /// Run ULID.
        run_id: String,
        /// Why it stopped.
        stop_reason: StopReason,
        /// Optional summary or error detail.
        summary: Option<String>,
    },
    /// Final event when a run finishes and is ready for developer review.
    RunReadyForReview {
        /// Run ULID.
        run_id: String,
        /// Model summary of what was done.
        summary: String,
        /// Number of changed files.
        files_changed: usize,
        /// Summary of the last build/test command if any.
        last_build_test: Option<String>,
    },
}

/// Invalid state transition error.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid AiRun transition from {from:?} via {action}")]
pub struct InvalidRunTransition {
    /// Current state.
    pub from: RunStatus,
    /// Attempted action.
    pub action: &'static str,
}

/// Persisted and live state of one autonomous AI run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiRun {
    /// Unique run identifier (ULID string).
    pub id: String,
    /// Owning [`crate::session::TaskSession`] id.
    pub session_id: String,
    /// Execution plan.
    pub plan: AiPlan,
    /// Isolated Git worktree directory.
    pub worktree_path: PathBuf,
    /// Isolated run branch (`ai/<id>/<n>`).
    pub run_branch: String,
    /// Developer HEAD commit SHA when the run started.
    pub base_commit: String,
    /// Approval mode copied from config at start.
    pub mode: AiMode,
    /// Budget limits copied from config at start.
    pub budget: RunBudget,
    /// Live usage counters.
    pub usage: RunUsage,
    /// Step log.
    pub steps: Vec<RunStep>,
    /// Currently pending approval, if `status == AwaitingApproval`.
    pub pending_approval: Option<ApprovalRequest>,
    /// Current lifecycle state.
    pub status: RunStatus,
    /// Stop reason once completed or stopped.
    pub stop_reason: Option<StopReason>,
    /// Final Markdown summary.
    pub summary: String,
    /// Created timestamp (epoch ms).
    pub created_at_ms: u64,
}

impl AiRun {
    /// Constructs a new run in the [`RunStatus::Planned`] state.
    #[must_use]
    pub fn new(
        session_id: impl Into<String>,
        plan: AiPlan,
        worktree_path: PathBuf,
        run_branch: impl Into<String>,
        base_commit: impl Into<String>,
        mode: AiMode,
        budget: RunBudget,
    ) -> Self {
        Self {
            id: Ulid::new().to_string(),
            session_id: session_id.into(),
            plan,
            worktree_path,
            run_branch: run_branch.into(),
            base_commit: base_commit.into(),
            mode,
            budget,
            usage: RunUsage::default(),
            steps: Vec::new(),
            pending_approval: None,
            status: RunStatus::Planned,
            stop_reason: None,
            summary: String::new(),
            created_at_ms: now_ms(),
        }
    }

    /// `Planned` → `Running`.
    pub fn start(&mut self) -> Result<(), InvalidRunTransition> {
        if self.status != RunStatus::Planned {
            return Err(InvalidRunTransition {
                from: self.status,
                action: "start",
            });
        }
        self.status = RunStatus::Running;
        Ok(())
    }

    /// `Running` → `AwaitingApproval`.
    pub fn request_approval(
        &mut self,
        request: ApprovalRequest,
    ) -> Result<(), InvalidRunTransition> {
        if self.status != RunStatus::Running {
            return Err(InvalidRunTransition {
                from: self.status,
                action: "request_approval",
            });
        }
        self.pending_approval = Some(request);
        self.status = RunStatus::AwaitingApproval;
        Ok(())
    }

    /// `AwaitingApproval` → `Running`.
    pub fn resolve_approval(
        &mut self,
        decision: ApprovalDecision,
    ) -> Result<ApprovalRequest, InvalidRunTransition> {
        if self.status != RunStatus::AwaitingApproval {
            return Err(InvalidRunTransition {
                from: self.status,
                action: "resolve_approval",
            });
        }
        let mut req = self.pending_approval.take().ok_or(InvalidRunTransition {
            from: self.status,
            action: "resolve_approval",
        })?;
        req.decision = Some(decision);
        req.decided_at_ms = Some(now_ms());
        self.status = RunStatus::Running;
        Ok(req)
    }

    /// `Running` → `ReadyForReview`.
    pub fn finish(&mut self, summary: impl Into<String>) -> Result<(), InvalidRunTransition> {
        if self.status != RunStatus::Running {
            return Err(InvalidRunTransition {
                from: self.status,
                action: "finish",
            });
        }
        self.status = RunStatus::ReadyForReview;
        self.stop_reason = Some(StopReason::Completed);
        self.summary = summary.into();
        Ok(())
    }

    /// `Planned | Running | AwaitingApproval` → `Stopped`.
    pub fn stop(
        &mut self,
        reason: StopReason,
        summary: Option<String>,
    ) -> Result<(), InvalidRunTransition> {
        match self.status {
            RunStatus::Planned | RunStatus::Running | RunStatus::AwaitingApproval => {
                self.pending_approval = None;
                self.status = RunStatus::Stopped;
                self.stop_reason = Some(reason);
                if let Some(s) = summary {
                    self.summary = s;
                }
                Ok(())
            }
            _ => Err(InvalidRunTransition {
                from: self.status,
                action: "stop",
            }),
        }
    }

    /// `ReadyForReview | Stopped` → `Running` (follow-up instructions on the same worktree).
    pub fn continue_followup(&mut self) -> Result<(), InvalidRunTransition> {
        match self.status {
            RunStatus::ReadyForReview | RunStatus::Stopped => {
                self.status = RunStatus::Running;
                self.stop_reason = None;
                self.pending_approval = None;
                Ok(())
            }
            _ => Err(InvalidRunTransition {
                from: self.status,
                action: "continue_followup",
            }),
        }
    }

    /// `ReadyForReview | Stopped` → `Closed` (after review accepted/rejected and worktree removed).
    pub fn close(&mut self) -> Result<(), InvalidRunTransition> {
        match self.status {
            RunStatus::ReadyForReview | RunStatus::Stopped => {
                self.status = RunStatus::Closed;
                Ok(())
            }
            _ => Err(InvalidRunTransition {
                from: self.status,
                action: "close",
            }),
        }
    }
}

/// Current epoch timestamp in milliseconds.
#[must_use]
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}
