//! Single-review model for a completed or stopped AI run (data-model.md `RunReview`, FR-009).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// How a file changed in the AI worktree relative to the developer branch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeKind {
    /// File created by the AI.
    Added,
    /// Existing file modified.
    Modified,
    /// Existing file deleted.
    Deleted,
    /// File renamed.
    Renamed,
}

/// One line inside a diff hunk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffLine {
    /// `' '`, `'+'`, or `'-'`.
    pub tag: char,
    /// Line text (without trailing newline).
    pub content: String,
}

/// One contiguous hunk in a [`FileDiff`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffHunk {
    /// Stable hunk id (`"<path>#<index>"`).
    pub id: String,
    /// 1-based start line in old text.
    pub old_start: usize,
    /// Number of old lines covered.
    pub old_count: usize,
    /// 1-based start line in new text.
    pub new_start: usize,
    /// Number of new lines covered.
    pub new_count: usize,
    /// Lines in the hunk.
    pub lines: Vec<DiffLine>,
}

/// Diff of one file between the developer's tree and the run's worktree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileDiff {
    /// Repository-relative path using forward slashes.
    pub path: String,
    /// Change kind.
    pub change: ChangeKind,
    /// Original file content on the developer's branch/tree (`None` for added).
    pub old_content: Option<String>,
    /// New file content in the AI worktree (`None` for deleted).
    pub new_content: Option<String>,
    /// Structured hunks for per-hunk accept/reject.
    pub hunks: Vec<DiffHunk>,
}

/// Per-hunk review decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HunkDecision {
    /// Include this hunk when applying.
    Accept,
    /// Exclude this hunk when applying.
    Reject,
}

/// Final outcome of a [`RunReview`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewOutcome {
    /// All hunks accepted and applied.
    Accepted,
    /// Some hunks accepted, some rejected.
    PartiallyAccepted,
    /// All changes discarded.
    Rejected,
    /// Developer sent follow-up instructions to continue on the same worktree.
    Continued,
}

/// The developer's single review of an [`crate::run::AiRun`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunReview {
    /// Reviewed run id.
    pub run_id: String,
    /// All changed files with hunks.
    pub diff: Vec<FileDiff>,
    /// Decision per hunk id (defaults to [`HunkDecision::Accept`]).
    pub decisions: BTreeMap<String, HunkDecision>,
    /// Summary of the last build step, if any.
    pub build_result: Option<String>,
    /// Summary of the last test step, if any.
    pub test_result: Option<String>,
    /// Paths where the developer also edited overlapping lines while the run was executing.
    pub conflicts: Vec<String>,
    /// Final outcome once decided.
    pub outcome: Option<ReviewOutcome>,
}

impl RunReview {
    /// Creates a review with every hunk defaulting to [`HunkDecision::Accept`].
    #[must_use]
    pub fn new(
        run_id: impl Into<String>,
        diff: Vec<FileDiff>,
        conflicts: Vec<String>,
        build_result: Option<String>,
        test_result: Option<String>,
    ) -> Self {
        let mut decisions = BTreeMap::new();
        for file in &diff {
            if file.hunks.is_empty() {
                decisions.insert(format!("{}#0", file.path), HunkDecision::Accept);
            } else {
                for hunk in &file.hunks {
                    decisions.insert(hunk.id.clone(), HunkDecision::Accept);
                }
            }
        }
        Self {
            run_id: run_id.into(),
            diff,
            decisions,
            build_result,
            test_result,
            conflicts,
            outcome: None,
        }
    }

    /// Toggles one hunk between Accept and Reject.
    pub fn toggle_hunk(&mut self, hunk_id: &str) {
        let entry = self
            .decisions
            .entry(hunk_id.to_owned())
            .or_insert(HunkDecision::Accept);
        *entry = match *entry {
            HunkDecision::Accept => HunkDecision::Reject,
            HunkDecision::Reject => HunkDecision::Accept,
        };
    }

    /// Sets every hunk of `path` to `decision`.
    pub fn set_file_decision(&mut self, path: &str, decision: HunkDecision) {
        for file in &self.diff {
            if file.path == path {
                if file.hunks.is_empty() {
                    self.decisions.insert(format!("{path}#0"), decision);
                } else {
                    for hunk in &file.hunks {
                        self.decisions.insert(hunk.id.clone(), decision);
                    }
                }
            }
        }
    }

    /// Decision for a hunk (defaults to Accept).
    #[must_use]
    pub fn decision_for(&self, hunk_id: &str) -> HunkDecision {
        self.decisions
            .get(hunk_id)
            .copied()
            .unwrap_or(HunkDecision::Accept)
    }

    /// Computes whether all, some, or zero hunks are accepted.
    #[must_use]
    pub fn computed_apply_outcome(&self) -> ReviewOutcome {
        let total = self.decisions.len();
        let accepted = self
            .decisions
            .values()
            .filter(|&&d| d == HunkDecision::Accept)
            .count();
        if accepted == 0 {
            ReviewOutcome::Rejected
        } else if accepted == total {
            ReviewOutcome::Accepted
        } else {
            ReviewOutcome::PartiallyAccepted
        }
    }

    /// Finalizes the review with `outcome`.
    pub fn finalize(&mut self, outcome: ReviewOutcome) {
        self.outcome = Some(outcome);
    }
}
