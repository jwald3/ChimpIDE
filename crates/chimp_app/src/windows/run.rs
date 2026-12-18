//! Run tool window (T031, FR-005): runs the project's build or test command, streams its
//! output, and lists compiler problems and failed tests; clicking one opens the source line.
//!
//! The process is read on two plain threads into a shared buffer that the UI drains on a timer,
//! so nothing outside the UI thread touches GPUI (its test scheduler forbids that).

use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use chimp_core::config::{BuildConfig, EnvKind, QuickAction, RunProfile};
use chimp_core::project::detect_run_profiles;
use chimp_core::test_results::{
    BuildProblem, Outcome, Severity, SourceLocation, TestCase, TestSummary, find_result_files,
    parse_build_line, parse_results, summarize,
};
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent};

use super::{button, env_action_button, ghost_button, primary_button};
use crate::theme::{
    ACCENT_AMBER, ACCENT_BLUE, ACCENT_GREEN, ACCENT_RED, BG_CHROME, BG_CONTROL, BG_EDITOR,
    BORDER_SUBTLE, TEXT_BRIGHT, TEXT_MUTED, TEXT_PRIMARY,
};
use gpui_kit::{
    App, Context, EventEmitter, FocusHandle, Focusable, InteractiveElement, IntoElement,
    ParentElement, Render, ScrollStrategy, SharedString, StatefulInteractiveElement, Styled, Task,
    TestSupportExt, UniformListScrollHandle, Window, div, px, rgb, uniform_list,
};

/// How often output is picked up while a command runs.
const POLL: Duration = Duration::from_millis(100);
/// Output lines kept (older lines are dropped).
const MAX_LINES: usize = 20_000;
/// Result files older than the run start by up to this much still count (coarse file times).
const RESULTS_SLACK: Duration = Duration::from_secs(2);

/// Which command runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunKind {
    /// `build.build_command`.
    Build,
    /// `build.test_command`, then the results files are read.
    Test,
}

/// State of the last run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunStatus {
    /// Nothing has run yet.
    Idle,
    /// The command is running.
    Running,
    /// Exit code 0.
    Succeeded,
    /// Non-zero exit (the code, when the process reported one).
    Failed(Option<i32>),
    /// Stopped by the user.
    Stopped,
    /// The program could not be started.
    CouldNotStart(String),
}

/// Asks the workspace to open a file at a line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenLocation(pub SourceLocation);

/// Asks the AI assistant to diagnose and fix the latest build/test failures (FR-012).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FixFailuresWithAi(pub String);

/// A listed failure.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Item {
    Problem(usize),
    Test(usize),
}

struct Process {
    child: Child,
    lines: Arc<Mutex<Vec<String>>>,
    exited: Option<ExitStatus>,
}

/// A concurrent background service / quick-action console tab inside the Run tool window (#7).
struct ServiceConsole {
    name: String,
    env: EnvKind,
    output: Vec<String>,
    process: Option<Process>,
    running: bool,
    status_label: String,
}

/// The Run tool window.
pub struct RunPanel {
    root: PathBuf,
    build: BuildConfig,
    profiles: Vec<RunProfile>,
    services: Vec<ServiceConsole>,
    /// `None` = primary Build / Test tab; `Some(ix)` = compound service or quick-action console tab.
    active_service: Option<usize>,
    focus: FocusHandle,
    kind: Option<RunKind>,
    status: RunStatus,
    started: SystemTime,
    output: Vec<String>,
    problems: Vec<BuildProblem>,
    tests: Vec<TestCase>,
    results_note: Option<String>,
    process: Option<Process>,
    scroll: UniformListScrollHandle,
    _poll: Option<Task<()>>,
    _service_poll: Option<Task<()>>,
}

impl RunPanel {
    /// A Run window for the project at `root`.
    pub fn new(root: &Path, build: BuildConfig, cx: &mut Context<Self>) -> Self {
        let profiles = if build.profiles.is_empty() {
            detect_run_profiles(root)
        } else {
            build.profiles.clone()
        };
        Self {
            root: root.to_path_buf(),
            build,
            profiles,
            services: Vec::new(),
            active_service: None,
            focus: cx.focus_handle(),
            kind: None,
            status: RunStatus::Idle,
            started: SystemTime::now(),
            output: Vec::new(),
            problems: Vec::new(),
            tests: Vec::new(),
            results_note: None,
            process: None,
            scroll: UniformListScrollHandle::new(),
            _poll: None,
            _service_poll: None,
        }
    }

    /// Starts all detected/configured compound run profiles concurrently (e.g. API + Web UI).
    pub fn start_unified_app(&mut self, cx: &mut Context<Self>) {
        let profiles = self.profiles.clone();
        for profile in profiles {
            self.start_service(
                profile.name,
                EnvKind::Local,
                profile.cwd.as_deref(),
                &profile.program,
                &profile.args,
                cx,
            );
        }
    }

    /// Runs a configured quick action (e.g. Migrate Dev / Migrate Test) in its own console tab.
    pub fn start_quick_action(&mut self, action: &QuickAction, cx: &mut Context<Self>) {
        self.start_service(
            action.name.clone(),
            action.env,
            action.cwd.as_deref(),
            &action.program,
            &action.args,
            cx,
        );
    }

    fn start_service(
        &mut self,
        name: String,
        env: EnvKind,
        cwd: Option<&str>,
        program: &str,
        args: &[String],
        cx: &mut Context<Self>,
    ) {
        let dir = cwd.map_or_else(|| self.root.clone(), |rel| self.root.join(rel));
        let mut command = vec![program.to_owned()];
        command.extend(args.iter().cloned());

        let idx = if let Some(existing) = self.services.iter().position(|s| s.name == name) {
            self.stop_service_at(existing);
            existing
        } else {
            self.services.push(ServiceConsole {
                name: name.clone(),
                env,
                output: Vec::new(),
                process: None,
                running: false,
                status_label: "Idle".into(),
            });
            self.services.len() - 1
        };

        let svc = &mut self.services[idx];
        svc.output.clear();
        svc.output
            .push(format!("[{}] > {}", dir.display(), command.join(" ")));
        match spawn(&command, &dir) {
            Ok(proc) => {
                svc.process = Some(proc);
                svc.running = true;
                svc.status_label = "Running".into();
                self.active_service = Some(idx);
                self.ensure_service_poll(cx);
            }
            Err(err) => {
                svc.output.push(err.clone());
                svc.running = false;
                svc.status_label = format!("Failed: {err}");
                self.active_service = Some(idx);
            }
        }
        cx.notify();
    }

    fn stop_service_at(&mut self, idx: usize) {
        if let Some(svc) = self.services.get_mut(idx)
            && let Some(mut process) = svc.process.take()
        {
            if process.exited.is_none() {
                kill_tree(process.child.id());
                let _ = process.child.kill();
                let _ = process.child.wait();
            }
            svc.running = false;
            svc.status_label = "Stopped".into();
            svc.output.push("Stopped.".into());
        }
    }

    fn stop_all_services(&mut self, cx: &mut Context<Self>) {
        for idx in 0..self.services.len() {
            self.stop_service_at(idx);
        }
        self._service_poll = None;
        cx.notify();
    }

    fn ensure_service_poll(&mut self, cx: &mut Context<Self>) {
        if self._service_poll.is_some() {
            return;
        }
        self._service_poll = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL).await;
                let keep = this.update(cx, |panel, cx| panel.poll_services(cx));
                if !matches!(keep, Ok(true)) {
                    let _ = this.update(cx, |panel, _| panel._service_poll = None);
                    break;
                }
            }
        }));
    }

    fn poll_services(&mut self, cx: &mut Context<Self>) -> bool {
        let mut any_running = false;
        let mut changed = false;
        for svc in &mut self.services {
            let Some(mut proc) = svc.process.take() else {
                continue;
            };
            let lines = std::mem::take(
                &mut *proc.lines.lock().unwrap_or_else(PoisonError::into_inner),
            );
            if !lines.is_empty() {
                changed = true;
                svc.output.extend(lines);
                if svc.output.len() > MAX_LINES {
                    let drop_n = svc.output.len() - MAX_LINES;
                    svc.output.drain(..drop_n);
                }
            }
            if let Some(status) = proc.exited {
                svc.running = false;
                svc.status_label = if status.success() {
                    "Exited 0".into()
                } else {
                    format!("Exited {}", status.code().unwrap_or(-1))
                };
                changed = true;
                continue;
            }
            match proc.child.try_wait() {
                Ok(Some(status)) => proc.exited = Some(status),
                Ok(None) => {}
                Err(_) => proc.exited = Some(ExitStatus::default()),
            }
            svc.process = Some(proc);
            any_running = true;
        }
        if changed {
            cx.notify();
        }
        any_running
    }

    /// Starts `kind`, stopping a command that is still running.
    pub fn start(&mut self, kind: RunKind, cx: &mut Context<Self>) {
        self.stop(cx);
        self.kind = Some(kind);
        self.output.clear();
        self.problems.clear();
        self.tests.clear();
        self.results_note = None;
        self.started = SystemTime::now();
        let command = match kind {
            RunKind::Build => &self.build.build_command,
            RunKind::Test => &self.build.test_command,
        };
        self.output.push(format!("> {}", command.join(" ")));
        match spawn(command, &self.root) {
            Ok(process) => {
                self.process = Some(process);
                self.status = RunStatus::Running;
                self._poll = Some(cx.spawn(async move |this, cx| {
                    loop {
                        cx.background_executor().timer(POLL).await;
                        let more = this.update(cx, |panel, cx| panel.poll(cx));
                        if !matches!(more, Ok(true)) {
                            break;
                        }
                    }
                }));
            }
            Err(message) => {
                self.output.push(message.clone());
                self.status = RunStatus::CouldNotStart(message);
            }
        }
        cx.notify();
    }

    /// Ends the running command and everything it started.
    pub fn stop(&mut self, cx: &mut Context<Self>) {
        if let Some(mut process) = self.process.take() {
            if process.exited.is_none() {
                kill_tree(process.child.id());
                let _ = process.child.kill();
                let _ = process.child.wait();
                self.drain(&process);
                self.output.push("Stopped.".into());
                self.status = RunStatus::Stopped;
            }
            self._poll = None;
            cx.notify();
        }
    }

    /// Picks up output; finishes the run one tick after the process exits (so its last lines,
    /// still in the pipe, are read). Returns whether to keep polling.
    fn poll(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(mut process) = self.process.take() else {
            return false;
        };
        let before = self.output.len();
        self.drain(&process);
        if let Some(status) = process.exited {
            self.finish(status);
            cx.notify();
            return false;
        }
        match process.child.try_wait() {
            Ok(Some(status)) => process.exited = Some(status),
            Ok(None) => {}
            Err(e) => {
                self.output.push(format!("Lost track of the process: {e}"));
                process.exited = Some(ExitStatus::default());
            }
        }
        self.process = Some(process);
        if self.output.len() != before {
            self.scroll
                .scroll_to_item(self.output.len().saturating_sub(1), ScrollStrategy::Top);
            cx.notify();
        }
        true
    }

    fn drain(&mut self, process: &Process) {
        let lines =
            std::mem::take(&mut *process.lines.lock().unwrap_or_else(PoisonError::into_inner));
        for line in lines {
            if let Some(problem) = parse_build_line(&line, &self.root)
                && !self.problems.contains(&problem)
            {
                self.problems.push(problem);
            }
            self.output.push(line);
        }
        if self.output.len() > MAX_LINES {
            self.output.drain(..self.output.len() - MAX_LINES);
        }
    }

    fn finish(&mut self, status: ExitStatus) {
        if self.kind == Some(RunKind::Test) {
            self.read_test_results();
        }
        self.status = if status.success() {
            RunStatus::Succeeded
        } else {
            RunStatus::Failed(status.code())
        };
        let code = status
            .code()
            .map_or_else(|| "none".to_owned(), |c| c.to_string());
        self.output
            .push(format!("Process finished with exit code {code}"));
    }

    fn read_test_results(&mut self) {
        let since = self
            .started
            .checked_sub(RESULTS_SLACK)
            .unwrap_or(self.started);
        let files = find_result_files(&self.root, &self.build.test_results_glob, since);
        if files.is_empty() {
            self.results_note = Some(format!(
                "No test results matching {}",
                self.build.test_results_glob
            ));
        }
        for file in files {
            let parsed = std::fs::read_to_string(&file)
                .map_err(|e| e.to_string())
                .and_then(|xml| parse_results(&xml, &self.root).map_err(|e| e.to_string()));
            match parsed {
                Ok(cases) => self.tests.extend(cases),
                Err(e) => self.results_note = Some(format!("{}: {e}", file.display())),
            }
        }
    }

    /// State of the last run.
    #[must_use]
    pub fn status(&self) -> &RunStatus {
        &self.status
    }

    /// Output lines (colour codes removed).
    #[must_use]
    pub fn output(&self) -> &[String] {
        &self.output
    }

    /// Compiler errors and warnings found in the output, without repeats.
    #[must_use]
    pub fn problems(&self) -> &[BuildProblem] {
        &self.problems
    }

    /// Tests read from the results files of the last test run.
    #[must_use]
    pub fn tests(&self) -> &[TestCase] {
        &self.tests
    }

    /// Counts for the last test run that produced results.
    #[must_use]
    pub fn summary(&self) -> Option<TestSummary> {
        (!self.tests.is_empty()).then(|| summarize(&self.tests))
    }

    /// Process id while a command runs.
    #[must_use]
    pub fn pid(&self) -> Option<u32> {
        self.process.as_ref().map(|p| p.child.id())
    }

    /// Failures in display order: compiler errors, failed tests, then warnings.
    fn items(&self) -> Vec<Item> {
        let errors = self
            .problems
            .iter()
            .enumerate()
            .filter(|(_, p)| p.severity == Severity::Error)
            .map(|(i, _)| Item::Problem(i));
        let failed = self
            .tests
            .iter()
            .enumerate()
            .filter(|(_, t)| t.outcome == Outcome::Failed)
            .map(|(i, _)| Item::Test(i));
        let warnings = self
            .problems
            .iter()
            .enumerate()
            .filter(|(_, p)| p.severity == Severity::Warning)
            .map(|(i, _)| Item::Problem(i));
        errors.chain(failed).chain(warnings).collect()
    }

    fn describe(&self, item: &Item) -> (String, Option<SourceLocation>) {
        match *item {
            Item::Problem(i) => {
                let p = &self.problems[i];
                let kind = match p.severity {
                    Severity::Error => "error",
                    Severity::Warning => "warning",
                };
                let file = relative(&self.root, &p.location.path);
                let code = p.code.as_deref().unwrap_or_default();
                (
                    format!("{file}:{} {kind} {code}: {}", p.location.line, p.message),
                    Some(p.location.clone()),
                )
            }
            Item::Test(i) => {
                let t = &self.tests[i];
                let message = t.message.as_deref().unwrap_or_default();
                let first = message.lines().next().unwrap_or_default();
                (format!("✗ {}: {first}", t.name), t.location.clone())
            }
        }
    }

    fn status_text(&self) -> String {
        let what = match self.kind {
            Some(RunKind::Build) => "Build",
            Some(RunKind::Test) => "Tests",
            None => "Run",
        };
        let state = match &self.status {
            RunStatus::Idle => "not run yet".to_owned(),
            RunStatus::Running => "running…".to_owned(),
            RunStatus::Succeeded => "succeeded".to_owned(),
            RunStatus::Failed(Some(code)) => format!("failed (exit code {code})"),
            RunStatus::Failed(None) => "failed".to_owned(),
            RunStatus::Stopped => "stopped".to_owned(),
            RunStatus::CouldNotStart(_) => "could not start".to_owned(),
        };
        let mut text = format!("{what} {state}");
        if let Some(summary) = self.summary() {
            text.push_str(&format!(" · {summary}"));
        } else if let Some(note) = &self.results_note {
            text.push_str(&format!(" · {note}"));
        }
        let errors = self
            .problems
            .iter()
            .filter(|p| p.severity == Severity::Error)
            .count();
        if errors > 0 {
            text.push_str(&format!(
                " · {errors} error{}",
                if errors == 1 { "" } else { "s" }
            ));
        }
        text
    }
}

fn relative(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .display()
        .to_string()
}

/// Starts `command` in `root` with both output streams read into a shared buffer. A bare
/// program name that is not an executable (`npm`, a `.cmd` script) is retried through `cmd`.
fn spawn(command: &[String], root: &Path) -> Result<Process, String> {
    let Some((program, args)) = command.split_first() else {
        return Err("No command is configured (project.toml [build]).".into());
    };
    let mut child = match start(program, args, root) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && cfg!(windows) && is_bare(program) => {
            let mut via_cmd = vec!["/c".to_owned(), program.clone()];
            via_cmd.extend(args.iter().cloned());
            start("cmd", &via_cmd, root)
        }
        other => other,
    }
    .map_err(|e| format!("Could not start {program}: {e}"))?;

    let lines = Arc::new(Mutex::new(Vec::new()));
    if let Some(out) = child.stdout.take() {
        read_lines(out, Arc::clone(&lines));
    }
    if let Some(err) = child.stderr.take() {
        read_lines(err, Arc::clone(&lines));
    }
    Ok(Process {
        child,
        lines,
        exited: None,
    })
}

fn is_bare(program: &str) -> bool {
    !program.contains(['/', '\\']) && Path::new(program).extension().is_none()
}

fn start(program: &str, args: &[String], root: &Path) -> std::io::Result<Child> {
    // `.\build.cmd`, `scripts/test.sh`: relative to the project, not to the IDE's own folder.
    let path = Path::new(program);
    let program = if path.is_relative() && !is_bare(program) {
        root.join(path)
    } else {
        path.to_path_buf()
    };
    let mut cmd = Command::new(program);
    cmd.args(args)
        .current_dir(root)
        // Plain output: no colour codes, no progress spinners.
        .env("NO_COLOR", "1")
        .env("FORCE_COLOR", "0")
        .env("DOTNET_CLI_UI_LANGUAGE", "en")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    hide_console(&mut cmd);
    cmd.spawn()
}

fn read_lines(stream: impl Read + Send + 'static, lines: Arc<Mutex<Vec<String>>>) {
    std::thread::spawn(move || {
        let mut reader = BufReader::new(stream);
        let mut buf = Vec::new();
        loop {
            buf.clear();
            match reader.read_until(b'\n', &mut buf) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    let text = String::from_utf8_lossy(&buf);
                    let line = strip_ansi(text.trim_end_matches(['\r', '\n']));
                    lines
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push(line);
                }
            }
        }
    });
}

/// Removes ANSI escape sequences (colours, cursor moves).
fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                // Parameters, then one final byte in @..~.
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

/// Ends `pid` and its descendants (`dotnet test` starts test hosts, npm starts node).
#[cfg(windows)]
fn kill_tree(pid: u32) {
    let mut cmd = Command::new("taskkill");
    cmd.args(["/PID", &pid.to_string(), "/T", "/F"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    hide_console(&mut cmd);
    let _ = cmd.status();
}

#[cfg(not(windows))]
fn kill_tree(_pid: u32) {}

#[cfg(windows)]
fn hide_console(cmd: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
fn hide_console(_cmd: &mut Command) {}

impl Drop for RunPanel {
    fn drop(&mut self) {
        if let Some(process) = &mut self.process
            && process.exited.is_none()
        {
            kill_tree(process.child.id());
            let _ = process.child.kill();
        }
        for svc in &mut self.services {
            if let Some(process) = &mut svc.process
                && process.exited.is_none()
            {
                kill_tree(process.child.id());
                let _ = process.child.kill();
            }
        }
    }
}

impl EventEmitter<OpenLocation> for RunPanel {}
impl EventEmitter<FixFailuresWithAi> for RunPanel {}
impl EventEmitter<PanelEvent> for RunPanel {}

impl BasePanel for RunPanel {
    fn panel_name(&self) -> &'static str {
        "Run"
    }

    fn closable(&self, _: &App) -> bool {
        false
    }
}

impl Panel for RunPanel {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        "Run"
    }
}

impl Focusable for RunPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for RunPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let status = SharedString::from(self.status_text());
        let rows: Vec<_> = self
            .items()
            .iter()
            .enumerate()
            .map(|(ix, item)| {
                let (text, location) = self.describe(item);
                div()
                    .id(SharedString::from(format!("result:{ix}")))
                    .aria_label(SharedString::from(text.clone()))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        if let Some(location) = location.clone() {
                            cx.emit(OpenLocation(location));
                        }
                    }))
                    .test_support()
                    .px_2()
                    .cursor_pointer()
                    .child(text)
            })
            .collect();
        let active_service = self.active_service;
        let line_count = match active_service {
            Some(idx) => self.services.get(idx).map_or(0, |s| s.output.len()),
            None => self.output.len(),
        };
        let has_profiles = !self.profiles.is_empty();
        let any_svc_running = self.services.iter().any(|s| s.running);

        let mut toolbar = div()
            .flex()
            .flex_wrap()
            .gap(px(6.))
            .items_center()
            .px(px(8.))
            .py(px(4.))
            .bg(rgb(BG_CHROME))
            .border_b_1()
            .border_color(rgb(BORDER_SUBTLE))
            .child(button(
                "run-build",
                "Build",
                cx.listener(|this, _, _, cx| {
                    this.active_service = None;
                    this.start(RunKind::Build, cx);
                }),
            ))
            .child(button(
                "run-tests",
                "Run Tests",
                cx.listener(|this, _, _, cx| {
                    this.active_service = None;
                    this.start(RunKind::Test, cx);
                }),
            ))
            .child(button(
                "run-stop",
                "Stop",
                cx.listener(|this, _, _, cx| {
                    if let Some(idx) = this.active_service {
                        this.stop_service_at(idx);
                        cx.notify();
                    } else {
                        this.stop(cx);
                    }
                }),
            ));

        if has_profiles {
            let label = if self.profiles.len() > 1 {
                format!("Run Unified ({} apps)", self.profiles.len())
            } else {
                format!("Run {}", self.profiles[0].name)
            };
            toolbar = toolbar.child(primary_button(
                "run-unified",
                label,
                cx.listener(|this, _, _, cx| this.start_unified_app(cx)),
            ));
        }
        if any_svc_running {
            toolbar = toolbar.child(ghost_button(
                "run-stop-all",
                "Stop All",
                cx.listener(|this, _, _, cx| this.stop_all_services(cx)),
            ));
        }
        for (ix, qa) in self.build.quick_actions.clone().into_iter().enumerate() {
            let stripe = env_stripe_color(qa.env);
            let name = qa.name.clone();
            toolbar = toolbar.child(env_action_button(
                format!("qa:{ix}"),
                name,
                stripe,
                cx.listener(move |this, _, _, cx| this.start_quick_action(&qa, cx)),
            ));
        }
        toolbar = toolbar
            .child(ghost_button(
                "run-fix-ai",
                "Fix with AI",
                cx.listener(|this, _, _, cx| {
                    let src = match this.active_service {
                        Some(idx) => this.services.get(idx).map(|s| &s.output).unwrap_or(&this.output),
                        None => &this.output,
                    };
                    let tail: Vec<&str> =
                        src.iter().rev().take(80).rev().map(String::as_str).collect();
                    cx.emit(FixFailuresWithAi(tail.join("\n")));
                }),
            ))
            .child(
                div()
                    .id("run-status")
                    .aria_label(status.clone())
                    .test_support()
                    .text_color(rgb(TEXT_MUTED))
                    .child(status),
            );

        // Console tabs bar (shown whenever compound services or quick actions have been started)
        let service_tabs = (!self.services.is_empty()).then(|| {
            let mut bar = div()
                .flex()
                .items_center()
                .gap(px(4.))
                .px(px(8.))
                .py(px(3.))
                .bg(rgb(BG_CHROME))
                .border_b_1()
                .border_color(rgb(BORDER_SUBTLE))
                .child(
                    div()
                        .rounded(px(3.))
                        .bg(rgb(if active_service.is_none() {
                            BG_CONTROL
                        } else {
                            BG_CHROME
                        }))
                        .child(ghost_button(
                            "run-tab:main",
                            "Build / Test",
                            cx.listener(|this, _, _, cx| {
                                this.active_service = None;
                                cx.notify();
                            }),
                        )),
                );
            for (idx, svc) in self.services.iter().enumerate() {
                let selected = active_service == Some(idx);
                let stripe = env_stripe_color(svc.env);
                let dot = if svc.running { "● " } else { "" };
                bar = bar.child(
                    div()
                        .rounded(px(3.))
                        .bg(rgb(if selected { BG_CONTROL } else { BG_CHROME }))
                        .border_l(px(3.))
                        .border_color(rgb(stripe))
                        .text_color(rgb(if selected { TEXT_BRIGHT } else { TEXT_MUTED }))
                        .child(ghost_button(
                            format!("run-tab:{idx}"),
                            format!("{dot}{} ({})", svc.name, svc.status_label),
                            cx.listener(move |this, _, _, cx| {
                                this.active_service = Some(idx);
                                cx.notify();
                            }),
                        )),
                );
            }
            bar
        });

        div()
            .id("run-panel")
            .track_focus(&self.focus)
            .size_full()
            .bg(rgb(BG_EDITOR))
            .text_color(rgb(TEXT_PRIMARY))
            .flex()
            .flex_col()
            .text_xs()
            .child(toolbar)
            .children(service_tabs)
            .children(active_service.is_none().then(|| {
                div()
                    .id("run-results")
                    .flex_none()
                    .max_h(px(160.))
                    .overflow_y_scroll()
                    .children(rows)
            }))
            .child(
                uniform_list(
                    "run-output",
                    line_count,
                    cx.processor(move |this, range: std::ops::Range<usize>, _, _| {
                        let lines = match this.active_service {
                            Some(idx) => this
                                .services
                                .get(idx)
                                .map(|s| s.output.as_slice())
                                .unwrap_or(&[]),
                            None => this.output.as_slice(),
                        };
                        range
                            .map(|ix| {
                                div()
                                    .px_2()
                                    .whitespace_nowrap()
                                    .child(lines.get(ix).cloned().unwrap_or_default())
                            })
                            .collect()
                    }),
                )
                .track_scroll(&self.scroll)
                .flex_1(),
            )
    }
}

const fn env_stripe_color(env: EnvKind) -> u32 {
    match env {
        EnvKind::Dev => ACCENT_GREEN,
        EnvKind::Test => ACCENT_AMBER,
        EnvKind::Staging => ACCENT_BLUE,
        EnvKind::Prod => ACCENT_RED,
        EnvKind::Local => TEXT_MUTED,
    }
}
