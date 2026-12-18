//! Find Usages & Rename Symbol tool window (FR-003, Story 6).

use std::path::PathBuf;

use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent};
use gpui_kit::base::StyledExt;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Window,
    div, px, rgb,
};

use super::button;
use crate::theme::{BG_CHROME, TEXT_PRIMARY};

/// One usage location returned by LSP `textDocument/references`.
#[derive(Debug, Clone)]
pub struct UsageLocation {
    /// Absolute file path.
    pub path: PathBuf,
    /// Display path relative to root.
    pub display_path: String,
    /// 1-based line.
    pub line: u32,
    /// 1-based column.
    pub column: u32,
    /// Source line preview.
    pub preview: String,
}

/// Events emitted by [`UsagesPanel`].
pub enum UsagesPanelEvent {
    /// Jump to a usage location.
    OpenLocation(PathBuf, u32, u32),
    /// Execute LSP rename with `new_name`.
    PerformRename(String),
}

/// Bottom tool window displaying Find Usages results and Rename prompt.
pub struct UsagesPanel {
    heading: String,
    usages: Vec<UsageLocation>,
    rename_active: bool,
    rename_input: Entity<InputState>,
    status: Option<String>,
    focus: FocusHandle,
}

impl UsagesPanel {
    /// Creates an empty Find Usages panel.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let rename_input = cx.new(|cx| InputState::new(window, cx).placeholder("New symbol name"));
        Self {
            heading: "Find Usages".into(),
            usages: Vec::new(),
            rename_active: false,
            rename_input,
            status: None,
            focus: cx.focus_handle(),
        }
    }

    /// Populates the panel with usage results.
    pub fn set_usages(&mut self, heading: String, usages: Vec<UsageLocation>, cx: &mut Context<Self>) {
        self.heading = heading;
        self.usages = usages;
        self.rename_active = false;
        self.status = None;
        cx.notify();
    }

    /// Shows the Rename Symbol input box.
    pub fn open_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.rename_active = true;
        self.status = Some("Enter new symbol name and click Apply Rename.".into());
        let h = self.rename_input.focus_handle(cx);
        window.focus(&h, cx);
        cx.notify();
    }

    /// Shows a status message.
    pub fn set_status(&mut self, msg: impl Into<String>, cx: &mut Context<Self>) {
        self.status = Some(msg.into());
        cx.notify();
    }
}

impl EventEmitter<UsagesPanelEvent> for UsagesPanel {}
impl EventEmitter<PanelEvent> for UsagesPanel {}

impl BasePanel for UsagesPanel {
    fn panel_name(&self) -> &'static str {
        "Usages"
    }

    fn closable(&self, _: &App) -> bool {
        false
    }
}

impl Panel for UsagesPanel {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        "Usages"
    }
}

impl Focusable for UsagesPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for UsagesPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut root = div()
            .id("usages-panel")
            .track_focus(&self.focus)
            .size_full()
            .bg(rgb(BG_CHROME))
            .text_color(rgb(TEXT_PRIMARY))
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .text_xs();

        root = root.child(div().font_bold().child(SharedString::from(format!(
            "{} ({})",
            self.heading,
            self.usages.len()
        ))));

        if self.rename_active {
            root = root.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().w(px(220.)).child(Input::new(&self.rename_input)))
                    .child(button(
                        "rename-apply",
                        "Apply Rename",
                        cx.listener(|this, _, _, cx| {
                            let new_name = this.rename_input.read(cx).value().trim().to_owned();
                            if !new_name.is_empty() {
                                this.rename_active = false;
                                cx.emit(UsagesPanelEvent::PerformRename(new_name));
                            }
                        }),
                    )),
            );
        }

        if let Some(status) = &self.status {
            root = root.child(div().child(SharedString::from(status.clone())));
        }

        let mut list = div()
            .id("usages-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col();

        for (i, u) in self.usages.iter().enumerate() {
            let path = u.path.clone();
            let line = u.line;
            let col = u.column;
            list = list.child(button(
                format!("usage:{i}"),
                format!("{}:{}:{}  {}", u.display_path, u.line, u.column, u.preview.trim()),
                cx.listener(move |_, _, _, cx| {
                    cx.emit(UsagesPanelEvent::OpenLocation(path.clone(), line, col));
                }),
            ));
        }

        root.child(list)
    }
}
