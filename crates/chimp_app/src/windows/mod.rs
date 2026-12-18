//! Tool windows, dock panels, and JetBrains-styled UI primitives.

pub mod ai_panel;
pub mod commit;
pub mod create_pr;
pub mod diff_view;
pub mod feedback;
pub mod git;
pub mod my_work;
pub mod pipeline;
pub mod pr_review;
pub mod project;
pub mod pull_requests;
pub mod run;
pub mod run_review;
pub mod search_everywhere;
pub mod settings;
pub mod terminal;
pub mod usages;
pub mod welcome;
pub mod work_item;

use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::{
    App, ClickEvent, Div, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, TestSupportExt, Window, div, px, rgb,
};

use crate::theme::{
    ACCENT_BLUE, ACCENT_BLUE_HOVER, ACCENT_RED, ACCENT_RED_BG, BG_CONTROL, BG_HOVER,
    BG_SELECTION, BORDER_CONTROL, BORDER_SUBTLE, TEXT_BRIGHT, TEXT_MUTED, TEXT_PRIMARY,
};

/// Standard JetBrains secondary button with hover state and accessibility/test id.
pub(crate) fn button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let label = label.into();
    div()
        .id(id.into())
        .aria_label(label.clone())
        .on_click(on_click)
        .test_support()
        .px(px(9.))
        .py(px(3.))
        .rounded(px(4.))
        .bg(rgb(BG_CONTROL))
        .border_1()
        .border_color(rgb(BORDER_CONTROL))
        .text_color(rgb(TEXT_BRIGHT))
        .hover(|s| s.bg(rgb(BG_HOVER)))
        .cursor_pointer()
        .flex()
        .items_center()
        .gap_1()
        .child(label)
}

/// JetBrains primary blue action button (Run Agent, Apply, Create PR, Commit).
pub(crate) fn primary_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let label = label.into();
    div()
        .id(id.into())
        .aria_label(label.clone())
        .on_click(on_click)
        .test_support()
        .px(px(10.))
        .py(px(4.))
        .rounded(px(4.))
        .bg(rgb(ACCENT_BLUE))
        .text_color(rgb(0xFF_FF_FF))
        .hover(|s| s.bg(rgb(ACCENT_BLUE_HOVER)))
        .cursor_pointer()
        .flex()
        .items_center()
        .gap_1()
        .child(label)
}

/// JetBrains danger/stop red button (Stop Run, Reject, Deny).
pub(crate) fn danger_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let label = label.into();
    div()
        .id(id.into())
        .aria_label(label.clone())
        .on_click(on_click)
        .test_support()
        .px(px(10.))
        .py(px(4.))
        .rounded(px(4.))
        .bg(rgb(ACCENT_RED_BG))
        .text_color(rgb(0xFF_FF_FF))
        .hover(|s| s.bg(rgb(ACCENT_RED)))
        .cursor_pointer()
        .flex()
        .items_center()
        .gap_1()
        .child(label)
}

/// Subtle ghost button (toolbar actions, tab pills, chip remove).
pub(crate) fn ghost_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let label = label.into();
    div()
        .id(id.into())
        .aria_label(label.clone())
        .on_click(on_click)
        .test_support()
        .px(px(7.))
        .py(px(3.))
        .rounded(px(4.))
        .text_color(rgb(TEXT_PRIMARY))
        .hover(|s| s.bg(rgb(BG_CONTROL)).text_color(rgb(TEXT_BRIGHT)))
        .cursor_pointer()
        .flex()
        .items_center()
        .gap_1()
        .child(label)
}

/// Compact icon button for the JetBrains main header toolbar.
pub(crate) fn toolbar_icon_button(
    id: impl Into<SharedString>,
    aria: impl Into<SharedString>,
    icon: IconName,
    color: u32,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id.into())
        .aria_label(aria.into())
        .on_click(on_click)
        .test_support()
        .w(px(28.))
        .h(px(28.))
        .rounded(px(5.))
        .flex()
        .items_center()
        .justify_center()
        .hover(|s| s.bg(rgb(BG_CONTROL)))
        .cursor_pointer()
        .child(Icon::new(icon).size(px(15.)).text_color(rgb(color)))
}

/// Vertical JetBrains New UI tool-window stripe rail icon button (`32×32`, rounded `6px`).
pub(crate) fn rail_button(
    id: impl Into<SharedString>,
    aria: impl Into<SharedString>,
    icon: IconName,
    active: bool,
    accent: u32,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let icon_color = if active { accent } else { TEXT_MUTED };
    let mut el = div()
        .id(id.into())
        .aria_label(aria.into())
        .on_click(on_click)
        .test_support()
        .w(px(30.))
        .h(px(30.))
        .rounded(px(6.))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .child(Icon::new(icon).size(px(16.)).text_color(rgb(icon_color)));
    if active {
        el = el.bg(rgb(BG_SELECTION));
    } else {
        el = el.hover(|s| s.bg(rgb(BG_CONTROL)));
    }
    el
}

/// Clean flat JetBrains section separated by a crisp 1px bottom hairline (no nested card box).
pub(crate) fn card() -> Div {
    div()
        .py(px(8.))
        .border_b_1()
        .border_color(rgb(BORDER_SUBTLE))
        .flex()
        .flex_col()
        .gap(px(6.))
}

/// Subtle flat callout strip with a 3px colored left accent bar (alerts, approvals, env notices).
pub(crate) fn accent_strip(stripe_hex: u32, tint_hex: u32) -> Div {
    div()
        .pl(px(10.))
        .pr(px(8.))
        .py(px(6.))
        .bg(rgb(tint_hex))
        .border_l(px(3.))
        .border_color(rgb(stripe_hex))
        .flex()
        .flex_col()
        .gap(px(4.))
}

/// Quick-action button with a subtle 3px left environment color stripe (dev/test/staging/prod).
pub(crate) fn env_action_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    stripe_hex: u32,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let label = label.into();
    div()
        .id(id.into())
        .aria_label(label.clone())
        .on_click(on_click)
        .test_support()
        .pl(px(7.))
        .pr(px(8.))
        .py(px(3.))
        .rounded(px(3.))
        .bg(rgb(BG_CONTROL))
        .border_l(px(3.))
        .border_color(rgb(stripe_hex))
        .text_color(rgb(TEXT_BRIGHT))
        .hover(|s| s.bg(rgb(BG_HOVER)))
        .cursor_pointer()
        .flex()
        .items_center()
        .gap_1()
        .child(label)
}

/// Compact pill badge (branch tag, counts, status).
pub(crate) fn badge(text: impl Into<SharedString>, bg_hex: u32, fg_hex: u32) -> Div {
    div()
        .px(px(6.))
        .py(px(1.))
        .rounded(px(4.))
        .bg(rgb(bg_hex))
        .text_color(rgb(fg_hex))
        .text_xs()
        .child(text.into())
}
