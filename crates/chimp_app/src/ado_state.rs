//! Shared Azure DevOps state, connection lifecycle, read-only AI tool bridge, and poller
//! (FR-016 – FR-026).

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, RwLock};

use chimp_ado::auth::{AdoAuth, load_credentials, save_credentials};
use chimp_ado::client::AdoClient;
use chimp_ado::models::{
    AzureDevOpsConnection, ConnectionStatus, Identity, PipelineRun, PullRequest, WorkItem,
};
use chimp_ado::work_items::WorkItemFilter;
use chimp_ai::tools::AdoToolProvider;
use chimp_core::project::AdoProjectRef;
use chimp_core::secrets::{SecretStore, SecretString};

/// Live shared handle to the connected Azure DevOps client and cached data.
#[derive(Clone, Default)]
pub struct SharedAdo {
    inner: Arc<RwLock<AdoInner>>,
}

#[derive(Default)]
struct AdoInner {
    client: Option<AdoClient>,
    connection: Option<AzureDevOpsConnection>,
    link: Option<AdoProjectRef>,
    work_items: Vec<WorkItem>,
    my_prs: Vec<PullRequest>,
    review_prs: Vec<PullRequest>,
    builds_by_pr: HashMap<u64, Vec<PipelineRun>>,
    last_error: Option<String>,
}

impl SharedAdo {
    /// Creates an empty handle pre-configured with the project's inferred/configured ADO link.
    #[must_use]
    pub fn new(link: Option<AdoProjectRef>) -> Self {
        let mut inner = AdoInner {
            link: link.clone(),
            ..AdoInner::default()
        };
        if let Some(ref link) = link {
            let store = SecretStore::default();
            if let Ok(Some(auth)) = load_credentials(&store, &link.organization)
                && let Ok(client) = AdoClient::new(link.organization.clone(), auth.clone())
            {
                inner.connection = Some(AzureDevOpsConnection {
                    organization: link.organization.clone(),
                    identity: Identity::default(),
                    auth_kind: auth.kind(),
                    credential_ref: chimp_ado::auth::ado_credential_ref(&link.organization),
                    status: ConnectionStatus::Connected,
                });
                inner.client = Some(client);
            }
        }
        Self {
            inner: Arc::new(RwLock::new(inner)),
        }
    }

    /// Configured Azure DevOps link (org/project/repo).
    #[must_use]
    pub fn link(&self) -> Option<AdoProjectRef> {
        self.inner.read().ok().and_then(|g| g.link.clone())
    }

    /// Updates the organization/project/repository link.
    pub fn set_link(&self, link: AdoProjectRef) {
        if let Ok(mut g) = self.inner.write() {
            g.link = Some(link);
        }
    }

    /// Current connection metadata.
    #[must_use]
    pub fn connection(&self) -> Option<AzureDevOpsConnection> {
        self.inner.read().ok().and_then(|g| g.connection.clone())
    }

    /// Active REST client, if signed in.
    #[must_use]
    pub fn client(&self) -> Option<AdoClient> {
        self.inner.read().ok().and_then(|g| g.client.clone())
    }

    /// Last error banner message.
    #[must_use]
    pub fn last_error(&self) -> Option<String> {
        self.inner.read().ok().and_then(|g| g.last_error.clone())
    }

    /// Cached work items.
    #[must_use]
    pub fn work_items(&self) -> Vec<WorkItem> {
        self.inner
            .read()
            .map_or_else(|_| Vec::new(), |g| g.work_items.clone())
    }

    /// Cached PRs created by the developer.
    #[must_use]
    pub fn my_prs(&self) -> Vec<PullRequest> {
        self.inner
            .read()
            .map_or_else(|_| Vec::new(), |g| g.my_prs.clone())
    }

    /// Cached PRs awaiting the developer's review.
    #[must_use]
    pub fn review_prs(&self) -> Vec<PullRequest> {
        self.inner
            .read()
            .map_or_else(|_| Vec::new(), |g| g.review_prs.clone())
    }

    /// Cached builds for a PR.
    #[must_use]
    pub fn builds_for_pr(&self, pr_id: u64) -> Vec<PipelineRun> {
        self.inner
            .read()
            .ok()
            .and_then(|g| g.builds_by_pr.get(&pr_id).cloned())
            .unwrap_or_default()
    }

    /// Connects with a PAT, saves it to Windows Credential Manager, and creates the client.
    pub fn connect_pat(&self, organization: String, pat: String) -> Result<(), String> {
        let auth = AdoAuth::Pat(SecretString::new(pat));
        self.connect_with_auth(organization, auth)
    }

    /// Connects with any [`AdoAuth`], persisting secrets only in Windows Credential Manager.
    pub fn connect_with_auth(&self, organization: String, auth: AdoAuth) -> Result<(), String> {
        let store = SecretStore::default();
        let cred_ref =
            save_credentials(&store, &organization, &auth).map_err(|e| e.to_string())?;
        let client = AdoClient::new(organization.clone(), auth.clone()).map_err(|e| e.to_string())?;
        if let Ok(mut g) = self.inner.write() {
            g.client = Some(client);
            g.connection = Some(AzureDevOpsConnection {
                organization,
                identity: Identity::default(),
                auth_kind: auth.kind(),
                credential_ref: cred_ref,
                status: ConnectionStatus::Connected,
            });
            g.last_error = None;
        }
        Ok(())
    }

    /// Signs out and removes saved credentials from Windows Credential Manager.
    pub fn disconnect(&self) {
        let org = self.connection().map(|c| c.organization);
        if let Some(org) = org {
            let store = SecretStore::default();
            let _ = chimp_ado::auth::delete_credentials(&store, &org);
        }
        if let Ok(mut g) = self.inner.write() {
            g.client = None;
            g.connection = None;
            g.work_items.clear();
            g.my_prs.clear();
            g.review_prs.clear();
            g.builds_by_pr.clear();
            g.last_error = None;
        }
    }

    /// Records the fetched profile identity.
    pub fn set_identity(&self, identity: Identity) {
        if let Ok(mut g) = self.inner.write()
            && let Some(conn) = &mut g.connection
        {
            conn.identity = identity;
            conn.status = ConnectionStatus::Connected;
        }
    }

    /// Records an error and updates connection status (`Expired` on 401, `Offline` on network).
    pub fn record_error(&self, err: &chimp_ado::Error) {
        if let Ok(mut g) = self.inner.write() {
            g.last_error = Some(err.to_string());
            if let Some(conn) = &mut g.connection {
                match err {
                    chimp_ado::Error::Unauthorized => conn.status = ConnectionStatus::Expired,
                    chimp_ado::Error::Network(_) => conn.status = ConnectionStatus::Offline,
                    _ => {}
                }
            }
        }
    }

    /// Stores freshly fetched work items.
    pub fn set_work_items(&self, items: Vec<WorkItem>) {
        if let Ok(mut g) = self.inner.write() {
            g.work_items = items;
            g.last_error = None;
            if let Some(conn) = &mut g.connection {
                conn.status = ConnectionStatus::Connected;
            }
        }
    }

    /// Stores freshly polled PRs and builds.
    pub fn set_prs(
        &self,
        my_prs: Vec<PullRequest>,
        review_prs: Vec<PullRequest>,
        builds: HashMap<u64, Vec<PipelineRun>>,
    ) {
        if let Ok(mut g) = self.inner.write() {
            g.my_prs = my_prs;
            g.review_prs = review_prs;
            g.builds_by_pr = builds;
            g.last_error = None;
            if let Some(conn) = &mut g.connection {
                conn.status = ConnectionStatus::Connected;
            }
        }
    }

    /// Refreshes work items asynchronously using the configured project link.
    pub async fn refresh_work_items(&self, filter: WorkItemFilter) -> Result<Vec<WorkItem>, String> {
        let Some(client) = self.client() else {
            return Err("Not signed in to Azure DevOps (configure in Settings -> Azure DevOps).".into());
        };
        let Some(link) = self.link() else {
            return Err("No Azure DevOps project linked (configure in Settings -> Azure DevOps).".into());
        };
        match client.query_my_work_items(&link.project, &filter).await {
            Ok(items) => {
                self.set_work_items(items.clone());
                Ok(items)
            }
            Err(e) => {
                self.record_error(&e);
                Err(e.to_string())
            }
        }
    }
}

impl AdoToolProvider for SharedAdo {
    fn get_work_item(
        &self,
        id: u64,
    ) -> Pin<Box<dyn Future<Output = Result<String, String>> + Send + '_>> {
        Box::pin(async move {
            let client = self
                .client()
                .ok_or_else(|| "Azure DevOps is not connected.".to_owned())?;
            let wi = client
                .get_work_item_full(id)
                .await
                .map_err(|e| e.to_string())?;
            Ok(wi.to_markdown())
        })
    }

    fn get_pr_threads(
        &self,
        pr_id: u64,
    ) -> Pin<Box<dyn Future<Output = Result<String, String>> + Send + '_>> {
        Box::pin(async move {
            let client = self
                .client()
                .ok_or_else(|| "Azure DevOps is not connected.".to_owned())?;
            let link = self
                .link()
                .ok_or_else(|| "No Azure DevOps repository linked.".to_owned())?;
            let threads = client
                .get_pr_threads(&link.project, &link.repository, pr_id)
                .await
                .map_err(|e| e.to_string())?;
            let mut out = format!("# PR #{pr_id} Comment Threads\n\n");
            for t in threads {
                let loc = match (&t.file_path, t.line_range) {
                    (Some(f), Some((s, _))) => format!("{f}:{s}"),
                    (Some(f), None) => f.clone(),
                    _ => "PR-level".into(),
                };
                out.push_str(&format!("## Thread #{} ({loc}) [{:?}]\n", t.id, t.status));
                for c in t.comments {
                    out.push_str(&format!("- **{}**: {}\n", c.author, c.text));
                }
                out.push('\n');
            }
            Ok(out)
        })
    }

    fn get_pipeline_failure(
        &self,
        build_id: u64,
    ) -> Pin<Box<dyn Future<Output = Result<String, String>> + Send + '_>> {
        Box::pin(async move {
            let client = self
                .client()
                .ok_or_else(|| "Azure DevOps is not connected.".to_owned())?;
            let link = self
                .link()
                .ok_or_else(|| "No Azure DevOps project linked.".to_owned())?;
            let steps = client
                .get_build_failures(&link.project, build_id)
                .await
                .map_err(|e| e.to_string())?;
            let mut out = format!("# Build #{build_id} Failures\n\n");
            for s in steps {
                out.push_str(&format!("## {} / {}\n```\n{}\n```\n\n", s.job, s.step, s.error_lines.join("\n")));
            }
            Ok(out)
        })
    }
}
