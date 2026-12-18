//! `run_command` tool: direct exec without shell, timeout, process-tree kill on stop/timeout,
//! 30 KB output cap with middle elision, and TRX/JUnit summary parsing (contracts/agent-tools.md §2).

use std::fmt::Write;
use std::path::Path;
use std::process::Stdio;
use std::time::{Duration, SystemTime};

use chimp_core::test_results::{self, Outcome};
use serde_json::{Value, json};
use tokio::io::AsyncReadExt;
use tokio::process::Command;
use tokio::sync::watch;

use crate::claude::ToolDefinition;

const MAX_TIMEOUT_S: u64 = 1_800;
const DEFAULT_TIMEOUT_S: u64 = 300;
const MAX_OUTPUT_BYTES: usize = 30 * 1024;

/// Tool schema for `run_command`.
#[must_use]
pub fn definition() -> ToolDefinition {
    ToolDefinition {
        name: "run_command".into(),
        description: "Run an executable directly (no shell) inside the worktree root.".into(),
        input_schema: json!({
            "type": "object",
            "properties": {
                "program": { "type": "string", "description": "Executable name (no shell)" },
                "args": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Argument list"
                },
                "timeout_s": { "type": "integer", "description": "Optional timeout in seconds (<= 1800)" }
            },
            "required": ["program", "args"],
            "additionalProperties": false
        }),
        strict: true,
        eager_input_streaming: true,
    }
}

/// Parsed arguments for `run_command`.
#[derive(Debug, Clone)]
pub struct CommandArgs {
    /// Executable program.
    pub program: String,
    /// Arguments.
    pub args: Vec<String>,
    /// Timeout.
    pub timeout: Duration,
}

impl CommandArgs {
    /// Validates and parses tool input JSON.
    pub fn parse(input: &Value) -> Result<Self, String> {
        let program = input
            .get("program")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| "missing non-empty string field `program`".to_owned())?
            .to_owned();
        let args = input
            .get("args")
            .and_then(Value::as_array)
            .ok_or_else(|| "missing string array field `args`".to_owned())?
            .iter()
            .map(|v| {
                v.as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| "every element of `args` must be a string".to_owned())
            })
            .collect::<Result<Vec<_>, _>>()?;
        let secs = input
            .get("timeout_s")
            .and_then(Value::as_u64)
            .unwrap_or(DEFAULT_TIMEOUT_S)
            .clamp(1, MAX_TIMEOUT_S);
        Ok(Self {
            program,
            args,
            timeout: Duration::from_secs(secs),
        })
    }
}

/// Output of running a command.
#[derive(Debug, Clone)]
pub struct CommandOutput {
    /// Process exit code (`None` if killed/timed out).
    pub exit_code: Option<i32>,
    /// Formatted output for the model (with exit code, elided stdout/stderr, and test summary).
    pub rendered: String,
    /// True if exit code was non-zero, timed out, or cancelled.
    pub is_error: bool,
    /// Compact failure signature (used for no-progress detection on repeated test runs).
    pub test_failure_signature: Option<String>,
    /// Short summary of build/test results for the review panel.
    pub test_summary: Option<String>,
}

/// Executes `cmd_args` in `worktree`, cancelling cleanly if `cancel_rx` becomes `true`.
pub async fn run_command(
    worktree: &Path,
    cmd_args: &CommandArgs,
    test_results_glob: &str,
    cancel_rx: &mut watch::Receiver<bool>,
) -> Result<CommandOutput, String> {
    let started = SystemTime::now();
    let mut cmd = Command::new(&cmd_args.program);
    cmd.args(&cmd_args.args)
        .current_dir(worktree)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed to spawn `{}`: {e}", cmd_args.program))?;
    let pid = child.id();

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();

    let stdout_task = tokio::spawn(async move {
        let mut buf = Vec::new();
        if let Some(mut s) = stdout_pipe {
            let _ = s.read_to_end(&mut buf).await;
        }
        String::from_utf8_lossy(&buf).into_owned()
    });
    let stderr_task = tokio::spawn(async move {
        let mut buf = Vec::new();
        if let Some(mut s) = stderr_pipe {
            let _ = s.read_to_end(&mut buf).await;
        }
        String::from_utf8_lossy(&buf).into_owned()
    });

    let timed_out;
    let cancelled;
    let status = tokio::select! {
        res = child.wait() => {
            timed_out = false;
            cancelled = false;
            res.ok()
        }
        () = tokio::time::sleep(cmd_args.timeout) => {
            timed_out = true;
            cancelled = false;
            kill_process_tree(pid, &mut child).await;
            None
        }
        _ = wait_cancelled(cancel_rx) => {
            timed_out = false;
            cancelled = true;
            kill_process_tree(pid, &mut child).await;
            None
        }
    };

    let stdout = stdout_task.await.unwrap_or_default();
    let stderr = stderr_task.await.unwrap_or_default();

    let exit_code = status.and_then(|s| s.code());
    let is_error = timed_out || cancelled || exit_code != Some(0);

    let mut combined = String::new();
    if !stdout.is_empty() {
        combined.push_str(&stdout);
    }
    if !stderr.is_empty() {
        if !combined.is_empty() && !combined.ends_with('\n') {
            combined.push('\n');
        }
        combined.push_str(&stderr);
    }
    let trimmed_output = elide_middle(&combined, MAX_OUTPUT_BYTES);

    let (test_summary, test_failure_signature) =
        summarize_tests(worktree, test_results_glob, started);

    let mut rendered = String::new();
    if cancelled {
        rendered.push_str("Command cancelled by developer.\n");
    } else if timed_out {
        let _ = writeln!(
            rendered,
            "Command timed out after {}s.",
            cmd_args.timeout.as_secs()
        );
    } else {
        let _ = writeln!(rendered, "exit_code: {}", exit_code.unwrap_or(-1));
    }
    if let Some(summary) = &test_summary {
        let _ = writeln!(rendered, "test_summary: {summary}");
    }
    if !trimmed_output.is_empty() {
        rendered.push_str(&trimmed_output);
    }

    Ok(CommandOutput {
        exit_code,
        rendered,
        is_error,
        test_failure_signature,
        test_summary,
    })
}

async fn wait_cancelled(rx: &mut watch::Receiver<bool>) {
    if *rx.borrow() {
        return;
    }
    while rx.changed().await.is_ok() {
        if *rx.borrow() {
            return;
        }
    }
    std::future::pending::<()>().await;
}

async fn kill_process_tree(pid: Option<u32>, child: &mut tokio::process::Child) {
    #[cfg(windows)]
    if let Some(pid) = pid {
        let mut kill = Command::new("taskkill");
        kill.args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        kill.creation_flags(0x0800_0000);
        let _ = kill.status().await;
    }
    #[cfg(not(windows))]
    let _ = pid;
    let _ = child.kill().await;
    let _ = child.wait().await;
}

/// Keeps head and tail of output within `max_bytes`, eliding the middle if too large.
#[must_use]
pub fn elide_middle(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    let keep_head = max_bytes / 3;
    let keep_tail = max_bytes.saturating_sub(keep_head + 64);

    let mut head_end = keep_head.min(text.len());
    while head_end > 0 && !text.is_char_boundary(head_end) {
        head_end -= 1;
    }
    let mut tail_start = text.len().saturating_sub(keep_tail);
    while tail_start < text.len() && !text.is_char_boundary(tail_start) {
        tail_start += 1;
    }
    let omitted = tail_start.saturating_sub(head_end);
    format!(
        "{}\n... [{omitted} bytes omitted] ...\n{}",
        &text[..head_end],
        &text[tail_start..]
    )
}

fn summarize_tests(
    worktree: &Path,
    glob: &str,
    since: SystemTime,
) -> (Option<String>, Option<String>) {
    let files = test_results::find_result_files(worktree, glob, since);
    let mut cases = Vec::new();
    for file in files {
        if let Ok(xml) = std::fs::read_to_string(&file)
            && let Ok(parsed) = test_results::parse_results(&xml, worktree)
        {
            cases.extend(parsed);
        }
    }
    if cases.is_empty() {
        return (None, None);
    }
    let summary = test_results::summarize(&cases).to_string();
    let mut failed: Vec<&str> = cases
        .iter()
        .filter(|c| c.outcome == Outcome::Failed)
        .map(|c| c.name.as_str())
        .collect();
    let sig = if failed.is_empty() {
        None
    } else {
        failed.sort_unstable();
        Some(failed.join("|"))
    };
    (Some(summary), sig)
}
