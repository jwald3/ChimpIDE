//! Claude Code CLI (`claude`) streaming backend.
//!
//! Spawns the developer's locally authenticated `claude` CLI in `--print` +
//! `--input-format stream-json` + `--output-format stream-json --verbose --include-partial-messages`
//! mode inside an isolated Git worktree, inheriting their Claude subscription, MCP servers,
//! skills, plugins, and `CLAUDE.md` while streaming live text, tool calls, and token usage into
//! ChimpIDE's AI panel and Run Review diff workflow.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Instant;

use chimp_core::config::AiMode;
use chimp_core::plan::AiPlan;
use chimp_core::review::RunReview;
use chimp_core::run::{AiRun, RunEvent, RunStep, RunStepKind, StopReason, now_ms};
use chimp_git::{Git, compute_run_diff};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::{mpsc, watch};

use crate::claude::ImageAttachment;
use crate::engine::{CompletedRun, RunControl, RunHandle, RunLaunch, run_root_fallback};
use crate::prompt::build_initial_user_message;
use crate::{Error, Result};

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Locates the local Claude Code CLI executable (`claude.exe` / `claude.cmd` / `claude`).
#[must_use]
pub fn find_claude_cli() -> Option<PathBuf> {
    if let Some(explicit) = std::env::var_os("CHIMPIDE_CLAUDE_PATH") {
        let p = PathBuf::from(explicit);
        if p.is_file() {
            return Some(p);
        }
    }

    // 1. Search PATH (prefer native `claude.exe` over `claude.cmd` wrapper on Windows)
    if let Some(path_var) = std::env::var_os("PATH") {
        let names: &[&str] = if cfg!(windows) {
            &["claude.exe", "claude.cmd", "claude"]
        } else {
            &["claude"]
        };
        for name in names {
            for dir in std::env::split_paths(&path_var) {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }

    // 2. Check standard Windows install locations (WinGet native binary, npm global, ~/.local/bin)
    #[cfg(windows)]
    {
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            let winget_root = PathBuf::from(local).join(r"Microsoft\WinGet\Packages");
            if let Ok(entries) = std::fs::read_dir(&winget_root) {
                for entry in entries.flatten() {
                    let name = entry.file_name().to_string_lossy().to_lowercase();
                    if name.starts_with("anthropic.claudecode") {
                        let exe = entry.path().join("claude.exe");
                        if exe.is_file() {
                            return Some(exe);
                        }
                    }
                }
            }
        }
        if let Some(appdata) = std::env::var_os("APPDATA") {
            let npm_cmd = PathBuf::from(appdata).join(r"npm\claude.cmd");
            if npm_cmd.is_file() {
                return Some(npm_cmd);
            }
        }
        if let Some(profile) = std::env::var_os("USERPROFILE") {
            let local_bin = PathBuf::from(profile).join(r".local\bin\claude.exe");
            if local_bin.is_file() {
                return Some(local_bin);
            }
        }
    }

    None
}

/// Builds a `tokio::process::Command` for `exe` (handling `.cmd` via `cmd /C` on Windows with
/// `CREATE_NO_WINDOW` so zero console windows ever flash).
fn build_cli_command(exe: &Path, args: &[String], cwd: &Path) -> Command {
    let mut cmd = if cfg!(windows)
        && exe
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"))
    {
        let mut c = Command::new("cmd.exe");
        c.arg("/C").arg(exe);
        c
    } else {
        Command::new(exe)
    };
    cmd.args(args)
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env_remove("CLAUDECODE"); // Allow spawning inside nested environments cleanly.
    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// Kills `pid` and its child tree on Windows (e.g. `claude.exe` + spawned shell/tools).
#[cfg(windows)]
fn kill_pid_tree(pid: u32) {
    use std::os::windows::process::CommandExt as _;
    let _ = std::process::Command::new("taskkill")
        .args(["/F", "/T", "/PID", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .status();
}

#[cfg(not(windows))]
fn kill_pid_tree(_pid: u32) {}

fn permission_mode_arg(mode: AiMode) -> &'static str {
    match mode {
        AiMode::Autonomous => "bypassPermissions",
        AiMode::ApproveCommands => "acceptEdits",
        AiMode::ApproveEverything => "plan",
    }
}

/// Formats the NDJSON user message sent on stdin for `--input-format stream-json`.
#[must_use]
pub fn format_stream_json_user_input(text: &str, images: &[ImageAttachment]) -> String {
    let mut content = Vec::with_capacity(images.len() + 1);
    for img in images {
        content.push(json!({
            "type": "image",
            "source": {
                "type": "base64",
                "media_type": img.media_type,
                "data": img.data_base64,
            }
        }));
    }
    content.push(json!({
        "type": "text",
        "text": text,
    }));
    let payload = json!({
        "type": "user",
        "message": {
            "role": "user",
            "content": content,
        }
    });
    format!("{payload}\n")
}

/// Spawns an autonomous run backed by the local Claude Code CLI (`claude`).
pub fn spawn_claude_code_run(
    launch: RunLaunch,
    resume_session_id: Option<String>,
) -> Result<(RunHandle, tokio::task::JoinHandle<CompletedRun>)> {
    let cli_exe = find_claude_cli().ok_or(Error::ClaudeCodeNotFound)?;
    let dev_git = Git::new(&launch.project.root_path);

    let (mut run, user_prompt_text) = if let Some(mut existing) = launch.continue_run {
        let _ = existing.continue_followup();
        (existing, launch.prompt.clone())
    } else {
        let temp_id = ulid::Ulid::new().to_string();
        let (worktree_path, run_branch, base_commit) = if launch.project.is_git_repo {
            let label = launch.session_id.chars().take(10).collect::<String>();
            let wt = dev_git.create_run_worktree(&launch.runs_dir, &temp_id, &label)?;
            (wt.path, wt.branch, wt.base_commit)
        } else {
            (
                launch.project.root_path.clone(),
                "local".into(),
                String::new(),
            )
        };
        let initial_plan = AiPlan::proposed(Vec::new(), &launch.acceptance_criteria);
        let mut new_run = AiRun::new(
            launch.session_id.clone(),
            initial_plan,
            worktree_path,
            run_branch,
            base_commit,
            launch.project.config.ai.mode,
            launch.project.config.ai.budget,
        );
        new_run.id = temp_id;
        let _ = new_run.start();

        let rendered = build_initial_user_message(
            &launch.prompt,
            &launch.context_items,
            &launch.reference_repos,
            &launch.project.root_path,
            &launch.project.config.ai,
        );
        let mut prompt_text = rendered.message;
        if !launch.reference_repos.is_empty() {
            prompt_text.push_str(
                "\n\nNote: Any directories passed via --add-dir are READ-ONLY reference repositories for styling/architecture reference only. Do NOT modify files inside them.\n",
            );
        }
        (new_run, prompt_text)
    };

    let (event_tx, event_rx) = async_channel::unbounded();
    let (control_tx, _control_rx) = mpsc::unbounded_channel::<RunControl>();
    let (cancel_tx, mut cancel_rx) = watch::channel(false);

    let handle = RunHandle::new(
        run.id.clone(),
        run.worktree_path.clone(),
        run.run_branch.clone(),
        run.base_commit.clone(),
        event_rx,
        control_tx,
        cancel_tx,
    );

    let task = tokio::spawn(async move {
        let _ = event_tx.try_send(RunEvent::RunStarted {
            run_id: run.id.clone(),
            plan: run.plan.clone(),
            budget: run.budget,
            worktree_path: run.worktree_path.clone(),
            run_branch: run.run_branch.clone(),
        });

        let mut args = vec![
            "-p".to_owned(),
            "--input-format".to_owned(),
            "stream-json".to_owned(),
            "--output-format".to_owned(),
            "stream-json".to_owned(),
            "--verbose".to_owned(),
            "--include-partial-messages".to_owned(),
            "--permission-mode".to_owned(),
            permission_mode_arg(launch.project.config.ai.mode).to_owned(),
        ];
        if let Some(ref sid) = resume_session_id
            && !sid.is_empty()
        {
            args.push("--resume".to_owned());
            args.push(sid.clone());
        }
        for r in &launch.reference_repos {
            args.push("--add-dir".to_owned());
            args.push(r.root_path.display().to_string());
        }

        let mut cmd = build_cli_command(&cli_exe, &args, &run.worktree_path);
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                let msg = format!("Failed to launch Claude Code CLI: {e}");
                let _ = run.stop(StopReason::Error, Some(msg.clone()));
                let _ = event_tx.try_send(RunEvent::RunStopped {
                    run_id: run.id.clone(),
                    stop_reason: StopReason::Error,
                    summary: Some(msg),
                });
                let review = RunReview::new(run.id.clone(), Vec::new(), Vec::new(), None, None);
                return CompletedRun {
                    run,
                    messages: Vec::new(),
                    claude_session_id: resume_session_id,
                    review,
                };
            }
        };

        // Write NDJSON user message (with any Vision images) and close stdin so Claude starts immediately.
        let stdin_payload = format_stream_json_user_input(&user_prompt_text, &launch.images);
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(stdin_payload.as_bytes()).await;
            let _ = stdin.flush().await;
            drop(stdin);
        }

        // Capture stderr in background so errors (e.g. auth expired) surface cleanly.
        let stderr_task = child.stderr.take().map(|stderr| {
            tokio::spawn(async move {
                let mut reader = BufReader::new(stderr);
                let mut buf = String::new();
                let mut line = String::new();
                while let Ok(n) = reader.read_line(&mut line).await {
                    if n == 0 {
                        break;
                    }
                    buf.push_str(&line);
                    line.clear();
                }
                buf
            })
        });

        let mut claude_session_id = resume_session_id;
        let mut step_counter: u64 = run.steps.len() as u64;
        let mut active_tools: HashMap<String, (u64, String, Instant)> = HashMap::new();
        let mut saw_stream_delta = false;
        let mut accumulated_text = String::new();
        let mut final_result_text: Option<String> = None;
        let mut stop_reason = StopReason::Completed;

        if let Some(stdout) = child.stdout.take() {
            let mut lines = BufReader::new(stdout).lines();
            loop {
                tokio::select! {
                    _ = cancel_rx.changed() => {
                        if *cancel_rx.borrow() {
                            stop_reason = StopReason::StoppedByUser;
                            if let Some(pid) = child.id() {
                                kill_pid_tree(pid);
                            }
                            let _ = child.kill().await;
                            break;
                        }
                    }
                    line_res = lines.next_line() => {
                        match line_res {
                            Ok(Some(line)) => {
                                let trimmed = line.trim();
                                if trimmed.is_empty() {
                                    continue;
                                }
                                let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
                                    continue;
                                };
                                handle_stream_json_line(
                                    &val,
                                    &mut run,
                                    &event_tx,
                                    &mut claude_session_id,
                                    &mut step_counter,
                                    &mut active_tools,
                                    &mut saw_stream_delta,
                                    &mut accumulated_text,
                                    &mut final_result_text,
                                    &mut stop_reason,
                                );
                            }
                            Ok(None) | Err(_) => break,
                        }
                    }
                }
            }
        }

        let exit_status = child.wait().await.ok();
        let stderr_text = match stderr_task {
            Some(t) => t.await.unwrap_or_default(),
            None => String::new(),
        };

        let summary = if stop_reason == StopReason::StoppedByUser {
            "Stopped by developer.".into()
        } else if let Some(res) = final_result_text {
            res
        } else if !accumulated_text.trim().is_empty() {
            accumulated_text.trim().to_owned()
        } else if exit_status.is_some_and(|s| !s.success()) {
            stop_reason = StopReason::Error;
            let err_detail = stderr_text.trim();
            if err_detail.is_empty() {
                "Claude Code CLI exited with an error.".into()
            } else {
                format!("Claude Code error: {err_detail}")
            }
        } else {
            "Completed.".into()
        };

        let review = if !run.base_commit.is_empty() {
            let dev_git = Git::new(&run_root_fallback(&run));
            let wt_git = Git::new(&run.worktree_path);
            let (diffs, conflicts) =
                compute_run_diff(&dev_git, &wt_git, &run.base_commit).unwrap_or_default();
            let last_test = run
                .steps
                .iter()
                .rev()
                .find(|s| {
                    s.tool
                        .as_deref()
                        .is_some_and(|t| t == "Bash" || t == "PowerShell")
                })
                .map(|s| s.result_summary.clone());
            RunReview::new(run.id.clone(), diffs, conflicts, None, last_test)
        } else {
            RunReview::new(run.id.clone(), Vec::new(), Vec::new(), None, None)
        };

        let final_event = if stop_reason == StopReason::Completed {
            let _ = run.finish(summary.clone());
            RunEvent::RunReadyForReview {
                run_id: run.id.clone(),
                summary,
                files_changed: review.diff.len(),
                last_build_test: review.test_result.clone(),
            }
        } else {
            let _ = run.stop(stop_reason, Some(summary.clone()));
            RunEvent::RunStopped {
                run_id: run.id.clone(),
                stop_reason,
                summary: Some(summary),
            }
        };
        let _ = launch.history.append(&final_event);
        let _ = event_tx.try_send(final_event);

        CompletedRun {
            run,
            messages: Vec::new(),
            claude_session_id,
            review,
        }
    });

    Ok((handle, task))
}

#[allow(clippy::too_many_arguments)]
fn handle_stream_json_line(
    val: &Value,
    run: &mut AiRun,
    event_tx: &async_channel::Sender<RunEvent>,
    claude_session_id: &mut Option<String>,
    step_counter: &mut u64,
    active_tools: &mut HashMap<String, (u64, String, Instant)>,
    saw_stream_delta: &mut bool,
    accumulated_text: &mut String,
    final_result_text: &mut Option<String>,
    stop_reason: &mut StopReason,
) {
    if let Some(sid) = val.get("session_id").and_then(Value::as_str)
        && !sid.is_empty()
    {
        *claude_session_id = Some(sid.to_owned());
    }

    match val.get("type").and_then(Value::as_str).unwrap_or("") {
        "stream_event" => {
            if let Some(ev) = val.get("event")
                && ev.get("type").and_then(Value::as_str) == Some("content_block_delta")
                && let Some(delta) = ev.get("delta")
                && delta.get("type").and_then(Value::as_str) == Some("text_delta")
                && let Some(text) = delta.get("text").and_then(Value::as_str)
                && !text.is_empty()
            {
                *saw_stream_delta = true;
                accumulated_text.push_str(text);
                let _ = event_tx.try_send(RunEvent::ModelText {
                    run_id: run.id.clone(),
                    delta: text.to_owned(),
                });
            }
        }
        "assistant" => {
            if let Some(blocks) = val
                .get("message")
                .and_then(|m| m.get("content"))
                .and_then(Value::as_array)
            {
                for block in blocks {
                    match block.get("type").and_then(Value::as_str).unwrap_or("") {
                        "text" => {
                            if !*saw_stream_delta
                                && let Some(text) = block.get("text").and_then(Value::as_str)
                                && !text.is_empty()
                            {
                                accumulated_text.push_str(text);
                                let _ = event_tx.try_send(RunEvent::ModelText {
                                    run_id: run.id.clone(),
                                    delta: text.to_owned(),
                                });
                            }
                        }
                        "tool_use" => {
                            let id = block
                                .get("id")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_owned();
                            let name = block
                                .get("name")
                                .and_then(Value::as_str)
                                .unwrap_or("tool")
                                .to_owned();
                            let input_summary = summarize_tool_input(block.get("input"));
                            *step_counter += 1;
                            let step = *step_counter;
                            run.usage.steps = step;
                            active_tools.insert(id, (step, name.clone(), Instant::now()));
                            let _ = event_tx.try_send(RunEvent::ToolCallStarted {
                                run_id: run.id.clone(),
                                step,
                                tool: name,
                                input_summary,
                            });
                        }
                        _ => {}
                    }
                }
            }
            // Reset per-message flag so the next assistant turn can fall back if needed.
            *saw_stream_delta = false;
        }
        "user" => {
            if let Some(blocks) = val
                .get("message")
                .and_then(|m| m.get("content"))
                .and_then(Value::as_array)
            {
                for block in blocks {
                    if block.get("type").and_then(Value::as_str) == Some("tool_result") {
                        let tool_use_id = block
                            .get("tool_use_id")
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        let is_error = block
                            .get("is_error")
                            .and_then(Value::as_bool)
                            .unwrap_or(false);
                        let summary = summarize_tool_result(block.get("content"));
                        if let Some((step, tool, started)) = active_tools.remove(tool_use_id) {
                            let duration_ms =
                                u64::try_from(started.elapsed().as_millis()).unwrap_or(0);
                            run.steps.push(RunStep {
                                index: step,
                                at_ms: now_ms(),
                                kind: RunStepKind::ToolCall,
                                tool: Some(tool.clone()),
                                input_summary: String::new(),
                                result_summary: summary.clone(),
                                is_error,
                                duration_ms,
                            });
                            let _ = event_tx.try_send(RunEvent::ToolCallFinished {
                                run_id: run.id.clone(),
                                step,
                                tool,
                                result_summary: summary,
                                is_error,
                                duration_ms,
                            });
                        }
                    }
                }
            }
        }
        "result" => {
            if let Some(usage) = val.get("usage") {
                run.usage.input_tokens = usage
                    .get("input_tokens")
                    .and_then(Value::as_u64)
                    .unwrap_or(run.usage.input_tokens);
                run.usage.output_tokens = usage
                    .get("output_tokens")
                    .and_then(Value::as_u64)
                    .unwrap_or(run.usage.output_tokens);
                run.usage.cache_read_tokens = usage
                    .get("cache_read_input_tokens")
                    .and_then(Value::as_u64)
                    .unwrap_or(run.usage.cache_read_tokens);
                let _ = event_tx.try_send(RunEvent::UsageUpdated {
                    run_id: run.id.clone(),
                    usage: run.usage,
                });
            }
            if val.get("is_error").and_then(Value::as_bool).unwrap_or(false) {
                *stop_reason = StopReason::Error;
            }
            if let Some(res) = val.get("result").and_then(Value::as_str)
                && !res.is_empty()
            {
                if accumulated_text.trim().is_empty() {
                    let _ = event_tx.try_send(RunEvent::ModelText {
                        run_id: run.id.clone(),
                        delta: res.to_owned(),
                    });
                }
                *final_result_text = Some(res.to_owned());
            }
        }
        _ => {}
    }
}

fn summarize_tool_input(input: Option<&Value>) -> String {
    let Some(val) = input else {
        return String::new();
    };
    // Highlight the most informative parameter (file_path, command, pattern, query).
    for key in ["file_path", "path", "command", "pattern", "query", "url"] {
        if let Some(s) = val.get(key).and_then(Value::as_str) {
            return truncate_str(s, 120);
        }
    }
    truncate_str(&val.to_string(), 120)
}

fn summarize_tool_result(content: Option<&Value>) -> String {
    let Some(val) = content else {
        return "ok".into();
    };
    if let Some(s) = val.as_str() {
        return truncate_str(s.trim(), 160);
    }
    if let Some(arr) = val.as_array() {
        let joined: String = arr
            .iter()
            .filter_map(|item| item.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join(" ");
        if !joined.is_empty() {
            return truncate_str(joined.trim(), 160);
        }
    }
    truncate_str(&val.to_string(), 160)
}

fn truncate_str(s: &str, max: usize) -> String {
    let one_line = s.replace(['\r', '\n'], " ");
    if one_line.len() <= max {
        return one_line;
    }
    let mut end = max;
    while end > 0 && !one_line.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...", &one_line[..end])
}

/// Runs a fast single-shot text prompt through the local Claude Code CLI (used by drafting helpers
/// like commit message, PR description, PR review summary, and pipeline failure analysis).
pub async fn run_one_shot_prompt(system: &str, user_prompt: &str, cwd: &Path) -> Result<String> {
    let cli_exe = find_claude_cli().ok_or(Error::ClaudeCodeNotFound)?;
    let args = vec![
        "-p".to_owned(),
        "--input-format".to_owned(),
        "stream-json".to_owned(),
        "--output-format".to_owned(),
        "stream-json".to_owned(),
        "--verbose".to_owned(),
        "--permission-mode".to_owned(),
        "plan".to_owned(),
        "--append-system-prompt".to_owned(),
        system.to_owned(),
    ];
    let mut cmd = build_cli_command(&cli_exe, &args, cwd);
    let mut child = cmd
        .spawn()
        .map_err(|e| Error::Http(format!("Failed to launch Claude Code CLI: {e}")))?;

    let payload = format_stream_json_user_input(user_prompt, &[]);
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(payload.as_bytes()).await;
        let _ = stdin.flush().await;
        drop(stdin);
    }

    let output = child
        .wait_with_output()
        .await
        .map_err(|e| Error::Http(format!("Claude Code CLI failed: {e}")))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut final_text = String::new();
    for line in stdout.lines() {
        let Ok(val) = serde_json::from_str::<Value>(line.trim()) else {
            continue;
        };
        if val.get("type").and_then(Value::as_str) == Some("result") {
            if let Some(res) = val.get("result").and_then(Value::as_str) {
                final_text = res.trim().to_owned();
            }
            if val.get("is_error").and_then(Value::as_bool).unwrap_or(false) {
                return Err(Error::Http(if final_text.is_empty() {
                    "Claude Code CLI returned an error".into()
                } else {
                    final_text
                }));
            }
        }
    }

    if !final_text.is_empty() {
        return Ok(final_text);
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    Err(Error::Http(format!(
        "Claude Code CLI returned no output: {}",
        stderr.trim()
    )))
}
