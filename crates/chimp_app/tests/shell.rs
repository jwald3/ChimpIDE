#![allow(clippy::expect_used)]
//! Headless UI tests for the IDE shell (T016): project tree, editor tabs, keymap.

use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use chimp_app::actions;
use chimp_app::keymap::Keymap;
use chimp_app::workspace::{Workspace, WorkspaceOptions};
use chimp_core::project::{Project, canonical_root};
use chimp_core::settings::AppDirs;
use gpui_kit::base::Root;
use gpui_kit::component::dock::DockPlacement;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{AppContext, Entity, TestAppContext, WindowHandle, px, size};

const PROGRAM: &str = "class Program\n{\n    static void Main() { }\n}\n";

struct Fixture {
    tmp: Rc<tempfile::TempDir>,
    root: PathBuf,
    keymap_toml: Option<String>,
    window: WindowHandle<Root>,
    workspace: Entity<Workspace>,
}

fn project_dir(tmp: &Path) -> PathBuf {
    let root = tmp.join("Sample");
    fs::create_dir_all(root.join(".git")).expect("git");
    fs::create_dir_all(root.join("src/Util")).expect("src");
    fs::write(root.join("src/Program.cs"), PROGRAM).expect("program");
    fs::write(root.join("src/Util/Helper.cs"), "class Helper { }\n").expect("helper");
    fs::write(root.join("README.md"), "# Sample\n").expect("readme");
    canonical_root(&root).expect("canonical")
}

fn open(cx: &mut TestAppContext, keymap_toml: Option<&str>) -> Fixture {
    let tmp = Rc::new(tempfile::tempdir().expect("tempdir"));
    let root = project_dir(tmp.path());
    let keymap = Keymap::load(keymap_toml);
    cx.update(|cx| {
        gpui_kit::init(cx);
        actions::bind(&keymap, cx);
    });
    open_window(cx, tmp, root, keymap_toml.map(str::to_owned))
}

/// Opens a window on the fixture project; the layout file lives with the fixture.
fn open_window(
    cx: &mut TestAppContext,
    tmp: Rc<tempfile::TempDir>,
    root: PathBuf,
    keymap_toml: Option<String>,
) -> Fixture {
    let dirs = AppDirs::from_roots(tmp.path().join("roaming"), tmp.path().join("local"));
    let project = Project::open(&root, &dirs).expect("project");
    let keymap = Keymap::load(keymap_toml.as_deref());
    let options = WorkspaceOptions {
        watch_files: false,
        state_file: Some(dirs.window_state_file(&root)),
        ..WorkspaceOptions::default()
    };
    let mut workspace = None;
    let window = cx.open_window(size(px(1200.), px(800.)), |window, cx| {
        let ws = cx.new(|cx| Workspace::new(project, &keymap, options, window, cx));
        workspace = Some(ws.clone());
        Root::new(ws, window, cx)
    });
    cx.run_until_parked();
    Fixture {
        tmp,
        root,
        keymap_toml,
        window,
        workspace: workspace.expect("built"),
    }
}

impl Fixture {
    /// A second window on the same project, as after restarting the IDE.
    fn reopen(&self, cx: &mut TestAppContext) -> Fixture {
        open_window(
            cx,
            self.tmp.clone(),
            self.root.clone(),
            self.keymap_toml.clone(),
        )
    }

    fn open_file(&self, cx: &mut TestAppContext, rel: &str) {
        let path = self.root.join(rel);
        self.ui(cx, |window, cx| {
            self.workspace
                .update(cx, |ws, cx| ws.open_file(path, window, cx));
        });
        cx.run_until_parked();
    }

    fn ui<R>(
        &self,
        cx: &mut TestAppContext,
        f: impl FnOnce(&mut gpui_kit::Window, &mut gpui_kit::App) -> R,
    ) -> R {
        cx.update_window(self.window.into(), |_, window, cx| {
            window.render_frame(cx);
            f(window, cx)
        })
        .expect("window")
    }

    fn open_files(&self, cx: &mut TestAppContext) -> Vec<PathBuf> {
        cx.update(|cx| self.workspace.update(cx, |ws, cx| ws.open_files(cx)))
    }

    fn editor_text(&self, cx: &mut TestAppContext, index: usize) -> String {
        cx.update(|cx| {
            let editors = self.workspace.update(cx, |ws, cx| ws.editors(cx));
            editors[index]
                .read(cx)
                .editor()
                .read(cx)
                .value()
                .to_string()
        })
    }
}

#[gpui_kit::test]
fn project_tree_shows_root_folders_first_and_status_bar_names_project(cx: &mut TestAppContext) {
    let f = open(cx, None);
    f.ui(cx, |window, _| {
        assert!(window.try_find("node:src").is_some());
        assert!(window.try_find("node:README.md").is_some());
        assert!(
            window.try_find("node:.git").is_none(),
            ".git is never shown"
        );
        assert!(
            window.try_find("node:src/Program.cs").is_none(),
            "folders start collapsed"
        );
        let status = window.find("status-bar");
        assert!(
            status.label().expect("label").starts_with("Sample"),
            "{:?}",
            status.label()
        );
    });
}

#[gpui_kit::test]
fn expanding_a_folder_then_double_clicking_a_file_opens_it(cx: &mut TestAppContext) {
    let f = open(cx, None);
    f.ui(cx, |window, cx| window.click("node:src", cx));
    cx.run_until_parked();
    f.ui(cx, |window, cx| {
        assert!(window.try_find("node:src/Util").is_some());
        window.click("node:src/Program.cs", cx);
    });
    cx.run_until_parked();
    assert_eq!(
        f.open_files(cx),
        Vec::<PathBuf>::new(),
        "a single click only selects"
    );

    f.ui(cx, |window, cx| {
        window.double_click("node:src/Program.cs", cx)
    });
    cx.run_until_parked();
    assert_eq!(
        f.open_files(cx),
        vec![f.root.join("src").join("Program.cs")]
    );
    assert_eq!(f.editor_text(cx, 0), PROGRAM);
}

#[gpui_kit::test]
fn enter_on_a_selected_file_opens_it(cx: &mut TestAppContext) {
    let f = open(cx, None);
    f.ui(cx, |window, cx| window.click("node:README.md", cx));
    f.ui(cx, |window, cx| window.press("enter", cx));
    cx.run_until_parked();
    assert_eq!(f.open_files(cx), vec![f.root.join("README.md")]);
}

#[gpui_kit::test]
fn opening_an_open_file_reuses_its_tab_and_reveals_it(cx: &mut TestAppContext) {
    let f = open(cx, None);
    let path = f.root.join("src").join("Util").join("Helper.cs");
    for _ in 0..2 {
        f.ui(cx, |window, cx| {
            f.workspace
                .update(cx, |ws, cx| ws.open_file(path.clone(), window, cx));
        });
        cx.run_until_parked();
    }
    assert_eq!(f.open_files(cx), vec![path]);
    f.ui(cx, |window, _| {
        assert!(
            window.try_find("node:src/Util/Helper.cs").is_some(),
            "tree revealed the file"
        );
    });
}

#[gpui_kit::test]
fn edits_autosave_after_a_pause_and_on_close(cx: &mut TestAppContext) {
    let f = open(cx, None);
    let path = f.root.join("src").join("Program.cs");
    f.ui(cx, |window, cx| {
        f.workspace
            .update(cx, |ws, cx| ws.open_file(path.clone(), window, cx));
    });
    cx.run_until_parked();

    f.ui(cx, |window, cx| window.input("// a\n", cx));
    cx.run_until_parked();
    assert_eq!(
        fs::read_to_string(&path).expect("read"),
        PROGRAM,
        "not saved while typing"
    );
    cx.executor().advance_clock(Duration::from_millis(1100));
    cx.run_until_parked();
    assert_eq!(
        fs::read_to_string(&path).expect("read"),
        format!("// a\n{PROGRAM}")
    );

    f.ui(cx, |window, cx| window.input("// b\n", cx));
    f.ui(cx, |window, cx| window.press("ctrl-f4", cx));
    cx.run_until_parked();
    assert_eq!(
        f.open_files(cx),
        Vec::<PathBuf>::new(),
        "Ctrl+F4 closed the tab"
    );
    assert_eq!(
        fs::read_to_string(&path).expect("read"),
        format!("// a\n// b\n{PROGRAM}")
    );
}

#[gpui_kit::test]
fn missing_file_shows_an_error_in_its_tab(cx: &mut TestAppContext) {
    let f = open(cx, None);
    let path = f.root.join("gone.cs");
    f.ui(cx, |window, cx| {
        f.workspace
            .update(cx, |ws, cx| ws.open_file(path.clone(), window, cx));
    });
    cx.run_until_parked();
    let state = cx.update(|cx| {
        let editors = f.workspace.update(cx, |ws, cx| ws.editors(cx));
        editors[0].read(cx).load_state().clone()
    });
    assert!(
        matches!(state, chimp_app::editor::LoadState::Failed(_)),
        "{state:?}"
    );
}

#[gpui_kit::test]
fn default_keys_toggle_the_project_window(cx: &mut TestAppContext) {
    let f = open(cx, None);
    let left_open = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            f.workspace
                .read(cx)
                .dock()
                .read(cx)
                .is_dock_open(DockPlacement::Left)
        })
    };
    assert!(left_open(cx));
    f.ui(cx, |window, cx| window.press("alt-1", cx));
    cx.run_until_parked();
    assert!(!left_open(cx));
}

#[gpui_kit::test]
fn keymap_override_rebinds_and_releases_the_default(cx: &mut TestAppContext) {
    let f = open(cx, Some("\"window.project\" = \"Ctrl+Alt+1\"\n"));
    let left_open = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            f.workspace
                .read(cx)
                .dock()
                .read(cx)
                .is_dock_open(DockPlacement::Left)
        })
    };
    f.ui(cx, |window, cx| window.press("alt-1", cx));
    cx.run_until_parked();
    assert!(left_open(cx), "old keys do nothing");
    f.ui(cx, |window, cx| window.press("ctrl-alt-1", cx));
    cx.run_until_parked();
    assert!(!left_open(cx));
}

#[gpui_kit::test]
fn keymap_conflict_is_reported_in_the_status_bar(cx: &mut TestAppContext) {
    let f = open(cx, Some("\"git.push\" = \"Ctrl+K\"\n"));
    let problems = cx.update(|cx| f.workspace.read(cx).problems().to_vec());
    assert_eq!(problems.len(), 1);
    assert!(
        problems[0].contains("already bound to `git.commit`"),
        "{problems:?}"
    );
    f.ui(cx, |window, _| {
        let label = window.find("status-bar").label().expect("label").to_owned();
        assert!(label.ends_with("1 problem"), "{label}");
    });
}

#[gpui_kit::test]
fn file_changes_refresh_expanded_folders(cx: &mut TestAppContext) {
    let f = open(cx, None);
    f.ui(cx, |window, cx| window.click("node:src", cx));
    cx.run_until_parked();
    let added = f.root.join("src").join("Added.cs");
    fs::write(&added, "").expect("write");
    // What the watcher delivers in the app.
    cx.update(|cx| {
        let panel = f.workspace.read(cx).project_panel().clone();
        panel.update(cx, |p, cx| p.refresh(std::slice::from_ref(&added), cx));
    });
    f.ui(cx, |window, _| {
        assert!(window.try_find("node:src/Added.cs").is_some());
        assert!(
            window.try_find("node:src/Program.cs").is_some(),
            "still expanded"
        );
    });
}

#[gpui_kit::test]
fn layout_and_tabs_are_restored_on_reopen(cx: &mut TestAppContext) {
    let f = open(cx, None);
    f.open_file(cx, "src/Program.cs");
    f.open_file(cx, "README.md");
    f.open_file(cx, "src/Program.cs"); // back to the first tab: it is the active one
    f.ui(cx, |window, cx| window.press("alt-1", cx));
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();

    let saved = cx.update(|cx| f.workspace.read(cx).window_state(cx));
    assert_eq!(saved.open_files, vec!["src/Program.cs", "README.md"]);
    assert_eq!(saved.active_file.as_deref(), Some("src/Program.cs"));
    assert!(
        !saved.docks[0].open,
        "Alt+1 with an editor focused closed it: {saved:?}"
    );

    let again = f.reopen(cx);
    assert_eq!(
        again.open_files(cx),
        vec![f.root.join("src/Program.cs"), f.root.join("README.md")]
    );
    let state = cx.update(|cx| again.workspace.read(cx).window_state(cx));
    assert_eq!(state.active_file.as_deref(), Some("src/Program.cs"));
    assert!(
        !state.docks[0].open,
        "Project window stays closed: {state:?}"
    );
    assert_eq!(again.editor_text(cx, 0), PROGRAM);
}

#[gpui_kit::test]
fn deleted_files_are_not_reopened(cx: &mut TestAppContext) {
    let f = open(cx, None);
    f.open_file(cx, "README.md");
    f.open_file(cx, "src/Util/Helper.cs");
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    fs::remove_file(f.root.join("README.md")).expect("rm");
    let again = f.reopen(cx);
    assert_eq!(
        again.open_files(cx),
        vec![f.root.join("src/Util/Helper.cs")]
    );
}

#[gpui_kit::test]
fn status_bar_shows_memory_use(cx: &mut TestAppContext) {
    let f = open(cx, None);
    let memory = cx.update(|cx| f.workspace.read(cx).status().memory_bytes);
    assert!(memory.is_some_and(|b| b > 1024 * 1024), "{memory:?}");
    f.ui(cx, |window, _| {
        let label = window.find("status-bar").label().expect("label").to_owned();
        assert!(label.contains(" MB"), "{label}");
    });
}

#[gpui_kit::test]
fn closing_the_window_saves_immediately(cx: &mut TestAppContext) {
    let f = open(cx, None);
    f.open_file(cx, "README.md");
    // No time passes, so the debounced save has not run.
    let state_file = AppDirs::from_roots(f.tmp.path().join("roaming"), f.tmp.path().join("local"))
        .window_state_file(&f.root);
    let _ = fs::remove_file(&state_file);
    let mut visual = gpui_kit::VisualTestContext::from_window(f.window.into(), cx);
    assert!(visual.simulate_close());
    let saved = chimp_app::window_state::WindowState::load(&state_file).expect("saved on close");
    assert_eq!(saved.open_files, vec!["README.md"]);
}
