//! Basic operations used by the Commit and Git tool windows (FR-006).

use std::path::Path;

use crate::{Error, Git, NETWORK_TIMEOUT, Result, Status, exec, status};

/// A compact commit summary (`git log`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitSummary {
    /// Short commit SHA.
    pub sha: String,
    /// Subject line.
    pub subject: String,
    /// Author name.
    pub author: String,
}

/// What to diff.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiffTarget {
    /// Unstaged changes (working tree vs index).
    WorkingTree,
    /// Staged changes (index vs HEAD).
    Staged,
    /// A revision range or single revision, e.g. `main..HEAD`.
    Range(String),
}

impl Git {
    /// Installed Git version as `(major, minor, patch)`.
    ///
    /// # Errors
    /// Git missing or an unrecognized version string.
    pub fn version() -> Result<(u32, u32, u32)> {
        let out = exec(None, &["--version"], None, NETWORK_TIMEOUT)?;
        let numbers: Vec<u32> = out
            .trim()
            .trim_start_matches("git version ")
            .split(['.', ' '])
            .take(3)
            .map_while(|part| part.parse().ok())
            .collect();
        match numbers.as_slice() {
            [major, minor, patch] => Ok((*major, *minor, *patch)),
            _ => Err(Error::Parse(out)),
        }
    }

    /// `git init` with `main` as the initial branch.
    ///
    /// # Errors
    /// See [`Error`].
    pub fn init(path: &Path, bare: bool) -> Result<Self> {
        let p = path_arg(path)?;
        let mut args = vec!["init", "-q", "-b", "main"];
        if bare {
            args.push("--bare");
        }
        args.push(p);
        exec(None, &args, None, NETWORK_TIMEOUT)?;
        Ok(Self::new(path))
    }

    /// `git clone` into `dest`.
    ///
    /// # Errors
    /// See [`Error`].
    pub fn clone(url: &str, dest: &Path) -> Result<Self> {
        exec(
            None,
            &["clone", "-q", "--", url, path_arg(dest)?],
            None,
            NETWORK_TIMEOUT,
        )?;
        Ok(Self::new(dest))
    }

    /// Branch, upstream, ahead/behind and changed paths (untracked files listed individually).
    ///
    /// # Errors
    /// See [`Error`].
    pub fn status(&self) -> Result<Status> {
        let raw = self.run(&[
            "status",
            "--porcelain=v2",
            "-z",
            "--branch",
            "--untracked-files=all",
        ])?;
        status::parse(&raw)
    }

    /// Unified diff text.
    ///
    /// # Errors
    /// See [`Error`].
    pub fn diff(&self, target: &DiffTarget) -> Result<String> {
        let mut args = vec!["diff", "--no-color", "--no-ext-diff"];
        match target {
            DiffTarget::WorkingTree => {}
            DiffTarget::Staged => args.push("--cached"),
            DiffTarget::Range(range) => args.push(range),
        }
        self.run(&args)
    }

    /// Stages paths.
    ///
    /// # Errors
    /// See [`Error`].
    pub fn stage(&self, paths: &[&str]) -> Result<()> {
        self.run(&[&["add", "--"], paths].concat()).map(drop)
    }

    /// Unstages paths (keeps working-tree changes).
    ///
    /// # Errors
    /// See [`Error`].
    pub fn unstage(&self, paths: &[&str]) -> Result<()> {
        self.run(&[&["restore", "--staged", "--"], paths].concat())
            .map(drop)
    }

    /// Commits the index with `message` (passed on stdin, so any text is safe) and returns the
    /// new commit's SHA.
    ///
    /// # Errors
    /// Nothing staged, hooks failing, or any other Git failure.
    pub fn commit(&self, message: &str) -> Result<String> {
        self.exec(
            &["commit", "-q", "--cleanup=verbatim", "-F", "-"],
            Some(message.as_bytes()),
            false,
        )?;
        Ok(self.run(&["rev-parse", "HEAD"])?.trim().to_owned())
    }

    /// Current branch; `None` when detached.
    ///
    /// # Errors
    /// See [`Error`].
    pub fn current_branch(&self) -> Result<Option<String>> {
        let name = self.run(&["branch", "--show-current"])?.trim().to_owned();
        Ok((!name.is_empty()).then_some(name))
    }

    /// Local branch names.
    ///
    /// # Errors
    /// See [`Error`].
    pub fn branches(&self) -> Result<Vec<String>> {
        let out = self.run(&["for-each-ref", "--format=%(refname:short)", "refs/heads"])?;
        Ok(out.lines().map(str::to_owned).collect())
    }

    /// Creates a branch at `start` (default `HEAD`) without switching to it.
    ///
    /// # Errors
    /// Invalid or existing name, unknown start point.
    pub fn create_branch(&self, name: &str, start: Option<&str>) -> Result<()> {
        let mut args = vec!["branch", "--", name];
        args.extend(start);
        self.run(&args).map(drop)
    }

    /// Switches to an existing branch.
    ///
    /// # Errors
    /// Unknown branch or local changes that would be overwritten.
    pub fn checkout(&self, name: &str) -> Result<()> {
        self.run(&["switch", "-q", name]).map(drop)
    }

    /// Whether `name` is a valid branch name (`git check-ref-format --branch`).
    ///
    /// # Errors
    /// Git could not be run.
    pub fn check_ref_format(&self, name: &str) -> Result<bool> {
        self.succeeds(&["check-ref-format", "--branch", name])
    }

    /// Stashes tracked changes; `false` when there was nothing to stash.
    ///
    /// # Errors
    /// See [`Error`].
    pub fn stash_push(&self, message: Option<&str>) -> Result<bool> {
        let mut args = vec!["stash", "push"];
        if let Some(m) = message {
            args.extend(["-m", m]);
        }
        let out = self.run(&args)?;
        Ok(!out.contains("No local changes to save"))
    }

    /// Stash entries, newest first, as `stash@{n}: message`.
    ///
    /// # Errors
    /// See [`Error`].
    pub fn stash_list(&self) -> Result<Vec<String>> {
        Ok(self
            .run(&["stash", "list"])?
            .lines()
            .map(str::to_owned)
            .collect())
    }

    /// Applies and drops the newest stash.
    ///
    /// # Errors
    /// Conflicts or no stash.
    pub fn stash_pop(&self) -> Result<()> {
        self.run(&["stash", "pop", "-q"]).map(drop)
    }

    /// `git pull` using the user's configured strategy.
    ///
    /// # Errors
    /// Network, authentication or merge failures.
    pub fn pull(&self) -> Result<()> {
        self.exec(&["pull", "-q"], None, true).map(drop)
    }

    /// Pushes `branch` to `remote`, optionally setting it as upstream. Callers confirm with the
    /// developer first (FR-006).
    ///
    /// # Errors
    /// Network, authentication or rejected pushes.
    pub fn push(&self, remote: &str, branch: &str, set_upstream: bool) -> Result<()> {
        let mut args = vec!["push", "-q"];
        if set_upstream {
            args.push("-u");
        }
        args.extend([remote, branch]);
        self.exec(&args, None, true).map(drop)
    }

    /// Full SHA of `HEAD`.
    ///
    /// # Errors
    /// Unborn repository or Git failure.
    pub fn head_sha(&self) -> Result<String> {
        Ok(self.run(&["rev-parse", "HEAD"])?.trim().to_owned())
    }

    /// Fetches a refspec (e.g. a PR source ref `refs/pull/42/head`) from `remote`.
    ///
    /// # Errors
    /// Network or authentication failure.
    pub fn fetch_ref(&self, remote: &str, refspec: &str) -> Result<()> {
        self.exec(&["fetch", "-q", remote, refspec], None, true)
            .map(drop)
    }

    /// Commits reachable from `head` but not `base` (for PR creation preview).
    ///
    /// # Errors
    /// Invalid refs or Git failure.
    pub fn commits_between(&self, base: &str, head: &str) -> Result<Vec<CommitSummary>> {
        let range = format!("{base}..{head}");
        let out = self.run(&["log", "--format=%h%x1f%an%x1f%s", &range])?;
        Ok(out
            .lines()
            .filter_map(|line| {
                let mut parts = line.splitn(3, '\x1f');
                Some(CommitSummary {
                    sha: parts.next()?.to_owned(),
                    author: parts.next()?.to_owned(),
                    subject: parts.next()?.to_owned(),
                })
            })
            .collect())
    }

    /// Recent distinct authors who touched `paths` (for PR reviewer suggestions).
    ///
    /// # Errors
    /// Git failure.
    pub fn recent_authors(&self, paths: &[String], limit: usize) -> Result<Vec<String>> {
        let mut args = vec!["log", "-n", "40", "--format=%an"];
        if !paths.is_empty() {
            args.push("--");
            for p in paths {
                args.push(p.as_str());
            }
        }
        let out = self.run(&args)?;
        let mut authors = Vec::new();
        for line in out.lines().map(str::trim).filter(|s| !s.is_empty()) {
            if !authors.iter().any(|a: &String| a == line) {
                authors.push(line.to_owned());
                if authors.len() >= limit {
                    break;
                }
            }
        }
        Ok(authors)
    }
}

fn path_arg(path: &Path) -> Result<&str> {
    path.to_str()
        .ok_or_else(|| Error::Parse(format!("non-UTF-8 path {}", path.display())))
}
