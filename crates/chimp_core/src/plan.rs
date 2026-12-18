//! AI implementation plan and acceptance-criteria traceability (data-model.md `AiPlan`).

use serde::{Deserialize, Serialize};

/// What kind of work a plan step performs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanStepKind {
    /// Edit, create, or delete source code.
    Change,
    /// Add or run tests.
    Test,
    /// Read code or gather information before editing.
    Investigate,
}

/// One ordered step in an [`AiPlan`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanStep {
    /// Short description of what this step does.
    pub description: String,
    /// Project-relative paths this step intends to touch or inspect.
    #[serde(default)]
    pub files: Vec<String>,
    /// Acceptance-criteria strings covered by this step.
    #[serde(default)]
    pub criteria: Vec<String>,
    /// Step category.
    pub kind: PlanStepKind,
}

/// Lifecycle of a proposed plan (FR-008).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanStatus {
    /// Shown to the developer; auto-approves if left untouched.
    Proposed,
    /// Modified by the developer before starting.
    Edited,
    /// Ready to execute (auto-approved or explicitly approved).
    Approved,
    /// Rejected by the developer; run will not start.
    Rejected,
}

/// Ordered list of steps and acceptance-criteria coverage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiPlan {
    /// Steps in execution order.
    pub steps: Vec<PlanStep>,
    /// Acceptance criteria that no step currently covers (Story 2, scenario 5).
    #[serde(default)]
    pub unmapped_criteria: Vec<String>,
    /// Approval status.
    pub status: PlanStatus,
}

impl AiPlan {
    /// Creates a newly proposed plan and computes any acceptance criteria not covered by `steps`.
    #[must_use]
    pub fn proposed(steps: Vec<PlanStep>, acceptance_criteria: &[String]) -> Self {
        let mut plan = Self {
            steps,
            unmapped_criteria: Vec::new(),
            status: PlanStatus::Proposed,
        };
        plan.recompute_unmapped(acceptance_criteria);
        plan
    }

    /// Recomputes `unmapped_criteria` by checking which criteria appear in at least one step.
    pub fn recompute_unmapped(&mut self, acceptance_criteria: &[String]) {
        self.unmapped_criteria = acceptance_criteria
            .iter()
            .filter(|criterion| {
                let needle = criterion.trim().to_ascii_lowercase();
                if needle.is_empty() {
                    return false;
                }
                !self.steps.iter().any(|step| {
                    step.criteria.iter().any(|c| {
                        let hay = c.trim().to_ascii_lowercase();
                        hay == needle || hay.contains(&needle) || needle.contains(&hay)
                    })
                })
            })
            .cloned()
            .collect();
    }

    /// Marks the plan approved.
    pub fn approve(&mut self) {
        self.status = PlanStatus::Approved;
    }

    /// Replaces steps after developer editing and marks the plan edited.
    pub fn edit(&mut self, steps: Vec<PlanStep>, acceptance_criteria: &[String]) {
        self.steps = steps;
        self.status = PlanStatus::Edited;
        self.recompute_unmapped(acceptance_criteria);
    }

    /// Marks the plan rejected.
    pub fn reject(&mut self) {
        self.status = PlanStatus::Rejected;
    }
}
