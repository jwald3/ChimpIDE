//! Azure DevOps Pull Request endpoints: create, list, threads, comments, votes, iterations,
//! and branch policy evaluations (contracts/azure-devops.md, FR-021 – FR-024).

use reqwest::Method;
use serde_json::{Value, json};

use crate::Result;
use crate::auth::percent_encode;
use crate::client::AdoClient;
use crate::models::{
    CommentThread, Identity, MergeStatus, PolicyStatus, PrChangedFile, PrComment, PrReviewer,
    PullRequest, PullRequestDraft, PullRequestStatus, ReviewerVote, ThreadStatus,
};

impl AdoClient {
    /// `POST /{project}/_apis/git/repositories/{repo}/pullrequests?api-version=7.1`
    pub async fn create_pull_request(
        &self,
        project: &str,
        repository: &str,
        draft: &PullRequestDraft,
    ) -> Result<PullRequest> {
        let url = format!(
            "{}/{}/_apis/git/repositories/{}/pullrequests?api-version=7.1",
            self.base_url(),
            percent_encode(project),
            percent_encode(repository)
        );
        let reviewers: Vec<Value> = draft
            .reviewer_ids
            .iter()
            .map(|id| json!({ "id": id }))
            .collect();
        let work_item_refs: Vec<Value> = draft
            .work_item_ids
            .iter()
            .map(|id| json!({ "id": id.to_string() }))
            .collect();
        let body = json!({
            "sourceRefName": ensure_heads_ref(&draft.source_branch),
            "targetRefName": ensure_heads_ref(&draft.target_branch),
            "title": draft.title,
            "description": draft.description,
            "isDraft": draft.is_draft,
            "reviewers": reviewers,
            "workItemRefs": work_item_refs,
        });
        let val = self.request_json(Method::POST, &url, Some(&body), None).await?;
        self.parse_pull_request(&val, project, repository)
            .ok_or_else(|| crate::Error::Protocol("invalid create PR response".into()))
    }

    /// Lists active PRs created by `creator_id`.
    pub async fn list_created_pull_requests(
        &self,
        project: &str,
        repository: &str,
        creator_id: &str,
    ) -> Result<Vec<PullRequest>> {
        let url = format!(
            "{}/{}/_apis/git/repositories/{}/pullrequests?searchCriteria.creatorId={}&searchCriteria.status=active&api-version=7.1",
            self.base_url(),
            percent_encode(project),
            percent_encode(repository),
            percent_encode(creator_id),
        );
        self.fetch_pr_list(&url, project, repository).await
    }

    /// Lists active PRs where `reviewer_id` is a requested reviewer.
    pub async fn list_review_pull_requests(
        &self,
        project: &str,
        repository: &str,
        reviewer_id: &str,
    ) -> Result<Vec<PullRequest>> {
        let url = format!(
            "{}/{}/_apis/git/repositories/{}/pullrequests?searchCriteria.reviewerId={}&searchCriteria.status=active&api-version=7.1",
            self.base_url(),
            percent_encode(project),
            percent_encode(repository),
            percent_encode(reviewer_id),
        );
        self.fetch_pr_list(&url, project, repository).await
    }

    /// Lists all active PRs in `repository`.
    pub async fn list_active_pull_requests(
        &self,
        project: &str,
        repository: &str,
    ) -> Result<Vec<PullRequest>> {
        let url = format!(
            "{}/{}/_apis/git/repositories/{}/pullrequests?searchCriteria.status=active&api-version=7.1",
            self.base_url(),
            percent_encode(project),
            percent_encode(repository),
        );
        self.fetch_pr_list(&url, project, repository).await
    }

    async fn fetch_pr_list(
        &self,
        url: &str,
        project: &str,
        repository: &str,
    ) -> Result<Vec<PullRequest>> {
        let val = self.request_json(Method::GET, url, None, None).await?;
        Ok(val
            .get("value")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|raw| self.parse_pull_request(raw, project, repository))
                    .collect()
            })
            .unwrap_or_default())
    }

    /// `GET /{project}/_apis/git/repositories/{repo}/pullRequests/{pr_id}/threads?api-version=7.1`
    pub async fn get_pr_threads(
        &self,
        project: &str,
        repository: &str,
        pr_id: u64,
    ) -> Result<Vec<CommentThread>> {
        let url = format!(
            "{}/{}/_apis/git/repositories/{}/pullRequests/{pr_id}/threads?api-version=7.1",
            self.base_url(),
            percent_encode(project),
            percent_encode(repository),
        );
        let val = self.request_json(Method::GET, &url, None, None).await?;
        Ok(val
            .get("value")
            .and_then(Value::as_array)
            .map(|arr| arr.iter().filter_map(parse_thread).collect())
            .unwrap_or_default())
    }

    /// Creates a new comment thread on a PR (optionally anchored to `file_path` and `line`).
    pub async fn create_pr_thread(
        &self,
        project: &str,
        repository: &str,
        pr_id: u64,
        content: &str,
        file_path: Option<&str>,
        line: Option<u32>,
    ) -> Result<CommentThread> {
        let url = format!(
            "{}/{}/_apis/git/repositories/{}/pullRequests/{pr_id}/threads?api-version=7.1",
            self.base_url(),
            percent_encode(project),
            percent_encode(repository),
        );
        let mut body = json!({
            "comments": [{ "parentCommentId": 0, "content": content, "commentType": 1 }],
            "status": "active",
        });
        if let Some(fp) = file_path {
            let normalized = if fp.starts_with('/') {
                fp.to_owned()
            } else {
                format!("/{fp}")
            };
            let mut ctx = json!({ "filePath": normalized });
            if let Some(l) = line {
                ctx["rightFileStart"] = json!({ "line": l, "offset": 1 });
                ctx["rightFileEnd"] = json!({ "line": l, "offset": 1 });
            }
            body["threadContext"] = ctx;
        }
        let val = self.request_json(Method::POST, &url, Some(&body), None).await?;
        parse_thread(&val).ok_or_else(|| crate::Error::Protocol("invalid thread response".into()))
    }

    /// Replies to an existing comment thread.
    pub async fn reply_pr_thread(
        &self,
        project: &str,
        repository: &str,
        pr_id: u64,
        thread_id: u64,
        content: &str,
    ) -> Result<PrComment> {
        let url = format!(
            "{}/{}/_apis/git/repositories/{}/pullRequests/{pr_id}/threads/{thread_id}/comments?api-version=7.1",
            self.base_url(),
            percent_encode(project),
            percent_encode(repository),
        );
        let body = json!({
            "content": content,
            "parentCommentId": 1,
            "commentType": 1,
        });
        let val = self.request_json(Method::POST, &url, Some(&body), None).await?;
        Ok(PrComment {
            id: val.get("id").and_then(Value::as_u64).unwrap_or(0),
            author: val
                .pointer("/author/displayName")
                .and_then(Value::as_str)
                .unwrap_or("Me")
                .to_owned(),
            text: val
                .get("content")
                .and_then(Value::as_str)
                .unwrap_or(content)
                .to_owned(),
            published_at: val
                .get("publishedDate")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
        })
    }

    /// Updates a thread's status (e.g. `fixed`, `active`, `wontFix`, `closed`).
    pub async fn update_thread_status(
        &self,
        project: &str,
        repository: &str,
        pr_id: u64,
        thread_id: u64,
        status: ThreadStatus,
    ) -> Result<()> {
        let url = format!(
            "{}/{}/_apis/git/repositories/{}/pullRequests/{pr_id}/threads/{thread_id}?api-version=7.1",
            self.base_url(),
            percent_encode(project),
            percent_encode(repository),
        );
        self.request_json(
            Method::PATCH,
            &url,
            Some(&json!({ "status": status.as_ado() })),
            None,
        )
        .await?;
        Ok(())
    }

    /// Casts a reviewer vote on a PR (`PUT .../reviewers/{reviewer_id}`).
    pub async fn cast_vote(
        &self,
        project: &str,
        repository: &str,
        pr_id: u64,
        reviewer_id: &str,
        vote: ReviewerVote,
    ) -> Result<()> {
        let url = format!(
            "{}/{}/_apis/git/repositories/{}/pullRequests/{pr_id}/reviewers/{}?api-version=7.1",
            self.base_url(),
            percent_encode(project),
            percent_encode(repository),
            percent_encode(reviewer_id),
        );
        self.request_json(
            Method::PUT,
            &url,
            Some(&json!({ "vote": vote.as_i32() })),
            None,
        )
        .await?;
        Ok(())
    }

    /// Lists files changed in the latest iteration of a PR (Story 5).
    pub async fn get_pr_changed_files(
        &self,
        project: &str,
        repository: &str,
        pr_id: u64,
    ) -> Result<Vec<PrChangedFile>> {
        let iter_url = format!(
            "{}/{}/_apis/git/repositories/{}/pullRequests/{pr_id}/iterations?api-version=7.1",
            self.base_url(),
            percent_encode(project),
            percent_encode(repository),
        );
        let iters = self.request_json(Method::GET, &iter_url, None, None).await?;
        let latest = iters
            .get("value")
            .and_then(Value::as_array)
            .and_then(|arr| arr.iter().filter_map(|v| v.get("id").and_then(Value::as_u64)).max())
            .unwrap_or(1);

        let changes_url = format!(
            "{}/{}/_apis/git/repositories/{}/pullRequests/{pr_id}/iterations/{latest}/changes?api-version=7.1",
            self.base_url(),
            percent_encode(project),
            percent_encode(repository),
        );
        let val = self.request_json(Method::GET, &changes_url, None, None).await?;
        Ok(val
            .get("changeEntries")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|entry| {
                        let path = entry
                            .pointer("/item/path")
                            .and_then(Value::as_str)?
                            .trim_start_matches('/')
                            .to_owned();
                        let change_type = entry
                            .get("changeType")
                            .and_then(Value::as_str)
                            .unwrap_or("edit")
                            .to_owned();
                        Some(PrChangedFile { path, change_type })
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    /// `GET /{project}/_apis/policy/evaluations?artifactId=vstfs:///CodeReview/CodeReviewId/{projectId}/{prId}&api-version=7.1-preview.1`
    pub async fn get_policy_evaluations(
        &self,
        project: &str,
        project_id: &str,
        pr_id: u64,
    ) -> Result<Vec<PolicyStatus>> {
        let artifact_id = format!("vstfs:///CodeReview/CodeReviewId/{project_id}/{pr_id}");
        let url = format!(
            "{}/{}/_apis/policy/evaluations?artifactId={}&api-version=7.1-preview.1",
            self.base_url(),
            percent_encode(project),
            percent_encode(&artifact_id),
        );
        let val = self.request_json(Method::GET, &url, None, None).await?;
        Ok(val
            .get("value")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|e| {
                        let name = e
                            .pointer("/configuration/type/displayName")
                            .and_then(Value::as_str)?
                            .to_owned();
                        let status = e
                            .get("status")
                            .and_then(Value::as_str)
                            .unwrap_or("unknown")
                            .to_owned();
                        Some(PolicyStatus { name, status })
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    fn parse_pull_request(
        &self,
        raw: &Value,
        project: &str,
        repository: &str,
    ) -> Option<PullRequest> {
        let id = raw.get("pullRequestId")?.as_u64()?;
        let source_branch = strip_heads_ref(
            raw.get("sourceRefName").and_then(Value::as_str).unwrap_or(""),
        );
        let target_branch = strip_heads_ref(
            raw.get("targetRefName").and_then(Value::as_str).unwrap_or(""),
        );
        let status = match raw
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("active")
            .to_ascii_lowercase()
            .as_str()
        {
            "completed" => PullRequestStatus::Completed,
            "abandoned" => PullRequestStatus::Abandoned,
            _ => PullRequestStatus::Active,
        };
        let merge_status = match raw
            .get("mergeStatus")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str()
        {
            "conflicts" => MergeStatus::Conflicts,
            "succeeded" => MergeStatus::Succeeded,
            "failure" | "rejectedbypolicy" => MergeStatus::Failure,
            _ => MergeStatus::Queued,
        };
        let created_by = Identity {
            id: raw
                .pointer("/createdBy/id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
            display_name: raw
                .pointer("/createdBy/displayName")
                .and_then(Value::as_str)
                .unwrap_or("Unknown")
                .to_owned(),
            unique_name: raw
                .pointer("/createdBy/uniqueName")
                .and_then(Value::as_str)
                .map(str::to_owned),
        };
        let reviewers = raw
            .get("reviewers")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .map(|r| PrReviewer {
                        identity: Identity {
                            id: r.get("id").and_then(Value::as_str).unwrap_or("").to_owned(),
                            display_name: r
                                .get("displayName")
                                .and_then(Value::as_str)
                                .unwrap_or("Reviewer")
                                .to_owned(),
                            unique_name: r
                                .get("uniqueName")
                                .and_then(Value::as_str)
                                .map(str::to_owned),
                        },
                        vote: ReviewerVote::from_i32(
                            r.get("vote")
                                .and_then(Value::as_i64)
                                .map_or(0, |v| i32::try_from(v).unwrap_or(0)),
                        ),
                        is_required: r
                            .get("isRequired")
                            .and_then(Value::as_bool)
                            .unwrap_or(false),
                    })
                    .collect()
            })
            .unwrap_or_default();

        let repo_id = raw
            .pointer("/repository/id")
            .and_then(Value::as_str)
            .unwrap_or(repository)
            .to_owned();
        let repo_name = raw
            .pointer("/repository/name")
            .and_then(Value::as_str)
            .unwrap_or(repository)
            .to_owned();
        let url = format!(
            "{}/{}/_git/{}/pullrequest/{id}",
            self.base_url(),
            percent_encode(project),
            percent_encode(&repo_name)
        );

        Some(PullRequest {
            id,
            repository_id: repo_id,
            repository_name: repo_name,
            project: project.to_owned(),
            source_branch,
            target_branch,
            last_merge_source_commit: raw
                .pointer("/lastMergeSourceCommit/commitId")
                .and_then(Value::as_str)
                .map(str::to_owned),
            title: raw
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
            description: raw
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
            is_draft: raw
                .get("isDraft")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            status,
            created_by,
            reviewers,
            threads: Vec::new(),
            work_item_ids: Vec::new(),
            merge_status,
            policy_status: Vec::new(),
            url,
        })
    }
}

fn parse_thread(raw: &Value) -> Option<CommentThread> {
    if raw.get("isDeleted").and_then(Value::as_bool).unwrap_or(false) {
        return None;
    }
    let id = raw.get("id")?.as_u64()?;
    let file_path = raw
        .pointer("/threadContext/filePath")
        .and_then(Value::as_str)
        .map(|s| s.trim_start_matches('/').to_owned());
    let start = raw
        .pointer("/threadContext/rightFileStart/line")
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok());
    let end = raw
        .pointer("/threadContext/rightFileEnd/line")
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .or(start);
    let line_range = start.zip(end);

    let status_raw = raw
        .get("status")
        .map(|v| match v {
            Value::String(s) => s.clone(),
            Value::Number(n) => n.to_string(),
            _ => "active".into(),
        })
        .unwrap_or_else(|| "active".into());

    let comments = raw
        .get("comments")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter(|c| {
                    !c.get("isDeleted").and_then(Value::as_bool).unwrap_or(false)
                        && c.get("commentType").and_then(Value::as_str) != Some("system")
                })
                .filter_map(|c| {
                    let text = c.get("content").and_then(Value::as_str)?.to_owned();
                    Some(PrComment {
                        id: c.get("id").and_then(Value::as_u64).unwrap_or(0),
                        author: c
                            .pointer("/author/displayName")
                            .and_then(Value::as_str)
                            .unwrap_or("Unknown")
                            .to_owned(),
                        text,
                        published_at: c
                            .get("publishedDate")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_owned(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    Some(CommentThread {
        id,
        file_path,
        line_range,
        status: ThreadStatus::from_ado(&status_raw),
        comments,
    })
}

fn ensure_heads_ref(branch: &str) -> String {
    if branch.starts_with("refs/") {
        branch.to_owned()
    } else {
        format!("refs/heads/{branch}")
    }
}

fn strip_heads_ref(r: &str) -> String {
    r.strip_prefix("refs/heads/").unwrap_or(r).to_owned()
}
