#![allow(clippy::expect_used)]
//! Commit and Git tool windows (T032, FR-006) on real temporary repositories: status, diff,
//! stage, commit, branches, pull, push confirmation, stash, and merge conflict resolution.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use chimp_app::actions;
use chimp_app::diff::RowKind;
use chimp_app::keymap::Keymap;
use chimp_app::windows::diff_view::DiffMode;
use chimp_app::workspace::{Workspace, WorkspaceOptions};
use chimp_core::project::{Project, canonical_root};
use chimp_core::settings::AppDirs;
use chimp_git::Git;
use gpui_kit::base::Root;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{AppContext, Entity, SharedString, TestAppContext, WindowHandle, px, size};

struct Fixture {
    tmp: tempfile::TempDir,
    root: PathBuf,
    remote: PathBuf,
    window: WindowHandle<Root>,
    workspace: Entity<Workspace>,
}

fn configure(git: &Git) {
    for (k, v) in [
        ("user.name", "Test"),
        ("user.email", "test@example.com"),
        ("core.autocrlf", "false"),
    ] {
        git.run(&["config", k, v]).expect("config");
    }
}

fn commit_file(root: &Path, file: &str, text: &str, message: &str) {
    fs::write(root.join(file), text).expect("write");
    let git = Git::new(root);
    git.stage(&[file]).expect("stage");
    git.commit(message).expect("commit");
}

/// A repository on `main` (`a.txt = "one\n"`) pushed to a bare `origin`, open in a window.
fn open(cx: &mut TestAppContext) -> Fixture {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path().join("Sample");
    let remote = tmp.path().join("origin.git");
    fs::create_dir_all(&root).expect("mkdir");
    Git::init(&remote, true).expect("bare");
    Git::init(&root, false).expect("init");
    let git = Git::new(&root);
    configure(&git);
    git.run(&["remote", "add", "origin", remote.to_str().expect("utf8")])
        .expect("remote");
    commit_file(&root, "a.txt", "one\n", "initial");
    git.push("origin", "main", true).expect("push");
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
        tmp,
        root,
        remote,
        window,
        workspace: workspace.expect("built"),
    }
}

impl Fixture {
    fn git(&self) -> Git {
        Git::new(&self.root)
    }

    fn write(&self, file: &str, text: &str) {
        fs::write(self.root.join(file), text).expect("write");
    }

    fn read(&self, file: &str) -> String {
        fs::read_to_string(self.root.join(file)).expect("read")
    }

    fn ui<R>(
        &self,
        cx: &mut TestAppContext,
        f: impl FnOnce(&mut gpui_kit::Window, &mut gpui_kit::App) -> R,
    ) -> R {
        let r = cx
            .update_window(self.window.into(), |_, window, cx| {
                window.render_frame(cx);
                f(window, cx)
            })
            .expect("window");
        cx.run_until_parked();
        r
    }

    fn press(&self, cx: &mut TestAppContext, keys: &str) {
        self.ui(cx, |window, cx| window.press(keys, cx));
    }

    fn click(&self, cx: &mut TestAppContext, id: &str) {
        let id = SharedString::from(id.to_owned());
        self.ui(cx, move |window, cx| window.click(id, cx));
    }

    fn label(&self, cx: &mut TestAppContext, id: &str) -> Option<String> {
        let id = SharedString::from(id.to_owned());
        self.ui(cx, move |window, _| {
            window
                .try_find(id)
                .and_then(|e| e.label().map(str::to_owned))
        })
    }

    fn set_text(&self, cx: &mut TestAppContext, id: &str, text: &str) {
        let (id, text) = (SharedString::from(id.to_owned()), text.to_owned());
        self.ui(cx, move |window, cx| {
            window.click(id, cx);
            window.input(&text, cx);
        });
    }

    fn subject(&self) -> String {
        self.git()
            .run(&["log", "-1", "--format=%s"])
            .expect("log")
            .trim()
            .to_owned()
    }
}

#[gpui_kit::test]
fn commit_window_lists_changes_stages_and_commits(cx: &mut TestAppContext) {
    let f = open(cx);
    f.write("a.txt", "two\n");
    f.write("new.txt", "new\n");
    f.press(cx, "alt-0");
    assert_eq!(f.label(cx, "change:a.txt").as_deref(), Some("M a.txt"));
    assert_eq!(f.label(cx, "change:new.txt").as_deref(), Some("? new.txt"));

    f.click(cx, "stage:a.txt");
    assert_eq!(f.label(cx, "stage:a.txt").as_deref(), Some("[x]"));
    f.set_text(cx, "commit-message", "Change a");
    f.click(cx, "commit-button");
    let status = f.label(cx, "commit-status");
    assert_eq!(f.subject(), "Change a", "{status:?}");
    assert!(
        f.label(cx, "change:a.txt").is_none(),
        "committed files leave the list"
    );
    assert!(
        f.label(cx, "change:new.txt").is_some(),
        "unstaged files stay"
    );

    // Committing with nothing staged explains why instead of failing silently.
    f.click(cx, "commit-button");
    let message = f.label(cx, "commit-status").expect("status");
    assert!(message.contains("Nothing staged"), "{message}");
}

#[gpui_kit::test]
fn clicking_a_change_opens_its_diff(cx: &mut TestAppContext) {
    let f = open(cx);
    f.write("a.txt", "two\n");
    f.press(cx, "alt-0");
    f.click(cx, "change:a.txt");
    let view = cx
        .update(|cx| f.workspace.update(cx, |ws, cx| ws.diff_views(cx)))
        .pop()
        .expect("diff tab");
    let rows = cx.update(|cx| view.read(cx).rows().to_vec());
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].kind, RowKind::Changed);
    assert_eq!(rows[0].left.as_ref().map(|l| l.1.as_str()), Some("one"));
    assert_eq!(rows[0].right.as_ref().map(|r| r.1.as_str()), Some("two"));

    assert_eq!(cx.update(|cx| view.read(cx).mode()), DiffMode::SideBySide);
    f.click(cx, "diff-mode");
    assert_eq!(cx.update(|cx| view.read(cx).mode()), DiffMode::Unified);
    assert!(
        f.label(cx, "hunk:0")
            .is_some_and(|h| h.starts_with("@@ -1,1 +1,1 @@"))
    );
}

#[gpui_kit::test]
fn push_asks_for_confirmation_first(cx: &mut TestAppContext) {
    let f = open(cx);
    commit_file(&f.root, "a.txt", "two\n", "Local work");
    let remote_head = || {
        Git::new(&f.remote)
            .run(&["rev-parse", "main"])
            .expect("rev")
            .trim()
            .to_owned()
    };
    let before = remote_head();

    f.press(cx, "ctrl-shift-k");
    let prompt = f.label(cx, "push-confirm").expect("confirmation shown");
    assert!(prompt.contains("1 commit"), "{prompt}");
    assert!(prompt.contains("origin/main"), "{prompt}");
    assert!(prompt.contains("Local work"), "{prompt}");
    f.click(cx, "push-cancel");
    assert!(f.label(cx, "push-confirm").is_none());
    assert_eq!(remote_head(), before, "nothing pushed without confirmation");

    f.press(cx, "ctrl-shift-k");
    f.click(cx, "push-yes");
    assert_ne!(remote_head(), before);
    assert_eq!(
        f.git().outgoing_commits().expect("outgoing"),
        Vec::<String>::new()
    );
}

#[gpui_kit::test]
fn branches_are_created_validated_and_switched(cx: &mut TestAppContext) {
    let f = open(cx);
    f.press(cx, "alt-9");
    f.set_text(cx, "branch-name", "bad..name");
    f.click(cx, "branch-create");
    let message = f.label(cx, "git-message").expect("message");
    assert!(message.contains("not a valid branch name"), "{message}");
    assert!(
        !f.git()
            .branches()
            .expect("branches")
            .contains(&"bad..name".to_owned())
    );

    f.ui(cx, |window, cx| {
        window.click("branch-name", cx);
        window.press("ctrl-a", cx);
        window.input("feature/x", cx);
    });
    f.click(cx, "branch-create");
    assert_eq!(
        f.git().current_branch().expect("branch").as_deref(),
        Some("feature/x")
    );
    assert_eq!(
        f.label(cx, "branch:feature/x").as_deref(),
        Some("* feature/x")
    );

    f.click(cx, "checkout:main");
    assert_eq!(
        f.git().current_branch().expect("branch").as_deref(),
        Some("main")
    );
}

#[gpui_kit::test]
fn merge_conflicts_are_resolved_from_the_windows(cx: &mut TestAppContext) {
    let f = open(cx);
    let git = f.git();
    git.create_branch("feature", None).expect("branch");
    git.checkout("feature").expect("switch");
    commit_file(&f.root, "a.txt", "feature\n", "feature change");
    git.checkout("main").expect("switch");
    commit_file(&f.root, "a.txt", "main\n", "main change");

    f.press(cx, "alt-9");
    f.click(cx, "merge:feature");
    let banner = f.label(cx, "git-operation").expect("banner");
    assert!(
        banner.contains("Merge") && banner.contains("1 conflict"),
        "{banner}"
    );

    f.press(cx, "alt-0");
    f.click(cx, "conflict:a.txt");
    let view = cx
        .update(|cx| f.workspace.update(cx, |ws, cx| ws.diff_views(cx)))
        .pop()
        .expect("conflict tab");
    assert_eq!(cx.update(|cx| view.read(cx).mode()), DiffMode::Conflict);
    f.click(cx, "accept-incoming");
    assert_eq!(f.read("a.txt"), "feature\n");

    f.press(cx, "alt-9");
    f.click(cx, "op-continue");
    assert_eq!(git.operation().expect("op"), None);
    assert!(f.label(cx, "git-operation").is_none());
    let parents = git.run(&["log", "-1", "--format=%P"]).expect("log");
    assert_eq!(parents.split_whitespace().count(), 2);
}

#[gpui_kit::test]
fn unsaved_editor_text_is_saved_before_a_stash_and_editors_follow_the_disk(
    cx: &mut TestAppContext,
) {
    let f = open(cx);
    f.ui(cx, |window, cx| {
        f.workspace
            .update(cx, |ws, cx| ws.open_file(f.root.join("a.txt"), window, cx));
    });
    // Typed but not yet autosaved.
    f.ui(cx, |window, cx| window.input("typed ", cx));
    let editor_text = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            let editors = f.workspace.update(cx, |ws, cx| ws.editors(cx));
            editors[0].read(cx).editor().read(cx).value().to_string()
        })
    };
    assert_eq!(editor_text(cx), "typed one\n");

    f.press(cx, "alt-9");
    f.click(cx, "stash-push");
    assert_eq!(f.read("a.txt"), "one\n", "the stash took the typed text");
    assert_eq!(
        editor_text(cx),
        "one\n",
        "the tab shows the file as it now is"
    );
    assert_eq!(f.git().stash_list().expect("stash").len(), 1);

    f.click(cx, "stash-pop");
    assert_eq!(f.read("a.txt"), "typed one\n");
    assert_eq!(editor_text(cx), "typed one\n");
}

#[gpui_kit::test]
fn pull_brings_in_remote_commits(cx: &mut TestAppContext) {
    let f = open(cx);
    // Someone else pushes.
    let other = f.tmp.path().join("other");
    let other_git = Git::clone(f.remote.to_str().expect("utf8"), &other).expect("clone");
    configure(&other_git);
    commit_file(&other, "a.txt", "theirs\n", "Their change");
    other_git.push("origin", "main", false).expect("push");

    f.press(cx, "ctrl-t");
    // Pull runs in the background; the test scheduler runs it when parked.
    cx.executor().advance_clock(Duration::from_millis(10));
    cx.run_until_parked();
    assert_eq!(f.read("a.txt"), "theirs\n");
    assert_eq!(f.subject(), "Their change");
}
