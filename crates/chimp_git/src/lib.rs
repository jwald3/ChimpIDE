//! `chimp_git` — typed wrapper over the installed Git CLI (research R6).
//!
//! Git is spawned directly with an argument list (never through a shell), with prompts disabled,
//! C locale for parseable messages, and a timeout after which the process is killed.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

mod apply;
mod merge;
mod ops;
mod status;
mod worktree;

pub use apply::{apply_review, build_hunks, compute_run_diff};
pub use merge::{ConflictVersions, MergeOutcome, Operation, Side};
pub use ops::{CommitSummary, DiffTarget};
pub use status::{Change, Status, StatusEntry};
pub use worktree::{EXPIRED_WORKTREE_DAYS, RunWorktree};

/// Local operations normally finish in well under a second; this only stops hangs.
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
/// Fetch/pull/push/clone talk to a server.
const NETWORK_TIMEOUT: Duration = Duration::from_secs(300);

/// Errors produced by this crate.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// `git` is not on PATH.
    #[error("Git is not installed or not on PATH")]
    NotInstalled,
    /// Spawning or talking to the process failed.
    #[error("could not run git: {0}")]
    Io(#[from] std::io::Error),
    /// The process ran past its timeout and was killed.
    #[error("git {args} timed out after {after:?}")]
    Timeout {
        /// Arguments, space-joined.
        args: String,
        /// The timeout that elapsed.
        after: Duration,
    },
    /// Git exited unsuccessfully.
    #[error("git {args} failed: {output}")]
    Failed {
        /// Arguments, space-joined.
        args: String,
        /// Exit code, if the process exited normally.
        code: Option<i32>,
        /// Combined stderr and stdout, trimmed.
        output: String,
    },
    /// Git produced output this crate does not understand.
    #[error("unexpected git output: {0}")]
    Parse(String),
}

/// Result alias for this crate.
pub type Result<T> = std::result::Result<T, Error>;

/// Git commands run in one working tree.
#[derive(Debug, Clone)]
pub struct Git {
    dir: PathBuf,
    timeout: Option<Duration>,
}

impl Git {
    /// Commands run in `dir` (a working tree or any folder inside one).
    #[must_use]
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            timeout: None,
        }
    }

    /// Overrides the timeout for every command (local and network).
    #[must_use]
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }

    /// Working directory.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Runs `git <args>` and returns stdout.
    ///
    /// # Errors
    /// See [`Error`].
    pub fn run(&self, args: &[&str]) -> Result<String> {
        self.exec(args, None, false)
    }

    fn exec(&self, args: &[&str], stdin: Option<&[u8]>, network: bool) -> Result<String> {
        let default = if network {
            NETWORK_TIMEOUT
        } else {
            DEFAULT_TIMEOUT
        };
        exec(
            Some(&self.dir),
            args,
            stdin,
            self.timeout.unwrap_or(default),
        )
    }

    /// Runs `git <args>` and reports only whether it exited successfully.
    fn succeeds(&self, args: &[&str]) -> Result<bool> {
        match self.run(args) {
            Ok(_) => Ok(true),
            Err(Error::Failed { .. }) => Ok(false),
            Err(e) => Err(e),
        }
    }
}

/// Runs git with an argument list; no shell is involved.
fn exec(
    dir: Option<&Path>,
    args: &[&str],
    stdin: Option<&[u8]>,
    timeout: Duration,
) -> Result<String> {
    let mut cmd = Command::new("git");
    cmd.args(["-c", "core.quotepath=false", "-c", "color.ui=false"])
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        // Never wait on an editor (merge commits, `rebase --continue`).
        .env("GIT_EDITOR", "true")
        .env("LC_ALL", "C")
        .env("LANGUAGE", "C")
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(dir) = dir {
        cmd.current_dir(dir);
    }
    hide_console(&mut cmd);

    let joined = args.join(" ");
    let mut child = cmd.spawn().map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => Error::NotInstalled,
        _ => Error::Io(e),
    })?;
    if let (Some(data), Some(mut pipe)) = (stdin, child.stdin.take()) {
        pipe.write_all(data)?;
    }
    let stdout = drain(child.stdout.take());
    let stderr = drain(child.stderr.take());

    let status = wait_with_timeout(&mut child, timeout).ok_or_else(|| Error::Timeout {
        args: joined.clone(),
        after: timeout,
    })??;
    let out = stdout.join().unwrap_or_default();
    let err = stderr.join().unwrap_or_default();
    if status.success() {
        Ok(out)
    } else {
        let output = format!("{}\n{}", err.trim(), out.trim()).trim().to_owned();
        Err(Error::Failed {
            args: joined,
            code: status.code(),
            output,
        })
    }
}

/// `None` on timeout (the process is killed); otherwise the exit status.
fn wait_with_timeout(
    child: &mut Child,
    timeout: Duration,
) -> Option<std::io::Result<std::process::ExitStatus>> {
    let deadline = Instant::now() + timeout;
    let mut pause = Duration::from_millis(1);
    loop {
        if Instant::now() >= deadline {
            // Already exited or unkillable: either way the caller reports a timeout.
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        match child.try_wait() {
            Ok(Some(status)) => return Some(Ok(status)),
            Ok(None) => {}
            Err(e) => return Some(Err(e)),
        }
        thread::sleep(pause);
        pause = (pause * 2).min(Duration::from_millis(20));
    }
}

fn drain<R: Read + Send + 'static>(pipe: Option<R>) -> thread::JoinHandle<String> {
    thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(mut pipe) = pipe {
            // A read error leaves what was read so far; the exit status still decides success.
            let _ = pipe.read_to_end(&mut bytes);
        }
        String::from_utf8_lossy(&bytes).into_owned()
    })
}

#[cfg(windows)]
fn hide_console(cmd: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
fn hide_console(_cmd: &mut Command) {}
