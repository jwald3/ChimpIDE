//! Pull Requests tool window (FR-022, Stories 4 & 5):
//! lists developer's open PRs and PRs awaiting their review with votes, unresolved comment count,
//! merge conflicts, and pipeline status.

use chimp_ado::models::{MergeStatus, PipelineRun, PullRequest};
use chimp_ado::poller::poll_once;
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent};
use gpui_kit::base::StyledExt;
use gpui_kit::{
    App, Context, EventEmitter, FocusHandle, Focusable, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Task,
    Window, div, rgb,
};

use super::{button, env_action_button};
use crate::ado_state::SharedAdo;
use crate::runtime::runtime;
use crate::theme::{ACCENT_GREEN, ACCENT_RED, BG_CHROME, TEXT_PRIMARY};

/// Events emitted by [`PullRequestsPanel`].
pub enum PullRequestsEvent {
    /// Open Create Pull Request tab.
    CreatePr,
    /// Open a PR in the PR Review & Feedback tab.
    OpenPr {
        /// The selected PR.
        pr: PullRequest,
        /// True when opened from the "Awaiting My Review" section.
        is_reviewer: bool,
    },
    /// Open a failed pipeline run in the Pipeline Failure tab.
    OpenPipeline(PipelineRun),
    /// Open Settings -> Azure DevOps.
    OpenSettings,
}

/// Docked Pull Requests panel.
pub struct PullRequestsPanel {
    ado: SharedAdo,
    loading: bool,
    status: Option<String>,
    _task: Option<Task<()>>,
    focus: FocusHandle,
}

impl PullRequestsPanel {
    /// Creates the panel and fetches PRs if signed in.
    pub fn new(ado: SharedAdo, cx: &mut Context<Self>) -> Self {
        let mut panel = Self {
            ado,
            loading: false,
            status: None,
            _task: None,
            focus: cx.focus_handle(),
        };
        if panel.ado.client().is_some() {
            panel.refresh(cx);
        }
        panel
    }

    /// Refreshes My PRs, Review PRs, threads, and builds.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(client) = self.ado.client() else {
            self.status = Some("Not connected to Azure DevOps.".into());
            cx.notify();
            return;
        };
        let Some(link) = self.ado.link() else {
            self.status = Some("No Azure DevOps repository linked.".into());
            cx.notify();
            return;
        };
        let my_id = self
            .ado
            .connection()
            .map(|c| c.identity.id)
            .unwrap_or_default();
        let ado = self.ado.clone();
        self.loading = true;
        self.status = Some("Refreshing pull requests...".into());

        self._task = Some(cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    runtime().block_on(async {
                        let resolved_id = if my_id.is_empty() {
                            if let Ok(profile) = client.get_profile().await {
                                ado.set_identity(profile.clone());
                                profile.id
                            } else {
                                String::new()
                            }
                        } else {
                            my_id
                        };
                        poll_once(&client, &link.project, &link.repository, &resolved_id).await
                    })
                })
                .await;
            let _ = this.update(cx, |panel, cx| {
                panel.loading = false;
                match res {
                    Ok((mine, review, builds)) => {
                        let msg = format!(
                            "{} my PR(s), {} awaiting review",
                            mine.len(),
                            review.len()
                        );
                        panel.ado.set_prs(mine, review, builds);
                        panel.status = Some(msg);
                    }
                    Err(e) => {
                        panel.ado.record_error(&e);
                        panel.status = Some(e.to_string());
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl EventEmitter<PullRequestsEvent> for PullRequestsPanel {}
impl EventEmitter<PanelEvent> for PullRequestsPanel {}

impl BasePanel for PullRequestsPanel {
    fn panel_name(&self) -> &'static str {
        "PullRequests"
    }

    fn closable(&self, _: &App) -> bool {
        false
    }
}

impl Panel for PullRequestsPanel {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        "Pull Requests"
    }
}

impl Focusable for PullRequestsPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for PullRequestsPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let my_prs = self.ado.my_prs();
        let review_prs = self.ado.review_prs();

        let mut root = div()
            .id("pull-requests-panel")
            .track_focus(&self.focus)
            .size_full()
            .bg(rgb(BG_CHROME))
            .text_color(rgb(TEXT_PRIMARY))
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .text_xs();

        // Top bar
        root = root.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(button(
                    "pr-create-btn",
                    "+ Create Pull Request",
                    cx.listener(|_, _, _, cx| cx.emit(PullRequestsEvent::CreatePr)),
                ))
                .child(button(
                    "pr-refresh-btn",
                    if self.loading { "Refreshing..." } else { "Refresh" },
                    cx.listener(|this, _, _, cx| this.refresh(cx)),
                ))
                .child(button(
                    "pr-settings-btn",
                    "ADO Settings",
                    cx.listener(|_, _, _, cx| cx.emit(PullRequestsEvent::OpenSettings)),
                )),
        );

        if let Some(status) = &self.status {
            root = root.child(div().child(SharedString::from(status.clone())));
        }

        let mut list = div()
            .id("pr-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_1();

        list = list.child(div().font_bold().pt_1().child(SharedString::from(format!(
            "My Open Pull Requests ({})",
            my_prs.len()
        ))));
        for pr in my_prs {
            let builds = self.ado.builds_for_pr(pr.id);
            let latest_build = builds.first().cloned();
            let pr_open = pr.clone();
            let unresolved = pr.unresolved_thread_count();
            let conflict_tag = if pr.merge_status == MergeStatus::Conflicts {
                " [CONFLICTS]"
            } else {
                ""
            };
            let draft_tag = if pr.is_draft { "[Draft] " } else { "" };
            let label = format!(
                "!{} {}{} ({} -> {}) • {} unresolved{}",
                pr.id, draft_tag, pr.title, pr.source_branch, pr.target_branch, unresolved, conflict_tag
            );
            let mut row = div().flex().items_center().gap_2().child(button(
                format!("my-pr:{}", pr.id),
                label,
                cx.listener(move |_, _, _, cx| {
                    cx.emit(PullRequestsEvent::OpenPr {
                        pr: pr_open.clone(),
                        is_reviewer: false,
                    });
                }),
            ));
            if let Some(build) = latest_build {
                let b_label = format!("CI: {} ({})", build.definition_name, build.result);
                let stripe = if build.is_failed() {
                    ACCENT_RED
                } else {
                    ACCENT_GREEN
                };
                row = row.child(env_action_button(
                    format!("pr-build:{}", build.id),
                    b_label,
                    stripe,
                    cx.listener(move |_, _, _, cx| {
                        cx.emit(PullRequestsEvent::OpenPipeline(build.clone()));
                    }),
                ));
            }
            list = list.child(row);
        }

        list = list.child(div().font_bold().pt_2().child(SharedString::from(format!(
            "Awaiting My Review ({})",
            review_prs.len()
        ))));
        for pr in review_prs {
            let pr_open = pr.clone();
            let label = format!(
                "!{} {} by {} ({} -> {})",
                pr.id, pr.title, pr.created_by.display_name, pr.source_branch, pr.target_branch
            );
            list = list.child(button(
                format!("review-pr:{}", pr.id),
                label,
                cx.listener(move |_, _, _, cx| {
                    cx.emit(PullRequestsEvent::OpenPr {
                        pr: pr_open.clone(),
                        is_reviewer: true,
                    });
                }),
            ));
        }

        root.child(list)
    }
}
