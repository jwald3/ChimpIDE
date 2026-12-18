//! Commit tool window (T032, FR-006): changed files with a checkbox to stage each, conflicts to
//! resolve, the commit message, and Commit. Clicking a file opens its diff.

use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent};
use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled,
    TestSupportExt, Window, div, px, rgb,
};

use super::{button, ghost_button, primary_button};
use crate::repo::{GitOp, Repo, RepoEvent, VcsRequest, change_letter, is_staged};
use crate::theme::{BG_CHROME, BG_EDITOR, BORDER_CONTROL, TEXT_MUTED, TEXT_PRIMARY};

/// Optional callback invoked when the developer clicks "Draft with AI" in the Commit window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DraftCommitMessage;

/// The Commit window.
pub struct CommitPanel {
    repo: Entity<Repo>,
    message: Entity<TextareaState>,
    focus: FocusHandle,
}

impl CommitPanel {
    /// A window over `repo`.
    pub fn new(repo: Entity<Repo>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let message = cx.new(|cx| TextareaState::new(window, cx));
        cx.observe(&repo, |_, _, cx| cx.notify()).detach();
        cx.subscribe_in(&repo, window, |this, _, event, window, cx| {
            if *event == RepoEvent::Committed {
                this.message.update(cx, |m, cx| m.set_value("", window, cx));
            }
        })
        .detach();
        Self {
            repo,
            message,
            focus: cx.focus_handle(),
        }
    }

    /// Focus handle of the message box.
    #[must_use]
    pub fn message_focus(&self, cx: &App) -> FocusHandle {
        self.message.focus_handle(cx)
    }

    /// Sets the commit message text (e.g. from AI drafting, Story 3 scenario 1).
    pub fn set_message_text(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.message.update(cx, |m, cx| m.set_value(text, window, cx));
        cx.notify();
    }

    fn commit(&mut self, cx: &mut Context<Self>) {
        let message = self.message.read(cx).value().trim().to_owned();
        let staged = self
            .repo
            .read(cx)
            .snapshot()
            .is_ok_and(crate::repo::Snapshot::has_staged);
        let hint = if !staged {
            Some("Nothing staged: tick the files to include in the commit.")
        } else if message.is_empty() {
            Some("Write a commit message first.")
        } else {
            None
        };
        match hint {
            Some(hint) => self.repo.update(cx, |r, cx| r.set_message(hint, cx)),
            None => cx.emit(VcsRequest::Run(GitOp::Commit(message))),
        }
    }
}

impl EventEmitter<VcsRequest> for CommitPanel {}
impl EventEmitter<DraftCommitMessage> for CommitPanel {}
impl EventEmitter<PanelEvent> for CommitPanel {}

impl BasePanel for CommitPanel {
    fn panel_name(&self) -> &'static str {
        "Commit"
    }

    fn closable(&self, _: &App) -> bool {
        false
    }
}

impl Panel for CommitPanel {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        "Commit"
    }
}

impl Focusable for CommitPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for CommitPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let repo = self.repo.read(cx);
        let mut list = div()
            .id("commit-changes")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll();
        match repo.snapshot() {
            Err(error) => list = list.child(error.to_owned()),
            Ok(snapshot) => {
                let conflicts = snapshot.conflicts();
                if !conflicts.is_empty() {
                    list = list.child(div().px_2().child("Conflicts"));
                }
                for entry in conflicts {
                    let path = entry.path.clone();
                    let label = SharedString::from(format!("U {path}"));
                    list = list.child(
                        div()
                            .id(SharedString::from(format!("conflict:{path}")))
                            .aria_label(label.clone())
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(VcsRequest::OpenConflict(path.clone()));
                            }))
                            .test_support()
                            .px_2()
                            .cursor_pointer()
                            .child(label),
                    );
                }
                if snapshot.status.entries.iter().all(|e| e.conflicted) {
                    list = list.child(div().px_2().child("No local changes"));
                }
                for entry in snapshot.status.entries.iter().filter(|e| !e.conflicted) {
                    let staged = is_staged(entry);
                    let path = entry.path.clone();
                    let (stage_path, diff_path) = (path.clone(), path.clone());
                    let label = SharedString::from(format!("{} {path}", change_letter(entry)));
                    list = list.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(2.))
                            .child(ghost_button(
                                format!("stage:{path}"),
                                if staged { "[x]" } else { "[ ]" },
                                cx.listener(move |_, _, _, cx| {
                                    let paths = vec![stage_path.clone()];
                                    cx.emit(VcsRequest::Run(if staged {
                                        GitOp::Unstage(paths)
                                    } else {
                                        GitOp::Stage(paths)
                                    }));
                                }),
                            ))
                            .child(ghost_button(
                                format!("change:{path}"),
                                label,
                                cx.listener(move |_, _, _, cx| {
                                    cx.emit(VcsRequest::OpenDiff(diff_path.clone()));
                                }),
                            )),
                    );
                }
            }
        }
        let status = repo.message().map(|m| SharedString::from(m.to_owned()));
        div()
            .id("commit-panel")
            .track_focus(&self.focus)
            .size_full()
            .bg(rgb(BG_CHROME))
            .text_color(rgb(TEXT_PRIMARY))
            .p(px(8.))
            .gap(px(6.))
            .flex()
            .flex_col()
            .text_xs()
            .child(list)
            .child(
                div()
                    .id("commit-message")
                    .aria_label("Commit message")
                    // Anywhere in the box puts the cursor in the message.
                    .on_click(cx.listener(|this, _, window, cx| {
                        let handle = this.message.focus_handle(cx);
                        window.focus(&handle, cx);
                    }))
                    .test_support()
                    .h(px(84.))
                    .rounded(px(5.))
                    .bg(rgb(BG_EDITOR))
                    .border_1()
                    .border_color(rgb(BORDER_CONTROL))
                    .p(px(2.))
                    .child(Textarea::new(&self.message)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .h(px(30.))
                    .child(primary_button(
                        "commit-button",
                        "Commit",
                        cx.listener(|this, _, _, cx| this.commit(cx)),
                    ))
                    .child(button(
                        "commit-ai-draft",
                        "Draft with AI",
                        cx.listener(|_, _, _, cx| cx.emit(DraftCommitMessage)),
                    )),
            )
            .children(status.map(|status| {
                div()
                    .id("commit-status")
                    .aria_label(status.clone())
                    .test_support()
                    .text_color(rgb(TEXT_MUTED))
                    .child(status)
            }))
    }
}
