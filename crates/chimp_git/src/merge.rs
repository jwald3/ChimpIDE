//! File versions, merge and rebase with conflict resolution, and outgoing commits (FR-006).

use std::path::PathBuf;

use crate::{Error, Git, Result};

/// A merge or rebase stopped for conflicts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    /// `git merge`.
    Merge,
    /// `git rebase`.
    Rebase,
    /// `git cherry-pick`.
    CherryPick,
}

/// How a merge or rebase ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MergeOutcome {
    /// Done.
    Clean,
    /// Stopped with conflicts to resolve.
    Conflicts,
}

/// Which side of a conflict to keep, named from the developer's point of view (Git's
/// `--ours`/`--theirs` swap meaning during a rebase).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    /// The developer's own work: the current branch in a merge, the replayed commit in a rebase.
    Mine,
    /// What is being brought in.
    Incoming,
}

/// The three versions of a conflicted file (`None` where the file does not exist on a side).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConflictVersions {
    /// Common ancestor.
    pub base: Option<String>,
    /// See [`Side::Mine`].
    pub mine: Option<String>,
    /// See [`Side::Incoming`].
    pub incoming: Option<String>,
}

impl Git {
    /// Contents of `path` (repository-relative, `/`-separated) at `rev`; `""` is the index and
    /// `:1:`..`:3:` style stage prefixes are accepted. `None` when it does not exist there.
    ///
    /// # Errors
    /// Git could not be run.
    pub fn show(&self, rev: &str, path: &str) -> Result<Option<String>> {
        let spec = if rev.starts_with(':') && rev.ends_with(':') && rev.len() > 1 {
            format!("{rev}{path}")
        } else {
            format!("{rev}:{path}")
        };
        match self.run(&["show", &spec]) {
            Ok(text) => Ok(Some(text)),
            Err(Error::Failed { .. }) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// The merge, rebase or cherry-pick in progress, if any.
    ///
    /// # Errors
    /// Not a repository.
    pub fn operation(&self) -> Result<Option<Operation>> {
        let checks = [
            ("rebase-merge", Operation::Rebase),
            ("rebase-apply", Operation::Rebase),
            ("MERGE_HEAD", Operation::Merge),
            ("CHERRY_PICK_HEAD", Operation::CherryPick),
        ];
        for (name, op) in checks {
            if self.git_path(name)?.exists() {
                return Ok(Some(op));
            }
        }
        Ok(None)
    }

    fn git_path(&self, name: &str) -> Result<PathBuf> {
        let out = self.run(&["rev-parse", "--git-path", name])?;
        let path = PathBuf::from(out.trim());
        Ok(if path.is_absolute() {
            path
        } else {
            self.dir().join(path)
        })
    }

    /// Merges `branch` into the current branch (no editor; Git's default message).
    ///
    /// # Errors
    /// Unknown branch, local changes in the way, or any failure other than conflicts.
    pub fn merge(&self, branch: &str) -> Result<MergeOutcome> {
        self.stops_for_conflicts(&["merge", "--no-edit", branch])
    }

    /// Rebases the current branch onto `onto`.
    ///
    /// # Errors
    /// See [`Self::merge`].
    pub fn rebase(&self, onto: &str) -> Result<MergeOutcome> {
        self.stops_for_conflicts(&["rebase", onto])
    }

    fn stops_for_conflicts(&self, args: &[&str]) -> Result<MergeOutcome> {
        match self.run(args) {
            Ok(_) => Ok(MergeOutcome::Clean),
            Err(e @ Error::Failed { .. }) => {
                if self.operation()?.is_some() {
                    Ok(MergeOutcome::Conflicts)
                } else {
                    Err(e)
                }
            }
            Err(e) => Err(e),
        }
    }

    /// Base, mine and incoming versions of a conflicted file.
    ///
    /// # Errors
    /// Git could not be run.
    pub fn conflict_versions(&self, path: &str) -> Result<ConflictVersions> {
        let (mine, incoming) = self.stages()?;
        Ok(ConflictVersions {
            base: self.show(":1:", path)?,
            mine: self.show(mine, path)?,
            incoming: self.show(incoming, path)?,
        })
    }

    /// Index stages holding (mine, incoming): Git's "ours" is the upstream during a rebase.
    fn stages(&self) -> Result<(&'static str, &'static str)> {
        Ok(if self.operation()? == Some(Operation::Rebase) {
            (":3:", ":2:")
        } else {
            (":2:", ":3:")
        })
    }

    /// Resolves a conflicted file by keeping one side entirely, and stages it.
    ///
    /// # Errors
    /// The path is not conflicted, or the side has no version of it.
    pub fn resolve(&self, path: &str, side: Side) -> Result<()> {
        let rebase = self.operation()? == Some(Operation::Rebase);
        let flag = match (side, rebase) {
            (Side::Mine, false) | (Side::Incoming, true) => "--ours",
            (Side::Mine, true) | (Side::Incoming, false) => "--theirs",
        };
        self.run(&["checkout", flag, "--", path])?;
        self.stage(&[path])
    }

    /// Finishes the operation once every conflict is resolved and staged.
    ///
    /// # Errors
    /// Conflicts remain, or nothing is in progress.
    pub fn continue_operation(&self) -> Result<()> {
        match self.operation()? {
            Some(Operation::Rebase) => self.run(&["rebase", "--continue"]).map(drop),
            Some(Operation::Merge) => self.run(&["commit", "--no-edit"]).map(drop),
            Some(Operation::CherryPick) => self.run(&["cherry-pick", "--continue"]).map(drop),
            None => Err(Error::Parse("no merge or rebase in progress".into())),
        }
    }

    /// Abandons the operation and restores the state before it.
    ///
    /// # Errors
    /// Nothing is in progress.
    pub fn abort_operation(&self) -> Result<()> {
        match self.operation()? {
            Some(Operation::Rebase) => self.run(&["rebase", "--abort"]).map(drop),
            Some(Operation::Merge) => self.run(&["merge", "--abort"]).map(drop),
            Some(Operation::CherryPick) => self.run(&["cherry-pick", "--abort"]).map(drop),
            None => Err(Error::Parse("no merge or rebase in progress".into())),
        }
    }

    /// Subjects of the commits a push would send, newest first: those not on the upstream, or,
    /// without one, not on any remote.
    ///
    /// # Errors
    /// Git could not be run.
    pub fn outgoing_commits(&self) -> Result<Vec<String>> {
        let has_upstream = self.succeeds(&["rev-parse", "--abbrev-ref", "@{upstream}"])?;
        let out = if has_upstream {
            self.run(&["log", "--format=%s", "@{upstream}..HEAD"])?
        } else {
            self.run(&["log", "--format=%s", "HEAD", "--not", "--remotes"])?
        };
        Ok(out.lines().map(str::to_owned).collect())
    }

    /// The remote to push to: `origin` if present, else the first one.
    ///
    /// # Errors
    /// Git could not be run.
    pub fn default_remote(&self) -> Result<Option<String>> {
        let remotes: Vec<String> = self.run(&["remote"])?.lines().map(str::to_owned).collect();
        Ok(remotes
            .iter()
            .find(|r| *r == "origin")
            .or_else(|| remotes.first())
            .cloned())
    }
}
