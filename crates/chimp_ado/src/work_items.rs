//! Azure DevOps profile, projects, repositories, and work item endpoints
//! (contracts/azure-devops.md, FR-016 – FR-019).

use reqwest::Method;
use serde_json::{Value, json};

use crate::Result;
use crate::auth::percent_encode;
use crate::client::AdoClient;
use crate::models::{
    AdoRepository, Identity, StateCategory, WorkItem, WorkItemComment, WorkItemLink,
    WorkItemTypeState, html_to_markdown,
};

/// Filters for the "My Work" WIQL query (FR-017).
#[derive(Debug, Clone, Default)]
pub struct WorkItemFilter {
    /// Optional area path prefix.
    pub area_path: Option<String>,
    /// Optional iteration path prefix.
    pub iteration_path: Option<String>,
    /// Optional exact state filter.
    pub state: Option<String>,
    /// Optional work item type filter (e.g. `User Story`, `Bug`).
    pub work_item_type: Option<String>,
}

impl AdoClient {
    /// `GET https://app.vssps.visualstudio.com/_apis/profile/profiles/me?api-version=7.1`
    pub async fn get_profile(&self) -> Result<Identity> {
        let url = format!(
            "{}/_apis/profile/profiles/me?api-version=7.1",
            self.vssps_url()
        );
        let val = self.request_json(Method::GET, &url, None, None).await?;
        Ok(Identity {
            id: val
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
            display_name: val
                .get("displayName")
                .and_then(Value::as_str)
                .unwrap_or("Developer")
                .to_owned(),
            unique_name: val
                .get("emailAddress")
                .and_then(Value::as_str)
                .map(str::to_owned),
        })
    }

    /// `GET /_apis/projects?api-version=7.1`
    pub async fn list_projects(&self) -> Result<Vec<String>> {
        let url = format!("{}/_apis/projects?api-version=7.1", self.base_url());
        let val = self.request_json(Method::GET, &url, None, None).await?;
        Ok(val
            .get("value")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|p| p.get("name").and_then(Value::as_str).map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default())
    }

    /// `GET /{project}/_apis/git/repositories?api-version=7.1`
    pub async fn list_repositories(&self, project: &str) -> Result<Vec<AdoRepository>> {
        let url = format!(
            "{}/{}/_apis/git/repositories?api-version=7.1",
            self.base_url(),
            percent_encode(project)
        );
        let val = self.request_json(Method::GET, &url, None, None).await?;
        Ok(val
            .get("value")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|r| {
                        Some(AdoRepository {
                            id: r.get("id")?.as_str()?.to_owned(),
                            name: r.get("name")?.as_str()?.to_owned(),
                            project_id: r
                                .pointer("/project/id")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_owned(),
                            project_name: r
                                .pointer("/project/name")
                                .and_then(Value::as_str)
                                .unwrap_or(project)
                                .to_owned(),
                            default_branch: r
                                .get("defaultBranch")
                                .and_then(Value::as_str)
                                .map(str::to_owned),
                            remote_url: r
                                .get("remoteUrl")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_owned(),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    /// Queries assigned open work items in `project` via WIQL and fetches their full details.
    pub async fn query_my_work_items(
        &self,
        project: &str,
        filter: &WorkItemFilter,
    ) -> Result<Vec<WorkItem>> {
        let mut clauses = vec![
            "[System.AssignedTo] = @Me".to_owned(),
            "[System.State] NOT IN ('Closed', 'Done', 'Removed')".to_owned(),
            format!("[System.TeamProject] = '{}'", escape_wiql(project)),
        ];
        if let Some(area) = &filter.area_path
            && !area.trim().is_empty()
        {
            clauses.push(format!("[System.AreaPath] UNDER '{}'", escape_wiql(area)));
        }
        if let Some(iter) = &filter.iteration_path
            && !iter.trim().is_empty()
        {
            clauses.push(format!(
                "[System.IterationPath] UNDER '{}'",
                escape_wiql(iter)
            ));
        }
        if let Some(state) = &filter.state
            && !state.trim().is_empty()
        {
            clauses.push(format!("[System.State] = '{}'", escape_wiql(state)));
        }
        if let Some(ty) = &filter.work_item_type
            && !ty.trim().is_empty()
        {
            clauses.push(format!("[System.WorkItemType] = '{}'", escape_wiql(ty)));
        }

        let query = format!(
            "SELECT [System.Id] FROM WorkItems WHERE {} ORDER BY [System.ChangedDate] DESC",
            clauses.join(" AND ")
        );
        let url = format!(
            "{}/{}/_apis/wit/wiql?api-version=7.1",
            self.base_url(),
            percent_encode(project)
        );
        let val = self
            .request_json(Method::POST, &url, Some(&json!({ "query": query })), None)
            .await?;

        let ids: Vec<u64> = val
            .get("workItems")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|item| item.get("id").and_then(Value::as_u64))
                    .collect()
            })
            .unwrap_or_default();

        if ids.is_empty() {
            return Ok(Vec::new());
        }
        self.get_work_items_batch(&ids).await
    }

    /// `GET /_apis/wit/workitems?ids=...&$expand=relations&api-version=7.1` (batched <= 200 ids).
    pub async fn get_work_items_batch(&self, ids: &[u64]) -> Result<Vec<WorkItem>> {
        let mut all = Vec::new();
        for chunk in ids.chunks(200) {
            let joined = chunk
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(",");
            let url = format!(
                "{}/_apis/wit/workitems?ids={joined}&$expand=relations&api-version=7.1",
                self.base_url()
            );
            let val = self.request_json(Method::GET, &url, None, None).await?;
            if let Some(arr) = val.get("value").and_then(Value::as_array) {
                for raw in arr {
                    if let Some(wi) = self.parse_work_item(raw) {
                        all.push(wi);
                    }
                }
            }
        }
        Ok(all)
    }

    /// Fetches one work item by ID together with its comments.
    pub async fn get_work_item_full(&self, id: u64) -> Result<WorkItem> {
        let url = format!(
            "{}/_apis/wit/workitems/{id}?$expand=relations&api-version=7.1",
            self.base_url()
        );
        let val = self.request_json(Method::GET, &url, None, None).await?;
        let mut wi = self
            .parse_work_item(&val)
            .ok_or_else(|| crate::Error::Protocol(format!("invalid work item {id}")))?;
        if let Ok(comments) = self.get_work_item_comments(&wi.project, id).await {
            wi.comments = comments;
        }
        Ok(wi)
    }

    /// `GET /{project}/_apis/wit/workitemtypes/{type}/states?api-version=7.1`
    pub async fn get_work_item_type_states(
        &self,
        project: &str,
        work_item_type: &str,
    ) -> Result<Vec<WorkItemTypeState>> {
        let url = format!(
            "{}/{}/_apis/wit/workitemtypes/{}/states?api-version=7.1",
            self.base_url(),
            percent_encode(project),
            percent_encode(work_item_type)
        );
        let val = self.request_json(Method::GET, &url, None, None).await?;
        Ok(val
            .get("value")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|s| {
                        Some(WorkItemTypeState {
                            name: s.get("name")?.as_str()?.to_owned(),
                            category: StateCategory::from_ado(
                                s.get("category").and_then(Value::as_str).unwrap_or(""),
                            ),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    /// `PATCH /_apis/wit/workitems/{id}?api-version=7.1` with optimistic concurrency (`test /rev`).
    pub async fn update_work_item_state(
        &self,
        id: u64,
        expected_rev: u64,
        new_state: &str,
    ) -> Result<WorkItem> {
        let url = format!("{}/_apis/wit/workitems/{id}?api-version=7.1", self.base_url());
        let patch = json!([
            { "op": "test", "path": "/rev", "value": expected_rev },
            { "op": "replace", "path": "/fields/System.State", "value": new_state }
        ]);
        let val = self
            .request_json(
                Method::PATCH,
                &url,
                Some(&patch),
                Some("application/json-patch+json"),
            )
            .await?;
        self.parse_work_item(&val)
            .ok_or_else(|| crate::Error::Protocol(format!("invalid updated work item {id}")))
    }

    /// Links a Git branch to a work item via `ArtifactLink` (`vstfs:///Git/Ref/...`).
    pub async fn link_branch_to_work_item(
        &self,
        work_item_id: u64,
        project_id: &str,
        repo_id: &str,
        branch_name: &str,
    ) -> Result<()> {
        let url = format!(
            "{}/_apis/wit/workitems/{work_item_id}?api-version=7.1",
            self.base_url()
        );
        let artifact = format!(
            "vstfs:///Git/Ref/{}%2F{}%2FGB{}",
            percent_encode(project_id),
            percent_encode(repo_id),
            percent_encode(branch_name)
        );
        let patch = json!([
            {
                "op": "add",
                "path": "/relations/-",
                "value": {
                    "rel": "ArtifactLink",
                    "url": artifact,
                    "attributes": { "name": "Branch" }
                }
            }
        ]);
        self.request_json(
            Method::PATCH,
            &url,
            Some(&patch),
            Some("application/json-patch+json"),
        )
        .await?;
        Ok(())
    }

    /// `GET /{project}/_apis/wit/workItems/{id}/comments?api-version=7.1-preview.4`
    pub async fn get_work_item_comments(
        &self,
        project: &str,
        id: u64,
    ) -> Result<Vec<WorkItemComment>> {
        let url = format!(
            "{}/{}/_apis/wit/workItems/{id}/comments?api-version=7.1-preview.4",
            self.base_url(),
            percent_encode(project)
        );
        let val = self.request_json(Method::GET, &url, None, None).await?;
        Ok(val
            .get("comments")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|c| {
                        Some(WorkItemComment {
                            id: c.get("id")?.as_u64()?,
                            author: c
                                .pointer("/createdBy/displayName")
                                .and_then(Value::as_str)
                                .unwrap_or("Unknown")
                                .to_owned(),
                            created_date: c
                                .get("createdDate")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_owned(),
                            text: html_to_markdown(
                                c.get("text").and_then(Value::as_str).unwrap_or(""),
                            ),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    /// `POST /{project}/_apis/wit/workItems/{id}/comments?api-version=7.1-preview.4`
    pub async fn post_work_item_comment(
        &self,
        project: &str,
        id: u64,
        text: &str,
    ) -> Result<WorkItemComment> {
        let url = format!(
            "{}/{}/_apis/wit/workItems/{id}/comments?api-version=7.1-preview.4",
            self.base_url(),
            percent_encode(project)
        );
        let val = self
            .request_json(Method::POST, &url, Some(&json!({ "text": text })), None)
            .await?;
        Ok(WorkItemComment {
            id: val.get("id").and_then(Value::as_u64).unwrap_or(0),
            author: val
                .pointer("/createdBy/displayName")
                .and_then(Value::as_str)
                .unwrap_or("Me")
                .to_owned(),
            created_date: val
                .get("createdDate")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
            text: html_to_markdown(val.get("text").and_then(Value::as_str).unwrap_or(text)),
        })
    }

    fn parse_work_item(&self, raw: &Value) -> Option<WorkItem> {
        let id = raw.get("id")?.as_u64()?;
        let fields = raw.get("fields")?;
        let str_field = |key: &str| {
            fields
                .get(key)
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned()
        };
        let project = str_field("System.TeamProject");
        let state = str_field("System.State");
        let assigned_to = fields.get("System.AssignedTo").and_then(|v| {
            if let Some(name) = v.as_str() {
                Some(Identity {
                    id: String::new(),
                    display_name: name.to_owned(),
                    unique_name: None,
                })
            } else {
                Some(Identity {
                    id: v.get("id").and_then(Value::as_str).unwrap_or("").to_owned(),
                    display_name: v
                        .get("displayName")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned(),
                    unique_name: v
                        .get("uniqueName")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                })
            }
        });

        let links = raw
            .get("relations")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|r| {
                        Some(WorkItemLink {
                            kind: r
                                .pointer("/attributes/name")
                                .or_else(|| r.get("rel"))
                                .and_then(Value::as_str)?
                                .to_owned(),
                            target: r.get("url")?.as_str()?.to_owned(),
                            title: r
                                .pointer("/attributes/comment")
                                .and_then(Value::as_str)
                                .map(str::to_owned),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();

        let state_category = infer_state_category(&state);
        let url = raw
            .pointer("/_links/html/href")
            .and_then(Value::as_str)
            .map_or_else(
                || {
                    format!(
                        "{}/{}/_workitems/edit/{id}",
                        self.base_url(),
                        percent_encode(&project)
                    )
                },
                str::to_owned,
            );

        Some(WorkItem {
            id,
            organization: self.organization().to_owned(),
            project,
            work_item_type: str_field("System.WorkItemType"),
            title: str_field("System.Title"),
            state,
            state_category,
            assigned_to,
            area_path: str_field("System.AreaPath"),
            iteration_path: str_field("System.IterationPath"),
            description: html_to_markdown(&str_field("System.Description")),
            acceptance_criteria: html_to_markdown(&str_field(
                "Microsoft.VSTS.Common.AcceptanceCriteria",
            )),
            comments: Vec::new(),
            links,
            rev: raw.get("rev").and_then(Value::as_u64).unwrap_or(1),
            url,
        })
    }
}

fn infer_state_category(state: &str) -> StateCategory {
    match state.to_ascii_lowercase().as_str() {
        "active" | "in progress" | "doing" | "committed" => StateCategory::InProgress,
        "resolved" => StateCategory::Resolved,
        "closed" | "done" | "completed" => StateCategory::Completed,
        "removed" | "cut" => StateCategory::Removed,
        _ => StateCategory::Proposed,
    }
}

fn escape_wiql(s: &str) -> String {
    s.replace('\'', "''")
}
