//! Work Item Detail tab (FR-019):
//! fields, description, acceptance criteria, comments, links, Start Work, change state, post comment.

use chimp_ado::models::WorkItem;
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent};
use gpui_kit::base::StyledExt;
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Task,
    Window, div, px, rgb,
};

use super::{accent_strip, button, card, primary_button};
use crate::ado_state::SharedAdo;
use crate::runtime::runtime;
use crate::theme::{
    ACCENT_BLUE, BG_EDITOR, BG_INFO_TINT, BORDER_CONTROL, TEXT_BRIGHT, TEXT_MUTED, TEXT_PRIMARY,
};

/// Events emitted by [`WorkItemPanel`].
pub enum WorkItemPanelEvent {
    /// Start work on this work item.
    StartWork(WorkItem),
}

/// Center tab showing full details of one Azure DevOps work item.
pub struct WorkItemPanel {
    ado: SharedAdo,
    item: WorkItem,
    comment_input: Entity<TextareaState>,
    state_input: Entity<InputState>,
    status: Option<String>,
    _task: Option<Task<()>>,
    focus: FocusHandle,
}

impl WorkItemPanel {
    /// Creates the detail tab for `item` and hydrates comments if missing.
    pub fn new(
        ado: SharedAdo,
        item: WorkItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let comment_input = cx.new(|cx| TextareaState::new(window, cx));
        let state_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("New state (e.g. Active)");
            s.set_value(item.state.clone(), window, cx);
            s
        });
        let mut panel = Self {
            ado,
            item,
            comment_input,
            state_input,
            status: None,
            _task: None,
            focus: cx.focus_handle(),
        };
        panel.reload_full(cx);
        panel
    }

    /// Work item ID.
    #[must_use]
    pub const fn work_item_id(&self) -> u64 {
        self.item.id
    }

    fn reload_full(&mut self, cx: &mut Context<Self>) {
        let Some(client) = self.ado.client() else {
            return;
        };
        let id = self.item.id;
        let ado = self.ado.clone();
        self._task = Some(cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { runtime().block_on(client.get_work_item_full(id)) })
                .await;
            let _ = this.update(cx, |panel, cx| {
                match res {
                    Ok(full) => panel.item = full,
                    Err(e) => {
                        ado.record_error(&e);
                        panel.status = Some(e.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    fn post_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.comment_input.read(cx).value().trim().to_owned();
        if text.is_empty() {
            return;
        }
        let Some(client) = self.ado.client() else {
            self.status = Some("Not signed in to Azure DevOps.".into());
            cx.notify();
            return;
        };
        let project = self.item.project.clone();
        let id = self.item.id;
        let ado = self.ado.clone();
        self.status = Some("Posting comment...".into());
        self.comment_input
            .update(cx, |t, cx| t.set_value("", window, cx));

        self._task = Some(cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    runtime().block_on(client.post_work_item_comment(&project, id, &text))
                })
                .await;
            let _ = this.update(cx, |panel, cx| {
                match res {
                    Ok(comment) => {
                        panel.item.comments.push(comment);
                        panel.status = Some("Comment posted.".into());
                    }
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

    fn change_state(&mut self, cx: &mut Context<Self>) {
        let new_state = self.state_input.read(cx).value().trim().to_owned();
        if new_state.is_empty() {
            return;
        }
        let Some(client) = self.ado.client() else {
            self.status = Some("Not signed in to Azure DevOps.".into());
            cx.notify();
            return;
        };
        let id = self.item.id;
        let rev = self.item.rev;
        let ado = self.ado.clone();
        self.status = Some(format!("Updating state to {new_state}..."));
        self._task = Some(cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    runtime().block_on(client.update_work_item_state(id, rev, &new_state))
                })
                .await;
            let _ = this.update(cx, |panel, cx| {
                match res {
                    Ok(updated) => {
                        panel.item.state = updated.state;
                        panel.item.rev = updated.rev;
                        panel.status = Some("State updated.".into());
                    }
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

impl EventEmitter<WorkItemPanelEvent> for WorkItemPanel {}
impl EventEmitter<PanelEvent> for WorkItemPanel {}

impl BasePanel for WorkItemPanel {
    fn panel_name(&self) -> &'static str {
        "WorkItem"
    }

    fn closable(&self, _: &App) -> bool {
        true
    }
}

impl Panel for WorkItemPanel {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        format!("#{} {}", self.item.id, self.item.work_item_type)
    }
}

impl Focusable for WorkItemPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for WorkItemPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let wi = &self.item;
        let mut root = div()
            .id(SharedString::from(format!("work-item:{}", wi.id)))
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
                    "#{} [{}] {}",
                    wi.id, wi.work_item_type, wi.title
                ))))
                .child(primary_button(
                    "wi-detail-start",
                    "Start Work",
                    cx.listener(|this, _, _, cx| {
                        cx.emit(WorkItemPanelEvent::StartWork(this.item.clone()));
                    }),
                )),
        );

        root = root.child(SharedString::from(format!(
            "Project: {} | State: {} | Iteration: {} | Area: {}",
            wi.project, wi.state, wi.iteration_path, wi.area_path
        )));

        // Change state row
        root = root.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().w(px(160.)).child(Input::new(&self.state_input)))
                .child(button(
                    "wi-change-state",
                    "Update State",
                    cx.listener(|this, _, _, cx| this.change_state(cx)),
                )),
        );

        if let Some(status) = &self.status {
            root = root.child(
                accent_strip(ACCENT_BLUE, BG_INFO_TINT)
                    .child(SharedString::from(status.clone())),
            );
        }

        // Description
        root = root.child(
            card()
                .child(div().font_semibold().text_color(rgb(TEXT_BRIGHT)).child("Description"))
                .child(SharedString::from(if wi.description.trim().is_empty() {
                    "(no description)".into()
                } else {
                    wi.description.clone()
                })),
        );

        // Acceptance criteria
        root = root.child(
            card()
                .child(
                    div()
                        .font_semibold()
                        .text_color(rgb(TEXT_BRIGHT))
                        .child("Acceptance Criteria"),
                )
                .child(SharedString::from(
                    if wi.acceptance_criteria.trim().is_empty() {
                        "(no acceptance criteria)".into()
                    } else {
                        wi.acceptance_criteria.clone()
                    },
                )),
        );

        // Links
        if !wi.links.is_empty() {
            let mut links = card().child(
                div()
                    .font_semibold()
                    .text_color(rgb(TEXT_BRIGHT))
                    .child("Linked Items"),
            );
            for l in &wi.links {
                links = links.child(div().text_color(rgb(TEXT_MUTED)).child(SharedString::from(
                    format!("[{}] {}", l.kind, l.title.as_deref().unwrap_or(&l.target)),
                )));
            }
            root = root.child(links);
        }

        // Comments
        let mut comments = card().child(
            div()
                .font_semibold()
                .text_color(rgb(TEXT_BRIGHT))
                .child(SharedString::from(format!("Comments ({})", wi.comments.len()))),
        );
        for c in &wi.comments {
            comments = comments.child(SharedString::from(format!(
                "{} ({}): {}",
                c.author, c.created_date, c.text
            )));
        }
        comments = comments
            .child(
                div()
                    .h(px(64.))
                    .border_1()
                    .border_color(rgb(BORDER_CONTROL))
                    .rounded(px(4.))
                    .child(Textarea::new(&self.comment_input)),
            )
            .child(button(
                "wi-post-comment",
                "Post Progress Note",
                cx.listener(|this, _, window, cx| this.post_comment(window, cx)),
            ));

        root.child(comments)
    }
}
