//! Diff tab (T032): a changed file side by side or as unified hunks, and a conflicted file's two
//! sides with buttons to keep one of them.

use chimp_git::{ConflictVersions, Side};
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent};
use gpui_kit::{
    App, Context, EventEmitter, FocusHandle, Focusable, Hsla, InteractiveElement, IntoElement,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, TestSupportExt,
    Window, div, px, rgba, uniform_list,
};

use super::button;
use crate::diff::{Hunk, LineKind, Row, RowKind, side_by_side, unified};
use crate::repo::{GitOp, VcsRequest};

/// Unchanged lines shown around each change in unified mode.
const CONTEXT: usize = 3;

/// How the diff is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffMode {
    /// Old and new next to each other.
    SideBySide,
    /// Hunks with `+`/`-` lines.
    Unified,
    /// A conflicted file: the developer's side and the incoming side.
    Conflict,
}

/// What a diff tab compares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiffContent {
    /// `HEAD` against the working tree.
    Change {
        /// Last committed text (empty for a new file).
        old: String,
        /// Working-tree text (empty for a deleted file).
        new: String,
    },
    /// The versions of a conflicted file.
    Conflict(ConflictVersions),
}

/// One flattened line of the unified view.
enum UnifiedItem {
    Header(usize, SharedString),
    Line(LineKind, String),
}

/// A diff tab.
pub struct DiffView {
    path: String,
    mode: DiffMode,
    rows: Vec<Row>,
    hunks: Vec<Hunk>,
    focus: FocusHandle,
}

impl DiffView {
    /// A tab for repository-relative `path`.
    pub fn new(path: String, content: DiffContent, cx: &mut Context<Self>) -> Self {
        let mut view = Self {
            path,
            mode: DiffMode::SideBySide,
            rows: Vec::new(),
            hunks: Vec::new(),
            focus: cx.focus_handle(),
        };
        view.set_content(content, cx);
        view
    }

    /// Replaces what is compared (the file changed again).
    pub fn set_content(&mut self, content: DiffContent, cx: &mut Context<Self>) {
        match content {
            DiffContent::Change { old, new } => {
                self.rows = side_by_side(&old, &new);
                self.hunks = unified(&old, &new, CONTEXT);
                if self.mode == DiffMode::Conflict {
                    self.mode = DiffMode::SideBySide;
                }
            }
            DiffContent::Conflict(v) => {
                let (mine, incoming) = (v.mine.unwrap_or_default(), v.incoming.unwrap_or_default());
                self.rows = side_by_side(&mine, &incoming);
                self.hunks = unified(&mine, &incoming, CONTEXT);
                self.mode = DiffMode::Conflict;
            }
        }
        cx.notify();
    }

    /// Repository-relative path.
    #[must_use]
    pub fn path(&self) -> &str {
        &self.path
    }

    /// Current mode.
    #[must_use]
    pub fn mode(&self) -> DiffMode {
        self.mode
    }

    /// Whether this tab shows a conflict.
    #[must_use]
    pub fn is_conflict(&self) -> bool {
        self.mode == DiffMode::Conflict
    }

    /// Side-by-side rows.
    #[must_use]
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    /// Unified hunks.
    #[must_use]
    pub fn hunks(&self) -> &[Hunk] {
        &self.hunks
    }

    /// Switches between side-by-side and unified (not for conflicts).
    pub fn toggle_mode(&mut self, cx: &mut Context<Self>) {
        self.mode = match self.mode {
            DiffMode::SideBySide => DiffMode::Unified,
            DiffMode::Unified => DiffMode::SideBySide,
            DiffMode::Conflict => DiffMode::Conflict,
        };
        cx.notify();
    }

    fn unified_items(&self) -> Vec<UnifiedItem> {
        let mut items = Vec::new();
        for (ix, hunk) in self.hunks.iter().enumerate() {
            items.push(UnifiedItem::Header(ix, hunk.header.clone().into()));
            items.extend(
                hunk.lines
                    .iter()
                    .map(|l| UnifiedItem::Line(l.kind, l.text.clone())),
            );
        }
        items
    }
}

fn added() -> Hsla {
    rgba(0x2ea04333).into()
}

fn removed() -> Hsla {
    rgba(0xf8514933).into()
}

fn changed() -> Hsla {
    rgba(0x388bfd26).into()
}

fn cell(side: Option<&(u32, String)>, background: Option<Hsla>) -> impl IntoElement {
    let (number, text) = side.map_or((String::new(), String::new()), |(n, t)| {
        (n.to_string(), t.clone())
    });
    let mut cell = div()
        .flex_1()
        .min_w_0()
        .flex()
        .whitespace_nowrap()
        .overflow_hidden()
        .child(
            div()
                .w(px(44.))
                .flex_none()
                .pr_2()
                .text_right()
                .child(number),
        )
        .child(text);
    if let Some(bg) = background {
        cell = cell.bg(bg);
    }
    cell
}

impl EventEmitter<VcsRequest> for DiffView {}
impl EventEmitter<PanelEvent> for DiffView {}

impl BasePanel for DiffView {
    fn panel_name(&self) -> &'static str {
        "Diff"
    }
}

impl Panel for DiffView {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let name = self
            .path
            .rsplit('/')
            .next()
            .unwrap_or(&self.path)
            .to_owned();
        if self.is_conflict() {
            format!("{name} (conflict)")
        } else {
            format!("{name} (diff)")
        }
    }
}

impl Focusable for DiffView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for DiffView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut toolbar = div().flex().gap_2().items_center().h(px(24.));
        if self.is_conflict() {
            let path = self.path.clone();
            let other = self.path.clone();
            toolbar = toolbar
                .child("Left: your changes · Right: incoming")
                .child(button(
                    "accept-mine",
                    "Accept Yours",
                    cx.listener(move |_, _, _, cx| {
                        cx.emit(VcsRequest::Run(GitOp::Resolve(path.clone(), Side::Mine)));
                    }),
                ))
                .child(button(
                    "accept-incoming",
                    "Accept Theirs",
                    cx.listener(move |_, _, _, cx| {
                        cx.emit(VcsRequest::Run(GitOp::Resolve(
                            other.clone(),
                            Side::Incoming,
                        )));
                    }),
                ));
        } else {
            let label = match self.mode {
                DiffMode::SideBySide => "Unified",
                _ => "Side by Side",
            };
            toolbar = toolbar.child(button(
                "diff-mode",
                label,
                cx.listener(|this, _, _, cx| this.toggle_mode(cx)),
            ));
        }
        let body = if self.mode == DiffMode::Unified {
            let items = self.unified_items();
            uniform_list(
                "diff-lines",
                items.len(),
                cx.processor(move |this, range: std::ops::Range<usize>, _, _| {
                    let items = this.unified_items();
                    range
                        .filter_map(|ix| items.get(ix))
                        .map(|item| match item {
                            UnifiedItem::Header(ix, header) => div()
                                .id(SharedString::from(format!("hunk:{ix}")))
                                .aria_label(header.clone())
                                .test_support()
                                .px_2()
                                .bg(changed())
                                .child(header.clone())
                                .into_any_element(),
                            UnifiedItem::Line(kind, text) => {
                                let (sign, bg) = match kind {
                                    LineKind::Same => (' ', None),
                                    LineKind::Added => ('+', Some(added())),
                                    LineKind::Removed => ('-', Some(removed())),
                                };
                                let mut line = div()
                                    .px_2()
                                    .whitespace_nowrap()
                                    .child(format!("{sign} {text}"));
                                if let Some(bg) = bg {
                                    line = line.bg(bg);
                                }
                                line.into_any_element()
                            }
                        })
                        .collect()
                }),
            )
            .flex_1()
        } else {
            uniform_list(
                "diff-rows",
                self.rows.len(),
                cx.processor(|this, range: std::ops::Range<usize>, _, _| {
                    range
                        .filter_map(|ix| this.rows.get(ix))
                        .map(|row| {
                            let (left, right) = match row.kind {
                                RowKind::Same => (None, None),
                                RowKind::Changed => (Some(changed()), Some(changed())),
                                RowKind::Added => (None, Some(added())),
                                RowKind::Removed => (Some(removed()), None),
                            };
                            div()
                                .flex()
                                .gap_2()
                                .child(cell(row.left.as_ref(), left))
                                .child(cell(row.right.as_ref(), right))
                                .into_any_element()
                        })
                        .collect()
                }),
            )
            .flex_1()
        };
        div()
            .id("diff-view")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .text_xs()
            .child(toolbar)
            .child(body)
    }
}
