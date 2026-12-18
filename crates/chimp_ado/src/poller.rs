//! Background PR and pipeline poller with focus-aware backoff and activity notifications
//! (contracts/azure-devops.md "Polling", FR-026).

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::client::AdoClient;
use crate::models::{PipelineRun, PullRequest};

/// Normal polling interval when the IDE window is focused.
pub const ACTIVE_CADENCE: Duration = Duration::from_secs(60);
/// Backoff polling interval after 15 minutes unfocused.
pub const IDLE_CADENCE: Duration = Duration::from_secs(300);
/// How long unfocused before switching to [`IDLE_CADENCE`].
pub const IDLE_THRESHOLD: Duration = Duration::from_secs(15 * 60);

/// Notification emitted when PR comments, votes, or pipeline statuses change (FR-026).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivityNotification {
    /// Related PR id.
    pub pr_id: u64,
    /// Short notification headline.
    pub title: String,
    /// Human-readable description.
    pub body: String,
}

/// Snapshot tracked per PR to detect changes between polls.
#[derive(Debug, Clone, PartialEq, Eq)]
struct PrDigest {
    commit: Option<String>,
    unresolved_threads: usize,
    votes: Vec<(String, i32)>,
    last_build_result: Option<String>,
}

/// Stateless/clock-injectable poll scheduler & change detector.
pub struct PollTracker {
    unfocused_since: Option<Instant>,
    seen: HashMap<u64, PrDigest>,
    initialized: bool,
}

impl Default for PollTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl PollTracker {
    /// Creates a new tracker.
    #[must_use]
    pub fn new() -> Self {
        Self {
            unfocused_since: None,
            seen: HashMap::new(),
            initialized: false,
        }
    }

    /// Records window focus transitions; returns `true` if an immediate refresh should run.
    pub fn set_focused(&mut self, focused: bool, now: Instant) -> bool {
        if focused {
            let was_unfocused = self.unfocused_since.take().is_some();
            was_unfocused
        } else {
            if self.unfocused_since.is_none() {
                self.unfocused_since = Some(now);
            }
            false
        }
    }

    /// Current cadence given `now`.
    #[must_use]
    pub fn next_interval(&self, now: Instant) -> Duration {
        if let Some(since) = self.unfocused_since
            && now.saturating_duration_since(since) >= IDLE_THRESHOLD
        {
            return IDLE_CADENCE;
        }
        ACTIVE_CADENCE
    }

    /// Compares freshly polled PRs + latest build results against previous state and returns
    /// any new notifications. The first poll seeds state without firing spurious notifications.
    pub fn diff_prs(
        &mut self,
        prs: &[PullRequest],
        builds_by_pr: &HashMap<u64, Vec<PipelineRun>>,
    ) -> Vec<ActivityNotification> {
        let mut notifications = Vec::new();
        for pr in prs {
            let mut votes: Vec<(String, i32)> = pr
                .reviewers
                .iter()
                .map(|r| (r.identity.display_name.clone(), r.vote.as_i32()))
                .collect();
            votes.sort();
            let last_build_result = builds_by_pr
                .get(&pr.id)
                .and_then(|b| b.first())
                .map(|b| format!("{}:{}", b.status, b.result));
            let digest = PrDigest {
                commit: pr.last_merge_source_commit.clone(),
                unresolved_threads: pr.unresolved_thread_count(),
                votes,
                last_build_result,
            };

            if self.initialized
                && let Some(prev) = self.seen.get(&pr.id)
            {
                if digest.unresolved_threads > prev.unresolved_threads {
                    let delta = digest.unresolved_threads - prev.unresolved_threads;
                    notifications.push(ActivityNotification {
                        pr_id: pr.id,
                        title: format!("PR #{}: new review comment(s)", pr.id),
                        body: format!("{delta} new unresolved thread(s) on \"{}\"", pr.title),
                    });
                }
                if digest.votes != prev.votes {
                    notifications.push(ActivityNotification {
                        pr_id: pr.id,
                        title: format!("PR #{}: reviewer vote updated", pr.id),
                        body: format!("Review status changed on \"{}\"", pr.title),
                    });
                }
                if digest.last_build_result != prev.last_build_result
                    && let Some(res) = &digest.last_build_result
                {
                    notifications.push(ActivityNotification {
                        pr_id: pr.id,
                        title: format!("PR #{}: pipeline updated", pr.id),
                        body: format!("Build status is now {res} on \"{}\"", pr.title),
                    });
                }
            }
            self.seen.insert(pr.id, digest);
        }
        self.initialized = true;
        notifications
    }
}

/// Runs one poll cycle: lists my PRs and PRs awaiting review, hydrates threads + builds, and
/// returns `(my_prs, review_prs, builds_by_pr)`.
pub async fn poll_once(
    client: &AdoClient,
    project: &str,
    repository: &str,
    my_id: &str,
) -> crate::Result<(
    Vec<PullRequest>,
    Vec<PullRequest>,
    HashMap<u64, Vec<PipelineRun>>,
)> {
    let mut my_prs = if my_id.is_empty() {
        client.list_active_pull_requests(project, repository).await?
    } else {
        client
            .list_created_pull_requests(project, repository, my_id)
            .await?
    };
    let review_prs = if my_id.is_empty() {
        Vec::new()
    } else {
        client
            .list_review_pull_requests(project, repository, my_id)
            .await
            .unwrap_or_default()
    };

    let mut builds_by_pr = HashMap::new();
    for pr in &mut my_prs {
        if let Ok(threads) = client.get_pr_threads(project, repository, pr.id).await {
            pr.threads = threads;
        }
        if let Ok(builds) = client.list_builds_for_pr(project, pr.id).await {
            builds_by_pr.insert(pr.id, builds);
        }
    }

    Ok((my_prs, review_prs, builds_by_pr))
}
