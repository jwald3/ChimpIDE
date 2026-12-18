//! Git tool window (T032, FR-006): branches (new, checkout, merge, rebase), update and push,
//! stash, and a banner while a merge or rebase waits for its conflicts.

use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled,
    TestSupportExt, Window, div, px, rgb,
};

use super::button;
use crate::repo::{GitOp, Repo, VcsRequest, operation_text};
use crate::theme::{BG_CHROME, TEXT_PRIMARY};

/// The Git window.
pub struct GitPanel {
    repo: Entity<Repo>,
    branch_name: Entity<InputState>,
    focus: FocusHandle,
}

impl GitPanel {
    /// A window over `repo`.
    pub fn new(repo: Entity<Repo>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let branch_name = cx.new(|cx| InputState::new(window, cx).placeholder("New branch name"));
        cx.observe(&repo, |_, _, cx| cx.notify()).detach();
        Self {
            repo,
            branch_name,
            focus: cx.focus_handle(),
        }
    }

    fn create_branch(&mut self, cx: &mut Context<Self>) {
        let name = self.branch_name.read(cx).value().trim().to_owned();
        if name.is_empty() {
            self.repo.update(cx, |r, cx| {
                r.set_message("Type a name for the new branch.", cx)
            });
        } else {
            cx.emit(VcsRequest::Run(GitOp::CreateBranch(name)));
        }
    }
}

impl EventEmitter<VcsRequest> for GitPanel {}
impl EventEmitter<PanelEvent> for GitPanel {}

impl BasePanel for GitPanel {
    fn panel_name(&self) -> &'static str {
        "Git"
    }

    fn closable(&self, _: &App) -> bool {
        false
    }
}

impl Panel for GitPanel {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        "Git"
    }
}

impl Focusable for GitPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

fn request(
    op: GitOp,
) -> impl Fn(&mut GitPanel, &gpui_kit::ClickEvent, &mut Window, &mut Context<GitPanel>) {
    move |_, _, _, cx| cx.emit(VcsRequest::Run(op.clone()))
}

impl Render for GitPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let repo = self.repo.read(cx);
        let mut panel = div()
            .id("git-panel")
            .track_focus(&self.focus)
            .size_full()
            .bg(rgb(BG_CHROME))
            .text_color(rgb(TEXT_PRIMARY))
            .p(px(8.))
            .gap(px(6.))
            .flex()
            .flex_col()
            .text_xs();
        let snapshot = repo.snapshot().ok().cloned();
        if let Some(operation) = snapshot.as_ref().and_then(|s| s.operation) {
            let conflicts = snapshot.as_ref().map_or(0, |s| s.conflicts().len());
            let text = SharedString::from(operation_text(operation, conflicts));
            panel = panel.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .id("git-operation")
                            .aria_label(text.clone())
                            .test_support()
                            .px_2()
                            .child(text),
                    )
                    .child(button(
                        "op-continue",
                        "Continue",
                        cx.listener(request(GitOp::Continue)),
                    ))
                    .child(button(
                        "op-abort",
                        "Abort",
                        cx.listener(request(GitOp::Abort)),
                    )),
            );
        }
        panel = panel.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .h(px(24.))
                .child(button(
                    "git-pull",
                    "Update",
                    cx.listener(request(GitOp::Pull)),
                ))
                .child(button(
                    "git-push",
                    "Push…",
                    cx.listener(|_, _, _, cx| cx.emit(VcsRequest::Push)),
                ))
                .child(button(
                    "stash-push",
                    "Stash",
                    cx.listener(request(GitOp::StashPush)),
                ))
                .child(button(
                    "stash-pop",
                    "Unstash",
                    cx.listener(request(GitOp::StashPop)),
                )),
        );
        if let Some(message) = repo.message() {
            let message = SharedString::from(message.to_owned());
            panel = panel.child(
                div()
                    .id("git-message")
                    .aria_label(message.clone())
                    .test_support()
                    .px_2()
                    .child(message),
            );
        } else if let Err(error) = repo.snapshot() {
            panel = panel.child(div().px_2().child(error.to_owned()));
        }
        panel = panel.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .id("branch-name")
                        .aria_label("New branch name")
                        .test_support()
                        .w(px(220.))
                        .child(Input::new(&self.branch_name)),
                )
                .child(button(
                    "branch-create",
                    "New Branch",
                    cx.listener(|this, _, _, cx| this.create_branch(cx)),
                )),
        );
        let current = snapshot.as_ref().and_then(|s| s.status.branch.clone());
        let mut branches = div()
            .id("git-branches")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll();
        for branch in snapshot.iter().flat_map(|s| s.branches.iter()) {
            let is_current = current.as_deref() == Some(branch.as_str());
            let label = SharedString::from(if is_current {
                format!("* {branch}")
            } else {
                branch.clone()
            });
            let mut row = div().flex().items_center().gap_2().child(
                div()
                    .id(SharedString::from(format!("branch:{branch}")))
                    .aria_label(label.clone())
                    .test_support()
                    .w(px(220.))
                    .px_2()
                    .child(label),
            );
            if !is_current {
                row = row
                    .child(button(
                        format!("checkout:{branch}"),
                        "Checkout",
                        cx.listener(request(GitOp::Checkout(branch.clone()))),
                    ))
                    .child(button(
                        format!("merge:{branch}"),
                        "Merge into Current",
                        cx.listener(request(GitOp::Merge(branch.clone()))),
                    ))
                    .child(button(
                        format!("rebase:{branch}"),
                        "Rebase Current onto This",
                        cx.listener(request(GitOp::Rebase(branch.clone()))),
                    ));
            }
            branches = branches.child(row);
        }
        let stashes = snapshot.map(|s| s.stashes).unwrap_or_default();
        if !stashes.is_empty() {
            branches = branches
                .child(div().px_2().pt_2().child("Stashes"))
                .children(stashes.into_iter().map(|s| div().px_2().child(s)));
        }
        panel.child(branches)
    }
}
