//! Spike T009 (research R12): GPUI + gpui-component dock with a project tree over a large
//! repository and a code editor on a large C# file, to measure the footprint budget (R2).
//!
//! Usage: `cargo run -p chimp_app --release --example spike -- <repo-root> <file-to-open>`

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use gpui_kit::component::{
    dock::{BasePanel, DockPlacement, DockSkin, Panel, PanelEvent},
    input::{Editor, EditorState},
    list::ListItem,
    tree::{TreeItem, TreeState, tree},
};
use gpui_kit::*;

/// Directory node used to turn a flat, sorted path list into nested tree items.
#[derive(Default)]
struct DirNode {
    dirs: BTreeMap<String, DirNode>,
    files: Vec<String>,
}

impl DirNode {
    fn insert(&mut self, rel: &Path) {
        let mut node = self;
        let parts: Vec<_> = rel
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        let Some((file, dirs)) = parts.split_last() else {
            return;
        };
        for d in dirs {
            node = node.dirs.entry(d.clone()).or_default();
        }
        node.files.push(file.clone());
    }

    fn into_items(self, prefix: &str) -> Vec<TreeItem> {
        let mut items = Vec::with_capacity(self.dirs.len() + self.files.len());
        for (name, child) in self.dirs {
            let id = format!("{prefix}/{name}");
            let children = child.into_items(&id);
            items.push(TreeItem::new(id, name).children(children));
        }
        for name in self.files {
            items.push(TreeItem::new(format!("{prefix}/{name}"), name));
        }
        items
    }
}

fn project_items(root: &Path) -> Vec<TreeItem> {
    let mut tree = DirNode::default();
    let mut paths: Vec<PathBuf> = ignore::WalkBuilder::new(root)
        .build()
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_some_and(|t| t.is_file()))
        .filter_map(|e| e.path().strip_prefix(root).ok().map(Path::to_path_buf))
        .collect();
    paths.sort();
    for p in &paths {
        tree.insert(p);
    }
    tree.into_items("")
}

struct ProjectPanel {
    focus: FocusHandle,
    tree: Entity<TreeState>,
}

impl ProjectPanel {
    fn new(root: &Path, cx: &mut App) -> Entity<Self> {
        let items = project_items(root);
        cx.new(|cx| Self {
            focus: cx.focus_handle(),
            tree: cx.new(|cx| TreeState::new(cx).items(items)),
        })
    }
}

impl BasePanel for ProjectPanel {
    fn panel_name(&self) -> &'static str {
        "Project"
    }
}
impl Panel for ProjectPanel {}
impl EventEmitter<PanelEvent> for ProjectPanel {}
impl Focusable for ProjectPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl Render for ProjectPanel {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .child(tree(&self.tree, |ix, entry, selected, _, _| {
                let indent = px(12. * entry.depth() as f32);
                ListItem::new(ix)
                    .selected(selected)
                    .child(div().pl(indent).child(entry.item().label.clone()))
            }))
    }
}

struct EditorPanel {
    focus: FocusHandle,
    title: SharedString,
    editor: Entity<EditorState>,
}

impl EditorPanel {
    fn new(file: &Path, window: &mut Window, cx: &mut App) -> Entity<Self> {
        let text = std::fs::read_to_string(file).unwrap_or_default();
        let language = match file.extension().and_then(|e| e.to_str()) {
            Some("cs") => "csharp",
            Some("ts" | "tsx") => "typescript",
            Some("js") => "javascript",
            _ => "text",
        };
        let title = file.file_name().map_or_else(
            || "untitled".into(),
            |n| n.to_string_lossy().into_owned().into(),
        );
        cx.new(|cx| Self {
            focus: cx.focus_handle(),
            title,
            editor: cx.new(|cx| {
                EditorState::new(window, cx)
                    .language(language)
                    .default_value(text)
            }),
        })
    }
}

impl BasePanel for EditorPanel {
    fn panel_name(&self) -> &'static str {
        "Editor"
    }
}
impl Panel for EditorPanel {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.title.clone()
    }
}
impl EventEmitter<PanelEvent> for EditorPanel {}
impl Focusable for EditorPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl Render for EditorPanel {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .child(Editor::new(&self.editor).size_full())
    }
}

struct Workspace {
    dock: Entity<gpui_kit::component::dock::DockArea>,
}

impl Render for Workspace {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.dock.clone())
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let root = PathBuf::from(args.next().unwrap_or_else(|| ".".into()));
    let file = args.next().map(PathBuf::from);

    gpui_kit::application().run(move |cx| {
        gpui_kit::init(cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(1400.), px(900.)),
                cx,
            ))),
            ..WindowOptions::default()
        };
        gpui_kit::open_window(options, cx, move |window, cx| {
            let (dock, _skin) = DockSkin::dock_area("chimpide-spike", Some(1), window, cx);
            let project = ProjectPanel::new(&root, cx);
            dock.update(cx, |area, cx| {
                area.add_panel(project, DockPlacement::Left, Some(px(300.)), window, cx);
            });
            if let Some(file) = &file {
                let editor = EditorPanel::new(file, window, cx);
                dock.update(cx, |area, cx| {
                    area.add_panel(editor, DockPlacement::Center, None, window, cx);
                });
            }
            cx.new(|_| Workspace { dock })
        })
        .detach_and_log_err(cx);
    });
}
