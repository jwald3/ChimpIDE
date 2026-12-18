//! Isolated Git worktrees for autonomous AI runs (FR-009, research R6).
//!
//! Each AI run gets its own worktree under `%LOCALAPPDATA%\ChimpIDE\runs\<run_id>` on a branch
//! `ai/<slug>/<n>`, leaving the developer's working tree and branch completely untouched.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::{Error, Git, Result};

/// How long `ide_closed` worktrees are retained before automatic cleanup.
pub const EXPIRED_WORKTREE_DAYS: u64 = 7;

/// Metadata for a live isolated run worktree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunWorktree {
    /// Directory where the worktree is checked out.
    pub path: PathBuf,
    /// Dedicated branch name (`ai/<label>/<n>`).
    pub branch: String,
    /// Developer HEAD commit SHA when the worktree was created.
    pub base_commit: String,
}

impl Git {
    /// Creates an isolated worktree at `runs_dir/<run_id>` branched from `HEAD`.
    ///
    /// # Errors
    /// Git fails to resolve `HEAD` or create the worktree.
    pub fn create_run_worktree(
        &self,
        runs_dir: &Path,
        run_id: &str,
        label: &str,
    ) -> Result<RunWorktree> {
        fs::create_dir_all(runs_dir)?;
        let base_commit = self.head_sha()?;
        let branch = self.next_run_branch(label)?;
        let path = runs_dir.join(run_id);
        let path_str = path
            .to_str()
            .ok_or_else(|| Error::Parse(format!("non-UTF-8 path {}", path.display())))?;
        self.run(&["worktree", "add", "-b", &branch, path_str, &base_commit])?;
        Ok(RunWorktree {
            path,
            branch,
            base_commit,
        })
    }

    /// Removes a run worktree and deletes its temporary `ai/...` branch.
    ///
    /// # Errors
    /// Git fails to remove or prune the worktree.
    pub fn remove_run_worktree(&self, worktree_path: &Path, branch: Option<&str>) -> Result<()> {
        if let Some(path_str) = worktree_path.to_str() {
            let _ = self.run(&["worktree", "remove", "--force", path_str]);
        }
        if worktree_path.exists() {
            let _ = fs::remove_dir_all(worktree_path);
        }
        let _ = self.run(&["worktree", "prune"]);
        if let Some(branch) = branch
            && branch.starts_with("ai/")
        {
            let _ = self.run(&["branch", "-D", branch]);
        }
        Ok(())
    }

    /// Picks the next unused `ai/<sanitized-label>/<n>` branch name.
    fn next_run_branch(&self, label: &str) -> Result<String> {
        let existing = self.branches()?;
        let clean: String = label
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c.to_ascii_lowercase()
                } else {
                    '-'
                }
            })
            .collect();
        let clean = clean.trim_matches('-');
        let slug = if clean.is_empty() { "session" } else { clean };
        for n in 1..10_000 {
            let candidate = format!("ai/{slug}/{n}");
            if !existing.iter().any(|b| b == &candidate) {
                return Ok(candidate);
            }
        }
        Err(Error::Parse("exhausted run branch numbers".into()))
    }

    /// Removes worktree directories in `runs_dir` older than `max_age` and prunes Git metadata.
    pub fn cleanup_expired_worktrees(&self, runs_dir: &Path, max_age: Duration) -> usize {
        let Ok(entries) = fs::read_dir(runs_dir) else {
            return 0;
        };
        let now = SystemTime::now();
        let mut removed = 0;
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let age = entry
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|mtime| now.duration_since(mtime).ok());
            if age.is_some_and(|d| d >= max_age) {
                let _ = self.remove_run_worktree(&path, None);
                removed += 1;
            }
        }
        let _ = self.run(&["worktree", "prune"]);
        removed
    }
}
