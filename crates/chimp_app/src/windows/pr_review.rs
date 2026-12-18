//! PR Review & Feedback tab (FR-023, FR-024, Stories 4 & 5):
//! displays PR diff/files, AI summary & risks, inline comment threads (Reply, Resolve, "Fix with AI",
//! new comment with optional AI draft never auto-posted), Reviewer Vote controls, and Rebase offer
//! when merge conflicts exist.

use chimp_ado::models::{
    CommentThread, MergeStatus, PrChangedFile, PullRequest, ReviewerVote, ThreadStatus,
};
use chimp_ai::claude::{ClaudeAuth, ClaudeClient};
use chimp_ai::drafting::{draft_pr_reply, draft_pr_review_summary};
use chimp_core::project::Project;
use chimp_core::secrets::SecretStore;
use chimp_git::{DiffTarget, Git};
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent};
use gpui_kit::base::StyledExt;
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Task,
    Window, div, px, rgb,
};

use super::{accent_strip, button, card};
use crate::ado_state::SharedAdo;
use crate::runtime::runtime;
use crate::theme::{
    ACCENT_AI, ACCENT_BLUE, ACCENT_RED, BG_EDITOR, BG_ERROR_TINT, BG_INFO_TINT, BORDER_CONTROL,
    BORDER_SUBTLE, TEXT_BRIGHT, TEXT_PRIMARY,
};

/// Events emitted by [`PrReviewPanel`].
pub enum PrReviewEvent {
    /// Start an AI run to address a reviewer comment thread.
    FixThreadWithAi {
        /// PR id.
        pr_id: u64,
        /// Thread being addressed.
        thread: CommentThread,
    },
    /// Open a local file in the editor at an optional line.
    OpenFileAt {
        /// Relative file path.
        path: String,
        /// Optional 1-based line number.
        line: Option<u32>,
    },
    /// Offer to rebase the PR source branch onto the target branch locally.
    RebaseOntoTarget(String),
}

/// Center tab for reviewing a PR or responding to feedback on your own PR.
pub struct PrReviewPanel {
    project: Project,
    ado: SharedAdo,
    pr: PullRequest,
    is_reviewer: bool,
    changed_files: Vec<PrChangedFile>,
    diff_text: String,
    ai_summary: Option<String>,
    /// Reply composer text (shared for replying to the selected thread or posting a new comment).
    selected_thread_id: Option<u64>,
    reply_input: Entity<TextareaState>,
    new_comment_file: Entity<InputState>,
    new_comment_line: Entity<InputState>,
    /// Tracks whether current draft text came from AI and has not yet been confirmed.
    ai_draft_pending: bool,
    status: Option<String>,
    _task: Option<Task<()>>,
    focus: FocusHandle,
}

impl PrReviewPanel {
    /// Opens a PR review tab and loads its threads, changed files, and local diff.
    pub fn new(
        project: Project,
        ado: SharedAdo,
        pr: PullRequest,
        is_reviewer: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let reply_input = cx.new(|cx| TextareaState::new(window, cx));
        let new_comment_file =
            cx.new(|cx| InputState::new(window, cx).placeholder("File path (optional)"));
        let new_comment_line = cx.new(|cx| InputState::new(window, cx).placeholder("Line #"));
        let mut panel = Self {
            project,
            ado,
            pr,
            is_reviewer,
            changed_files: Vec::new(),
            diff_text: String::new(),
            ai_summary: None,
            selected_thread_id: None,
            reply_input,
            new_comment_file,
            new_comment_line,
            ai_draft_pending: false,
            status: Some("Loading PR details...".into()),
            _task: None,
            focus: cx.focus_handle(),
        };
        panel.hydrate(cx);
        panel
    }

    /// Pull request ID.
    #[must_use]
    pub const fn pr_id(&self) -> u64 {
        self.pr.id
    }

    fn hydrate(&mut self, cx: &mut Context<Self>) {
        let Some(client) = self.ado.client() else {
            self.status = Some("Azure DevOps not connected.".into());
            return;
        };
        let project = self.pr.project.clone();
        let repo = self.pr.repository_name.clone();
        let pr_id = self.pr.id;
        let target = self.pr.target_branch.clone();
        let source = self.pr.source_branch.clone();
        let git = Git::new(&self.project.root_path);
        let ado = self.ado.clone();

        self._task = Some(cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let threads = runtime()
                        .block_on(client.get_pr_threads(&project, &repo, pr_id))
                        .map_err(|e| {
                            ado.record_error(&e);
                            e.to_string()
                        })?;
                    let files = runtime()
                        .block_on(client.get_pr_changed_files(&project, &repo, pr_id))
                        .unwrap_or_default();
                    let _ = git.fetch_ref("origin", &format!("refs/pull/{pr_id}/head"));
                    let diff = git
                        .diff(&DiffTarget::Range(format!("origin/{target}...FETCH_HEAD")))
                        .or_else(|_| {
                            git.diff(&DiffTarget::Range(format!("{target}...{source}")))
                        })
                        .unwrap_or_default();
                    Ok::<_, String>((threads, files, diff))
                })
                .await;
            let _ = this.update(cx, |panel, cx| {
                match res {
                    Ok((threads, files, diff)) => {
                        panel.pr.threads = threads;
                        panel.changed_files = files;
                        panel.diff_text = diff;
                        panel.status = None;
                    }
                    Err(e) => panel.status = Some(e),
                }
                cx.notify();
            });
        }));
    }

    fn generate_ai_summary(&mut self, cx: &mut Context<Self>) {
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
        let title = self.pr.title.clone();
        let desc = self.pr.description.clone();
        let diff = self.diff_text.clone();
        self.status = Some("Generating AI PR summary & risk analysis...".into());
        self._task = Some(cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    runtime().block_on(draft_pr_review_summary(&client, &model, &title, &desc, &diff))
                })
                .await;
            let _ = this.update(cx, |panel, cx| {
                match res {
                    Ok(summary) => {
                        panel.ai_summary = Some(summary);
                        panel.status = None;
                    }
                    Err(e) => panel.status = Some(format!("AI summary failed: {e}")),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn draft_reply_with_ai(
        &mut self,
        thread: &CommentThread,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
        let thread_text = thread
            .comments
            .iter()
            .map(|c| format!("{}: {}", c.author, c.text))
            .collect::<Vec<_>>()
            .join("\n");
        self.selected_thread_id = Some(thread.id);
        self.status = Some("Drafting reply with AI (will NOT be posted automatically)...".into());
        self._task = Some(cx.spawn_in(window, async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    runtime().block_on(draft_pr_reply(&client, &model, &thread_text, None))
                })
                .await;
            let _ = this.update_in(cx, |panel, window, cx| {
                match res {
                    Ok(draft) => {
                        panel
                            .reply_input
                            .update(cx, |r, cx| r.set_value(draft, window, cx));
                        panel.ai_draft_pending = true;
                        panel.status = Some(
                            "AI draft ready — edit and click Post Comment to submit.".into(),
                        );
                    }
                    Err(e) => panel.status = Some(e.to_string()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn post_reply_or_thread(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let content = self.reply_input.read(cx).value().trim().to_owned();
        if content.is_empty() {
            return;
        }
        let Some(client) = self.ado.client() else {
            self.status = Some("Not connected to Azure DevOps.".into());
            cx.notify();
            return;
        };
        let project = self.pr.project.clone();
        let repo = self.pr.repository_name.clone();
        let pr_id = self.pr.id;
        let thread_id = self.selected_thread_id;
        let file = self.new_comment_file.read(cx).value().trim().to_owned();
        let line = self
            .new_comment_line
            .read(cx)
            .value()
            .trim()
            .parse::<u32>()
            .ok();
        let ado = self.ado.clone();

        self.reply_input
            .update(cx, |r, cx| r.set_value("", window, cx));
        self.ai_draft_pending = false;
        self.status = Some("Posting comment...".into());

        self._task = Some(cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    if let Some(tid) = thread_id {
                        runtime()
                            .block_on(client.reply_pr_thread(&project, &repo, pr_id, tid, &content))
                            .map(|c| (Some(tid), Ok(c)))
                            .map_err(|e| {
                                ado.record_error(&e);
                                e.to_string()
                            })
                    } else {
                        let fp = (!file.is_empty()).then_some(file.as_str());
                        runtime()
                            .block_on(client.create_pr_thread(&project, &repo, pr_id, &content, fp, line))
                            .map(|t| (None, Err(t)))
                            .map_err(|e| {
                                ado.record_error(&e);
                                e.to_string()
                            })
                    }
                })
                .await;

            let _ = this.update(cx, |panel, cx| {
                match res {
                    Ok((Some(tid), Ok(comment))) => {
                        if let Some(t) = panel.pr.threads.iter_mut().find(|t| t.id == tid) {
                            t.comments.push(comment);
                        }
                        panel.status = Some("Reply posted.".into());
                    }
                    Ok((None, Err(thread))) => {
                        panel.pr.threads.push(thread);
                        panel.status = Some("Comment thread created.".into());
                    }
                    Ok(_) => {}
                    Err(e) => panel.status = Some(e),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn resolve_thread(&mut self, thread_id: u64, cx: &mut Context<Self>) {
        let Some(client) = self.ado.client() else {
            return;
        };
        let project = self.pr.project.clone();
        let repo = self.pr.repository_name.clone();
        let pr_id = self.pr.id;
        let ado = self.ado.clone();
        self._task = Some(cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    runtime().block_on(client.update_thread_status(
                        &project,
                        &repo,
                        pr_id,
                        thread_id,
                        ThreadStatus::Fixed,
                    ))
                })
                .await;
            let _ = this.update(cx, |panel, cx| {
                match res {
                    Ok(()) => {
                        if let Some(t) = panel.pr.threads.iter_mut().find(|t| t.id == thread_id) {
                            t.status = ThreadStatus::Fixed;
                        }
                        panel.status = Some(format!("Thread #{thread_id} resolved."));
                    }
                    Err(e) => {
                        ado.record_error(&e);
                        panel.status = Some(e.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    fn cast_vote(&mut self, vote: ReviewerVote, cx: &mut Context<Self>) {
        let Some(client) = self.ado.client() else {
            return;
        };
        let project = self.pr.project.clone();
        let repo = self.pr.repository_name.clone();
        let pr_id = self.pr.id;
        let reviewer_id = self
            .ado
            .connection()
            .map(|c| c.identity.id)
            .unwrap_or_default();
        let ado = self.ado.clone();
        self.status = Some(format!("Submitting vote: {}...", vote.label()));
        self._task = Some(cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let id = if reviewer_id.is_empty() {
                        client.get_profile().await.map(|p| p.id).unwrap_or_default()
                    } else {
                        reviewer_id
                    };
                    runtime().block_on(client.cast_vote(&project, &repo, pr_id, &id, vote))
                })
                .await;
            let _ = this.update(cx, |panel, cx| {
                match res {
                    Ok(()) => panel.status = Some(format!("Vote recorded: {}", vote.label())),
                    Err(e) => {
                        ado.record_error(&e);
                        panel.status = Some(e.to_string());
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl EventEmitter<PrReviewEvent> for PrReviewPanel {}
impl EventEmitter<PanelEvent> for PrReviewPanel {}

impl BasePanel for PrReviewPanel {
    fn panel_name(&self) -> &'static str {
        "PrReview"
    }

    fn closable(&self, _: &App) -> bool {
        true
    }
}

impl Panel for PrReviewPanel {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        format!("PR !{}", self.pr.id)
    }
}

impl Focusable for PrReviewPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for PrReviewPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut root = div()
            .id(SharedString::from(format!("pr-review:{}", self.pr.id)))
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
                    "!{} {} ({} -> {})",
                    self.pr.id, self.pr.title, self.pr.source_branch, self.pr.target_branch
                ))))
                .child(button(
                    "pr-ai-summary-btn",
                    "AI Summary & Risks",
                    cx.listener(|this, _, _, cx| this.generate_ai_summary(cx)),
                )),
        );

        // Merge conflict offer (edge case: target branch moved)
        if self.pr.merge_status == MergeStatus::Conflicts {
            let target = self.pr.target_branch.clone();
            root = root.child(
                accent_strip(ACCENT_RED, BG_ERROR_TINT).child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child("This PR has merge conflicts with the target branch.")
                        .child(button(
                            "pr-rebase-btn",
                            format!("Rebase onto {target}"),
                            cx.listener(move |_, _, _, cx| {
                                cx.emit(PrReviewEvent::RebaseOntoTarget(target.clone()));
                            }),
                        )),
                ),
            );
        }

        // Reviewer vote buttons (FR-024)
        let role_label = if self.is_reviewer {
            "Cast Review Vote:"
        } else {
            "Vote:"
        };
        root = root.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(role_label)
                .child(button(
                    "vote-approve",
                    "Approve",
                    cx.listener(|this, _, _, cx| this.cast_vote(ReviewerVote::Approved, cx)),
                ))
                .child(button(
                    "vote-suggestions",
                    "Approve w/ Suggestions",
                    cx.listener(|this, _, _, cx| {
                        this.cast_vote(ReviewerVote::ApprovedWithSuggestions, cx);
                    }),
                ))
                .child(button(
                    "vote-wait",
                    "Wait for Author",
                    cx.listener(|this, _, _, cx| {
                        this.cast_vote(ReviewerVote::WaitingForAuthor, cx);
                    }),
                ))
                .child(button(
                    "vote-reject",
                    "Reject",
                    cx.listener(|this, _, _, cx| this.cast_vote(ReviewerVote::Rejected, cx)),
                )),
        );

        if let Some(status) = &self.status {
            root = root.child(
                accent_strip(ACCENT_BLUE, BG_INFO_TINT)
                    .child(SharedString::from(status.clone())),
            );
        }

        // AI Summary & Risks panel
        if let Some(summary) = &self.ai_summary {
            root = root.child(
                accent_strip(ACCENT_AI, BG_INFO_TINT)
                    .child(
                        div()
                            .font_semibold()
                            .text_color(rgb(TEXT_BRIGHT))
                            .child("AI Review Summary & Risks"),
                    )
                    .child(SharedString::from(summary.clone())),
            );
        }

        // Changed files
        if !self.changed_files.is_empty() {
            let mut files_box = card().child(
                div()
                    .font_semibold()
                    .text_color(rgb(TEXT_BRIGHT))
                    .child(SharedString::from(format!(
                        "Changed Files ({})",
                        self.changed_files.len()
                    ))),
            );
            for f in &self.changed_files {
                let p = f.path.clone();
                files_box = files_box.child(button(
                    format!("pr-file:{}", f.path),
                    format!("[{}] {}", f.change_type, f.path),
                    cx.listener(move |_, _, _, cx| {
                        cx.emit(PrReviewEvent::OpenFileAt {
                            path: p.clone(),
                            line: None,
                        });
                    }),
                ));
            }
            root = root.child(files_box);
        }

        // Comment threads (FR-023)
        let mut threads_box = card().child(
            div()
                .font_semibold()
                .text_color(rgb(TEXT_BRIGHT))
                .child(SharedString::from(format!(
                    "Comment Threads ({})",
                    self.pr.threads.len()
                ))),
        );
        for thread in &self.pr.threads {
            if thread.comments.is_empty() {
                continue;
            }
            let tid = thread.id;
            let t_ai = thread.clone();
            let t_draft = thread.clone();
            let loc = match (&thread.file_path, thread.line_range) {
                (Some(f), Some((s, _))) => format!("{f}:{s}"),
                (Some(f), None) => f.clone(),
                _ => "PR-level".into(),
            };
            let mut thread_row = div()
                .pl(px(8.))
                .py(px(4.))
                .border_l(px(2.))
                .border_color(rgb(BORDER_SUBTLE))
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap_2()
                        .child(div().font_semibold().text_color(rgb(TEXT_BRIGHT)).child(
                            SharedString::from(format!(
                                "Thread #{tid} ({loc}) [{:?}]",
                                thread.status
                            )),
                        ))
                        .children(thread.file_path.clone().map(|fp| {
                            let line = thread.line_range.map(|(s, _)| s);
                            button(
                                format!("thread-open:{tid}"),
                                "Jump to Line",
                                cx.listener(move |_, _, _, cx| {
                                    cx.emit(PrReviewEvent::OpenFileAt {
                                        path: fp.clone(),
                                        line,
                                    });
                                }),
                            )
                        }))
                        .child(button(
                            format!("thread-reply:{tid}"),
                            "Reply",
                            cx.listener(move |this, _, window, cx| {
                                this.selected_thread_id = Some(tid);
                                let h = this.reply_input.focus_handle(cx);
                                window.focus(&h, cx);
                                cx.notify();
                            }),
                        ))
                        .child(button(
                            format!("thread-draft-reply:{tid}"),
                            "AI Draft Reply",
                            cx.listener(move |this, _, window, cx| {
                                this.draft_reply_with_ai(&t_draft, window, cx);
                            }),
                        ))
                        .child(button(
                            format!("thread-fix:{tid}"),
                            "Fix with AI",
                            cx.listener(move |this, _, _, cx| {
                                cx.emit(PrReviewEvent::FixThreadWithAi {
                                    pr_id: this.pr.id,
                                    thread: t_ai.clone(),
                                });
                            }),
                        ))
                        .child(button(
                            format!("thread-resolve:{tid}"),
                            "Resolve",
                            cx.listener(move |this, _, _, cx| this.resolve_thread(tid, cx)),
                        )),
                );
            for c in &thread.comments {
                thread_row =
                    thread_row.child(SharedString::from(format!("{}: {}", c.author, c.text)));
            }
            threads_box = threads_box.child(thread_row);
        }

        // Composer (reply to selected thread OR new inline/PR comment)
        let composer_header = match self.selected_thread_id {
            Some(tid) => format!("Replying to Thread #{tid}"),
            None => "New PR / Inline Comment".into(),
        };
        let mut composer = card().child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .font_semibold()
                        .text_color(rgb(TEXT_BRIGHT))
                        .child(SharedString::from(composer_header)),
                )
                .children(self.selected_thread_id.map(|_| {
                    button(
                        "thread-clear-reply",
                        "Switch to New Thread",
                        cx.listener(|this, _, _, cx| {
                            this.selected_thread_id = None;
                            cx.notify();
                        }),
                    )
                })),
        );
        if self.selected_thread_id.is_none() {
            composer = composer.child(
                div()
                    .flex()
                    .gap_2()
                    .child(div().flex_1().child(Input::new(&self.new_comment_file)))
                    .child(div().w(px(80.)).child(Input::new(&self.new_comment_line))),
            );
        }
        composer = composer
            .child(
                div()
                    .h(px(72.))
                    .border_1()
                    .border_color(rgb(BORDER_CONTROL))
                    .rounded(px(4.))
                    .child(Textarea::new(&self.reply_input)),
            )
            .child(button(
                "pr-post-comment",
                if self.ai_draft_pending {
                    "Confirm & Post AI Draft"
                } else {
                    "Post Comment"
                },
                cx.listener(|this, _, window, cx| this.post_reply_or_thread(window, cx)),
            ));

        root = root.child(threads_box).child(composer);

        // Raw unified diff excerpt
        if !self.diff_text.is_empty() {
            let preview: String = self.diff_text.lines().take(200).collect::<Vec<_>>().join("\n");
            root = root.child(
                card()
                    .child(
                        div()
                            .font_semibold()
                            .text_color(rgb(TEXT_BRIGHT))
                            .child("Diff Preview"),
                    )
                    .child(SharedString::from(preview)),
            );
        }

        root
    }
}
