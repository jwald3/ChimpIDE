#![allow(clippy::expect_used)]
//! File versions, merge/rebase with conflicts, and outgoing commits (FR-006) on real repositories.

use std::fs;
use std::path::PathBuf;

use chimp_git::{Git, MergeOutcome, Operation, Side};

struct Fixture {
    _tmp: tempfile::TempDir,
    root: PathBuf,
}

impl Fixture {
    /// `main` with `a.txt = "one\n"`, pushed to a bare `origin`; `feature` changes the same line
    /// as `main` does afterwards, so merging or rebasing conflicts.
    fn conflicting() -> Self {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path().join("work");
        let remote = tmp.path().join("origin.git");
        fs::create_dir_all(&root).expect("mkdir");
        Git::init(&remote, true).expect("bare");
        Git::init(&root, false).expect("init");
        let f = Self { _tmp: tmp, root };
        let git = f.git();
        for (k, v) in [
            ("user.name", "Test"),
            ("user.email", "test@example.com"),
            ("core.autocrlf", "false"),
        ] {
            git.run(&["config", k, v]).expect("config");
        }
        git.run(&["remote", "add", "origin", remote.to_str().expect("utf8")])
            .expect("remote");
        f.commit("a.txt", "one\n", "initial");
        git.push("origin", "main", true).expect("push");
        git.create_branch("feature", None).expect("branch");
        git.checkout("feature").expect("switch");
        f.commit("a.txt", "feature\n", "feature change");
        git.checkout("main").expect("switch");
        f.commit("a.txt", "main\n", "main change");
        f
    }

    fn git(&self) -> Git {
        Git::new(&self.root)
    }

    fn commit(&self, file: &str, text: &str, message: &str) {
        fs::write(self.root.join(file), text).expect("write");
        self.git().stage(&[file]).expect("stage");
        self.git().commit(message).expect("commit");
    }

    fn read(&self, file: &str) -> String {
        fs::read_to_string(self.root.join(file)).expect("read")
    }
}

#[test]
fn file_versions_at_head_index_and_missing() {
    let f = Fixture::conflicting();
    let git = f.git();
    assert_eq!(
        git.show("HEAD", "a.txt").expect("show").as_deref(),
        Some("main\n")
    );
    fs::write(f.root.join("a.txt"), "staged\n").expect("write");
    git.stage(&["a.txt"]).expect("stage");
    assert_eq!(
        git.show("", "a.txt").expect("index").as_deref(),
        Some("staged\n")
    );
    assert_eq!(git.show("HEAD", "nope.txt").expect("missing"), None);
}

#[test]
fn merge_conflict_resolved_with_incoming_and_continued() {
    let f = Fixture::conflicting();
    let git = f.git();
    assert_eq!(git.operation().expect("op"), None);
    assert_eq!(
        git.merge("feature").expect("merge"),
        MergeOutcome::Conflicts
    );
    assert_eq!(git.operation().expect("op"), Some(Operation::Merge));
    let status = git.status().expect("status");
    assert!(
        status
            .entries
            .iter()
            .any(|e| e.path == "a.txt" && e.conflicted)
    );

    let v = git.conflict_versions("a.txt").expect("versions");
    assert_eq!(v.base.as_deref(), Some("one\n"));
    assert_eq!(
        v.mine.as_deref(),
        Some("main\n"),
        "merge: mine is the current branch"
    );
    assert_eq!(v.incoming.as_deref(), Some("feature\n"));

    git.resolve("a.txt", Side::Incoming).expect("resolve");
    assert_eq!(f.read("a.txt"), "feature\n");
    assert!(
        !git.status()
            .expect("status")
            .entries
            .iter()
            .any(|e| e.conflicted)
    );
    git.continue_operation().expect("continue");
    assert_eq!(git.operation().expect("op"), None);
    let log = git.run(&["log", "-1", "--format=%P"]).expect("log");
    assert_eq!(log.split_whitespace().count(), 2, "a merge commit");
}

#[test]
fn merge_without_conflicts_is_clean() {
    let f = Fixture::conflicting();
    let git = f.git();
    git.create_branch("other", Some("main")).expect("branch");
    git.checkout("other").expect("switch");
    f.commit("b.txt", "b\n", "add b");
    git.checkout("main").expect("switch");
    assert_eq!(git.merge("other").expect("merge"), MergeOutcome::Clean);
    assert_eq!(git.operation().expect("op"), None);
    assert!(git.merge("no-such-branch").is_err());
}

#[test]
fn rebase_conflict_sides_follow_the_developer_and_abort_restores() {
    let f = Fixture::conflicting();
    let git = f.git();
    git.checkout("feature").expect("switch");
    assert_eq!(git.rebase("main").expect("rebase"), MergeOutcome::Conflicts);
    assert_eq!(git.operation().expect("op"), Some(Operation::Rebase));
    let v = git.conflict_versions("a.txt").expect("versions");
    assert_eq!(
        v.mine.as_deref(),
        Some("feature\n"),
        "rebase: mine is the commit being replayed"
    );
    assert_eq!(v.incoming.as_deref(), Some("main\n"));

    git.abort_operation().expect("abort");
    assert_eq!(git.operation().expect("op"), None);
    assert_eq!(
        git.current_branch().expect("branch").as_deref(),
        Some("feature")
    );
    assert_eq!(f.read("a.txt"), "feature\n");
}

#[test]
fn rebase_continues_after_keeping_mine() {
    let f = Fixture::conflicting();
    let git = f.git();
    git.checkout("feature").expect("switch");
    assert_eq!(git.rebase("main").expect("rebase"), MergeOutcome::Conflicts);
    git.resolve("a.txt", Side::Mine).expect("resolve");
    assert_eq!(f.read("a.txt"), "feature\n");
    git.continue_operation().expect("continue");
    assert_eq!(git.operation().expect("op"), None);
    let parents = git.run(&["log", "--format=%s", "-2"]).expect("log");
    assert_eq!(
        parents.lines().collect::<Vec<_>>(),
        ["feature change", "main change"]
    );
}

#[test]
fn outgoing_commits_with_and_without_upstream() {
    let f = Fixture::conflicting();
    let git = f.git();
    // main tracks origin/main and has one commit more.
    assert_eq!(git.outgoing_commits().expect("outgoing"), ["main change"]);
    // feature has no upstream: everything not on any remote.
    git.checkout("feature").expect("switch");
    assert_eq!(
        git.outgoing_commits().expect("outgoing"),
        ["feature change"]
    );
    assert_eq!(
        git.default_remote().expect("remote").as_deref(),
        Some("origin")
    );
}
