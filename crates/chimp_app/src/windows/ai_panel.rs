//! AI Assistant tool window (FR-007 – FR-015, FR-032):
//! flat JetBrains-native layout with prompt input (`Ctrl+Enter` submit), clipboard screenshot paste
//! (`Ctrl+V` / `+ Paste Image` / `+ Image File`) sent as native Claude Vision blocks, read-only
//! sibling Reference Repo picker (`+ Ref Repo`), visible context chips, proposed plan, live step
//! log, inline approval strip, Stop button, Open Review, and follow-up continuation.

use std::path::PathBuf;
use std::sync::Arc;

use chimp_ai::claude::{ClaudeAuth, ClaudeClient, ImageAttachment};
use chimp_ai::claude_code::{find_claude_cli, spawn_claude_code_run};
use chimp_ai::engine::{
    CompletedRun, PLAN_AUTO_APPROVE_DELAY, PlanDecision, RunHandle, RunLaunch, spawn_run,
};
use chimp_ai::recovery::{remove_run_snapshot, save_run_snapshot};
use chimp_core::config::AiProvider;
use chimp_core::history::HistoryStore;
use chimp_core::plan::AiPlan;
use chimp_core::project::{Project, sibling_repos};
use chimp_core::review::RunReview;
use chimp_core::run::{
    AiRun, ApprovalDecision, ApprovalKind, ApprovalRequest, RunEvent, RunUsage, StopReason,
};
use chimp_core::secrets::SecretStore;
use chimp_core::session::{ContextItem, ContextItemKind, ReferenceRepo, TaskSession};
use gpui_kit::base::StyledExt;
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent};
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::{
    App, AppContext, ClipboardEntry, Context, Entity, EventEmitter, FocusHandle, Focusable, Image,
    ImageFormat, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, PathPromptOptions,
    Render, SharedString, StatefulInteractiveElement, Styled, Task, TestSupportExt, Window, div,
    img, px, rgb,
};

use super::{accent_strip, badge, button, danger_button, ghost_button, primary_button};
use crate::ado_state::SharedAdo;
use crate::runtime::runtime;
use crate::theme::{
    ACCENT_AI, ACCENT_AMBER, ACCENT_BLUE, ACCENT_RED, BG_CHROME, BG_CONTROL, BG_EDITOR, BG_HOVER,
    BORDER_CONTROL, BORDER_SUBTLE, TEXT_BRIGHT, TEXT_MUTED, TEXT_PRIMARY, TEXT_SUBTLE,
};

/// Events emitted by [`AiPanel`] to [`crate::workspace::Workspace`].
pub enum AiPanelEvent {
    /// Developer clicked "Open Review" (or a run completed ready for review).
    OpenReview {
        /// Completed run snapshot.
        run: AiRun,
        /// Computed diff review.
        review: RunReview,
    },
    /// Developer wants to attach the currently open editor file to context.
    AttachActiveFile,
    /// Open Settings -> AI to configure credentials.
    OpenSettings,
}

#[derive(Debug, Clone)]
struct StepLogEntry {
    step: u64,
    tool: String,
    input: String,
    result: Option<String>,
    is_error: bool,
    duration_ms: Option<u64>,
}

/// One attached screenshot/image waiting to be sent with the next prompt.
#[derive(Clone)]
struct PendingImage {
    attachment: ImageAttachment,
    preview: Arc<Image>,
}

/// The docked AI assistant panel.
pub struct AiPanel {
    project: Project,
    ado: SharedAdo,
    runs_dir: PathBuf,
    claude_cli_available: bool,
    session: TaskSession,
    prompt_input: Entity<TextareaState>,
    ref_filter_input: Entity<InputState>,
    ref_picker_open: bool,
    available_refs: Vec<ReferenceRepo>,
    attached_refs: Vec<ReferenceRepo>,
    attached_images: Vec<PendingImage>,
    next_image_seq: usize,
    active_handle: Option<RunHandle>,
    active_plan: Option<AiPlan>,
    plan_awaiting_confirm: bool,
    pending_approval: Option<ApprovalRequest>,
    streamed_text: String,
    step_log: Vec<StepLogEntry>,
    usage: RunUsage,
    budget_warning: Option<String>,
    status_line: String,
    error_banner: Option<String>,
    last_completed: Option<CompletedRun>,
    acceptance_criteria: Vec<String>,
    _event_task: Option<Task<()>>,
    _join_task: Option<Task<()>>,
    _picker_task: Option<Task<()>>,
    focus: FocusHandle,
}

impl AiPanel {
    /// Creates the AI panel for `project`.
    pub fn new(
        project: Project,
        ado: SharedAdo,
        runs_dir: PathBuf,
        sessions_dir: PathBuf,
        branch: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let prompt_input = cx.new(|cx| TextareaState::new(window, cx));
        let ref_filter_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Filter sibling repos..."));
        let available_refs = sibling_repos(&project.root_path);
        let claude_cli_available = find_claude_cli().is_some();
        let session = TaskSession::new(project.root_path.clone(), branch, &sessions_dir);
        let status_line = if project.config.ai.provider == AiProvider::ClaudeCode && claude_cli_available {
            "Ready (Claude Code)".into()
        } else {
            "Ready".into()
        };
        Self {
            project,
            ado,
            runs_dir,
            claude_cli_available,
            session,
            prompt_input,
            ref_filter_input,
            ref_picker_open: false,
            available_refs,
            attached_refs: Vec::new(),
            attached_images: Vec::new(),
            next_image_seq: 1,
            active_handle: None,
            active_plan: None,
            plan_awaiting_confirm: false,
            pending_approval: None,
            streamed_text: String::new(),
            step_log: Vec::new(),
            usage: RunUsage::default(),
            budget_warning: None,
            status_line,
            error_banner: None,
            last_completed: None,
            acceptance_criteria: Vec::new(),
            _event_task: None,
            _join_task: None,
            _picker_task: None,
            focus: cx.focus_handle(),
        }
    }

    /// Updates project config (after Settings changes).
    pub fn update_project(&mut self, project: Project, cx: &mut Context<Self>) {
        self.project = project;
        cx.notify();
    }

    /// Current active task session.
    #[must_use]
    pub fn session(&self) -> &TaskSession {
        &self.session
    }

    /// Mutable access to the session (for attaching work items / PRs).
    pub fn session_mut(&mut self) -> &mut TaskSession {
        &mut self.session
    }

    /// Adds a context chip, respecting `ai.exclusions` (FR-011, FR-013).
    pub fn add_context_item(&mut self, item: ContextItem, cx: &mut Context<Self>) {
        match self.session.add_context(item, &self.project.config.ai) {
            Ok(()) => self.error_banner = None,
            Err(e) => self.error_banner = Some(e.to_string()),
        }
        cx.notify();
    }

    /// Attaches a sibling repository as a read-only reference repo.
    pub fn attach_reference_repo(&mut self, repo: ReferenceRepo, cx: &mut Context<Self>) {
        if !self.attached_refs.iter().any(|r| r.name == repo.name) {
            self.attached_refs.push(repo);
        }
        self.ref_picker_open = false;
        cx.notify();
    }

    /// Removes a read-only reference repo.
    pub fn remove_reference_repo(&mut self, name: &str, cx: &mut Context<Self>) {
        self.attached_refs.retain(|r| r.name != name);
        cx.notify();
    }

    /// Pastes a screenshot/image from the system clipboard if one is present.
    /// Returns `true` if an image was found and attached.
    pub fn paste_image_from_clipboard(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(clip) = cx.read_from_clipboard() else {
            return false;
        };
        let mut added = false;
        for entry in clip.entries() {
            if let ClipboardEntry::Image(image) = entry {
                let mime = image.format.mime_type();
                if matches!(
                    image.format,
                    ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Webp | ImageFormat::Gif
                ) {
                    let label = format!("Image #{}", self.next_image_seq);
                    self.next_image_seq += 1;
                    let attachment =
                        ImageAttachment::from_bytes(label, mime, image.bytes());
                    self.attached_images.push(PendingImage {
                        attachment,
                        preview: Arc::new(image.clone()),
                    });
                    added = true;
                }
            }
        }
        if added {
            self.error_banner = None;
            cx.notify();
        }
        added
    }

    /// Opens a native file dialog to attach one or more PNG/JPG/WebP/GIF images.
    fn pick_image_files(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Attach Screenshot / Image".into()),
        });
        self._picker_task = Some(cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            let _ = this.update(cx, |panel, cx| {
                for path in paths {
                    let ext = path
                        .extension()
                        .and_then(|e| e.to_str())
                        .map(str::to_ascii_lowercase);
                    let format = match ext.as_deref() {
                        Some("png") => ImageFormat::Png,
                        Some("jpg" | "jpeg") => ImageFormat::Jpeg,
                        Some("webp") => ImageFormat::Webp,
                        Some("gif") => ImageFormat::Gif,
                        _ => continue,
                    };
                    if let Ok(bytes) = std::fs::read(&path) {
                        let label = path
                            .file_name()
                            .map_or_else(|| format!("Image #{}", panel.next_image_seq), |n| {
                                n.to_string_lossy().into_owned()
                            });
                        panel.next_image_seq += 1;
                        let attachment =
                            ImageAttachment::from_bytes(label, format.mime_type(), &bytes);
                        let preview = Arc::new(Image::from_bytes(format, bytes));
                        panel.attached_images.push(PendingImage {
                            attachment,
                            preview,
                        });
                    }
                }
                cx.notify();
            });
        }));
    }

    /// Handles `Ctrl+V` (paste clipboard screenshot) and `Ctrl+Enter` (submit prompt immediately).
    fn on_prompt_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let k = &event.keystroke;
        if k.modifiers.control && !k.modifiers.alt {
            if k.key.eq_ignore_ascii_case("v") && self.paste_image_from_clipboard(cx) {
                cx.stop_propagation();
            } else if k.key == "enter" && self.active_handle.is_none() {
                let continue_existing = self.last_completed.is_some();
                self.start_run(continue_existing, window, cx);
                cx.stop_propagation();
            }
        }
    }

    /// Pins acceptance criteria from a work item for plan traceability.
    pub fn set_acceptance_criteria(&mut self, criteria: Vec<String>) {
        self.acceptance_criteria = criteria;
    }

    /// Pre-fills the prompt box and optionally starts a run immediately.
    pub fn prefill_prompt(
        &mut self,
        text: String,
        auto_start: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.prompt_input
            .update(cx, |t, cx| t.set_value(text, window, cx));
        if auto_start {
            self.start_run(false, window, cx);
        } else {
            let handle = self.prompt_input.focus_handle(cx);
            window.focus(&handle, cx);
        }
        cx.notify();
    }

    /// Stops any active run immediately (`ai.stop_run`, FR-010b).
    pub fn stop_run(&mut self, cx: &mut Context<Self>) {
        if let Some(handle) = &self.active_handle {
            handle.stop();
            self.status_line = "Stopping run...".into();
            cx.notify();
        }
    }

    /// Marks the last completed run as closed and cleans its recovery snapshot.
    pub fn mark_run_closed(&mut self, run_id: &str, cx: &mut Context<Self>) {
        remove_run_snapshot(&self.runs_dir, run_id);
        if self
            .last_completed
            .as_ref()
            .is_some_and(|c| c.run.id == run_id)
        {
            self.last_completed = None;
            self.status_line = "Ready".into();
        }
        cx.notify();
    }

    /// Continues the last completed run with follow-up instructions on the same worktree.
    pub fn continue_with_followup(
        &mut self,
        instructions: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.prompt_input
            .update(cx, |t, cx| t.set_value(instructions, window, cx));
        self.start_run(true, window, cx);
    }

    /// Clears session history JSONL (FR-014).
    pub fn clear_history(&mut self, cx: &mut Context<Self>) {
        let _ = HistoryStore::new(&self.session.history_file).clear();
        self.streamed_text.clear();
        self.step_log.clear();
        self.active_plan = None;
        self.attached_images.clear();
        self.status_line = "History cleared".into();
        cx.notify();
    }

    /// Returns whether a run is currently active.
    #[must_use]
    pub fn is_running(&self) -> bool {
        self.active_handle.is_some()
    }

    /// Starts a new autonomous run (or continues on the existing worktree if `continue_existing`).
    pub fn start_run(
        &mut self,
        continue_existing: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_handle.is_some() {
            self.error_banner = Some("A run is already in progress. Stop it first.".into());
            cx.notify();
            return;
        }
        let prompt = self.prompt_input.read(cx).value().trim().to_owned();
        if prompt.is_empty() && self.attached_images.is_empty() {
            self.error_banner = Some("Describe what you want the AI to build or fix.".into());
            cx.notify();
            return;
        }
        let provider = self.project.config.ai.provider;
        let use_claude_code = provider == AiProvider::ClaudeCode;

        let (continue_run, prior_messages, resume_session_id) = if continue_existing {
            if let Some(prev) = self.last_completed.take() {
                (Some(prev.run), prev.messages, prev.claude_session_id)
            } else {
                (None, Vec::new(), None)
            }
        } else {
            (None, Vec::new(), None)
        };

        let images: Vec<ImageAttachment> = self
            .attached_images
            .drain(..)
            .map(|p| p.attachment)
            .collect();

        let launch = RunLaunch {
            project: self.project.clone(),
            session_id: self.session.id.clone(),
            prompt: if prompt.is_empty() {
                "Inspect the attached screenshot(s) and address the issue shown.".into()
            } else {
                prompt
            },
            context_items: self.session.context_items.clone(),
            images,
            reference_repos: self.attached_refs.clone(),
            acceptance_criteria: self.acceptance_criteria.clone(),
            runs_dir: self.runs_dir.clone(),
            history: HistoryStore::new(&self.session.history_file),
            ado: self.ado.client().map(|_| {
                Arc::new(self.ado.clone()) as Arc<dyn chimp_ai::tools::AdoToolProvider>
            }),
            continue_run,
            prior_messages,
            plan_auto_approve_delay: PLAN_AUTO_APPROVE_DELAY,
        };

        let _guard = runtime().enter();
        let spawn_result = if use_claude_code {
            spawn_claude_code_run(launch, resume_session_id)
        } else {
            match ClaudeAuth::resolve(&SecretStore::default()).and_then(ClaudeClient::new) {
                Ok(client) => spawn_run(client, launch),
                Err(e) => Err(e),
            }
        };

        let (handle, join_handle) = match spawn_result {
            Ok(pair) => pair,
            Err(e) => {
                self.error_banner = Some(format!("Could not start run: {e}"));
                cx.notify();
                return;
            }
        };

        self.error_banner = None;
        self.pending_approval = None;
        self.plan_awaiting_confirm = false;
        self.budget_warning = None;
        if !continue_existing {
            self.streamed_text.clear();
            self.step_log.clear();
            self.active_plan = None;
            self.usage = RunUsage::default();
        } else {
            self.streamed_text.push_str("\n\n--- Follow-up ---\n\n");
        }
        self.status_line = format!("Running ({})", handle.run_branch);
        self.prompt_input
            .update(cx, |t, cx| t.set_value("", window, cx));

        let rx = handle.events.clone();
        self.active_handle = Some(handle);

        self._event_task = Some(cx.spawn(async move |this, cx| {
            while let Ok(event) = rx.recv().await {
                if this
                    .update(cx, |panel, cx| panel.apply_event(event, cx))
                    .is_err()
                {
                    break;
                }
            }
        }));

        let runs_dir = self.runs_dir.clone();
        self._join_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { runtime().block_on(join_handle) })
                .await;
            let _ = this.update(cx, |panel, cx| {
                panel.active_handle = None;
                panel.pending_approval = None;
                panel.plan_awaiting_confirm = false;
                if let Ok(completed) = result {
                    save_run_snapshot(&runs_dir, &completed.run);
                    panel.session.runs.push(completed.run.id.clone());
                    let has_changes = !completed.review.diff.is_empty();
                    let open_evt = AiPanelEvent::OpenReview {
                        run: completed.run.clone(),
                        review: completed.review.clone(),
                    };
                    panel.last_completed = Some(completed);
                    if has_changes {
                        cx.emit(open_evt);
                    }
                }
                cx.notify();
            });
        }));

        cx.notify();
    }

    fn apply_event(&mut self, event: RunEvent, cx: &mut Context<Self>) {
        match event {
            RunEvent::RunStarted {
                run_branch, plan, ..
            } => {
                if !plan.steps.is_empty() {
                    self.active_plan = Some(plan);
                }
                self.status_line = format!("Running ({run_branch})");
            }
            RunEvent::ModelText { delta, .. } => {
                self.streamed_text.push_str(&delta);
            }
            RunEvent::PlanProposed { plan, .. } => {
                self.active_plan = Some(plan);
                self.plan_awaiting_confirm = true;
                self.status_line = "Plan proposed (auto-starts shortly)".into();
            }
            RunEvent::ToolCallStarted {
                step,
                tool,
                input_summary,
                ..
            } => {
                self.plan_awaiting_confirm = false;
                self.step_log.push(StepLogEntry {
                    step,
                    tool,
                    input: input_summary,
                    result: None,
                    is_error: false,
                    duration_ms: None,
                });
            }
            RunEvent::ToolCallFinished {
                step,
                is_error,
                result_summary,
                duration_ms,
                ..
            } => {
                if let Some(entry) = self.step_log.iter_mut().rev().find(|e| e.step == step) {
                    entry.result = Some(result_summary);
                    entry.is_error = is_error;
                    entry.duration_ms = Some(duration_ms);
                }
            }
            RunEvent::FileChanged { path, kind, .. } => {
                self.status_line = format!("Updated {path} ({kind:?})");
            }
            RunEvent::ApprovalRequested { request, .. } => {
                self.status_line = "Paused: approval required".into();
                self.pending_approval = Some(request);
            }
            RunEvent::ApprovalResolved { .. } => {
                self.pending_approval = None;
                self.status_line = "Continuing run...".into();
            }
            RunEvent::BudgetWarning {
                which,
                percent_used,
                ..
            } => {
                self.budget_warning = Some(format!(
                    "Budget warning: {which} at {percent_used}% of limit"
                ));
            }
            RunEvent::UsageUpdated { usage, .. } => {
                self.usage = usage;
            }
            RunEvent::RunStopped {
                stop_reason,
                summary,
                ..
            } => {
                self.status_line = match stop_reason {
                    StopReason::StoppedByUser => "Stopped by user (partial work kept)".into(),
                    StopReason::BudgetExceeded => "Stopped: budget exceeded".into(),
                    StopReason::NoProgress => "Stopped: no progress detected".into(),
                    StopReason::Refused => "Stopped: model refused".into(),
                    StopReason::Error => "Stopped: error".into(),
                    _ => "Stopped".into(),
                };
                if let Some(s) = summary {
                    self.error_banner = Some(s);
                }
            }
            RunEvent::RunReadyForReview {
                files_changed,
                last_build_test,
                ..
            } => {
                let extra = last_build_test
                    .map(|t| format!(" • {t}"))
                    .unwrap_or_default();
                self.status_line = format!("Ready for review ({files_changed} files{extra})");
            }
        }
        cx.notify();
    }

    fn resolve_approval(&mut self, decision: ApprovalDecision, cx: &mut Context<Self>) {
        if let (Some(handle), Some(req)) = (&self.active_handle, self.pending_approval.take()) {
            handle.resolve_approval(req.id, decision);
            self.status_line = "Continuing run...".into();
            cx.notify();
        }
    }

    fn resolve_plan(&mut self, decision: PlanDecision, cx: &mut Context<Self>) {
        if let Some(handle) = &self.active_handle {
            self.plan_awaiting_confirm = false;
            handle.resolve_plan(decision);
            cx.notify();
        }
    }

    /// Graceful shutdown hook: stops any active run so its worktree stays for recovery.
    pub fn on_ide_closing(&mut self) {
        if let Some(handle) = &self.active_handle {
            handle.stop();
        }
    }
}

impl EventEmitter<AiPanelEvent> for AiPanel {}
impl EventEmitter<PanelEvent> for AiPanel {}

impl BasePanel for AiPanel {
    fn panel_name(&self) -> &'static str {
        "AI"
    }

    fn closable(&self, _: &App) -> bool {
        false
    }
}

impl Panel for AiPanel {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        "AI Assistant"
    }
}

impl Focusable for AiPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for AiPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let running = self.active_handle.is_some();
        let budget = self.project.config.ai.budget;
        let meter = format!(
            "{:?} · {} / {} steps · {} tok · {}s",
            self.project.config.ai.mode,
            self.usage.steps,
            budget.max_steps,
            self.usage.total_tokens(),
            self.usage.elapsed_secs
        );

        let mut root = div()
            .id("ai-panel")
            .track_focus(&self.focus)
            .size_full()
            .bg(rgb(BG_CHROME))
            .text_color(rgb(TEXT_PRIMARY))
            .flex()
            .flex_col()
            .text_xs();

        // Flat top status strip (no nested cards)
        root = root.child(
            div()
                .px(px(10.))
                .py(px(7.))
                .border_b_1()
                .border_color(rgb(BORDER_SUBTLE))
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(badge("AI", 0x35_2B_52, ACCENT_AI))
                                .child(
                                    div()
                                        .font_bold()
                                        .text_color(rgb(TEXT_BRIGHT))
                                        .child(SharedString::from(self.status_line.clone())),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .child(ghost_button(
                                    "ai-provider-toggle",
                                    match self.project.config.ai.provider {
                                        AiProvider::ClaudeCode => {
                                            if self.claude_cli_available {
                                                "Claude Code"
                                            } else {
                                                "Claude Code (missing)"
                                            }
                                        }
                                        AiProvider::AnthropicApi => "Anthropic API",
                                    },
                                    cx.listener(|this, _, _, cx| {
                                        this.project.config.ai.provider =
                                            match this.project.config.ai.provider {
                                                AiProvider::ClaudeCode => AiProvider::AnthropicApi,
                                                AiProvider::AnthropicApi => AiProvider::ClaudeCode,
                                            };
                                        this.error_banner = None;
                                        cx.notify();
                                    }),
                                ))
                                .child(ghost_button(
                                    "ai-settings-btn",
                                    "Settings",
                                    cx.listener(|_, _, _, cx| cx.emit(AiPanelEvent::OpenSettings)),
                                )),
                        ),
                )
                .child(
                    div()
                        .text_color(rgb(TEXT_SUBTLE))
                        .child(SharedString::from(meter)),
                ),
        );

        // Flat left-stripe warnings/errors
        if let Some(warn) = &self.budget_warning {
            root = root.child(
                accent_strip(ACCENT_AMBER, 0x33_2B_18)
                    .text_color(rgb(0xF5_D0_7A))
                    .child(SharedString::from(warn.clone())),
            );
        }
        if let Some(err) = &self.error_banner {
            root = root.child(
                accent_strip(ACCENT_RED, 0x38_1E_1E)
                    .id("ai-error")
                    .test_support()
                    .text_color(rgb(0xF7_A8_A8))
                    .child(SharedString::from(err.clone())),
            );
        }

        // Context + Reference Repo + Image attachment bar (flat hairline row)
        let mut ctx_bar = div()
            .px(px(10.))
            .py(px(6.))
            .border_b_1()
            .border_color(rgb(BORDER_SUBTLE))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(4.))
            .child(ghost_button(
                "ai-attach-file",
                "+ File",
                cx.listener(|_, _, _, cx| cx.emit(AiPanelEvent::AttachActiveFile)),
            ))
            .child(ghost_button(
                "ai-attach-ref",
                "+ Ref Repo",
                cx.listener(|this, _, window, cx| {
                    this.ref_picker_open = !this.ref_picker_open;
                    if this.ref_picker_open {
                        this.available_refs = sibling_repos(&this.project.root_path);
                        let h = this.ref_filter_input.focus_handle(cx);
                        window.focus(&h, cx);
                    }
                    cx.notify();
                }),
            ))
            .child(ghost_button(
                "ai-paste-img",
                "+ Paste Img",
                cx.listener(|this, _, _, cx| {
                    if !this.paste_image_from_clipboard(cx) {
                        this.error_banner =
                            Some("No image in clipboard — take a screenshot (Win+Shift+S) or use + Img File.".into());
                        cx.notify();
                    }
                }),
            ))
            .child(ghost_button(
                "ai-pick-img",
                "+ Img File",
                cx.listener(|this, _, _, cx| this.pick_image_files(cx)),
            ));

        for item in &self.session.context_items {
            let kind = item.kind;
            let reference = item.reference.clone();
            let chip_label = format!("[{}] {} ×", kind_short(kind), item.label);
            ctx_bar = ctx_bar.child(
                div()
                    .bg(rgb(BG_CONTROL))
                    .rounded(px(3.))
                    .child(ghost_button(
                        format!("ctx-chip:{reference}"),
                        chip_label,
                        cx.listener(move |this, _, _, cx| {
                            this.session.remove_context(kind, &reference);
                            cx.notify();
                        }),
                    )),
            );
        }
        for r in &self.attached_refs {
            let name = r.name.clone();
            let remove_name = name.clone();
            ctx_bar = ctx_bar.child(
                div()
                    .bg(rgb(0x28_34_4A))
                    .border_l(px(2.))
                    .border_color(rgb(ACCENT_BLUE))
                    .rounded(px(3.))
                    .child(ghost_button(
                        format!("ref-chip:{name}"),
                        format!("Ref: {name} ×"),
                        cx.listener(move |this, _, _, cx| {
                            this.remove_reference_repo(&remove_name, cx);
                        }),
                    )),
            );
        }
        root = root.child(ctx_bar);

        // Inline Read-Only Reference Repo Picker (#4)
        if self.ref_picker_open {
            let needle = self.ref_filter_input.read(cx).value().trim().to_lowercase();
            let mut picker = div()
                .px(px(10.))
                .py(px(6.))
                .bg(rgb(BG_EDITOR))
                .border_b_1()
                .border_color(rgb(BORDER_SUBTLE))
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_color(rgb(TEXT_MUTED))
                                .child("Attach read-only sibling repo (styling / architecture reference)"),
                        )
                        .child(ghost_button(
                            "ref-picker-close",
                            "×",
                            cx.listener(|this, _, _, cx| {
                                this.ref_picker_open = false;
                                cx.notify();
                            }),
                        )),
                )
                .child(Input::new(&self.ref_filter_input));

            let mut list = div()
                .id("ref-repo-list")
                .max_h(px(140.))
                .overflow_y_scroll()
                .flex()
                .flex_col();
            for repo in self.available_refs.iter().filter(|r| {
                needle.is_empty() || r.name.to_lowercase().contains(&needle)
            }) {
                let attach = repo.clone();
                let already = self.attached_refs.iter().any(|a| a.name == repo.name);
                list = list.child(
                    div()
                        .id(SharedString::from(format!("pick-ref:{}", repo.name)))
                        .px(px(6.))
                        .py(px(3.))
                        .hover(|s| s.bg(rgb(BG_HOVER)))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .justify_between()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.attach_reference_repo(attach.clone(), cx);
                        }))
                        .child(SharedString::from(repo.name.clone()))
                        .children(already.then(|| {
                            div().text_color(rgb(ACCENT_BLUE)).child("attached")
                        })),
                );
            }
            picker = picker.child(list);
            root = root.child(picker);
        }

        // Attached Screenshot Thumbnails (#3)
        if !self.attached_images.is_empty() {
            let mut img_strip = div()
                .px(px(10.))
                .py(px(6.))
                .border_b_1()
                .border_color(rgb(BORDER_SUBTLE))
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.));
            for (idx, pending) in self.attached_images.iter().enumerate() {
                let label = pending.attachment.label.clone();
                img_strip = img_strip.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .px(px(5.))
                        .py(px(3.))
                        .rounded(px(4.))
                        .bg(rgb(BG_EDITOR))
                        .border_1()
                        .border_color(rgb(BORDER_SUBTLE))
                        .child(
                            img(Arc::clone(&pending.preview))
                                .w(px(28.))
                                .h(px(28.))
                                .rounded(px(3.)),
                        )
                        .child(SharedString::from(label))
                        .child(ghost_button(
                            format!("rm-img:{idx}"),
                            "×",
                            cx.listener(move |this, _, _, cx| {
                                if idx < this.attached_images.len() {
                                    this.attached_images.remove(idx);
                                    cx.notify();
                                }
                            }),
                        )),
                );
            }
            root = root.child(img_strip);
        }

        // Flat left-stripe approval prompt (FR-010)
        if let Some(req) = &self.pending_approval {
            let is_danger = matches!(
                req.kind,
                ApprovalKind::Destructive | ApprovalKind::Push | ApprovalKind::AdoWrite
            );
            let mut strip = accent_strip(
                if is_danger { ACCENT_RED } else { ACCENT_BLUE },
                if is_danger { 0x38_1E_1E } else { 0x22_2D_42 },
            )
            .id("ai-approval-card")
            .test_support()
            .border_b_1()
            .border_color(rgb(BORDER_SUBTLE))
            .child(
                div()
                    .font_bold()
                    .text_color(rgb(TEXT_BRIGHT))
                    .child(SharedString::from(format!(
                        "Approval Required ({:?})",
                        req.kind
                    ))),
            )
            .child(SharedString::from(req.detail.clone()));
            let mut actions = div().flex().gap(px(6.)).pt(px(4.)).child(primary_button(
                "approve-once",
                "Approve Once",
                cx.listener(|this, _, _, cx| {
                    this.resolve_approval(ApprovalDecision::ApprovedOnce, cx);
                }),
            ));
            if req.can_approve_for_run {
                actions = actions.child(button(
                    "approve-run",
                    "Approve for Run",
                    cx.listener(|this, _, _, cx| {
                        this.resolve_approval(ApprovalDecision::ApprovedForRun, cx);
                    }),
                ));
            }
            actions = actions.child(danger_button(
                "approve-deny",
                "Deny",
                cx.listener(|this, _, _, cx| {
                    this.resolve_approval(ApprovalDecision::Denied, cx);
                }),
            ));
            strip = strip.child(actions);
            root = root.child(strip);
        }

        // Flat plan section (FR-008)
        if let Some(plan) = &self.active_plan {
            let mut plan_box = div()
                .id("ai-plan")
                .test_support()
                .px(px(10.))
                .py(px(8.))
                .border_b_1()
                .border_color(rgb(BORDER_SUBTLE))
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(
                    div()
                        .font_bold()
                        .text_color(rgb(TEXT_BRIGHT))
                        .child("Plan"),
                );
            for (i, step) in plan.steps.iter().enumerate() {
                let files_txt = if step.files.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", step.files.join(", "))
                };
                plan_box = plan_box.child(SharedString::from(format!(
                    "{}. [{:?}] {}{}",
                    i + 1,
                    step.kind,
                    step.description,
                    files_txt
                )));
            }
            if !plan.unmapped_criteria.is_empty() {
                plan_box = plan_box.child(
                    div()
                        .text_color(rgb(ACCENT_AMBER))
                        .child(SharedString::from(format!(
                            "Unmapped criteria: {}",
                            plan.unmapped_criteria.join("; ")
                        ))),
                );
            }
            if self.plan_awaiting_confirm {
                plan_box = plan_box.child(
                    div()
                        .flex()
                        .gap(px(6.))
                        .pt(px(4.))
                        .child(primary_button(
                            "plan-approve",
                            "Start Now",
                            cx.listener(|this, _, _, cx| {
                                this.resolve_plan(PlanDecision::Approve, cx);
                            }),
                        ))
                        .child(danger_button(
                            "plan-reject",
                            "Reject",
                            cx.listener(|this, _, _, cx| {
                                this.resolve_plan(PlanDecision::Reject, cx);
                            }),
                        )),
                );
            }
            root = root.child(plan_box);
        }

        // Flat scrollable output & step log
        let mut feed = div()
            .id("ai-feed")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(10.))
            .py(px(8.))
            .flex()
            .flex_col()
            .gap(px(6.));

        if self.streamed_text.is_empty() && self.step_log.is_empty() {
            feed = feed.child(
                div()
                    .text_color(rgb(TEXT_MUTED))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child("Describe a change, paste a screenshot (Ctrl+V), or attach a sibling Ref Repo.")
                    .child("Runs execute on an isolated Git branch and open a single diff review."),
            );
        }

        if !self.streamed_text.is_empty() {
            feed = feed.child(
                div()
                    .pb(px(6.))
                    .border_b_1()
                    .border_color(rgb(BORDER_SUBTLE))
                    .child(SharedString::from(self.streamed_text.clone())),
            );
        }
        for entry in &self.step_log {
            let status = match (&entry.result, entry.is_error, entry.duration_ms) {
                (None, _, _) => "running...".into(),
                (Some(res), true, Some(ms)) => format!("ERR ({ms}ms): {res}"),
                (Some(res), false, Some(ms)) => format!("OK ({ms}ms): {res}"),
                (Some(res), _, None) => res.clone(),
            };
            feed = feed.child(
                div()
                    .py(px(3.))
                    .pl(px(6.))
                    .border_l(px(2.))
                    .border_color(rgb(if entry.is_error { ACCENT_RED } else { BORDER_CONTROL }))
                    .text_color(rgb(if entry.is_error { 0xF7_A8_A8 } else { TEXT_MUTED }))
                    .child(SharedString::from(format!(
                        "#{} {} {} → {}",
                        entry.step, entry.tool, entry.input, status
                    ))),
            );
        }
        root = root.child(feed);

        // Prompt composer docked flush at bottom with 1px top hairline
        let mut bar = div().flex().items_center().justify_between().pt(px(6.));
        let mut left_btns = div().flex().items_center().gap(px(6.));
        if running {
            left_btns = left_btns.child(danger_button(
                "ai-stop-btn",
                "Stop Run",
                cx.listener(|this, _, _, cx| this.stop_run(cx)),
            ));
        } else {
            left_btns = left_btns.child(primary_button(
                "ai-run-btn",
                "Run Agent",
                cx.listener(|this, _, window, cx| this.start_run(false, window, cx)),
            ));
            if self.last_completed.is_some() {
                left_btns = left_btns
                    .child(button(
                        "ai-followup-btn",
                        "Follow-up",
                        cx.listener(|this, _, window, cx| this.start_run(true, window, cx)),
                    ))
                    .child(button(
                        "ai-open-review-btn",
                        "Review",
                        cx.listener(|this, _, _, cx| {
                            if let Some(comp) = &this.last_completed {
                                cx.emit(AiPanelEvent::OpenReview {
                                    run: comp.run.clone(),
                                    review: comp.review.clone(),
                                });
                            }
                        }),
                    ));
            }
        }
        bar = bar
            .child(left_btns)
            .child(div().text_color(rgb(TEXT_SUBTLE)).child("Ctrl+Enter"));

        root.child(
            div()
                .p(px(8.))
                .border_t_1()
                .border_color(rgb(BORDER_SUBTLE))
                .capture_key_down(cx.listener(Self::on_prompt_key_down))
                .child(
                    div()
                        .id("ai-prompt-box")
                        .aria_label("AI prompt")
                        .on_click(cx.listener(|this, _, window, cx| {
                            let h = this.prompt_input.focus_handle(cx);
                            window.focus(&h, cx);
                        }))
                        .test_support()
                        .h(px(80.))
                        .rounded(px(4.))
                        .bg(rgb(BG_EDITOR))
                        .border_1()
                        .border_color(rgb(BORDER_CONTROL))
                        .p(px(2.))
                        .child(Textarea::new(&self.prompt_input)),
                )
                .child(bar),
        )
    }
}

const fn kind_short(k: ContextItemKind) -> &'static str {
    match k {
        ContextItemKind::File => "File",
        ContextItemKind::Selection => "Sel",
        ContextItemKind::WorkItem => "WI",
        ContextItemKind::PrThread => "PR",
        ContextItemKind::PipelineFailure => "CI",
        ContextItemKind::TestFailure => "Test",
        ContextItemKind::Error => "Err",
        ContextItemKind::ReferenceRepo => "Ref",
        ContextItemKind::Feedback => "Feedback",
    }
}
