//! Control tools (`report_plan`, `finish_run`) and read-only Azure DevOps tools
//! (`get_work_item`, `get_pr_threads`, `get_pipeline_failure`) per contracts/agent-tools.md §2.

use chimp_core::plan::{AiPlan, PlanStep, PlanStepKind};
use serde_json::{Value, json};

use crate::claude::ToolDefinition;

/// Tool definitions for `report_plan` and `finish_run`.
#[must_use]
pub fn definitions() -> Vec<ToolDefinition> {
    vec![
        ToolDefinition {
            name: "report_plan".into(),
            description: "Report your ordered implementation plan, files to touch, and acceptance criteria coverage before editing code.".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "steps": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "description": { "type": "string" },
                                "files": { "type": "array", "items": { "type": "string" } },
                                "criteria": { "type": "array", "items": { "type": "string" } },
                                "kind": { "type": "string", "enum": ["change", "test", "investigate"] }
                            },
                            "required": ["description", "files", "criteria", "kind"],
                            "additionalProperties": false
                        }
                    },
                    "unmapped_criteria": {
                        "type": "array",
                        "items": { "type": "string" }
                    }
                },
                "required": ["steps", "unmapped_criteria"],
                "additionalProperties": false
            }),
            strict: true,
            eager_input_streaming: true,
        },
        ToolDefinition {
            name: "finish_run".into(),
            description: "Complete the autonomous run and present the worktree diff and summary for developer review.".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "summary": { "type": "string", "description": "Markdown summary of changes and test verification" }
                },
                "required": ["summary"],
                "additionalProperties": false
            }),
            strict: true,
            eager_input_streaming: true,
        },
    ]
}

/// Read-only Azure DevOps tool definitions.
#[must_use]
pub fn ado_definitions() -> Vec<ToolDefinition> {
    vec![
        ToolDefinition {
            name: "get_work_item".into(),
            description: "Fetch an Azure DevOps work item by numeric ID (read-only).".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "id": { "type": "integer" }
                },
                "required": ["id"],
                "additionalProperties": false
            }),
            strict: true,
            eager_input_streaming: true,
        },
        ToolDefinition {
            name: "get_pr_threads".into(),
            description: "Fetch pull request comment threads with file/line anchors (read-only).".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "pr_id": { "type": "integer" }
                },
                "required": ["pr_id"],
                "additionalProperties": false
            }),
            strict: true,
            eager_input_streaming: true,
        },
        ToolDefinition {
            name: "get_pipeline_failure".into(),
            description: "Fetch failed pipeline steps and error log lines for a build ID (read-only).".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "build_id": { "type": "integer" }
                },
                "required": ["build_id"],
                "additionalProperties": false
            }),
            strict: true,
            eager_input_streaming: true,
        },
    ]
}

/// Parses `report_plan` JSON input into an [`AiPlan`].
pub fn parse_plan(input: &Value, acceptance_criteria: &[String]) -> Result<AiPlan, String> {
    let raw_steps = input
        .get("steps")
        .and_then(Value::as_array)
        .ok_or_else(|| "missing array `steps`".to_owned())?;
    let mut steps = Vec::with_capacity(raw_steps.len());
    for raw in raw_steps {
        let description = raw
            .get("description")
            .and_then(Value::as_str)
            .ok_or_else(|| "step missing `description`".to_owned())?
            .to_owned();
        let files = raw
            .get("files")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let criteria = raw
            .get("criteria")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let kind = match raw.get("kind").and_then(Value::as_str).unwrap_or("change") {
            "test" => PlanStepKind::Test,
            "investigate" => PlanStepKind::Investigate,
            _ => PlanStepKind::Change,
        };
        steps.push(PlanStep {
            description,
            files,
            criteria,
            kind,
        });
    }

    let mut plan = AiPlan::proposed(steps, acceptance_criteria);
    if let Some(extra_unmapped) = input.get("unmapped_criteria").and_then(Value::as_array) {
        for item in extra_unmapped.iter().filter_map(Value::as_str) {
            if !item.trim().is_empty() && !plan.unmapped_criteria.iter().any(|u| u == item) {
                plan.unmapped_criteria.push(item.to_owned());
            }
        }
    }
    Ok(plan)
}

/// Parses `finish_run` JSON input into the summary text.
pub fn parse_finish(input: &Value) -> Result<String, String> {
    input
        .get("summary")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| "missing string field `summary`".to_owned())
}
