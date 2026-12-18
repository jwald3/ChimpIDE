#![allow(clippy::expect_used)]
//! Basic Git operations on real temporary repositories (research R6).

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use chimp_git::{Change, DiffTarget, Error, Git};

struct Fixture {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    remote: PathBuf,
}

impl Fixture {
    /// A repo on `main` with one commit, plus a bare `origin` that has that commit.
    fn new() -> Self {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path().join("work");
        let remote = tmp.path().join("origin.git");
        fs::create_dir_all(&root).expect("mkdir");
        Git::init(&remote, true).expect("init bare");
        Git::init(&root, false).expect("init");
        let git = Git::new(&root);
        git.run(&["config", "user.name", "Test"]).expect("cfg");
        git.run(&["config", "user.email", "test@example.com"])
            .expect("cfg");
        git.run(&["config", "core.autocrlf", "false"]).expect("cfg");
        git.run(&["remote", "add", "origin", remote.to_str().expect("utf8")])
            .expect("remote");
        fs::write(root.join("a.txt"), "one\n").expect("write");
        git.stage(&["a.txt"]).expect("stage");
        git.commit("initial").expect("commit");
        git.push("origin", "main", true).expect("push");
        Self {
            _tmp: tmp,
            root,
            remote,
        }
    }

    fn git(&self) -> Git {
        Git::new(&self.root)
    }

    fn write(&self, rel: &str, text: &str) {
        let path = self.root.join(rel);
        fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        fs::write(path, text).expect("write");
    }
}

#[test]
fn version_is_at_least_2_40() {
    let v = Git::version().expect("git installed");
    assert!(v >= (2, 40, 0), "{v:?}");
}

#[test]
fn clean_status_has_branch_and_upstream() {
    let f = Fixture::new();
    let s = f.git().status().expect("status");
    assert_eq!(s.branch.as_deref(), Some("main"));
    assert_eq!(s.upstream.as_deref(), Some("origin/main"));
    assert_eq!((s.ahead, s.behind), (0, 0));
    assert_eq!(s.entries, vec![]);
}

#[test]
fn status_reports_each_kind_of_change() {
    let f = Fixture::new();
    let git = f.git();
    f.write("a.txt", "one\ntwo\n");
    f.write("new dir/b.txt", "b\n");
    f.write("c.txt", "c\n");
    git.stage(&["c.txt"]).expect("stage");
    git.run(&["mv", "a.txt", "renamed.txt"]).expect("mv");

    let s = git.status().expect("status");
    let find = |p: &str| s.entries.iter().find(|e| e.path == p).cloned();

    let renamed = find("renamed.txt").expect("renamed entry");
    assert_eq!(renamed.index, Change::Renamed);
    assert_eq!(renamed.orig_path.as_deref(), Some("a.txt"));
    assert_eq!(renamed.worktree, Change::Modified);

    let added = find("c.txt").expect("staged add");
    assert_eq!(
        (added.index, added.worktree),
        (Change::Added, Change::Unmodified)
    );

    let untracked = find("new dir/b.txt").expect("untracked with space in path");
    assert_eq!(untracked.worktree, Change::Untracked);
}

#[test]
fn diff_worktree_and_staged() {
    let f = Fixture::new();
    let git = f.git();
    f.write("a.txt", "one\ntwo\n");
    let unstaged = git.diff(&DiffTarget::WorkingTree).expect("diff");
    assert!(unstaged.contains("+two"), "{unstaged}");
    assert_eq!(git.diff(&DiffTarget::Staged).expect("diff"), "");

    git.stage(&["a.txt"]).expect("stage");
    assert_eq!(git.diff(&DiffTarget::WorkingTree).expect("diff"), "");
    assert!(
        git.diff(&DiffTarget::Staged)
            .expect("diff")
            .contains("+two")
    );

    git.unstage(&["a.txt"]).expect("unstage");
    assert_eq!(git.diff(&DiffTarget::Staged).expect("diff"), "");
}

#[test]
fn commit_returns_sha_and_keeps_multiline_message() {
    let f = Fixture::new();
    let git = f.git();
    f.write("a.txt", "changed\n");
    git.stage(&["a.txt"]).expect("stage");
    let message = "Fix login #1234\n\nBody with \"quotes\" and $dollar; & ampersand";
    let sha = git.commit(message).expect("commit");
    assert_eq!(sha.len(), 40);
    let logged = git.run(&["log", "-1", "--format=%B"]).expect("log");
    assert_eq!(logged.trim_end(), message);
    let diff = git
        .diff(&DiffTarget::Range(format!("{sha}~1..{sha}")))
        .expect("range diff");
    assert!(diff.contains("+changed"));
}

#[test]
fn commit_with_nothing_staged_fails_with_git_message() {
    let f = Fixture::new();
    match f.git().commit("empty") {
        Err(Error::Failed { code, output, .. }) => {
            assert_ne!(code, Some(0));
            assert!(output.contains("nothing"), "{output}");
        }
        other => panic!("expected failure, got {other:?}"),
    }
}

#[test]
fn branch_create_checkout_and_list() {
    let f = Fixture::new();
    let git = f.git();
    git.create_branch("feature/1234-fix-login", None)
        .expect("create");
    assert_eq!(
        git.current_branch().expect("current").as_deref(),
        Some("main")
    );
    git.checkout("feature/1234-fix-login").expect("checkout");
    assert_eq!(
        git.current_branch().expect("current").as_deref(),
        Some("feature/1234-fix-login")
    );
    let branches = git.branches().expect("branches");
    assert!(
        branches.contains(&"main".to_owned())
            && branches.contains(&"feature/1234-fix-login".to_owned())
    );
    assert!(
        git.create_branch("feature/1234-fix-login", None).is_err(),
        "duplicate"
    );
}

#[test]
fn check_ref_format_matches_git() {
    let git = Git::new(Path::new("."));
    assert!(git.check_ref_format("feature/1234-fix-login").expect("run"));
    for bad in ["feature/..x", "a b", "-x", "x.lock", "x~1"] {
        assert!(!git.check_ref_format(bad).expect("run"), "{bad}");
    }
}

#[test]
fn stash_push_list_pop() {
    let f = Fixture::new();
    let git = f.git();
    assert!(
        !git.stash_push(Some("nothing")).expect("stash clean"),
        "nothing to stash"
    );
    f.write("a.txt", "wip\n");
    assert!(git.stash_push(Some("wip on a")).expect("stash"));
    assert_eq!(git.status().expect("status").entries, vec![]);
    let list = git.stash_list().expect("list");
    assert_eq!(list.len(), 1);
    assert!(list[0].contains("wip on a"), "{list:?}");
    git.stash_pop().expect("pop");
    assert_eq!(
        fs::read_to_string(f.root.join("a.txt")).expect("read"),
        "wip\n"
    );
}

#[test]
fn push_and_pull_against_local_bare_remote() {
    let f = Fixture::new();
    // A second clone pushes a commit; the first pulls it.
    let other = f.root.parent().expect("parent").join("other");
    Git::clone(f.remote.to_str().expect("utf8"), &other).expect("clone");
    let g2 = Git::new(&other);
    g2.run(&["config", "user.name", "Other"]).expect("cfg");
    g2.run(&["config", "user.email", "o@example.com"])
        .expect("cfg");
    fs::write(other.join("b.txt"), "from other\n").expect("write");
    g2.stage(&["b.txt"]).expect("stage");
    g2.commit("from other").expect("commit");
    g2.push("origin", "main", false).expect("push");

    let git = f.git();
    git.run(&["fetch", "-q"]).expect("fetch");
    assert_eq!(git.status().expect("status").behind, 1);
    git.pull().expect("pull");
    assert_eq!(
        fs::read_to_string(f.root.join("b.txt")).expect("read"),
        "from other\n"
    );
    assert_eq!(git.status().expect("status").behind, 0);

    f.write("c.txt", "c\n");
    git.stage(&["c.txt"]).expect("stage");
    git.commit("c").expect("commit");
    assert_eq!(git.status().expect("status").ahead, 1);
    git.push("origin", "main", false).expect("push");
    assert_eq!(git.status().expect("status").ahead, 0);
}

#[test]
fn timeout_kills_the_process() {
    let f = Fixture::new();
    let git = f.git().with_timeout(Duration::ZERO);
    assert!(matches!(git.status(), Err(Error::Timeout { .. })));
}

#[test]
fn not_a_repository_is_a_failure_not_a_panic() {
    let tmp = tempfile::tempdir().expect("tempdir");
    assert!(matches!(
        Git::new(tmp.path()).status(),
        Err(Error::Failed { .. })
    ));
}
