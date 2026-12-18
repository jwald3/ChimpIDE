//! Azure Pipelines build, timeline, and log tail endpoints (contracts/azure-devops.md, FR-025).

use reqwest::Method;
use serde_json::Value;

use crate::Result;
use crate::auth::percent_encode;
use crate::client::AdoClient;
use crate::models::{FailedStep, PipelineRun};

const LOG_TAIL_LINES: usize = 400;

impl AdoClient {
    /// Lists recent builds for a PR (`refs/pull/{pr_id}/merge`).
    pub async fn list_builds_for_pr(&self, project: &str, pr_id: u64) -> Result<Vec<PipelineRun>> {
        self.list_builds_for_ref(project, &format!("refs/pull/{pr_id}/merge"))
            .await
    }

    /// Lists recent builds for a branch (`refs/heads/{branch}`).
    pub async fn list_builds_for_branch(
        &self,
        project: &str,
        branch: &str,
    ) -> Result<Vec<PipelineRun>> {
        let ref_name = if branch.starts_with("refs/") {
            branch.to_owned()
        } else {
            format!("refs/heads/{branch}")
        };
        self.list_builds_for_ref(project, &ref_name).await
    }

    async fn list_builds_for_ref(
        &self,
        project: &str,
        branch_ref: &str,
    ) -> Result<Vec<PipelineRun>> {
        let url = format!(
            "{}/{}/_apis/build/builds?branchName={}&$top=10&api-version=7.1",
            self.base_url(),
            percent_encode(project),
            percent_encode(branch_ref)
        );
        let val = self.request_json(Method::GET, &url, None, None).await?;
        Ok(val
            .get("value")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|b| {
                        let id = b.get("id")?.as_u64()?;
                        Some(PipelineRun {
                            id,
                            definition_name: b
                                .pointer("/definition/name")
                                .and_then(Value::as_str)
                                .unwrap_or("Pipeline")
                                .to_owned(),
                            definition_id: b
                                .pointer("/definition/id")
                                .and_then(Value::as_u64)
                                .unwrap_or(0),
                            source_branch: b
                                .get("sourceBranch")
                                .and_then(Value::as_str)
                                .unwrap_or(branch_ref)
                                .to_owned(),
                            status: b
                                .get("status")
                                .and_then(Value::as_str)
                                .unwrap_or("unknown")
                                .to_owned(),
                            result: b
                                .get("result")
                                .and_then(Value::as_str)
                                .unwrap_or("none")
                                .to_owned(),
                            failed_steps: Vec::new(),
                            url: b
                                .pointer("/_links/web/href")
                                .and_then(Value::as_str)
                                .map_or_else(
                                    || {
                                        format!(
                                            "{}/{}/_build/results?buildId={id}",
                                            self.base_url(),
                                            percent_encode(project)
                                        )
                                    },
                                    str::to_owned,
                                ),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    /// Fetches failed jobs/steps from a build timeline along with the last 400 log lines of each.
    pub async fn get_build_failures(&self, project: &str, build_id: u64) -> Result<Vec<FailedStep>> {
        let url = format!(
            "{}/{}/_apis/build/builds/{build_id}/timeline?api-version=7.1",
            self.base_url(),
            percent_encode(project)
        );
        let val = self.request_json(Method::GET, &url, None, None).await?;
        let records = val
            .get("records")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();

        let parent_name = |parent_id: Option<&str>| -> String {
            let Some(pid) = parent_id else {
                return "Job".into();
            };
            records
                .iter()
                .find(|r| r.get("id").and_then(Value::as_str) == Some(pid))
                .and_then(|r| r.get("name").and_then(Value::as_str))
                .unwrap_or("Job")
                .to_owned()
        };

        let mut failed = Vec::new();
        for rec in &records {
            let result = rec.get("result").and_then(Value::as_str).unwrap_or("");
            let rec_type = rec.get("type").and_then(Value::as_str).unwrap_or("");
            if !result.eq_ignore_ascii_case("failed") {
                continue;
            }
            if !matches!(rec_type, "Task" | "Job") {
                continue;
            }
            let step = rec
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("Step")
                .to_owned();
            let job = parent_name(rec.get("parentId").and_then(Value::as_str));
            let log_id = rec.pointer("/log/id").and_then(Value::as_u64);

            let mut error_lines: Vec<String> = rec
                .get("issues")
                .and_then(Value::as_array)
                .map(|issues| {
                    issues
                        .iter()
                        .filter_map(|i| i.get("message").and_then(Value::as_str).map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default();

            if let Some(lid) = log_id
                && let Ok(tail) = self.get_build_log_tail(project, build_id, lid).await
            {
                error_lines.extend(tail);
            }

            failed.push(FailedStep {
                job,
                step,
                log_id,
                error_lines,
            });
        }
        Ok(failed)
    }

    /// Fetches the last 400 lines of a build log (`GET .../logs/{log_id}`).
    pub async fn get_build_log_tail(
        &self,
        project: &str,
        build_id: u64,
        log_id: u64,
    ) -> Result<Vec<String>> {
        let url = format!(
            "{}/{}/_apis/build/builds/{build_id}/logs/{log_id}?api-version=7.1",
            self.base_url(),
            percent_encode(project)
        );
        let text = self.request_text(Method::GET, &url, None, None).await?;
        let all: Vec<&str> = text.lines().collect();
        let start = all.len().saturating_sub(LOG_TAIL_LINES);
        Ok(all[start..].iter().map(|s| (*s).to_owned()).collect())
    }
}
