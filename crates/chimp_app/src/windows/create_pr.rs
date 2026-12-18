//! Create Pull Request tab (FR-021, Story 3):
//! shows commits & diff against target branch, AI-drafted title/description, suggested reviewers,
//! draft toggle, push-preview confirmation if unpushed, and creates the PR linked to the work item.

use chimp_ado::models::{PullRequest, PullRequestDraft};
use chimp_ai::claude::{ClaudeAuth, ClaudeClient};
use chimp_ai::drafting::draft_pull_request;
use chimp_core::project::Project;
use chimp_core::secrets::SecretStore;
use chimp_core::session::WorkItemRef;
use chimp_git::{CommitSummary, DiffTarget, Git};
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent};
use gpui_kit::base::StyledExt;
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Task,
    TestSupportExt, Window, div, px, rgb,
};

use super::{accent_strip, button, card, primary_button};
use crate::ado_state::SharedAdo;
use crate::runtime::runtime;
use crate::theme::{
    ACCENT_BLUE, ACCENT_YELLOW, BG_EDITOR, BG_INFO_TINT, BG_WARN_TINT, BORDER_CONTROL, TEXT_BRIGHT,
    TEXT_PRIMARY,
};

/// Events emitted by [`CreatePrPanel`].
pub enum CreatePrEvent {
    /// PR was created in Azure DevOps.
    Created(PullRequest),
}

/// Center tab for drafting and submitting a new Pull Request.
pub struct CreatePrPanel {
    project: Project,
    ado: SharedAdo,
    work_item: Option<WorkItemRef>,
    source_branch: String,
    target_input: Entity<InputState>,
    title_input: Entity<InputState>,
    description_input: Entity<TextareaState>,
    is_draft: bool,
    commits: Vec<CommitSummary>,
    suggested_reviewers: Vec<String>,
    diff_preview: String,
    /// When `Some`, shows push preview requiring explicit confirmation before pushing + submitting.
    awaiting_push_confirm: Option<String>,
    created_url: Option<String>,
    status: Option<String>,
    busy: bool,
    _task: Option<Task<()>>,
    focus: FocusHandle,
}

impl CreatePrPanel {
    /// Opens the Create PR tab for the current Git branch.
    pub fn new(
        project: Project,
        ado: SharedAdo,
        work_item: Option<WorkItemRef>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let git = Git::new(&project.root_path);
        let source_branch = git
            .current_branch()
            .ok()
            .flatten()
            .unwrap_or_else(|| "HEAD".into());
        let default_target = project
            .default_branch
            .clone()
            .unwrap_or_else(|| "main".into());
        let commits = git
            .commits_between(&default_target, "HEAD")
            .unwrap_or_default();
        let diff_preview = git
            .diff(&DiffTarget::Range(format!("{default_target}..HEAD")))
            .unwrap_or_default();
        let suggested_reviewers = git.recent_authors(&[], 5).unwrap_or_default();

        let target_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("Target branch");
            s.set_value(default_target, window, cx);
            s
        });
        let initial_title = work_item.as_ref().map_or_else(
            || {
                commits
                    .first()
                    .map(|c| c.subject.clone())
                    .unwrap_or_else(|| source_branch.clone())
            },
            |w| format!("#{}: {}", w.id, w.title),
        );
        let title_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("Pull request title");
            s.set_value(initial_title, window, cx);
            s
        });
        let description_input = cx.new(|cx| TextareaState::new(window, cx));

        Self {
            project,
            ado,
            work_item,
            source_branch,
            target_input,
            title_input,
            description_input,
            is_draft: false,
            commits,
            suggested_reviewers,
            diff_preview,
            awaiting_push_confirm: None,
            created_url: None,
            status: None,
            busy: false,
            _task: None,
            focus: cx.focus_handle(),
        }
    }

    fn draft_with_ai(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let auth = match ClaudeAuth::resolve(&SecretStore::default()) {
            Ok(a) => a,
            Err(e) => {
                self.status = Some(e.to_string());
                cx.notify();
                return;
            }
        };
        let client = match ClaudeClient::new(auth) {
            Ok(c) => c,
            Err(e) => {
                self.status = Some(e.to_string());
                cx.notify();
                return;
            }
        };
        let model = self.project.config.ai.model.clone();
        let commits_txt = self
            .commits
            .iter()
            .map(|c| format!("- {} {} ({})", c.sha, c.subject, c.author))
            .collect::<Vec<_>>()
            .join("\n");
        let diff = self.diff_preview.clone();
        let wi = self.work_item.clone();

        self.busy = true;
        self.status = Some("Drafting PR title & description with AI...".into());
        self._task = Some(cx.spawn_in(window, async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    runtime().block_on(draft_pull_request(
                        &client,
                        &model,
                        &commits_txt,
                        &diff,
                        wi.as_ref(),
                    ))
                })
                .await;
            let _ = this.update_in(cx, |panel, window, cx| {
                panel.busy = false;
                match res {
                    Ok(drafted) => {
                        panel
                            .title_input
                            .update(cx, |t, cx| t.set_value(drafted.title, window, cx));
                        panel
                            .description_input
                            .update(cx, |d, cx| d.set_value(drafted.description, window, cx));
                        panel.status =
                            Some("Draft ready. Review and edit before submitting.".into());
                    }
                    Err(e) => {
                        panel.status = Some(format!("AI drafting failed: {e}"));
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn request_submit(&mut self, cx: &mut Context<Self>) {
        let title = self.title_input.read(cx).value().trim().to_owned();
        if title.is_empty() {
            self.status = Some("Enter a PR title before submitting.".into());
            cx.notify();
            return;
        }
        let git = Git::new(&self.project.root_path);
        let status = git.status().ok();
        let needs_push = status
            .as_ref()
            .is_some_and(|s| s.upstream.is_none() || s.ahead > 0);
        if needs_push {
            let ahead = status.as_ref().map_or(self.commits.len(), |s| s.ahead as usize);
            self.awaiting_push_confirm = Some(format!(
                "Branch `{}` will be pushed to `origin` ({ahead} commit(s)) before creating the PR. Confirm push & create?",
                self.source_branch
            ));
            cx.notify();
            return;
        }
        self.submit_now(false, cx);
    }

    fn submit_now(&mut self, push_first: bool, cx: &mut Context<Self>) {
        self.awaiting_push_confirm = None;
        let Some(client) = self.ado.client() else {
            self.status = Some("Sign in to Azure DevOps in Settings first.".into());
            cx.notify();
            return;
        };
        let Some(link) = self.ado.link() else {
            self.status = Some("No Azure DevOps repository linked in Settings.".into());
            cx.notify();
            return;
        };

        let draft = PullRequestDraft {
            source_branch: self.source_branch.clone(),
            target_branch: self.target_input.read(cx).value().trim().to_owned(),
            title: self.title_input.read(cx).value().trim().to_owned(),
            description: self.description_input.read(cx).value().trim().to_owned(),
            reviewer_ids: Vec::new(),
            is_draft: self.is_draft,
            work_item_ids: self.work_item.iter().map(|w| w.id).collect(),
        };
        let git = Git::new(&self.project.root_path);
        let branch = self.source_branch.clone();
        let ado = self.ado.clone();

        self.busy = true;
        self.status = Some(if push_first {
            format!("Pushing `{branch}` and creating pull request...")
        } else {
            "Creating pull request...".into()
        });

        self._task = Some(cx.spawn(async move |this, cx| {
            let res: Result<PullRequest, String> = cx
                .background_executor()
                .spawn(async move {
                    if push_first {
                        git.push("origin", &branch, true)
                            .map_err(|e| format!("git push failed: {e}"))?;
                    }
                    runtime()
                        .block_on(client.create_pull_request(
                            &link.project,
                            &link.repository,
                            &draft,
                        ))
                        .map_err(|e| {
                            ado.record_error(&e);
                            e.to_string()
                        })
                })
                .await;

            let _ = this.update(cx, |panel, cx| {
                panel.busy = false;
                match res {
                    Ok(pr) => {
                        panel.created_url = Some(pr.url.clone());
                        panel.status = Some(format!("Pull Request !{} created: {}", pr.id, pr.url));
                        cx.emit(CreatePrEvent::Created(pr));
                    }
                    Err(e) => {
                        panel.status = Some(e);
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl EventEmitter<CreatePrEvent> for CreatePrPanel {}
impl EventEmitter<PanelEvent> for CreatePrPanel {}

impl BasePanel for CreatePrPanel {
    fn panel_name(&self) -> &'static str {
        "CreatePr"
    }

    fn closable(&self, _: &App) -> bool {
        true
    }
}

impl Panel for CreatePrPanel {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        format!("Create PR: {}", self.source_branch)
    }
}

impl Focusable for CreatePrPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for CreatePrPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut root = div()
            .id("create-pr-panel")
            .track_focus(&self.focus)
            .size_full()
            .bg(rgb(BG_EDITOR))
            .text_color(rgb(TEXT_PRIMARY))
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .text_xs()
            .overflow_y_scroll();

        root = root.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(div().font_bold().child(SharedString::from(format!(
                    "Create Pull Request from `{}`",
                    self.source_branch
                ))))
                .child(button(
                    "pr-draft-ai",
                    if self.busy { "Working..." } else { "Draft with AI" },
                    cx.listener(|this, _, window, cx| this.draft_with_ai(window, cx)),
                )),
        );

        if let Some(wi) = &self.work_item {
            root = root.child(SharedString::from(format!(
                "Linked Work Item: #{} [{}] {}",
                wi.id, wi.work_item_type, wi.title
            )));
        }

        // Target branch & Draft toggle
        root = root.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child("Target:")
                .child(div().w(px(180.)).child(Input::new(&self.target_input)))
                .child(button(
                    "pr-toggle-draft",
                    if self.is_draft {
                        "[x] Create as Draft"
                    } else {
                        "[ ] Create as Draft"
                    },
                    cx.listener(|this, _, _, cx| {
                        this.is_draft = !this.is_draft;
                        cx.notify();
                    }),
                )),
        );

        // Title & description
        root = root.child(div().child("Title")).child(Input::new(&self.title_input));
        root = root.child(div().child("Description")).child(
            div()
                .h(px(160.))
                .border_1()
                .border_color(rgb(BORDER_CONTROL))
                .rounded(px(4.))
                .child(Textarea::new(&self.description_input)),
        );

        // Suggested reviewers from recent authors
        if !self.suggested_reviewers.is_empty() {
            root = root.child(SharedString::from(format!(
                "Suggested reviewers (recent authors): {}",
                self.suggested_reviewers.join(", ")
            )));
        }

        // Push preview confirmation banner (Story 3, scenario 4)
        if let Some(prompt) = &self.awaiting_push_confirm {
            root = root.child(
                accent_strip(ACCENT_YELLOW, BG_WARN_TINT).child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().flex_1().child(SharedString::from(prompt.clone())))
                        .child(button(
                            "pr-confirm-push",
                            "Push & Create PR",
                            cx.listener(|this, _, _, cx| this.submit_now(true, cx)),
                        ))
                        .child(button(
                            "pr-cancel-push",
                            "Cancel",
                            cx.listener(|this, _, _, cx| {
                                this.awaiting_push_confirm = None;
                                cx.notify();
                            }),
                        )),
                ),
            );
        }

        // Submit button
        root = root.child(
            div().flex().items_center().gap_2().child(primary_button(
                "pr-submit-btn",
                "Create Pull Request",
                cx.listener(|this, _, _, cx| this.request_submit(cx)),
            )),
        );

        if let Some(status) = &self.status {
            root = root.child(
                accent_strip(ACCENT_BLUE, BG_INFO_TINT)
                    .id("create-pr-status")
                    .test_support()
                    .child(SharedString::from(status.clone())),
            );
        }

        // Commits list
        let mut commits_box = card().child(
            div()
                .font_semibold()
                .text_color(rgb(TEXT_BRIGHT))
                .child(SharedString::from(format!("Commits ({})", self.commits.len()))),
        );
        for c in &self.commits {
            commits_box = commits_box.child(SharedString::from(format!(
                "{} {} ({})",
                c.sha, c.subject, c.author
            )));
        }
        root.child(commits_box)
    }
}
