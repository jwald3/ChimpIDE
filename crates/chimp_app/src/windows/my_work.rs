//! "My Work" tool window (FR-017, Story 2):
//! assigned Azure DevOps work items grouped by state, filterable, open by ID, and "Start Work".

use std::collections::BTreeMap;

use chimp_ado::models::{ConnectionStatus, WorkItem};
use chimp_ado::work_items::WorkItemFilter;
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent};
use gpui_kit::base::StyledExt;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Task,
    Window, div, px, rgb,
};

use super::{accent_strip, button};
use crate::ado_state::SharedAdo;
use crate::runtime::runtime;
use crate::theme::{
    ACCENT_BLUE, ACCENT_RED, ACCENT_YELLOW, BG_CHROME, BG_ERROR_TINT, BG_INFO_TINT, BG_WARN_TINT,
    TEXT_PRIMARY,
};

/// Events emitted by [`MyWorkPanel`].
pub enum MyWorkEvent {
    /// Open a work item in a detail tab.
    OpenWorkItem(WorkItem),
    /// Start work on a work item (state -> active, create branch, pin to AI context).
    StartWork(WorkItem),
    /// Open Settings -> Azure DevOps.
    OpenSettings,
}

/// Docked "My Work" panel.
pub struct MyWorkPanel {
    ado: SharedAdo,
    filter_input: Entity<InputState>,
    open_id_input: Entity<InputState>,
    loading: bool,
    status: Option<String>,
    _task: Option<Task<()>>,
    focus: FocusHandle,
}

impl MyWorkPanel {
    /// Creates the panel and triggers an initial refresh if connected.
    pub fn new(ado: SharedAdo, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Filter by title, type, state..."));
        let open_id_input = cx.new(|cx| InputState::new(window, cx).placeholder("Open ID #"));
        let mut panel = Self {
            ado,
            filter_input,
            open_id_input,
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

    /// Queries Azure DevOps for assigned work items.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let ado = self.ado.clone();
        self.loading = true;
        self.status = Some("Loading assigned work items...".into());
        self._task = Some(cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    runtime().block_on(ado.refresh_work_items(WorkItemFilter::default()))
                })
                .await;
            let _ = this.update(cx, |panel, cx| {
                panel.loading = false;
                match res {
                    Ok(items) => {
                        panel.status = Some(format!("{} assigned work item(s)", items.len()));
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

    fn open_by_id(&mut self, cx: &mut Context<Self>) {
        let raw = self.open_id_input.read(cx).value().trim().to_owned();
        let Ok(id) = raw.trim_start_matches('#').parse::<u64>() else {
            self.status = Some("Enter a numeric work item ID.".into());
            cx.notify();
            return;
        };
        let Some(client) = self.ado.client() else {
            self.status = Some("Sign in to Azure DevOps in Settings first.".into());
            cx.notify();
            return;
        };
        let ado = self.ado.clone();
        self.loading = true;
        self.status = Some(format!("Fetching work item #{id}..."));
        self._task = Some(cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { runtime().block_on(client.get_work_item_full(id)) })
                .await;
            let _ = this.update(cx, |panel, cx| {
                panel.loading = false;
                match res {
                    Ok(wi) => {
                        panel.status = None;
                        cx.emit(MyWorkEvent::OpenWorkItem(wi));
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

impl EventEmitter<MyWorkEvent> for MyWorkPanel {}
impl EventEmitter<PanelEvent> for MyWorkPanel {}

impl BasePanel for MyWorkPanel {
    fn panel_name(&self) -> &'static str {
        "MyWork"
    }

    fn closable(&self, _: &App) -> bool {
        false
    }
}

impl Panel for MyWorkPanel {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        "My Work"
    }
}

impl Focusable for MyWorkPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for MyWorkPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let conn = self.ado.connection();
        let items = self.ado.work_items();
        let needle = self.filter_input.read(cx).value().trim().to_lowercase();

        let mut root = div()
            .id("my-work-panel")
            .track_focus(&self.focus)
            .size_full()
            .bg(rgb(BG_CHROME))
            .text_color(rgb(TEXT_PRIMARY))
            .flex()
            .flex_col()
            .gap(px(6.))
            .p(px(10.))
            .text_xs();

        // Connection status banner
        match conn.as_ref().map(|c| c.status) {
            None => {
                root = root.child(
                    accent_strip(ACCENT_BLUE, BG_INFO_TINT).child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child("Azure DevOps not connected")
                            .child(button(
                                "mywork-connect",
                                "Connect...",
                                cx.listener(|_, _, _, cx| cx.emit(MyWorkEvent::OpenSettings)),
                            )),
                    ),
                );
            }
            Some(ConnectionStatus::Expired) => {
                root = root.child(
                    accent_strip(ACCENT_RED, BG_ERROR_TINT).child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child("Azure DevOps session expired — sign in again")
                            .child(button(
                                "mywork-reauth",
                                "Sign In",
                                cx.listener(|_, _, _, cx| cx.emit(MyWorkEvent::OpenSettings)),
                            )),
                    ),
                );
            }
            Some(ConnectionStatus::Offline) => {
                root = root.child(
                    accent_strip(ACCENT_YELLOW, BG_WARN_TINT)
                        .child("Azure DevOps offline — local IDE features continue normally"),
                );
            }
            Some(ConnectionStatus::Connected) => {}
        }

        // Controls
        root = root.child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(div().flex_1().child(Input::new(&self.filter_input)))
                .child(button(
                    "mywork-refresh",
                    if self.loading { "..." } else { "Refresh" },
                    cx.listener(|this, _, _, cx| this.refresh(cx)),
                )),
        );
        root = root.child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(div().w(px(120.)).child(Input::new(&self.open_id_input)))
                .child(button(
                    "mywork-open-id",
                    "Open #ID",
                    cx.listener(|this, _, _, cx| this.open_by_id(cx)),
                )),
        );

        if let Some(status) = &self.status {
            root = root.child(div().child(SharedString::from(status.clone())));
        }

        // Grouped by state
        let mut grouped: BTreeMap<String, Vec<WorkItem>> = BTreeMap::new();
        for item in items {
            if !needle.is_empty() {
                let hay = format!(
                    "#{} {} {} {} {}",
                    item.id, item.work_item_type, item.title, item.state, item.iteration_path
                )
                .to_lowercase();
                if !hay.contains(&needle) {
                    continue;
                }
            }
            grouped.entry(item.state.clone()).or_default().push(item);
        }

        let mut list = div()
            .id("mywork-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_1();

        for (state, group) in grouped {
            list = list.child(
                div()
                    .pt_1()
                    .font_bold()
                    .child(SharedString::from(format!("{state} ({})", group.len()))),
            );
            for wi in group {
                let open_wi = wi.clone();
                let start_wi = wi.clone();
                let label = format!("#{} [{}] {}", wi.id, wi.work_item_type, wi.title);
                list = list.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_1()
                        .child(button(
                            format!("wi-open:{}", wi.id),
                            label,
                            cx.listener(move |_, _, _, cx| {
                                cx.emit(MyWorkEvent::OpenWorkItem(open_wi.clone()));
                            }),
                        ))
                        .child(button(
                            format!("wi-start:{}", wi.id),
                            "Start Work",
                            cx.listener(move |_, _, _, cx| {
                                cx.emit(MyWorkEvent::StartWork(start_wi.clone()));
                            }),
                        )),
                );
            }
        }

        root.child(list)
    }
}
