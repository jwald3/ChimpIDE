//! Project tool window (T028): virtualized tree over [`TreeModel`]; folders load when expanded,
//! a file watcher refreshes loaded folders, and double-click or Enter on a file asks the
//! workspace to open it (selection alone does not, as in JetBrains IDEs).

use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui_kit::KeyBinding;
use gpui_kit::assets::IconName;
use gpui_kit::base::actions::Confirm;
use gpui_kit::component::Icon;
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent};
use gpui_kit::component::list::ListItem;
use gpui_kit::component::tree::{TreeEvent, TreeItem, TreeState, tree};
use gpui_kit::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, Styled, Task, TestSupportExt, Window, div,
    px, rgb,
};

use crate::theme::{
    ACCENT_AI, ACCENT_AMBER, ACCENT_BLUE, ACCENT_GREEN, BG_CHROME, TEXT_BRIGHT, TEXT_MUTED,
    TEXT_PRIMARY,
};
use notify::{RecursiveMode, Watcher};

use crate::project_tree::{Node, TreeModel};

/// Batching window for file-system events (editors write files in several steps).
const WATCH_DEBOUNCE: Duration = Duration::from_millis(150);

/// Key bindings the tool window adds: Enter opens the selected file (the tree binds arrows only).
pub fn init(cx: &mut App) {
    cx.bind_keys([KeyBinding::new(
        "enter",
        Confirm { secondary: false },
        Some(gpui_kit::base::tree_key_context()),
    )]);
}

/// Emitted when the user opens a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenFile(pub PathBuf);

/// The Project tool window.
pub struct ProjectPanel {
    focus: FocusHandle,
    model: TreeModel,
    tree: Entity<TreeState>,
    _watcher: Option<notify::RecommendedWatcher>,
    _watch_task: Option<Task<()>>,
}

impl ProjectPanel {
    /// Shows the root folder of `model`; subfolders load on expand. With `watch_files`, changes
    /// on disk refresh loaded folders (tests turn it off: GPUI's test scheduler is single-threaded
    /// and call [`Self::refresh`] instead).
    pub fn new(model: TreeModel, watch_files: bool, cx: &mut Context<Self>) -> Self {
        let items = to_items(&model.nodes());
        let tree = cx.new(|cx| TreeState::new(cx).items(items));
        cx.subscribe(&tree, Self::on_tree_event).detach();
        let (watcher, watch_task) = if watch_files {
            watch_dir(model.root())
                .map(|(w, rx)| (w, apply_changes(rx, cx)))
                .unzip()
        } else {
            (None, None)
        };
        Self {
            focus: cx.focus_handle(),
            model,
            tree,
            _watcher: watcher,
            _watch_task: watch_task,
        }
    }

    /// The tree model (for tests and Search Everywhere).
    #[must_use]
    pub fn model(&self) -> &TreeModel {
        &self.model
    }

    /// Expands the folders above `rel` and selects it (used when a file is opened elsewhere).
    pub fn reveal(&mut self, rel: &str, cx: &mut Context<Self>) {
        if self.model.reveal(rel).is_ok() {
            self.rebuild(cx);
            let id = SharedString::from(rel.to_owned());
            self.tree.update(cx, |t, cx| {
                if let Some(ix) = t.index_of(&id) {
                    t.set_selected_index(Some(ix), cx);
                }
            });
        }
    }

    fn on_tree_event(&mut self, _: Entity<TreeState>, event: &TreeEvent, cx: &mut Context<Self>) {
        match event {
            TreeEvent::Expanded(id) => {
                // An unreadable folder simply stays empty; the next watcher event retries.
                let _ = self.model.expand(id);
                self.rebuild(cx);
            }
            TreeEvent::Collapsed(id) => self.model.collapse(id),
        }
    }

    /// Opens the selected file (folders are left to the tree, which toggles them).
    pub fn open_selected(&mut self, cx: &mut Context<Self>) {
        let Some(item) = self.tree.read(cx).selected_item() else {
            return;
        };
        if !item.is_folder() {
            cx.emit(OpenFile(self.model.root().join(item.id.as_ref())));
        }
    }

    fn on_confirm(&mut self, _: &Confirm, _: &mut Window, cx: &mut Context<Self>) {
        self.open_selected(cx);
        cx.propagate();
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let items = to_items(&self.model.nodes());
        let selected = self.tree.read(cx).selected_item().map(|i| i.id.clone());
        self.tree.update(cx, |t, cx| {
            t.set_items(items, cx);
            if let Some(ix) = selected.and_then(|id| t.index_of(&id)) {
                t.set_selected_index(Some(ix), cx);
            }
        });
    }

    /// Reloads the loaded folders that contain the changed paths.
    pub fn refresh(&mut self, changed: &[PathBuf], cx: &mut Context<Self>) {
        if self.model.refresh_paths(changed) {
            self.rebuild(cx);
        }
    }
}

fn to_items(nodes: &[Node]) -> Vec<TreeItem> {
    nodes
        .iter()
        .map(|n| {
            let item = TreeItem::new(n.rel_path.clone(), n.name.clone())
                .folder(n.is_dir)
                .expanded(n.expanded);
            match &n.children {
                Some(children) => item.children(to_items(children)),
                None => item,
            }
        })
        .collect()
}

fn is_noisy_watch_path(path: &Path) -> bool {
    path.components().any(|c| {
        let name = c.as_os_str();
        name == ".git"
            || name == "target"
            || name == "node_modules"
            || name == "bin"
            || name == "obj"
            || name == ".vs"
            || name == ".next"
            || name == "dist"
            || name == ".vite"
            || name == "TestResults"
            || name == "__pycache__"
    })
}

/// Watches `root` recursively and sends relevant changed paths (noisy build/cache directories are
/// filtered out on the OS watcher thread so builds never flood the UI). Best effort: `None` if
/// watching is unavailable, and the tree then simply does not live-update.
#[must_use]
pub fn watch_dir(
    root: &Path,
) -> Option<(notify::RecommendedWatcher, async_channel::Receiver<PathBuf>)> {
    let (tx, rx) = async_channel::bounded::<PathBuf>(512);
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        if let Ok(event) = event {
            for path in event.paths {
                if !is_noisy_watch_path(&path) {
                    let _ = tx.try_send(path);
                }
            }
        }
    })
    .ok()?;
    watcher.watch(root, RecursiveMode::Recursive).ok()?;
    Some((watcher, rx))
}

/// Applies watcher events in batches on the UI thread, ignoring noisy build/VCS internals.
fn apply_changes(rx: async_channel::Receiver<PathBuf>, cx: &mut Context<ProjectPanel>) -> Task<()> {
    cx.spawn(async move |this, cx| {
        while let Ok(first) = rx.recv().await {
            cx.background_executor().timer(WATCH_DEBOUNCE).await;
            let mut changed = vec![first];
            while let Ok(more) = rx.try_recv() {
                changed.push(more);
            }
            changed.retain(|p| !is_noisy_watch_path(p));
            if changed.is_empty() {
                continue;
            }
            if this
                .update(cx, |panel, cx| panel.refresh(&changed, cx))
                .is_err()
            {
                break;
            }
        }
    })
}

impl EventEmitter<OpenFile> for ProjectPanel {}
impl EventEmitter<PanelEvent> for ProjectPanel {}

impl BasePanel for ProjectPanel {
    fn panel_name(&self) -> &'static str {
        "Project"
    }

    fn closable(&self, _: &App) -> bool {
        false
    }
}

impl Panel for ProjectPanel {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        "Project"
    }
}

impl Focusable for ProjectPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for ProjectPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        div()
            .id("project-panel")
            .size_full()
            .bg(rgb(BG_CHROME))
            .text_color(rgb(TEXT_PRIMARY))
            .text_xs()
            .capture_action(cx.listener(Self::on_confirm))
            .child(tree(&self.tree, move |_ix, entry, selected, _, _| {
                let item = entry.item();
                let indent = px(14. * f32::from(u16::try_from(entry.depth()).unwrap_or(u16::MAX)));
                let (icon_name, icon_color) = if item.is_folder() {
                    if entry.is_expanded() {
                        (IconName::FolderOpen, TEXT_MUTED)
                    } else {
                        (IconName::Folder, TEXT_MUTED)
                    }
                } else {
                    file_icon_for(&item.label)
                };
                let chevron = if item.is_folder() {
                    Some(if entry.is_expanded() {
                        IconName::ChevronDown
                    } else {
                        IconName::ChevronRight
                    })
                } else {
                    None
                };
                let this = this.clone();
                ListItem::new(SharedString::from(format!("row:{}", item.id)))
                    .selected(selected)
                    .on_click(move |event, _, cx| {
                        // The first click of a double-click already selected the row.
                        if event.click_count() >= 2 {
                            let _ = this.update(cx, |panel, cx| panel.open_selected(cx));
                        }
                    })
                    .child(
                        div()
                            .id(SharedString::from(format!("node:{}", item.id)))
                            .test_support()
                            .pl(indent)
                            .h(px(22.))
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .text_xs()
                            .text_color(rgb(if selected { TEXT_BRIGHT } else { TEXT_PRIMARY }))
                            .child(
                                div()
                                    .w(px(12.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .children(chevron.map(|c| {
                                        Icon::new(c).size(px(12.)).text_color(rgb(TEXT_MUTED))
                                    })),
                            )
                            .child(Icon::new(icon_name).size(px(14.)).text_color(rgb(icon_color)))
                            .child(item.label.clone()),
                    )
            }))
    }
}

fn file_icon_for(name: &str) -> (IconName, u32) {
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".cs") || lower.ends_with(".csproj") || lower.ends_with(".sln") {
        (IconName::FileCode, ACCENT_GREEN)
    } else if lower.ends_with(".ts") || lower.ends_with(".tsx") || lower.ends_with(".js") || lower.ends_with(".jsx") {
        (IconName::FileCode, ACCENT_AMBER)
    } else if lower.ends_with(".rs") {
        (IconName::FileCode, 0xE0_7B_53)
    } else if lower.ends_with(".toml") || lower.ends_with(".json") || lower.ends_with(".yaml") || lower.ends_with(".yml") {
        (IconName::FileCode, ACCENT_AI)
    } else if lower.ends_with(".md") {
        (IconName::FileText, ACCENT_BLUE)
    } else {
        (IconName::FileText, TEXT_MUTED)
    }
}
