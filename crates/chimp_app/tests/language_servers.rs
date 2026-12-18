#![allow(clippy::expect_used)]
//! Editor tabs connected to a language server (T029), against the scripted stub server from
//! chimp_lsp (one "stub error" per line containing `bad`).

use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use chimp_app::actions;
use chimp_app::editor::EditorPanel;
use chimp_app::keymap::Keymap;
use chimp_app::language_servers::{ServerSource, is_completion_trigger, language_id};
use chimp_app::workspace::{Workspace, WorkspaceOptions};
use chimp_core::project::{Project, canonical_root};
use chimp_core::settings::AppDirs;
use chimp_lsp::{Language, ServerSpec};
use gpui_kit::base::Root;
use gpui_kit::component::input::{EditorState, Rope, RopeExt};
use gpui_kit::test::TestWindowExt;
use gpui_kit::{AppContext, Entity, Task, TestAppContext, WindowHandle, px, size};
use lsp_types::{CompletionContext, CompletionResponse, CompletionTriggerKind, HoverContents};

const CLASS: &str = "class A\n{\n    bad\n}\n";

struct Fixture {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    window: WindowHandle<Root>,
    workspace: Entity<Workspace>,
}

fn stub(mode: &'static str) -> ServerSource {
    ServerSource {
        specs: Arc::new(move |language| {
            if language == Language::TypeScript && mode == "no-typescript" {
                return Err(chimp_lsp::Error::Protocol("npm is not installed".into()));
            }
            Ok(ServerSpec {
                program: env!("CARGO_BIN_EXE_chimp-app-lsp-stub").into(),
                args: vec![],
                env: vec![("STUB_MODE".into(), mode.replace("no-typescript", "pull"))],
            })
        }),
        idle_timeout: Duration::from_secs(600),
    }
}

fn open(cx: &mut TestAppContext, mode: &'static str) -> Fixture {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path().join("Sample");
    fs::create_dir_all(root.join("src")).expect("src");
    fs::write(root.join("src/A.cs"), CLASS).expect("A.cs");
    fs::write(root.join("src/app.ts"), "const x = 1;\n").expect("app.ts");
    fs::write(root.join("README.md"), "# bad\n").expect("readme");
    let root = canonical_root(&root).expect("canonical");
    let dirs = AppDirs::from_roots(tmp.path().join("roaming"), tmp.path().join("local"));
    let project = Project::open(&root, &dirs).expect("project");
    let keymap = Keymap::load(None);
    cx.update(|cx| {
        gpui_kit::init(cx);
        actions::bind(&keymap, cx);
    });
    let options = WorkspaceOptions {
        watch_files: false,
        state_file: None,
        memory_refresh: Some(Duration::from_secs(1)),
        language_servers: Some(stub(mode)),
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
        _tmp: tmp,
        root,
        window,
        workspace: workspace.expect("built"),
    }
}

impl Fixture {
    fn open_file(&self, cx: &mut TestAppContext, rel: &str) -> Entity<EditorPanel> {
        let path = self.root.join(rel);
        self.ui(cx, |window, cx| {
            self.workspace
                .update(cx, |ws, cx| ws.open_file(path.clone(), window, cx));
        });
        cx.run_until_parked();
        cx.update(|cx| {
            self.workspace
                .update(cx, |ws, cx| ws.editors(cx))
                .into_iter()
                .find(|e| e.read(cx).path() == path)
                .expect("tab")
        })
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
}

fn state(cx: &mut TestAppContext, panel: &Entity<EditorPanel>) -> Entity<EditorState> {
    cx.update(|cx| panel.read(cx).editor().clone())
}

/// `(line, message)` of each diagnostic shown in the tab.
fn diagnostics(cx: &mut TestAppContext, panel: &Entity<EditorPanel>) -> Vec<(usize, String)> {
    let state = state(cx, panel);
    cx.update(|cx| {
        let state = state.read(cx);
        let text = Rope::from(state.value().as_ref());
        state
            .diagnostics()
            .map(|set| {
                set.iter()
                    .map(|d| {
                        let line = text.offset_to_position(d.range.start).line as usize;
                        (line, d.message.to_string())
                    })
                    .collect()
            })
            .unwrap_or_default()
    })
}

/// Waits for something the server sends on its own (pushed diagnostics arrive on the client's
/// reader thread, outside the test scheduler).
fn wait_for(cx: &mut TestAppContext, mut done: impl FnMut(&mut TestAppContext) -> bool) {
    for _ in 0..200 {
        cx.executor().advance_clock(Duration::from_millis(300));
        cx.run_until_parked();
        if done(cx) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("condition not reached");
}

fn finish<T: 'static>(cx: &mut TestAppContext, task: Task<gpui_kit::Result<T>>) -> T {
    let slot = Rc::new(RefCell::new(None));
    let out = slot.clone();
    cx.spawn(|_| async move { *out.borrow_mut() = Some(task.await) })
        .detach();
    cx.run_until_parked();
    let result = slot.borrow_mut().take().expect("finished");
    result.expect("request")
}

#[gpui_kit::test]
fn pulled_diagnostics_show_on_open_and_follow_edits(cx: &mut TestAppContext) {
    let f = open(cx, "pull");
    let panel = f.open_file(cx, "src/A.cs");
    assert_eq!(diagnostics(cx, &panel), [(2, "stub error".to_owned())]);

    f.ui(cx, |window, cx| window.input("bad\n", cx));
    cx.executor().advance_clock(Duration::from_millis(400));
    cx.run_until_parked();
    let lines: Vec<usize> = diagnostics(cx, &panel).into_iter().map(|d| d.0).collect();
    assert_eq!(lines, [0, 3], "the server saw the edit");
}

#[gpui_kit::test]
fn pushed_diagnostics_reach_their_tab(cx: &mut TestAppContext) {
    let f = open(cx, "normal");
    let panel = f.open_file(cx, "src/A.cs");
    wait_for(cx, |cx| !diagnostics(cx, &panel).is_empty());
    assert_eq!(diagnostics(cx, &panel), [(2, "stub error".to_owned())]);
}

#[gpui_kit::test]
fn hover_and_completion_come_from_the_server(cx: &mut TestAppContext) {
    let f = open(cx, "pull");
    let panel = f.open_file(cx, "src/A.cs");
    let state = state(cx, &panel);
    let (hover, completion, text) = cx.update(|cx| {
        let s = state.read(cx);
        (
            s.lsp().hover_provider.clone().expect("hover provider"),
            s.lsp()
                .completion_provider
                .clone()
                .expect("completion provider"),
            Rope::from(s.value().as_ref()),
        )
    });

    // Offset 3 is line 0, column 3.
    let task = f.ui(cx, |window, cx| hover.hover(&text, 3, window, cx));
    let shown = match finish(cx, task).expect("hover").contents {
        HoverContents::Markup(m) => m.value,
        other => format!("{other:?}"),
    };
    assert_eq!(shown, "stub hover at 0:3");

    let context = CompletionContext {
        trigger_kind: CompletionTriggerKind::INVOKED,
        trigger_character: None,
    };
    let task = f.ui(cx, |window, cx| {
        completion.completions(&text, 3, context, window, cx)
    });
    let items = match finish(cx, task) {
        CompletionResponse::Array(items) => items,
        CompletionResponse::List(list) => list.items,
    };
    let labels: Vec<_> = items.iter().map(|i| i.label.as_str()).collect();
    assert_eq!(labels, ["StubItem", "at 0:3"]);
}

#[gpui_kit::test]
fn status_bar_lists_running_servers_with_memory(cx: &mut TestAppContext) {
    let f = open(cx, "pull");
    let status = |cx: &mut TestAppContext| cx.update(|cx| f.workspace.read(cx).status().clone());
    assert!(
        status(cx).language_servers.is_empty(),
        "nothing started yet"
    );

    f.open_file(cx, "src/A.cs");
    cx.executor().advance_clock(Duration::from_millis(1100));
    cx.run_until_parked();
    let status = status(cx);
    assert_eq!(status.language_servers.len(), 1, "{status:?}");
    assert_eq!(status.language_servers[0].0, "C#");
    assert!(status.language_servers[0].1.is_some_and(|b| b > 0));
    assert!(status.text().contains("C# "), "{}", status.text());
    f.ui(cx, |window, _| {
        let label = window.find("status-bar").label().expect("label").to_owned();
        assert!(label.contains("C# "), "{label}");
    });
}

#[gpui_kit::test]
fn files_without_a_server_stay_plain_editors(cx: &mut TestAppContext) {
    let f = open(cx, "no-typescript");
    let readme = f.open_file(cx, "README.md");
    assert!(cx.update(|cx| readme.read(cx).document().is_none()));

    // TypeScript's server cannot be installed: the tab still opens and shows the text.
    let ts = f.open_file(cx, "src/app.ts");
    assert!(cx.update(|cx| ts.read(cx).document().is_some()));
    assert_eq!(
        cx.update(|cx| ts.read(cx).editor().read(cx).value().to_string()),
        "const x = 1;\n"
    );
    assert!(diagnostics(cx, &ts).is_empty());
    let running = cx.update(|cx| {
        f.workspace
            .read(cx)
            .language_servers()
            .expect("enabled")
            .running()
            .expect("idle")
    });
    assert!(running.is_empty(), "{running:?}");
}

#[test]
fn completion_triggers_and_language_ids() {
    assert!(is_completion_trigger("a"));
    assert!(is_completion_trigger("."));
    assert!(is_completion_trigger("_"));
    assert!(!is_completion_trigger(" "));
    assert!(!is_completion_trigger("("));
    assert!(!is_completion_trigger(""));
    for (file, id) in [
        ("A.cs", "csharp"),
        ("a.ts", "typescript"),
        ("a.tsx", "typescriptreact"),
        ("a.js", "javascript"),
        ("a.jsx", "javascriptreact"),
    ] {
        assert_eq!(language_id(std::path::Path::new(file)), id);
    }
}
