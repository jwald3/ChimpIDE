//! Search Everywhere & Search in Files (FR-002, Story 6):
//! single entry point covering Files, Symbols, Actions, Work Items, PRs, Recent Files, and
//! Full-Text Search in Files.

use std::path::PathBuf;
use std::sync::Arc;

use chimp_ado::models::{PullRequest, WorkItem};
use chimp_core::search::{FileIndex, TextMatch, fuzzy_rank, search_text};
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement,
    IntoElement, ParentElement, Render, StatefulInteractiveElement, Styled, Task,
    TestSupportExt, Window, div, rgb,
};

use super::button;
use crate::ado_state::SharedAdo;
use crate::keymap::ACTIONS;
use crate::language_servers::LanguageServers;
use crate::theme::{BG_EDITOR, TEXT_PRIMARY};

/// Active tab inside Search Everywhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchTab {
    /// Files, Actions, Work Items, PRs together.
    All,
    /// Project files (Ctrl+Shift+N).
    Files,
    /// Workspace symbols via LSP (Ctrl+Alt+Shift+N).
    Symbols,
    /// IDE actions (Ctrl+Shift+A).
    Actions,
    /// Azure DevOps work items.
    WorkItems,
    /// Azure DevOps pull requests.
    PullRequests,
    /// Full-text search across files (Ctrl+Shift+F).
    InFiles,
    /// Recently opened files (Ctrl+E).
    Recent,
}

/// One symbol hit from LSP `workspace/symbol`.
#[derive(Debug, Clone)]
pub struct SymbolHit {
    /// Symbol name.
    pub name: String,
    /// File path.
    pub path: PathBuf,
    /// 1-based line number.
    pub line: u32,
}

/// Selection events emitted by [`SearchEverywherePanel`] to [`crate::workspace::Workspace`].
pub enum SearchEverywhereEvent {
    /// Open a file (optionally at a 1-based line).
    OpenFile(PathBuf, Option<u32>),
    /// Run a contract action id (e.g. `"window.ai"`).
    RunAction(String),
    /// Open a work item detail tab.
    OpenWorkItem(WorkItem),
    /// Open a pull request review tab.
    OpenPullRequest(PullRequest),
}

/// Search Everywhere / Search in Files center tab.
pub struct SearchEverywherePanel {
    root: PathBuf,
    tab: SearchTab,
    query_input: Entity<InputState>,
    index: FileIndex,
    ado: SharedAdo,
    servers: Option<Arc<LanguageServers>>,
    recent_files: Vec<PathBuf>,
    text_matches: Vec<TextMatch>,
    symbol_hits: Vec<SymbolHit>,
    _search_task: Option<Task<()>>,
    focus: FocusHandle,
}

impl SearchEverywherePanel {
    /// Creates the search panel focused on `tab`.
    pub fn new(
        root: PathBuf,
        tab: SearchTab,
        ado: SharedAdo,
        servers: Option<Arc<LanguageServers>>,
        recent_files: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let query_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Search files, symbols, actions, work items, PRs...")
        });
        cx.subscribe_in(&query_input, window, |this, _, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::Change) {
                this.on_query_changed(cx);
            }
        })
        .detach();
        let index = FileIndex::build(&root);
        let focus = query_input.focus_handle(cx);
        window.focus(&focus, cx);
        Self {
            root,
            tab,
            query_input,
            index,
            ado,
            servers,
            recent_files,
            text_matches: Vec::new(),
            symbol_hits: Vec::new(),
            _search_task: None,
            focus: cx.focus_handle(),
        }
    }

    /// Switches tab and focuses the query box.
    pub fn set_tab(&mut self, tab: SearchTab, window: &mut Window, cx: &mut Context<Self>) {
        self.tab = tab;
        let h = self.query_input.focus_handle(cx);
        window.focus(&h, cx);
        self.on_query_changed(cx);
        cx.notify();
    }

    /// Updates recent files list.
    pub fn set_recent_files(&mut self, recent: Vec<PathBuf>, cx: &mut Context<Self>) {
        self.recent_files = recent;
        cx.notify();
    }

    fn on_query_changed(&mut self, cx: &mut Context<Self>) {
        let query = self.query_input.read(cx).value().trim().to_owned();
        if self.tab == SearchTab::InFiles {
            if query.len() < 2 {
                self.text_matches.clear();
                cx.notify();
                return;
            }
            let root = self.root.clone();
            self._search_task = Some(cx.spawn(async move |this, cx| {
                let matches = cx
                    .background_executor()
                    .spawn(async move {
                        search_text(&root, &query, false, None, 150, |_| false).unwrap_or_default()
                    })
                    .await;
                let _ = this.update(cx, |panel, cx| {
                    panel.text_matches = matches;
                    cx.notify();
                });
            }));
        } else if matches!(self.tab, SearchTab::Symbols | SearchTab::All) && query.len() >= 2 {
            if let Some(servers) = self.servers.clone() {
                self._search_task = Some(cx.spawn(async move |this, cx| {
                    let hits = cx
                        .background_executor()
                        .spawn(async move {
                            let mut out = Vec::new();
                            for client in servers.active_clients() {
                                if let Ok(syms) = client.workspace_symbols(&query) {
                                    for s in syms.into_iter().take(40) {
                                        if let Some(path) = chimp_lsp::uri_to_path(&s.location.uri)
                                        {
                                            out.push(SymbolHit {
                                                name: s.name,
                                                path,
                                                line: s.location.range.start.line + 1,
                                            });
                                        }
                                    }
                                }
                            }
                            out
                        })
                        .await;
                    let _ = this.update(cx, |panel, cx| {
                        panel.symbol_hits = hits;
                        cx.notify();
                    });
                }));
            }
        }
        cx.notify();
    }
}

impl EventEmitter<SearchEverywhereEvent> for SearchEverywherePanel {}
impl EventEmitter<PanelEvent> for SearchEverywherePanel {}

impl BasePanel for SearchEverywherePanel {
    fn panel_name(&self) -> &'static str {
        "SearchEverywhere"
    }

    fn closable(&self, _: &App) -> bool {
        true
    }
}

impl Panel for SearchEverywherePanel {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        "Search Everywhere"
    }
}

impl Focusable for SearchEverywherePanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.query_input.focus_handle(cx)
    }
}

impl Render for SearchEverywherePanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.query_input.read(cx).value().trim().to_owned();
        let tabs = [
            (SearchTab::All, "All"),
            (SearchTab::Files, "Files"),
            (SearchTab::Symbols, "Symbols"),
            (SearchTab::Actions, "Actions"),
            (SearchTab::WorkItems, "Work Items"),
            (SearchTab::PullRequests, "PRs"),
            (SearchTab::InFiles, "In Files"),
            (SearchTab::Recent, "Recent"),
        ];

        let mut tab_bar = div().flex().items_center().gap_1();
        for (tab, label) in tabs {
            let active = self.tab == tab;
            let btn = button(
                format!("search-tab:{label}"),
                label,
                cx.listener(move |this, _, window, cx| this.set_tab(tab, window, cx)),
            );
            tab_bar = tab_bar.child(if active {
                div().bg(rgb(0x2d3a54)).child(btn)
            } else {
                div().child(btn)
            });
        }

        let mut results = div()
            .id("search-results")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_1();

        // Files
        if matches!(self.tab, SearchTab::All | SearchTab::Files) {
            let limit = if self.tab == SearchTab::All { 15 } else { 60 };
            for m in self.index.search_files(&query, limit) {
                let full = self.root.join(&m.item);
                results = results.child(button(
                    format!("res-file:{}", m.item),
                    format!("[File] {}", m.item),
                    cx.listener(move |_, _, _, cx| {
                        cx.emit(SearchEverywhereEvent::OpenFile(full.clone(), None));
                    }),
                ));
            }
        }

        // Symbols
        if matches!(self.tab, SearchTab::All | SearchTab::Symbols) {
            for hit in &self.symbol_hits {
                let path = hit.path.clone();
                let line = hit.line;
                let rel = path
                    .strip_prefix(&self.root)
                    .unwrap_or(&path)
                    .display()
                    .to_string();
                results = results.child(button(
                    format!("res-sym:{}:{rel}:{line}", hit.name),
                    format!("[Symbol] {} ({rel}:{line})", hit.name),
                    cx.listener(move |_, _, _, cx| {
                        cx.emit(SearchEverywhereEvent::OpenFile(path.clone(), Some(line)));
                    }),
                ));
            }
        }

        // Actions
        if matches!(self.tab, SearchTab::All | SearchTab::Actions) {
            let limit = if self.tab == SearchTab::All { 10 } else { 50 };
            for m in fuzzy_rank(ACTIONS, &query, |a| a.title, limit) {
                let id = m.item.id.to_owned();
                results = results.child(button(
                    format!("res-act:{id}"),
                    format!("[Action] {} ({})", m.item.title, m.item.default_keys.join(" / ")),
                    cx.listener(move |_, _, _, cx| {
                        cx.emit(SearchEverywhereEvent::RunAction(id.clone()));
                    }),
                ));
            }
        }

        // Work Items
        if matches!(self.tab, SearchTab::All | SearchTab::WorkItems) {
            let items = self.ado.work_items();
            let labels: Vec<(String, WorkItem)> = items
                .into_iter()
                .map(|w| (format!("#{} [{}] {}", w.id, w.work_item_type, w.title), w))
                .collect();
            for m in fuzzy_rank(&labels, &query, |(l, _)| l.as_str(), 20) {
                let wi = m.item.1.clone();
                results = results.child(button(
                    format!("res-wi:{}", wi.id),
                    format!("[Work Item] {}", m.item.0),
                    cx.listener(move |_, _, _, cx| {
                        cx.emit(SearchEverywhereEvent::OpenWorkItem(wi.clone()));
                    }),
                ));
            }
        }

        // Pull Requests
        if matches!(self.tab, SearchTab::All | SearchTab::PullRequests) {
            let mut prs = self.ado.my_prs();
            prs.extend(self.ado.review_prs());
            let labels: Vec<(String, PullRequest)> = prs
                .into_iter()
                .map(|p| (format!("!{} {} ({})", p.id, p.title, p.source_branch), p))
                .collect();
            for m in fuzzy_rank(&labels, &query, |(l, _)| l.as_str(), 20) {
                let pr = m.item.1.clone();
                results = results.child(button(
                    format!("res-pr:{}", pr.id),
                    format!("[PR] {}", m.item.0),
                    cx.listener(move |_, _, _, cx| {
                        cx.emit(SearchEverywhereEvent::OpenPullRequest(pr.clone()));
                    }),
                ));
            }
        }

        // Search in Files
        if self.tab == SearchTab::InFiles {
            for (idx, m) in self.text_matches.iter().enumerate() {
                let path = self.root.join(&m.path);
                let line = m.line;
                results = results.child(button(
                    format!("res-grep:{idx}"),
                    format!("{}:{}: {}", m.path, m.line, m.text.trim()),
                    cx.listener(move |_, _, _, cx| {
                        cx.emit(SearchEverywhereEvent::OpenFile(path.clone(), Some(line)));
                    }),
                ));
            }
        }

        // Recent Files
        if self.tab == SearchTab::Recent {
            for path in &self.recent_files {
                let rel = path
                    .strip_prefix(&self.root)
                    .unwrap_or(path)
                    .display()
                    .to_string();
                let open_path = path.clone();
                results = results.child(button(
                    format!("res-recent:{rel}"),
                    rel,
                    cx.listener(move |_, _, _, cx| {
                        cx.emit(SearchEverywhereEvent::OpenFile(open_path.clone(), None));
                    }),
                ));
            }
        }

        div()
            .id("search-everywhere-panel")
            .track_focus(&self.focus)
            .size_full()
            .bg(rgb(BG_EDITOR))
            .text_color(rgb(TEXT_PRIMARY))
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .text_xs()
            .child(tab_bar)
            .child(
                div()
                    .id("search-query")
                    .test_support()
                    .child(Input::new(&self.query_input)),
            )
            .child(results)
    }
}
