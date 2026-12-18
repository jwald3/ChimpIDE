//! The project's Git repository as the Commit and Git windows see it (T032, FR-006). Every Git
//! command runs on the background executor; the model then re-reads status, branches and any
//! merge or rebase in progress, and tells the workspace when files on disk may have changed.

use chimp_git::{Change, Git, MergeOutcome, Operation, Side, Status, StatusEntry};
use gpui_kit::{Context, EventEmitter, Task};

/// A Git command the windows can ask for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitOp {
    /// Stage paths.
    Stage(Vec<String>),
    /// Unstage paths.
    Unstage(Vec<String>),
    /// Commit what is staged with this message.
    Commit(String),
    /// Create a branch at `HEAD` and switch to it.
    CreateBranch(String),
    /// Switch branch.
    Checkout(String),
    /// Merge a branch into the current one.
    Merge(String),
    /// Rebase the current branch onto another.
    Rebase(String),
    /// Resolve a conflicted file by keeping one side.
    Resolve(String, Side),
    /// Finish the merge or rebase.
    Continue,
    /// Abandon the merge or rebase.
    Abort,
    /// Stash local changes.
    StashPush,
    /// Apply and drop the newest stash.
    StashPop,
    /// Pull the current branch.
    Pull,
    /// Push (only after the developer confirmed, FR-006).
    Push {
        /// Remote name.
        remote: String,
        /// Branch name.
        branch: String,
        /// Set it as the branch's upstream (first push).
        set_upstream: bool,
    },
}

impl GitOp {
    /// Whether the command can change files in the working tree, so open editors must be saved
    /// before and re-read after.
    #[must_use]
    pub fn touches_files(&self) -> bool {
        !matches!(
            self,
            Self::Stage(_)
                | Self::Unstage(_)
                | Self::Commit(_)
                | Self::CreateBranch(_)
                | Self::Push { .. }
        )
    }
}

/// What the windows ask the workspace for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VcsRequest {
    /// Run a command (the workspace saves open editors first).
    Run(GitOp),
    /// Show the diff of a changed file (repository-relative path).
    OpenDiff(String),
    /// Show a conflicted file with its two sides.
    OpenConflict(String),
    /// Ask before pushing.
    Push,
}

/// Emitted by [`Repo`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepoEvent {
    /// A command that can change working-tree files finished (successfully or not).
    FilesChanged,
    /// A commit was made.
    Committed,
}

/// Status, branches and stashes as last read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Snapshot {
    /// Branch and changed files.
    pub status: Status,
    /// Local branches.
    pub branches: Vec<String>,
    /// Merge or rebase in progress.
    pub operation: Option<Operation>,
    /// Stash entries, newest first.
    pub stashes: Vec<String>,
}

impl Snapshot {
    fn read(git: &Git) -> Result<Self, String> {
        let status = git.status().map_err(|e| describe(&e))?;
        Ok(Self {
            status,
            branches: git.branches().unwrap_or_default(),
            operation: git.operation().unwrap_or(None),
            stashes: git.stash_list().unwrap_or_default(),
        })
    }

    /// Files with a merge conflict.
    #[must_use]
    pub fn conflicts(&self) -> Vec<&StatusEntry> {
        self.status
            .entries
            .iter()
            .filter(|e| e.conflicted)
            .collect()
    }

    /// Whether anything is staged.
    #[must_use]
    pub fn has_staged(&self) -> bool {
        self.status.entries.iter().any(is_staged)
    }
}

/// The change staged for `entry`.
#[must_use]
pub fn is_staged(entry: &StatusEntry) -> bool {
    !entry.conflicted && !matches!(entry.index, Change::Unmodified | Change::Untracked)
}

/// One-letter code shown before a changed file, as in `git status --short`.
#[must_use]
pub fn change_letter(entry: &StatusEntry) -> char {
    let change = if entry.worktree == Change::Unmodified {
        entry.index
    } else {
        entry.worktree
    };
    match change {
        Change::Modified | Change::Unmodified => 'M',
        Change::TypeChanged => 'T',
        Change::Added => 'A',
        Change::Deleted => 'D',
        Change::Renamed => 'R',
        Change::Copied => 'C',
        Change::Unmerged => 'U',
        Change::Untracked => '?',
    }
}

/// Banner text for a merge or rebase in progress.
#[must_use]
pub fn operation_text(operation: Operation, conflicts: usize) -> String {
    let name = match operation {
        Operation::Merge => "Merge",
        Operation::Rebase => "Rebase",
        Operation::CherryPick => "Cherry-pick",
    };
    match conflicts {
        0 => format!("{name} in progress · conflicts resolved, ready to continue"),
        1 => format!("{name} in progress · 1 conflict"),
        n => format!("{name} in progress · {n} conflicts"),
    }
}

/// Git's own message for a failed command, without the command line.
fn describe(error: &chimp_git::Error) -> String {
    match error {
        chimp_git::Error::Failed { output, .. } if !output.is_empty() => output.clone(),
        other => other.to_string(),
    }
}

/// The repository model shared by the Commit and Git windows.
pub struct Repo {
    git: Git,
    snapshot: Result<Snapshot, String>,
    message: Option<String>,
    busy: bool,
    task: Option<Task<()>>,
}

impl Repo {
    /// A model over the working tree at `git`'s folder; call [`Self::refresh`] to read it.
    #[must_use]
    pub fn new(git: Git) -> Self {
        Self {
            git,
            snapshot: Ok(Snapshot::default()),
            message: None,
            busy: false,
            task: None,
        }
    }

    /// Commands for this repository.
    #[must_use]
    pub fn git(&self) -> &Git {
        &self.git
    }

    /// Last read state, or why it could not be read (e.g. not a Git repository).
    pub fn snapshot(&self) -> Result<&Snapshot, &str> {
        self.snapshot.as_ref().map_err(String::as_str)
    }

    /// Outcome of the last command, or a hint for the developer.
    #[must_use]
    pub fn message(&self) -> Option<&str> {
        self.message.as_deref()
    }

    /// Replaces the message (e.g. a hint from a window).
    pub fn set_message(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        self.message = Some(message.into());
        cx.notify();
    }

    /// A command is running.
    #[must_use]
    pub fn is_busy(&self) -> bool {
        self.busy
    }

    /// Re-reads status, branches and stashes in the background.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let git = self.git.clone();
        self.task = Some(cx.spawn(async move |this, cx| {
            let snapshot = cx
                .background_executor()
                .spawn(async move { Snapshot::read(&git) })
                .await;
            let _ = this.update(cx, |repo, cx| {
                repo.snapshot = snapshot;
                cx.notify();
            });
        }));
    }

    /// Runs `op` in the background, then refreshes. Callers save open editors first when
    /// [`GitOp::touches_files`].
    pub fn perform(&mut self, op: GitOp, cx: &mut Context<Self>) {
        if self.busy {
            self.set_message("Wait for the current Git command to finish.", cx);
            return;
        }
        self.busy = true;
        cx.notify();
        let git = self.git.clone();
        let touches = op.touches_files();
        let committed = matches!(op, GitOp::Commit(_));
        self.task = Some(cx.spawn(async move |this, cx| {
            let (result, snapshot) = cx
                .background_executor()
                .spawn(async move {
                    let result = run(&git, op);
                    (result, Snapshot::read(&git))
                })
                .await;
            let _ = this.update(cx, |repo, cx| {
                repo.busy = false;
                repo.snapshot = snapshot;
                let ok = result.is_ok();
                repo.message = match result {
                    Ok(message) => message,
                    Err(message) => Some(message),
                };
                if ok && committed {
                    cx.emit(RepoEvent::Committed);
                }
                if touches {
                    cx.emit(RepoEvent::FilesChanged);
                }
                cx.notify();
            });
        }));
    }
}

impl EventEmitter<RepoEvent> for Repo {}

fn refs(paths: &[String]) -> Vec<&str> {
    paths.iter().map(String::as_str).collect()
}

/// Runs one command; `Ok(None)` needs no message.
fn run(git: &Git, op: GitOp) -> Result<Option<String>, String> {
    let fail = |e: chimp_git::Error| describe(&e);
    match op {
        GitOp::Stage(paths) => git.stage(&refs(&paths)).map(|()| None).map_err(fail),
        GitOp::Unstage(paths) => git.unstage(&refs(&paths)).map(|()| None).map_err(fail),
        GitOp::Commit(message) => {
            let sha = git.commit(&message).map_err(fail)?;
            let subject = message.lines().next().unwrap_or_default();
            let short: String = sha.chars().take(8).collect();
            Ok(Some(format!("Committed {short}: {subject}")))
        }
        GitOp::CreateBranch(name) => {
            if !git.check_ref_format(&name).map_err(fail)? {
                return Err(format!("`{name}` is not a valid branch name."));
            }
            git.create_branch(&name, None).map_err(fail)?;
            git.checkout(&name).map_err(fail)?;
            Ok(Some(format!("Created branch {name} and switched to it.")))
        }
        GitOp::Checkout(name) => git
            .checkout(&name)
            .map(|()| Some(format!("Switched to {name}.")))
            .map_err(fail),
        GitOp::Merge(branch) => match git.merge(&branch).map_err(fail)? {
            MergeOutcome::Clean => Ok(Some(format!("Merged {branch}."))),
            MergeOutcome::Conflicts => Ok(Some(format!(
                "Merging {branch} stopped with conflicts: resolve them in the Commit window, then Continue."
            ))),
        },
        GitOp::Rebase(onto) => match git.rebase(&onto).map_err(fail)? {
            MergeOutcome::Clean => Ok(Some(format!("Rebased onto {onto}."))),
            MergeOutcome::Conflicts => Ok(Some(format!(
                "Rebasing onto {onto} stopped with conflicts: resolve them in the Commit window, then Continue."
            ))),
        },
        GitOp::Resolve(path, side) => git
            .resolve(&path, side)
            .map(|()| Some(format!("Resolved {path}.")))
            .map_err(fail),
        GitOp::Continue => {
            let left = git
                .status()
                .map_err(fail)?
                .entries
                .iter()
                .filter(|e| e.conflicted)
                .count();
            if left > 0 {
                return Err(format!("Resolve every conflict first ({left} left)."));
            }
            git.continue_operation()
                .map(|()| Some("Finished.".to_owned()))
                .map_err(fail)
        }
        GitOp::Abort => git
            .abort_operation()
            .map(|()| Some("Aborted; the branch is as it was before.".to_owned()))
            .map_err(fail),
        GitOp::StashPush => git
            .stash_push(None)
            .map(|stashed| {
                Some(if stashed {
                    "Stashed local changes.".to_owned()
                } else {
                    "Nothing to stash.".to_owned()
                })
            })
            .map_err(fail),
        GitOp::StashPop => git
            .stash_pop()
            .map(|()| Some("Applied the latest stash.".to_owned()))
            .map_err(fail),
        GitOp::Pull => git
            .pull()
            .map(|()| Some("Updated from the remote.".to_owned()))
            .map_err(fail),
        GitOp::Push {
            remote,
            branch,
            set_upstream,
        } => git
            .push(&remote, &branch, set_upstream)
            .map(|()| Some(format!("Pushed {branch} to {remote}.")))
            .map_err(fail),
    }
}

/// What a push would do, for the confirmation (FR-006).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushPlan {
    /// Remote name.
    pub remote: String,
    /// Local branch.
    pub branch: String,
    /// No upstream yet.
    pub set_upstream: bool,
    /// Subjects of the commits sent, newest first.
    pub commits: Vec<String>,
}

impl PushPlan {
    /// Reads the plan; `Err` explains why there is nothing to push.
    ///
    /// # Errors
    /// Detached `HEAD`, no remote, nothing to push, or Git failed.
    pub fn read(git: &Git) -> Result<Self, String> {
        let fail = |e: chimp_git::Error| describe(&e);
        let status = git.status().map_err(fail)?;
        let branch = status
            .branch
            .ok_or_else(|| "Not on a branch: check one out before pushing.".to_owned())?;
        let (remote, set_upstream) =
            match status.upstream.as_deref().and_then(|u| u.split_once('/')) {
                Some((remote, _)) => (remote.to_owned(), false),
                None => (
                    git.default_remote()
                        .map_err(fail)?
                        .ok_or_else(|| "This repository has no remote to push to.".to_owned())?,
                    true,
                ),
            };
        let commits = git.outgoing_commits().map_err(fail)?;
        if commits.is_empty() && !set_upstream {
            return Err("Nothing to push.".to_owned());
        }
        Ok(Self {
            remote,
            branch,
            set_upstream,
            commits,
        })
    }

    /// The confirmation text.
    #[must_use]
    pub fn describe(&self) -> String {
        let count = match self.commits.len() {
            1 => "1 commit".to_owned(),
            n => format!("{n} commits"),
        };
        let mut text = format!("Push {count} to {}/{}?", self.remote, self.branch);
        if self.set_upstream {
            text.push_str(" (new branch on the remote)");
        }
        for subject in self.commits.iter().take(10) {
            text.push_str("\n  ");
            text.push_str(subject);
        }
        if self.commits.len() > 10 {
            text.push_str(&format!("\n  … and {} more", self.commits.len() - 10));
        }
        text
    }

    /// The command to run once confirmed.
    #[must_use]
    pub fn op(&self) -> GitOp {
        GitOp::Push {
            remote: self.remote.clone(),
            branch: self.branch.clone(),
            set_upstream: self.set_upstream,
        }
    }
}
