#![allow(clippy::expect_used)]
//! Run tool window (T031, FR-005): Build and Run Tests run the project's configured commands,
//! stream output, and list compiler problems and failed tests linked to source.

use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use chimp_app::actions;
use chimp_app::keymap::Keymap;
use chimp_app::windows::run::{RunPanel, RunStatus};
use chimp_app::workspace::{Workspace, WorkspaceOptions};
use chimp_core::config::BuildConfig;
use chimp_core::project::{Project, canonical_root};
use chimp_core::settings::AppDirs;
use chimp_core::test_results::Outcome;
use gpui_kit::base::Root;
use gpui_kit::component::dock::DockPlacement;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{AppContext, Entity, TestAppContext, WindowHandle, px, size};

const BUILD_CMD: &str = "@echo off\r\n\
echo Building Sample...\r\n\
echo src\\A.cs(3,5): error CS0103: The name 'x' does not exist [C:\\x\\Sample.csproj]\r\n\
echo src\\A.cs(3,5): error CS0103: The name 'x' does not exist [C:\\x\\Sample.csproj]\r\n\
echo \x1b[32mBuild FAILED.\x1b[0m\r\n\
exit /b 1\r\n";

const TEST_CMD: &str = "@echo off\r\n\
echo Running tests...\r\n\
mkdir TestResults 2>nul\r\n\
copy /y results.trx TestResults\\run.trx >nul\r\n\
exit /b 1\r\n";

struct Fixture {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    window: WindowHandle<Root>,
    workspace: Entity<Workspace>,
}

fn trx(root: &std::path::Path) -> String {
    format!(
        r#"<TestRun xmlns="http://microsoft.com/schemas/VisualStudio/TeamTest/2010"><Results>
<UnitTestResult testName="Sample.Tests.Passes" outcome="Passed" duration="00:00:00.01"/>
<UnitTestResult testName="Sample.Tests.Fails" outcome="Failed"><Output><ErrorInfo>
<Message>Expected 1 but was 2</Message>
<StackTrace>   at Sample.Tests.Fails() in {}:line 2</StackTrace>
</ErrorInfo></Output></UnitTestResult>
</Results></TestRun>"#,
        root.join("src").join("A.cs").display()
    )
}

/// A project whose build prints a compiler error and whose tests write a TRX file.
fn open(cx: &mut TestAppContext, build: &[&str], test: &[&str]) -> Fixture {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path().join("Sample");
    fs::create_dir_all(root.join("src")).expect("src");
    fs::write(root.join("src/A.cs"), "class A\n{\n    x\n}\n").expect("A.cs");
    fs::write(root.join("build.cmd"), BUILD_CMD).expect("build.cmd");
    fs::write(root.join("test.cmd"), TEST_CMD).expect("test.cmd");
    fs::write(root.join("slow.cmd"), "@ping -n 30 127.0.0.1 >nul\r\n").expect("slow.cmd");
    let root = canonical_root(&root).expect("canonical");
    fs::write(root.join("results.trx"), trx(&root)).expect("trx");

    let dirs = AppDirs::from_roots(tmp.path().join("roaming"), tmp.path().join("local"));
    let mut project = Project::open(&root, &dirs).expect("project");
    let words = |c: &[&str]| c.iter().map(|s| (*s).to_owned()).collect();
    project.config.build = BuildConfig {
        build_command: words(build),
        test_command: words(test),
        test_results_glob: "**/TestResults/*.trx".into(),
        profiles: Vec::new(),
        quick_actions: Vec::new(),
    };
    let keymap = Keymap::load(None);
    cx.update(|cx| {
        gpui_kit::init(cx);
        actions::bind(&keymap, cx);
    });
    let options = WorkspaceOptions {
        watch_files: false,
        memory_refresh: None,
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

    fn press(&self, cx: &mut TestAppContext, keys: &str) {
        self.ui(cx, |window, cx| window.press(keys, cx));
        cx.run_until_parked();
    }

    fn run_panel(&self, cx: &mut TestAppContext) -> Entity<RunPanel> {
        cx.update(|cx| self.workspace.read(cx).run_panel().cloned())
            .expect("run window")
    }

    /// Waits (in real time: the command is a real process) until the run ends.
    fn wait_until_done(&self, cx: &mut TestAppContext) -> RunStatus {
        let panel = self.run_panel(cx);
        for _ in 0..500 {
            cx.executor().advance_clock(Duration::from_millis(100));
            cx.run_until_parked();
            let status = cx.update(|cx| panel.read(cx).status().clone());
            if status != RunStatus::Running {
                return status;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("run did not finish");
    }
}

#[gpui_kit::test]
fn build_streams_output_and_links_compiler_errors(cx: &mut TestAppContext) {
    // A script relative to the project root.
    let f = open(cx, &[".\\build.cmd"], &[".\\test.cmd"]);
    assert!(cx.update(|cx| f.workspace.read(cx).run_panel().is_none()));

    f.press(cx, "ctrl-f9");
    assert_eq!(f.wait_until_done(cx), RunStatus::Failed(Some(1)));
    let panel = f.run_panel(cx);
    let (output, problems) = cx.update(|cx| {
        let p = panel.read(cx);
        (p.output().to_vec(), p.problems().to_vec())
    });
    assert!(
        output.iter().any(|l| l == "Building Sample..."),
        "{output:?}"
    );
    assert!(
        output.iter().any(|l| l == "Build FAILED."),
        "colour codes are removed: {output:?}"
    );
    assert_eq!(problems.len(), 1, "repeated lines are listed once");
    assert_eq!(problems[0].location.path, f.root.join("src\\A.cs"));
    assert_eq!(problems[0].location.line, 3);

    // The Run window is open at the bottom and lists the problem; clicking opens the file there.
    f.ui(cx, |window, cx| {
        let row = window.find("result:0").label().expect("label").to_owned();
        assert!(row.contains("CS0103"), "{row}");
        window.click("result:0", cx);
    });
    cx.run_until_parked();
    let (open, cursor) = cx.update(|cx| {
        let editors = f.workspace.update(cx, |ws, cx| ws.editors(cx));
        let editor = editors.first().expect("tab").read(cx);
        (
            editor.path().to_path_buf(),
            editor.editor().read(cx).cursor_position(),
        )
    });
    assert_eq!(open, f.root.join("src\\A.cs"));
    assert_eq!((cursor.line, cursor.character), (2, 4));
}

#[gpui_kit::test]
fn run_tests_lists_failures_from_the_results_file(cx: &mut TestAppContext) {
    let f = open(cx, &[".\\build.cmd"], &[".\\test.cmd"]);
    f.press(cx, "ctrl-shift-f10");
    assert_eq!(f.wait_until_done(cx), RunStatus::Failed(Some(1)));
    let panel = f.run_panel(cx);
    let (summary, tests) = cx.update(|cx| {
        let p = panel.read(cx);
        (p.summary(), p.tests().to_vec())
    });
    assert_eq!(
        summary.map(|s| s.to_string()).as_deref(),
        Some("1 passed, 1 failed, 0 skipped")
    );
    let failed: Vec<_> = tests
        .iter()
        .filter(|t| t.outcome == Outcome::Failed)
        .collect();
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].location.as_ref().map(|l| l.line), Some(2));
    f.ui(cx, |window, _| {
        let row = window.find("result:0").label().expect("label").to_owned();
        assert!(row.contains("Sample.Tests.Fails"), "{row}");
        let status = window.find("run-status").label().expect("label").to_owned();
        assert!(status.contains("1 failed"), "{status}");
    });
}

#[gpui_kit::test]
fn stop_ends_a_running_command(cx: &mut TestAppContext) {
    let f = open(cx, &[".\\slow.cmd"], &[".\\test.cmd"]);
    f.press(cx, "ctrl-f9");
    let panel = f.run_panel(cx);
    let pid = cx
        .update(|cx| panel.read(cx).pid())
        .expect("running process");
    f.ui(cx, |window, cx| window.click("run-stop", cx));
    assert_eq!(f.wait_until_done(cx), RunStatus::Stopped);
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        chimp_app::memory::private_bytes(pid).is_none(),
        "process {pid} still running"
    );
}

#[gpui_kit::test]
fn a_command_that_cannot_start_is_reported(cx: &mut TestAppContext) {
    let f = open(cx, &["C:\\nope\\missing.exe"], &[".\\test.cmd"]);
    f.press(cx, "ctrl-f9");
    match f.wait_until_done(cx) {
        RunStatus::CouldNotStart(message) => assert!(message.contains("missing.exe"), "{message}"),
        other => panic!("{other:?}"),
    }
}

#[gpui_kit::test]
fn alt_4_toggles_the_run_window(cx: &mut TestAppContext) {
    let f = open(cx, &[".\\build.cmd"], &[".\\test.cmd"]);
    let bottom_open = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            let ws = f.workspace.read(cx);
            ws.dock().read(cx).is_dock_open(DockPlacement::Bottom)
        })
    };
    f.press(cx, "alt-4");
    assert!(bottom_open(cx), "first press shows it");
    f.press(cx, "alt-4");
    assert!(!bottom_open(cx));
    f.press(cx, "alt-4");
    assert!(bottom_open(cx));
}
