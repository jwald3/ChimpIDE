//! JetBrains-style empty editor backdrop (shown when no editor tab is open on startup):
//! centered dark `#1E1F22` canvas with familiar JetBrains keyboard shortcut hints and quick actions.

use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt;
use gpui_kit::component::Icon;
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent};
use gpui_kit::{
    App, Context, EventEmitter, FocusHandle, Focusable, InteractiveElement, IntoElement,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Window, div, px, rgb,
};

use crate::theme::{
    ACCENT_AI, ACCENT_BLUE, BG_CHROME, BG_CONTROL, BG_EDITOR, BORDER_CONTROL, BORDER_SUBTLE,
    TEXT_BRIGHT, TEXT_MUTED, TEXT_PRIMARY, TEXT_SUBTLE,
};

/// Quick action triggered from the welcome view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WelcomeAction {
    /// Open Search Everywhere.
    SearchEverywhere,
    /// Focus AI Assistant.
    OpenAi,
    /// Open My Work (Azure DevOps).
    OpenMyWork,
    /// Open Settings.
    OpenSettings,
}

/// Center welcome view styled like JetBrains IDEs' empty editor area.
pub struct WelcomePanel {
    project_name: String,
    focus: FocusHandle,
}

impl WelcomePanel {
    /// Creates a welcome panel for `project_name`.
    pub fn new(project_name: String, cx: &mut Context<Self>) -> Self {
        Self {
            project_name,
            focus: cx.focus_handle(),
        }
    }
}

impl EventEmitter<WelcomeAction> for WelcomePanel {}
impl EventEmitter<PanelEvent> for WelcomePanel {}

impl BasePanel for WelcomePanel {
    fn panel_name(&self) -> &'static str {
        "Welcome"
    }

    fn closable(&self, _: &App) -> bool {
        true
    }
}

impl Panel for WelcomePanel {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        "Welcome"
    }
}

impl Focusable for WelcomePanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for WelcomePanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shortcuts = [
            ("Search Everywhere", "Double Shift"),
            ("Go to File", "Ctrl+Shift+N"),
            ("Find in Files", "Ctrl+Shift+F"),
            ("Recent Files", "Ctrl+E"),
            ("AI Assistant", "Alt+A"),
            ("My Work (Azure DevOps)", "Alt+M"),
            ("Pull Requests", "Alt+P"),
            ("Commit", "Ctrl+K"),
            ("Build Project", "Ctrl+F9"),
            ("Run Tests", "Ctrl+Shift+F10"),
        ];

        let mut grid = div().flex().flex_col().gap(px(8.)).w(px(360.));
        for (label, keys) in shortcuts {
            grid = grid.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_sm()
                            .text_color(rgb(TEXT_MUTED))
                            .child(label),
                    )
                    .child(
                        div()
                            .px(px(7.))
                            .py(px(2.))
                            .rounded(px(4.))
                            .bg(rgb(BG_CHROME))
                            .border_1()
                            .border_color(rgb(BORDER_SUBTLE))
                            .text_xs()
                            .text_color(rgb(TEXT_PRIMARY))
                            .child(keys),
                    ),
            );
        }

        let quick_pill = |id: &'static str,
                          icon: IconName,
                          color: u32,
                          label: &'static str,
                          action: WelcomeAction| {
            div()
                .id(id)
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(action)))
                .px(px(12.))
                .py(px(6.))
                .rounded(px(5.))
                .bg(rgb(BG_CHROME))
                .border_1()
                .border_color(rgb(BORDER_CONTROL))
                .hover(|s| s.bg(rgb(BG_CONTROL)))
                .cursor_pointer()
                .flex()
                .items_center()
                .gap(px(6.))
                .text_xs()
                .text_color(rgb(TEXT_BRIGHT))
                .child(Icon::new(icon).size(px(14.)).text_color(rgb(color)))
                .child(label)
        };

        div()
            .id("welcome-panel")
            .track_focus(&self.focus)
            .size_full()
            .bg(rgb(BG_EDITOR))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(20.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .w(px(44.))
                            .h(px(44.))
                            .rounded(px(10.))
                            .bg(rgb(ACCENT_BLUE))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(rgb(0xFF_FF_FF))
                            .font_bold()
                            .child("CH"),
                    )
                    .child(
                        div()
                            .text_base()
                            .font_bold()
                            .text_color(rgb(TEXT_BRIGHT))
                            .child(SharedString::from(format!("{} — ChimpIDE", self.project_name))),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT_SUBTLE))
                            .child("Open any file from the Project tree or use a shortcut below"),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(quick_pill(
                        "welcome-search",
                        IconName::Search,
                        ACCENT_BLUE,
                        "Search Everywhere",
                        WelcomeAction::SearchEverywhere,
                    ))
                    .child(quick_pill(
                        "welcome-ai",
                        IconName::Sparkles,
                        ACCENT_AI,
                        "AI Assistant",
                        WelcomeAction::OpenAi,
                    ))
                    .child(quick_pill(
                        "welcome-work",
                        IconName::ListTodo,
                        ACCENT_BLUE,
                        "My Work",
                        WelcomeAction::OpenMyWork,
                    ))
                    .child(quick_pill(
                        "welcome-settings",
                        IconName::Settings,
                        TEXT_MUTED,
                        "Settings",
                        WelcomeAction::OpenSettings,
                    )),
            )
            .child(grid)
    }
}
