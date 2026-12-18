//! Autonomous AI run engine (contracts/agent-tools.md §4, FR-008 – FR-010c).
//!
//! Runs Claude in a manual tool-use loop inside an isolated Git worktree, enforcing policy P1–P8,
//! budgets (steps / minutes / tokens), no-progress detection, live Stop within 2 s, plan approval,
//! and follow-up continuation on the same worktree.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chimp_core::commands::CommandRule;
use chimp_core::history::HistoryStore;
use chimp_core::plan::{AiPlan, PlanStatus};
use chimp_core::project::Project;
use chimp_core::review::RunReview;
use chimp_core::run::{
    AiRun, ApprovalDecision, RunEvent, RunStep, RunStepKind, StopReason, now_ms,
};
use chimp_core::session::{ContextItem, ReferenceRepo};
use chimp_git::{Git, compute_run_diff};
use serde_json::{Value, json};
use tokio::sync::{mpsc, watch};

use crate::claude::{
    ClaudeClient, Effort, ImageAttachment, Message, MessagesRequest, ModelStopReason, ToolUseCall,
    default_max_tokens,
};
use crate::policy::{PolicyDecision, PolicyEngine};
use crate::prompt::{build_initial_user_message, build_system_prompt};
use crate::tools::command::{CommandArgs, run_command};
use crate::tools::{AdoToolProvider, all_tool_definitions, control, files};
use crate::Result;

/// How long an untouched proposed plan waits before auto-approving (FR-008).
pub const PLAN_AUTO_APPROVE_DELAY: Duration = Duration::from_secs(6);

/// Commands sent from the UI to a live run.
#[derive(Debug, Clone)]
pub enum RunControl {
    /// Respond to a pending [`ApprovalRequest`].
    ResolveApproval {
        /// Request id.
        request_id: String,
        /// Developer decision.
        decision: ApprovalDecision,
    },
    /// Respond to a proposed plan (`report_plan`).
    ResolvePlan(PlanDecision),
    /// Immediately stop the run (FR-010b).
    Stop,
}

/// Developer response to a proposed plan.
#[derive(Debug, Clone)]
pub enum PlanDecision {
    /// Proceed as proposed.
    Approve,
    /// Proceed with an edited plan.
    Edit(AiPlan),
    /// Reject and stop the run.
    Reject,
}

/// Configuration for launching a run.
pub struct RunLaunch {
    /// Opened project.
    pub project: Project,
    /// Owning session id.
    pub session_id: String,
    /// Developer's prompt.
    pub prompt: String,
    /// Pinned context items.
    pub context_items: Vec<ContextItem>,
    /// Screenshot / image attachments sent as Claude Vision blocks.
    pub images: Vec<ImageAttachment>,
    /// Read-only sibling reference repositories Claude may inspect.
    pub reference_repos: Vec<ReferenceRepo>,
    /// Acceptance criteria (from linked work item, if any).
    pub acceptance_criteria: Vec<String>,
    /// Directory under which isolated worktrees are created (`%LOCALAPPDATA%\ChimpIDE\runs`).
    pub runs_dir: PathBuf,
    /// Session history JSONL store (FR-014).
    pub history: HistoryStore,
    /// Optional read-only Azure DevOps tool provider.
    pub ado: Option<Arc<dyn AdoToolProvider>>,
    /// Existing run to continue on the same worktree (follow-up instructions).
    pub continue_run: Option<AiRun>,
    /// Existing conversation history when continuing a run.
    pub prior_messages: Vec<Message>,
    /// Delay before auto-approving an untouched plan (overrideable in tests).
    pub plan_auto_approve_delay: Duration,
}

/// Handle returned to the UI to control and observe a running [`AiRun`].
pub struct RunHandle {
    /// Run id.
    pub run_id: String,
    /// Isolated worktree path.
    pub worktree_path: PathBuf,
    /// Run branch name.
    pub run_branch: String,
    /// Base commit SHA on developer's branch.
    pub base_commit: String,
    /// Ordered event receiver (UI subscribes to this).
    pub events: async_channel::Receiver<RunEvent>,
    control_tx: mpsc::UnboundedSender<RunControl>,
    cancel_tx: watch::Sender<bool>,
}

impl RunHandle {
    pub(crate) fn new(
        run_id: String,
        worktree_path: PathBuf,
        run_branch: String,
        base_commit: String,
        events: async_channel::Receiver<RunEvent>,
        control_tx: mpsc::UnboundedSender<RunControl>,
        cancel_tx: watch::Sender<bool>,
    ) -> Self {
        Self {
            run_id,
            worktree_path,
            run_branch,
            base_commit,
            events,
            control_tx,
            cancel_tx,
        }
    }

    /// Sends an approval decision to the paused run.
    pub fn resolve_approval(&self, request_id: String, decision: ApprovalDecision) {
        let _ = self
            .control_tx
            .send(RunControl::ResolveApproval {
                request_id,
                decision,
            });
    }

    /// Sends a plan decision (approve/edit/reject) to the run.
    pub fn resolve_plan(&self, decision: PlanDecision) {
        let _ = self.control_tx.send(RunControl::ResolvePlan(decision));
    }

    /// Immediately cancels the run (HTTP request + child process tree within 2 s).
    pub fn stop(&self) {
        let _ = self.cancel_tx.send(true);
        let _ = self.control_tx.send(RunControl::Stop);
    }
}

/// Final snapshot returned when the background run task completes.
#[derive(Debug, Clone)]
pub struct CompletedRun {
    /// Final run state.
    pub run: AiRun,
    /// Full conversation messages (retained for follow-up runs).
    pub messages: Vec<Message>,
    /// Claude Code CLI session id (used with `--resume` on follow-up runs).
    pub claude_session_id: Option<String>,
    /// Computed review against the developer's working tree.
    pub review: RunReview,
}

/// Spawns an autonomous AI run on the Tokio runtime and returns both a live [`RunHandle`]
/// and a join handle yielding [`CompletedRun`].
pub fn spawn_run(
    client: ClaudeClient,
    launch: RunLaunch,
) -> Result<(RunHandle, tokio::task::JoinHandle<CompletedRun>)> {
    let dev_git = Git::new(&launch.project.root_path);

    let (mut run, messages) = if let Some(mut existing) = launch.continue_run {
        let _ = existing.continue_followup();
        let mut msgs = launch.prior_messages;
        msgs.push(Message::user_with_images(
            launch.prompt.clone(),
            &launch.images,
        ));
        (existing, msgs)
    } else {
        let label = launch.session_id.chars().take(10).collect::<String>();
        let temp_id = ulid::Ulid::new().to_string();
        let wt = dev_git.create_run_worktree(&launch.runs_dir, &temp_id, &label)?;
        let initial_plan = AiPlan::proposed(Vec::new(), &launch.acceptance_criteria);
        let mut new_run = AiRun::new(
            launch.session_id.clone(),
            initial_plan,
            wt.path,
            wt.branch,
            wt.base_commit,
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
        (
            new_run,
            vec![Message::user_with_images(rendered.message, &launch.images)],
        )
    };

    let (event_tx, event_rx) = async_channel::unbounded();
    let (control_tx, control_rx) = mpsc::unbounded_channel();
    let (cancel_tx, cancel_rx) = watch::channel(false);

    let handle = RunHandle {
        run_id: run.id.clone(),
        worktree_path: run.worktree_path.clone(),
        run_branch: run.run_branch.clone(),
        base_commit: run.base_commit.clone(),
        events: event_rx,
        control_tx,
        cancel_tx,
    };

    let task = tokio::spawn(async move {
        let state = EngineCtx {
            client,
            project: launch.project,
            acceptance_criteria: launch.acceptance_criteria,
            reference_repos: launch.reference_repos,
            history: launch.history,
            ado: launch.ado,
            event_tx,
            control_rx,
            cancel_rx,
            plan_auto_approve_delay: launch.plan_auto_approve_delay,
        };
        let final_messages = execute_loop(&mut run, messages, state).await;

        let dev_git = Git::new(&run_root_fallback(&run));
        let wt_git = Git::new(&run.worktree_path);
        let (diffs, conflicts) =
            compute_run_diff(&dev_git, &wt_git, &run.base_commit).unwrap_or_default();
        let last_test = run
            .steps
            .iter()
            .rev()
            .find(|s| s.tool.as_deref() == Some("run_command"))
            .map(|s| s.result_summary.clone());
        let review = RunReview::new(run.id.clone(), diffs, conflicts, None, last_test);

        CompletedRun {
            run,
            messages: final_messages,
            claude_session_id: None,
            review,
        }
    });

    Ok((handle, task))
}

pub(crate) fn run_root_fallback(run: &AiRun) -> PathBuf {
    // Derive main repo root from git worktree common-dir when available.
    let wt_git = Git::new(&run.worktree_path);
    if let Ok(common) = wt_git.run(&["rev-parse", "--git-common-dir"]) {
        let p = PathBuf::from(common.trim());
        let abs = if p.is_absolute() {
            p
        } else {
            run.worktree_path.join(p)
        };
        if let Some(parent) = abs.parent() {
            return parent.to_path_buf();
        }
    }
    run.worktree_path.clone()
}

struct EngineCtx {
    client: ClaudeClient,
    project: Project,
    acceptance_criteria: Vec<String>,
    reference_repos: Vec<ReferenceRepo>,
    history: HistoryStore,
    ado: Option<Arc<dyn AdoToolProvider>>,
    event_tx: async_channel::Sender<RunEvent>,
    control_rx: mpsc::UnboundedReceiver<RunControl>,
    cancel_rx: watch::Receiver<bool>,
    plan_auto_approve_delay: Duration,
}

impl EngineCtx {
    async fn emit(&self, event: RunEvent) {
        let _ = self.history.append(&event);
        let _ = self.event_tx.send(event).await;
    }

    fn is_cancelled(&self) -> bool {
        *self.cancel_rx.borrow()
    }
}

async fn execute_loop(
    run: &mut AiRun,
    mut messages: Vec<Message>,
    mut ctx: EngineCtx,
) -> Vec<Message> {
    let started_at = Instant::now();
    let system_prompt = build_system_prompt(ctx.project.ai_instructions.as_deref());
    let tools = all_tool_definitions(ctx.ado.is_some(), !ctx.reference_repos.is_empty());
    let mut policy = PolicyEngine::new(
        run.mode,
        run.worktree_path.clone(),
        ctx.project.allowed_commands(),
        ctx.project.config.ai.clone(),
    );

    ctx.emit(RunEvent::RunStarted {
        run_id: run.id.clone(),
        plan: run.plan.clone(),
        budget: run.budget,
        worktree_path: run.worktree_path.clone(),
        run_branch: run.run_branch.clone(),
    })
    .await;

    let mut warned_steps = false;
    let mut warned_minutes = false;
    let mut warned_tokens = false;

    // No-progress trackers (data-model.md AiRun rules)
    let mut last_failed_call: Option<(String, String)> = None;
    let mut same_failed_call_streak: u32 = 0;
    let mut last_test_failure_sig: Option<String> = None;
    let mut same_test_failure_streak: u32 = 0;
    let mut last_build_test: Option<String> = None;

    loop {
        if ctx.is_cancelled() {
            stop_run(run, &ctx, StopReason::StoppedByUser, None).await;
            return messages;
        }

        run.usage.elapsed_secs = started_at.elapsed().as_secs();
        check_budget_warnings(
            run,
            &ctx,
            &mut warned_steps,
            &mut warned_minutes,
            &mut warned_tokens,
        )
        .await;

        if let Some(reason) = budget_exceeded_reason(run) {
            stop_run(run, &ctx, StopReason::BudgetExceeded, Some(reason)).await;
            return messages;
        }

        let req = MessagesRequest {
            model: ctx.project.config.ai.model.clone(),
            system: system_prompt.clone(),
            tools: tools.clone(),
            messages: messages.clone(),
            effort: Effort::High,
            task_budget_tokens: Some(run.budget.max_tokens),
            enable_compaction: true,
            max_tokens: default_max_tokens(),
        };

        let tx_text = ctx.event_tx.clone();
        let run_id_text = run.id.clone();
        let mut cancel_watch = ctx.cancel_rx.clone();

        let turn_res = tokio::select! {
            res = ctx.client.send_streaming(&req, move |delta| {
                let _ = tx_text.try_send(RunEvent::ModelText {
                    run_id: run_id_text.clone(),
                    delta: delta.to_owned(),
                });
            }) => Some(res),
            () = wait_cancel(&mut cancel_watch) => None,
        };

        let Some(turn_res) = turn_res else {
            stop_run(run, &ctx, StopReason::StoppedByUser, None).await;
            return messages;
        };

        let turn = match turn_res {
            Ok(t) => t,
            Err(e) => {
                stop_run(run, &ctx, StopReason::Error, Some(e.to_string())).await;
                return messages;
            }
        };

        run.usage.steps += 1;
        run.usage.input_tokens += turn.usage.input_tokens;
        run.usage.output_tokens += turn.usage.output_tokens;
        run.usage.cache_read_tokens += turn.usage.cache_read_tokens;
        run.usage.elapsed_secs = started_at.elapsed().as_secs();

        ctx.emit(RunEvent::UsageUpdated {
            run_id: run.id.clone(),
            usage: run.usage,
        })
        .await;

        if !turn.content.is_empty() {
            messages.push(Message {
                role: "assistant".into(),
                content: turn.content.clone(),
            });
        }

        // Stop-reason handling checked BEFORE any tool runs (contracts/agent-tools.md §1).
        match &turn.stop_reason {
            ModelStopReason::EndTurn => {
                let summary = if turn.text.trim().is_empty() {
                    "Run completed.".into()
                } else {
                    turn.text.clone()
                };
                finish_ready_for_review(run, &ctx, summary, last_build_test).await;
                return messages;
            }
            ModelStopReason::MaxTokens => {
                // Never execute a truncated tool input; ask model to continue.
                messages.push(Message::user_text(
                    "Your response hit max_tokens and was truncated. Continue cleanly without repeating completed work.",
                ));
                continue;
            }
            ModelStopReason::PauseTurn => {
                continue;
            }
            ModelStopReason::Refusal => {
                stop_run(
                    run,
                    &ctx,
                    StopReason::Refused,
                    turn.stop_details
                        .or_else(|| Some("Model refused the request.".into())),
                )
                .await;
                return messages;
            }
            ModelStopReason::ToolUse | ModelStopReason::Other(_) => {}
        }

        if turn.tool_uses.is_empty() {
            finish_ready_for_review(run, &ctx, turn.text, last_build_test).await;
            return messages;
        }

        // Execute tool calls and collect all tool_result blocks into one user message.
        let mut tool_results = Vec::new();
        for call in &turn.tool_uses {
            if ctx.is_cancelled() {
                stop_run(run, &ctx, StopReason::StoppedByUser, None).await;
                return messages;
            }

            let step_idx = u64::try_from(run.steps.len()).unwrap_or(0) + 1;
            let input_summary = summarize_tool_input(call);
            ctx.emit(RunEvent::ToolCallStarted {
                run_id: run.id.clone(),
                step: step_idx,
                tool: call.name.clone(),
                input_summary: input_summary.clone(),
            })
            .await;

            let t0 = Instant::now();
            let outcome = execute_one_tool(
                run,
                call,
                &mut policy,
                &mut ctx,
                &mut last_build_test,
            )
            .await;
            let duration_ms = u64::try_from(t0.elapsed().as_millis()).unwrap_or(u64::MAX);

            match outcome {
                ToolExec::Finished {
                    summary,
                    result_block,
                } => {
                    tool_results.push(result_block);
                    ctx.emit(RunEvent::ToolCallFinished {
                        run_id: run.id.clone(),
                        step: step_idx,
                        tool: call.name.clone(),
                        is_error: false,
                        result_summary: "Run finished".into(),
                        duration_ms,
                    })
                    .await;
                    messages.push(Message::tool_results(tool_results));
                    finish_ready_for_review(run, &ctx, summary, last_build_test).await;
                    return messages;
                }
                ToolExec::Stopped(reason, msg) => {
                    stop_run(run, &ctx, reason, msg).await;
                    return messages;
                }
                ToolExec::Result {
                    output,
                    is_error,
                    test_failure_sig,
                } => {
                    let result_summary = compact_summary(&output);
                    run.steps.push(RunStep {
                        index: step_idx,
                        at_ms: now_ms(),
                        kind: RunStepKind::ToolCall,
                        tool: Some(call.name.clone()),
                        input_summary,
                        result_summary: result_summary.clone(),
                        is_error,
                        duration_ms,
                    });
                    ctx.emit(RunEvent::ToolCallFinished {
                        run_id: run.id.clone(),
                        step: step_idx,
                        tool: call.name.clone(),
                        is_error,
                        result_summary,
                        duration_ms,
                    })
                    .await;

                    tool_results.push(json!({
                        "type": "tool_result",
                        "tool_use_id": call.id,
                        "content": output,
                        "is_error": is_error,
                    }));

                    // No-progress detection: 3 identical failing calls
                    if is_error {
                        let sig = (call.name.clone(), call.input.to_string());
                        if last_failed_call.as_ref() == Some(&sig) {
                            same_failed_call_streak += 1;
                        } else {
                            last_failed_call = Some(sig);
                            same_failed_call_streak = 1;
                        }
                        if same_failed_call_streak >= 3 {
                            stop_run(
                                run,
                                &ctx,
                                StopReason::NoProgress,
                                Some(format!(
                                    "Stopped: `{}` failed 3 times in a row with identical arguments.",
                                    call.name
                                )),
                            )
                            .await;
                            return messages;
                        }
                    } else {
                        last_failed_call = None;
                        same_failed_call_streak = 0;
                    }

                    // No-progress detection: 5 consecutive identical failing test runs
                    if let Some(sig) = test_failure_sig {
                        if last_test_failure_sig.as_deref() == Some(sig.as_str()) {
                            same_test_failure_streak += 1;
                        } else {
                            last_test_failure_sig = Some(sig);
                            same_test_failure_streak = 1;
                        }
                        if same_test_failure_streak >= 5 {
                            stop_run(
                                run,
                                &ctx,
                                StopReason::NoProgress,
                                Some("Stopped: 5 consecutive test runs produced identical failures.".into()),
                            )
                            .await;
                            return messages;
                        }
                    }
                }
            }
        }

        messages.push(Message::tool_results(tool_results));
    }
}

enum ToolExec {
    Result {
        output: String,
        is_error: bool,
        test_failure_sig: Option<String>,
    },
    Finished {
        summary: String,
        result_block: Value,
    },
    Stopped(StopReason, Option<String>),
}

async fn execute_one_tool(
    run: &mut AiRun,
    call: &ToolUseCall,
    policy: &mut PolicyEngine,
    ctx: &mut EngineCtx,
    last_build_test: &mut Option<String>,
) -> ToolExec {
    if call.input.get("__parse_error").is_some() {
        return ToolExec::Result {
            output: "invalid JSON tool input".into(),
            is_error: true,
            test_failure_sig: None,
        };
    }

    match call.name.as_str() {
        "list_files" => {
            let sub = call.input.get("path").and_then(Value::as_str).unwrap_or("");
            if !sub.is_empty()
                && let Some(err) = enforce_policy(run, policy.check_file_read(sub), policy, ctx).await
            {
                return err;
            }
            match files::list_files(&run.worktree_path, &call.input, &ctx.project.config.ai) {
                Ok(out) => ToolExec::Result {
                    output: out,
                    is_error: false,
                    test_failure_sig: None,
                },
                Err(e) => ToolExec::Result {
                    output: e,
                    is_error: true,
                    test_failure_sig: None,
                },
            }
        }
        "search_code" => match files::search_code(&run.worktree_path, &call.input, &ctx.project.config.ai) {
            Ok(out) => ToolExec::Result {
                output: out,
                is_error: false,
                test_failure_sig: None,
            },
            Err(e) => ToolExec::Result {
                output: e,
                is_error: true,
                test_failure_sig: None,
            },
        },
        "read_file" => {
            let path = call.input.get("path").and_then(Value::as_str).unwrap_or("");
            if let Some(err) = enforce_policy(run, policy.check_file_read(path), policy, ctx).await {
                return err;
            }
            match files::read_file(&run.worktree_path, &call.input) {
                Ok(out) => ToolExec::Result {
                    output: out,
                    is_error: false,
                    test_failure_sig: None,
                },
                Err(e) => ToolExec::Result {
                    output: e,
                    is_error: true,
                    test_failure_sig: None,
                },
            }
        }
        "list_reference_files" | "search_reference_code" | "read_reference_file" => {
            let repo_name = call.input.get("repo").and_then(Value::as_str).unwrap_or("");
            let Some(ref_repo) = ctx
                .reference_repos
                .iter()
                .find(|r| r.name.eq_ignore_ascii_case(repo_name))
            else {
                let names: Vec<&str> = ctx.reference_repos.iter().map(|r| r.name.as_str()).collect();
                return ToolExec::Result {
                    output: format!(
                        "reference repo `{repo_name}` is not attached (available: {})",
                        names.join(", ")
                    ),
                    is_error: true,
                    test_failure_sig: None,
                };
            };
            let res = match call.name.as_str() {
                "list_reference_files" => {
                    files::list_files(&ref_repo.root_path, &call.input, &ctx.project.config.ai)
                }
                "search_reference_code" => {
                    files::search_code(&ref_repo.root_path, &call.input, &ctx.project.config.ai)
                }
                _ => {
                    let path = call.input.get("path").and_then(Value::as_str).unwrap_or("");
                    if ctx.project.config.ai.is_excluded(path) {
                        Err(format!("path `{path}` is excluded by secrets/exclusion rules"))
                    } else {
                        files::read_file(&ref_repo.root_path, &call.input)
                    }
                }
            };
            match res {
                Ok(out) => ToolExec::Result {
                    output: out,
                    is_error: false,
                    test_failure_sig: None,
                },
                Err(e) => ToolExec::Result {
                    output: e,
                    is_error: true,
                    test_failure_sig: None,
                },
            }
        }
        "edit_file" | "write_file" | "delete_file" => {
            let path = call.input.get("path").and_then(Value::as_str).unwrap_or("");
            if let Some(err) = enforce_policy(run, policy.check_file_write(path), policy, ctx).await {
                return err;
            }
            let res = match call.name.as_str() {
                "edit_file" => files::edit_file(&run.worktree_path, &call.input),
                "write_file" => files::write_file(&run.worktree_path, &call.input),
                _ => files::delete_file(&run.worktree_path, &call.input),
            };
            match res {
                Ok(outcome) => {
                    if let Some((changed_path, kind)) = outcome.changed {
                        ctx.emit(RunEvent::FileChanged {
                            run_id: run.id.clone(),
                            path: changed_path,
                            kind,
                        })
                        .await;
                    }
                    ToolExec::Result {
                        output: outcome.output,
                        is_error: false,
                        test_failure_sig: None,
                    }
                }
                Err(e) => ToolExec::Result {
                    output: e,
                    is_error: true,
                    test_failure_sig: None,
                },
            }
        }
        "run_command" => {
            let args = match CommandArgs::parse(&call.input) {
                Ok(a) => a,
                Err(e) => {
                    return ToolExec::Result {
                        output: e,
                        is_error: true,
                        test_failure_sig: None,
                    };
                }
            };
            let decision = policy.check_command(&args.program, &args.args, &run.worktree_path);
            if let Some(err) = enforce_policy(run, decision, policy, ctx).await {
                return err;
            }
            let mut cancel_rx = ctx.cancel_rx.clone();
            match run_command(
                &run.worktree_path,
                &args,
                &ctx.project.config.build.test_results_glob,
                &mut cancel_rx,
            )
            .await
            {
                Ok(out) => {
                    if *cancel_rx.borrow() {
                        return ToolExec::Stopped(StopReason::StoppedByUser, None);
                    }
                    if let Some(summary) = out.test_summary {
                        *last_build_test = Some(summary);
                    } else if let Some(code) = out.exit_code {
                        *last_build_test = Some(format!(
                            "{} {} → exit {code}",
                            args.program,
                            args.args.join(" ")
                        ));
                    }
                    ToolExec::Result {
                        output: out.rendered,
                        is_error: out.is_error,
                        test_failure_sig: out.test_failure_signature,
                    }
                }
                Err(e) => ToolExec::Result {
                    output: e,
                    is_error: true,
                    test_failure_sig: None,
                },
            }
        }
        "report_plan" => match control::parse_plan(&call.input, &ctx.acceptance_criteria) {
            Ok(mut plan) => {
                run.plan = plan.clone();
                ctx.emit(RunEvent::PlanProposed {
                    run_id: run.id.clone(),
                    plan: plan.clone(),
                })
                .await;

                // Wait for developer edit/reject or auto-approve after delay (FR-008).
                let decision = wait_for_plan_decision(ctx).await;
                match decision {
                    Ok(PlanDecision::Approve) => {
                        plan.approve();
                        run.plan = plan;
                        ToolExec::Result {
                            output: "approved".into(),
                            is_error: false,
                            test_failure_sig: None,
                        }
                    }
                    Ok(PlanDecision::Edit(mut edited)) => {
                        edited.status = PlanStatus::Edited;
                        run.plan = edited.clone();
                        let json_plan = serde_json::to_string(&edited).unwrap_or_default();
                        ToolExec::Result {
                            output: format!("edited: {json_plan}"),
                            is_error: false,
                            test_failure_sig: None,
                        }
                    }
                    Ok(PlanDecision::Reject) => {
                        plan.reject();
                        run.plan = plan;
                        ToolExec::Stopped(
                            StopReason::StoppedByUser,
                            Some("Plan rejected by developer.".into()),
                        )
                    }
                    Err(()) => ToolExec::Stopped(StopReason::StoppedByUser, None),
                }
            }
            Err(e) => ToolExec::Result {
                output: e,
                is_error: true,
                test_failure_sig: None,
            },
        },
        "finish_run" => match control::parse_finish(&call.input) {
            Ok(summary) => ToolExec::Finished {
                summary,
                result_block: json!({
                    "type": "tool_result",
                    "tool_use_id": call.id,
                    "content": "ok",
                    "is_error": false,
                }),
            },
            Err(e) => ToolExec::Result {
                output: e,
                is_error: true,
                test_failure_sig: None,
            },
        },
        "get_work_item" => {
            let Some(ado) = &ctx.ado else {
                return ToolExec::Result {
                    output: "Azure DevOps is not connected.".into(),
                    is_error: true,
                    test_failure_sig: None,
                };
            };
            let Some(id) = call.input.get("id").and_then(Value::as_u64) else {
                return ToolExec::Result {
                    output: "missing integer field `id`".into(),
                    is_error: true,
                    test_failure_sig: None,
                };
            };
            match ado.get_work_item(id).await {
                Ok(md) => ToolExec::Result {
                    output: md,
                    is_error: false,
                    test_failure_sig: None,
                },
                Err(e) => ToolExec::Result {
                    output: e,
                    is_error: true,
                    test_failure_sig: None,
                },
            }
        }
        "get_pr_threads" => {
            let Some(ado) = &ctx.ado else {
                return ToolExec::Result {
                    output: "Azure DevOps is not connected.".into(),
                    is_error: true,
                    test_failure_sig: None,
                };
            };
            let Some(pr_id) = call.input.get("pr_id").and_then(Value::as_u64) else {
                return ToolExec::Result {
                    output: "missing integer field `pr_id`".into(),
                    is_error: true,
                    test_failure_sig: None,
                };
            };
            match ado.get_pr_threads(pr_id).await {
                Ok(md) => ToolExec::Result {
                    output: md,
                    is_error: false,
                    test_failure_sig: None,
                },
                Err(e) => ToolExec::Result {
                    output: e,
                    is_error: true,
                    test_failure_sig: None,
                },
            }
        }
        "get_pipeline_failure" => {
            let Some(ado) = &ctx.ado else {
                return ToolExec::Result {
                    output: "Azure DevOps is not connected.".into(),
                    is_error: true,
                    test_failure_sig: None,
                };
            };
            let Some(build_id) = call.input.get("build_id").and_then(Value::as_u64) else {
                return ToolExec::Result {
                    output: "missing integer field `build_id`".into(),
                    is_error: true,
                    test_failure_sig: None,
                };
            };
            match ado.get_pipeline_failure(build_id).await {
                Ok(md) => ToolExec::Result {
                    output: md,
                    is_error: false,
                    test_failure_sig: None,
                },
                Err(e) => ToolExec::Result {
                    output: e,
                    is_error: true,
                    test_failure_sig: None,
                },
            }
        }
        unknown => ToolExec::Result {
            output: format!("unknown tool `{unknown}`"),
            is_error: true,
            test_failure_sig: None,
        },
    }
}

async fn enforce_policy(
    run: &mut AiRun,
    decision: PolicyDecision,
    policy: &mut PolicyEngine,
    ctx: &mut EngineCtx,
) -> Option<ToolExec> {
    match decision {
        PolicyDecision::Allow => None,
        PolicyDecision::Block(msg) => Some(ToolExec::Result {
            output: msg,
            is_error: true,
            test_failure_sig: None,
        }),
        PolicyDecision::Ask(req) => {
            let req_id = req.id.clone();
            let _ = run.request_approval(req.clone());
            ctx.emit(RunEvent::ApprovalRequested {
                run_id: run.id.clone(),
                request: req.clone(),
            })
            .await;

            let decision = wait_for_approval(ctx, &req_id).await;
            match decision {
                Ok(dec) => {
                    let _ = run.resolve_approval(dec);
                    ctx.emit(RunEvent::ApprovalResolved {
                        run_id: run.id.clone(),
                        request_id: req_id,
                        decision: dec,
                    })
                    .await;
                    match dec {
                        ApprovalDecision::ApprovedOnce => None,
                        ApprovalDecision::ApprovedForRun => {
                            if req.can_approve_for_run
                                && let Some(program) = req.program
                            {
                                policy.grant_for_run(CommandRule {
                                    program,
                                    args_prefix: req.args_prefix,
                                });
                            }
                            None
                        }
                        ApprovalDecision::Denied => Some(ToolExec::Result {
                            output: "denied by developer".into(),
                            is_error: true,
                            test_failure_sig: None,
                        }),
                    }
                }
                Err(()) => Some(ToolExec::Stopped(StopReason::StoppedByUser, None)),
            }
        }
    }
}

async fn wait_for_approval(
    ctx: &mut EngineCtx,
    request_id: &str,
) -> std::result::Result<ApprovalDecision, ()> {
    let mut cancel = ctx.cancel_rx.clone();
    loop {
        tokio::select! {
            msg = ctx.control_rx.recv() => {
                match msg {
                    Some(RunControl::ResolveApproval { request_id: id, decision }) if id == request_id => {
                        return Ok(decision);
                    }
                    Some(RunControl::Stop) | None => return Err(()),
                    _ => {}
                }
            }
            () = wait_cancel(&mut cancel) => return Err(()),
        }
    }
}

async fn wait_for_plan_decision(ctx: &mut EngineCtx) -> std::result::Result<PlanDecision, ()> {
    let mut cancel = ctx.cancel_rx.clone();
    let delay = ctx.plan_auto_approve_delay;
    if delay.is_zero() {
        return Ok(PlanDecision::Approve);
    }
    let sleep = tokio::time::sleep(delay);
    tokio::pin!(sleep);
    loop {
        tokio::select! {
            () = &mut sleep => return Ok(PlanDecision::Approve),
            msg = ctx.control_rx.recv() => {
                match msg {
                    Some(RunControl::ResolvePlan(d)) => return Ok(d),
                    Some(RunControl::Stop) | None => return Err(()),
                    _ => {}
                }
            }
            () = wait_cancel(&mut cancel) => return Err(()),
        }
    }
}

async fn wait_cancel(rx: &mut watch::Receiver<bool>) {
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

async fn check_budget_warnings(
    run: &AiRun,
    ctx: &EngineCtx,
    warned_steps: &mut bool,
    warned_minutes: &mut bool,
    warned_tokens: &mut bool,
) {
    let pct = |used: u64, limit: u64| -> u8 {
        if limit == 0 {
            return 100;
        }
        u8::try_from((used.saturating_mul(100)) / limit).unwrap_or(100)
    };
    let steps_pct = pct(run.usage.steps, run.budget.max_steps);
    if !*warned_steps && steps_pct >= 80 {
        *warned_steps = true;
        ctx.emit(RunEvent::BudgetWarning {
            run_id: run.id.clone(),
            which: "steps".into(),
            percent_used: steps_pct,
        })
        .await;
    }
    let mins_pct = pct(run.usage.elapsed_secs, run.budget.max_minutes.saturating_mul(60));
    if !*warned_minutes && mins_pct >= 80 {
        *warned_minutes = true;
        ctx.emit(RunEvent::BudgetWarning {
            run_id: run.id.clone(),
            which: "minutes".into(),
            percent_used: mins_pct,
        })
        .await;
    }
    let tok_pct = pct(run.usage.total_tokens(), run.budget.max_tokens);
    if !*warned_tokens && tok_pct >= 80 {
        *warned_tokens = true;
        ctx.emit(RunEvent::BudgetWarning {
            run_id: run.id.clone(),
            which: "tokens".into(),
            percent_used: tok_pct,
        })
        .await;
    }
}

fn budget_exceeded_reason(run: &AiRun) -> Option<String> {
    if run.usage.steps >= run.budget.max_steps {
        return Some(format!(
            "Step budget reached ({} / {} steps).",
            run.usage.steps, run.budget.max_steps
        ));
    }
    let max_secs = run.budget.max_minutes.saturating_mul(60);
    if run.usage.elapsed_secs >= max_secs {
        return Some(format!(
            "Time budget reached ({} min).",
            run.budget.max_minutes
        ));
    }
    if run.usage.total_tokens() >= run.budget.max_tokens {
        return Some(format!(
            "Token budget reached ({} / {} tokens).",
            run.usage.total_tokens(),
            run.budget.max_tokens
        ));
    }
    None
}

async fn stop_run(
    run: &mut AiRun,
    ctx: &EngineCtx,
    reason: StopReason,
    summary: Option<String>,
) {
    let _ = run.stop(reason, summary.clone());
    ctx.emit(RunEvent::RunStopped {
        run_id: run.id.clone(),
        stop_reason: reason,
        summary,
    })
    .await;
}

async fn finish_ready_for_review(
    run: &mut AiRun,
    ctx: &EngineCtx,
    summary: String,
    last_build_test: Option<String>,
) {
    let _ = run.finish(summary.clone());
    let wt_git = Git::new(&run.worktree_path);
    let files_changed = wt_git
        .status()
        .map_or(0, |s| s.entries.len());
    ctx.emit(RunEvent::RunReadyForReview {
        run_id: run.id.clone(),
        summary,
        files_changed,
        last_build_test,
    })
    .await;
}

fn summarize_tool_input(call: &ToolUseCall) -> String {
    match call.name.as_str() {
        "read_file" | "edit_file" | "write_file" | "delete_file" => call
            .input
            .get("path")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        "list_files" => call
            .input
            .get("glob")
            .or_else(|| call.input.get("path"))
            .and_then(Value::as_str)
            .unwrap_or(".")
            .to_owned(),
        "search_code" => call
            .input
            .get("pattern")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        "run_command" => {
            let prog = call.input.get("program").and_then(Value::as_str).unwrap_or("");
            let args: Vec<&str> = call
                .input
                .get("args")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            if args.is_empty() {
                prog.to_owned()
            } else {
                format!("{prog} {}", args.join(" "))
            }
        }
        _ => compact_summary(&call.input.to_string()),
    }
}

fn compact_summary(text: &str) -> String {
    let first = text.lines().next().unwrap_or("").trim();
    if first.len() <= 140 {
        first.to_owned()
    } else {
        let mut end = 137;
        while !first.is_char_boundary(end) {
            end -= 1;
        }
        format!("{}...", &first[..end])
    }
}
