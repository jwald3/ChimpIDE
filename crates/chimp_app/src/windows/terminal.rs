//! Integrated native terminal tool window (Alt+F12):
//! real ConPTY shell sessions (PowerShell / pwsh / CMD / Git Bash) rendered with VT100 ANSI colors,
//! multi-tab support, dynamic resize, scrollback, clipboard paste/copy, and "Send to AI".

use std::io::{Read, Write};
use std::num::NonZeroU16;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent};
use gpui_kit::{
    App, ClipboardItem, Context, EventEmitter, FocusHandle, Focusable, FontStyle, FontWeight,
    HighlightStyle, Hsla, InteractiveElement, IntoElement, KeyDownEvent, MouseDownEvent,
    ParentElement, Render, Rgba, ScrollDelta, ScrollEvent, SharedString,
    StatefulInteractiveElement, Styled, StyledText, Task, TestSupportExt, UnderlineStyle, Window,
    canvas, div, px, rgb,
};
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
use vt100::Color as VtColor;

use super::{button, ghost_button};
use crate::theme::{
    ACCENT_AI, ACCENT_BLUE, ACCENT_GREEN, ACCENT_RED, BG_CHROME, BG_CONTROL, BG_EDITOR,
    BORDER_SUBTLE, TEXT_BRIGHT, TEXT_MUTED, TEXT_PRIMARY,
};

const SCROLLBACK_LINES: usize = 2000;
const INITIAL_ROWS: u16 = 22;
const INITIAL_COLS: u16 = 120;
const CELL_WIDTH_PX: f32 = 7.8;
const CELL_HEIGHT_PX: f32 = 17.0;
/// Cap rapid streaming bursts at ~60fps while keeping single keystrokes at 0ms latency.
const BURST_COALESCE: Duration = Duration::from_millis(16);

type RenderedRows = Vec<(SharedString, Vec<(Range<usize>, HighlightStyle)>)>;

struct RenderCache {
    session_id: usize,
    generation: u64,
    focused: bool,
    rows: RenderedRows,
    scrollback: usize,
}

/// Events emitted by [`TerminalPanel`] to [`crate::workspace::Workspace`].
pub enum TerminalPanelEvent {
    /// Attach recent terminal output as context in the AI Assistant panel.
    SendToAi {
        /// Tab title (e.g. `"PowerShell 1"`).
        title: String,
        /// Captured terminal text.
        output: String,
    },
}

/// Shell flavor for a terminal tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellKind {
    /// PowerShell (`pwsh.exe` if installed, else `powershell.exe`).
    PowerShell,
    /// Windows Command Prompt (`cmd.exe`).
    Cmd,
    /// Git Bash (`bash.exe --login`) when available on Windows.
    GitBash,
}

impl ShellKind {
    /// Short display label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::PowerShell => "PowerShell",
            Self::Cmd => "CMD",
            Self::GitBash => "Git Bash",
        }
    }

    fn build_command(self, cwd: &Path) -> CommandBuilder {
        let mut cmd = match self {
            Self::PowerShell => {
                if let Some(pwsh) = find_pwsh() {
                    let mut c = CommandBuilder::new(pwsh);
                    c.arg("-NoLogo");
                    c
                } else {
                    let mut c = CommandBuilder::new("powershell.exe");
                    c.arg("-NoLogo");
                    c
                }
            }
            Self::Cmd => CommandBuilder::new("cmd.exe"),
            Self::GitBash => {
                let mut c = CommandBuilder::new(find_git_bash().unwrap_or_else(|| "bash.exe".into()));
                c.arg("--login");
                c
            }
        };
        cmd.cwd(cwd);
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        cmd
    }
}

fn find_pwsh() -> Option<String> {
    let candidates = [
        r"C:\Program Files\PowerShell\7\pwsh.exe",
        r"C:\Program Files\PowerShell\7-preview\pwsh.exe",
    ];
    for c in candidates {
        if Path::new(c).exists() {
            return Some(c.to_owned());
        }
    }
    None
}

fn find_git_bash() -> Option<String> {
    let candidates = [
        r"C:\Program Files\Git\bin\bash.exe",
        r"C:\Program Files (x86)\Git\bin\bash.exe",
    ];
    for c in candidates {
        if Path::new(c).exists() {
            return Some(c.to_owned());
        }
    }
    None
}

/// VT100 callbacks that answer ConPTY / PSReadLine terminal queries (`CSI 6 n`, `CSI c`, OSC 10/11).
/// Without DSR (`\x1b[6n`) replies, PowerShell / ConPTY blocks on a blank screen waiting for cursor position.
struct PtyCallbacks {
    writer: Option<Arc<Mutex<Box<dyn Write + Send>>>>,
}

impl vt100::Callbacks for PtyCallbacks {
    fn unhandled_csi(
        &mut self,
        screen: &mut vt100::Screen,
        i1: Option<u8>,
        _i2: Option<u8>,
        params: &[&[u16]],
        c: char,
    ) {
        let Some(writer) = &self.writer else {
            return;
        };
        let reply: Option<String> = match (i1, c) {
            (None, 'n') => match params.first().and_then(|p| p.first()).copied() {
                Some(6) => {
                    let (row, col) = screen.cursor_position();
                    Some(format!("\x1b[{};{}R", row + 1, col + 1))
                }
                Some(5) => Some("\x1b[0n".into()),
                _ => None,
            },
            (Some(b'?'), 'n') => match params.first().and_then(|p| p.first()).copied() {
                Some(6) => {
                    let (row, col) = screen.cursor_position();
                    Some(format!("\x1b[?{};{}R", row + 1, col + 1))
                }
                _ => None,
            },
            (None, 'c') => Some("\x1b[?62;c".into()),
            (Some(b'>'), 'c') => Some("\x1b[>0;10;1c".into()),
            _ => None,
        };
        if let Some(reply) = reply {
            let mut w = writer.lock().unwrap_or_else(PoisonError::into_inner);
            let _ = w.write_all(reply.as_bytes());
            let _ = w.flush();
        }
    }

    fn unhandled_osc(&mut self, _screen: &mut vt100::Screen, params: &[&[u8]]) {
        let Some(writer) = &self.writer else {
            return;
        };
        let reply = match params {
            [b"10", b"?"] => Some("\x1b]10;rgb:bcbc/bebe/c4c4\x1b\\"),
            [b"11", b"?"] => Some("\x1b]11;rgb:1e1e/1f1f/2222\x1b\\"),
            _ => None,
        };
        if let Some(reply) = reply {
            let mut w = writer.lock().unwrap_or_else(PoisonError::into_inner);
            let _ = w.write_all(reply.as_bytes());
            let _ = w.flush();
        }
    }
}

/// One live ConPTY-backed terminal session.
struct TerminalSession {
    id: usize,
    title: String,
    shell: ShellKind,
    cwd: PathBuf,
    master: Option<Arc<Mutex<Box<dyn MasterPty + Send>>>>,
    writer: Option<Arc<Mutex<Box<dyn Write + Send>>>>,
    child: Option<Box<dyn Child + Send + Sync>>,
    parser: Arc<Mutex<vt100::Parser<PtyCallbacks>>>,
    generation: Arc<AtomicU64>,
    dirty: Arc<AtomicBool>,
    exited: Arc<AtomicBool>,
    rows: u16,
    cols: u16,
    error: Option<String>,
}

impl TerminalSession {
    fn spawn(
        id: usize,
        shell: ShellKind,
        cwd: &Path,
        rows: u16,
        cols: u16,
        wake_tx: Option<async_channel::Sender<()>>,
    ) -> Self {
        let rows_nz = NonZeroU16::new(rows.max(4)).unwrap_or(vt100::Parser::DEFAULT_ROWS);
        let cols_nz = NonZeroU16::new(cols.max(20)).unwrap_or(vt100::Parser::DEFAULT_COLS);
        let title = format!("{} {id}", shell.label());
        let generation = Arc::new(AtomicU64::new(1));
        let dirty = Arc::new(AtomicBool::new(true));
        let exited = Arc::new(AtomicBool::new(false));
        let make_failed = |err: String| {
            let parser = Arc::new(Mutex::new(vt100::Parser::new_with_callbacks(
                rows_nz,
                cols_nz,
                SCROLLBACK_LINES,
                PtyCallbacks { writer: None },
            )));
            Self::failed(
                id,
                title.clone(),
                shell,
                cwd,
                parser,
                Arc::clone(&generation),
                Arc::clone(&dirty),
                Arc::clone(&exited),
                err,
            )
        };

        let pty_system = native_pty_system();
        let pair = match pty_system.openpty(PtySize {
            rows: rows_nz.get(),
            cols: cols_nz.get(),
            pixel_width: 0,
            pixel_height: 0,
        }) {
            Ok(p) => p,
            Err(e) => return make_failed(e.to_string()),
        };

        let cmd = shell.build_command(cwd);
        let child = match pair.slave.spawn_command(cmd) {
            Ok(c) => c,
            Err(e) => return make_failed(e.to_string()),
        };
        drop(pair.slave);

        let reader = match pair.master.try_clone_reader() {
            Ok(r) => r,
            Err(e) => return make_failed(e.to_string()),
        };
        let writer = match pair.master.take_writer() {
            Ok(w) => Arc::new(Mutex::new(w)),
            Err(e) => return make_failed(e.to_string()),
        };

        let parser = Arc::new(Mutex::new(vt100::Parser::new_with_callbacks(
            rows_nz,
            cols_nz,
            SCROLLBACK_LINES,
            PtyCallbacks {
                writer: Some(Arc::clone(&writer)),
            },
        )));

        let p_clone = Arc::clone(&parser);
        let g_clone = Arc::clone(&generation);
        let d_clone = Arc::clone(&dirty);
        let e_clone = Arc::clone(&exited);
        let _ = std::thread::Builder::new()
            .name(format!("chimp-pty-{id}"))
            .spawn(move || {
                let mut reader = reader;
                let mut buf = [0u8; 16384];
                loop {
                    match reader.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            let mut guard =
                                p_clone.lock().unwrap_or_else(PoisonError::into_inner);
                            guard.process(&buf[..n]);
                            drop(guard);
                            g_clone.fetch_add(1, Ordering::Release);
                            d_clone.store(true, Ordering::Release);
                            if let Some(tx) = &wake_tx {
                                let _ = tx.try_send(());
                            }
                        }
                        Err(_) => break,
                    }
                }
                e_clone.store(true, Ordering::Release);
                g_clone.fetch_add(1, Ordering::Release);
                d_clone.store(true, Ordering::Release);
                if let Some(tx) = &wake_tx {
                    let _ = tx.try_send(());
                }
            });

        Self {
            id,
            title,
            shell,
            cwd: cwd.to_path_buf(),
            master: Some(Arc::new(Mutex::new(pair.master))),
            writer: Some(writer),
            child: Some(child),
            parser,
            generation,
            dirty,
            exited,
            rows: rows_nz.get(),
            cols: cols_nz.get(),
            error: None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn failed(
        id: usize,
        title: String,
        shell: ShellKind,
        cwd: &Path,
        parser: Arc<Mutex<vt100::Parser<PtyCallbacks>>>,
        generation: Arc<AtomicU64>,
        dirty: Arc<AtomicBool>,
        exited: Arc<AtomicBool>,
        err: String,
    ) -> Self {
        exited.store(true, Ordering::Release);
        {
            let mut p = parser.lock().unwrap_or_else(PoisonError::into_inner);
            p.process(format!("Failed to start {}: {err}\r\n", shell.label()).as_bytes());
        }
        Self {
            id,
            title,
            shell,
            cwd: cwd.to_path_buf(),
            master: None,
            writer: None,
            child: None,
            parser,
            generation,
            dirty,
            exited,
            rows: INITIAL_ROWS,
            cols: INITIAL_COLS,
            error: Some(err),
        }
    }

    fn write_bytes(&self, bytes: &[u8]) {
        if self.exited.load(Ordering::Acquire) || bytes.is_empty() {
            return;
        }
        let Some(writer) = &self.writer else {
            return;
        };
        // Snap back to live bottom when typing.
        {
            let mut p = self.parser.lock().unwrap_or_else(PoisonError::into_inner);
            if p.screen().scrollback() > 0 {
                p.screen_mut().set_scrollback(0);
                self.generation.fetch_add(1, Ordering::Release);
            }
        }
        let mut w = writer.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = w.write_all(bytes);
        let _ = w.flush();
    }

    fn resize(&mut self, rows: u16, cols: u16) {
        let rows = rows.clamp(4, 200);
        let cols = cols.clamp(20, 400);
        if rows == self.rows && cols == self.cols {
            return;
        }
        self.rows = rows;
        self.cols = cols;
        if let (Some(r), Some(c)) = (NonZeroU16::new(rows), NonZeroU16::new(cols)) {
            let mut p = self.parser.lock().unwrap_or_else(PoisonError::into_inner);
            p.set_size(r, c);
        }
        if !self.exited.load(Ordering::Acquire)
            && let Some(master) = &self.master
        {
            let m = master.lock().unwrap_or_else(PoisonError::into_inner);
            let _ = m.resize(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            });
        }
        self.generation.fetch_add(1, Ordering::Release);
        self.dirty.store(true, Ordering::Release);
    }

    fn scroll_by(&self, delta_lines: isize) {
        let mut p = self.parser.lock().unwrap_or_else(PoisonError::into_inner);
        let current = p.screen().scrollback();
        let max_scroll = p.screen().scrollback_len();
        let next = if delta_lines >= 0 {
            current.saturating_add(delta_lines as usize).min(max_scroll)
        } else {
            current.saturating_sub(delta_lines.unsigned_abs())
        };
        if next != current {
            p.screen_mut().set_scrollback(next);
            self.generation.fetch_add(1, Ordering::Release);
            self.dirty.store(true, Ordering::Release);
        }
    }

    fn scroll_to_bottom(&self) {
        let mut p = self.parser.lock().unwrap_or_else(PoisonError::into_inner);
        if p.screen().scrollback() > 0 {
            p.screen_mut().set_scrollback(0);
            self.generation.fetch_add(1, Ordering::Release);
            self.dirty.store(true, Ordering::Release);
        }
    }

    fn clear_screen(&self) {
        {
            let mut p = self.parser.lock().unwrap_or_else(PoisonError::into_inner);
            p.screen_mut().clear_scrollback();
            p.screen_mut().set_scrollback(0);
        }
        self.generation.fetch_add(1, Ordering::Release);
        self.write_bytes(b"\x0c");
        self.dirty.store(true, Ordering::Release);
    }

    fn visible_text(&self) -> String {
        let p = self.parser.lock().unwrap_or_else(PoisonError::into_inner);
        p.screen().contents()
    }

    fn recent_output_for_ai(&self) -> String {
        let text = self.visible_text();
        let trimmed: Vec<&str> = text
            .lines()
            .map(str::trim_end)
            .filter(|l| !l.is_empty())
            .collect();
        let start = trimmed.len().saturating_sub(80);
        trimmed[start..].join("\n")
    }

    fn terminate(&mut self) {
        self.exited.store(true, Ordering::Release);
        // Release callback writer clone too so the PTY input pipe closes completely.
        {
            let mut p = self.parser.lock().unwrap_or_else(PoisonError::into_inner);
            p.callbacks_mut().writer = None;
        }
        // Kill the child process FIRST on Windows ConPTY, then release pipes off the UI thread so
        // ClosePseudoConsole can never stall rendering or test teardown.
        let child = self.child.take();
        let writer = self.writer.take();
        let master = self.master.take();
        let _ = std::thread::Builder::new()
            .name("chimp-pty-close".into())
            .spawn(move || {
                if let Some(mut child) = child {
                    let _ = child.kill();
                    let _ = child.wait();
                }
                drop(writer);
                drop(master);
            });
    }
}

impl Drop for TerminalSession {
    fn drop(&mut self) {
        self.terminate();
    }
}

/// Docked bottom Terminal tool window (`Alt+F12`).
pub struct TerminalPanel {
    root: PathBuf,
    sessions: Vec<TerminalSession>,
    active: usize,
    next_id: usize,
    has_git_bash: bool,
    event_driven_wake: bool,
    measured_size: Arc<Mutex<(u16, u16)>>,
    wake_tx: async_channel::Sender<()>,
    render_cache: Option<RenderCache>,
    status_toast: Option<String>,
    focus: FocusHandle,
    _wake_task: Option<Task<()>>,
}

impl TerminalPanel {
    /// Creates the terminal tool window rooted at `root` and starts an initial PowerShell session.
    /// Pass `event_driven_wake = true` in the desktop app (disabled in single-threaded `TestAppContext`).
    pub fn new(root: PathBuf, event_driven_wake: bool, cx: &mut Context<Self>) -> Self {
        let has_git_bash = find_git_bash().is_some();
        let (wake_tx, wake_rx) = async_channel::bounded(1);
        let initial = TerminalSession::spawn(
            1,
            ShellKind::PowerShell,
            &root,
            INITIAL_ROWS,
            INITIAL_COLS,
            event_driven_wake.then(|| wake_tx.clone()),
        );
        let mut panel = Self {
            root,
            sessions: vec![initial],
            active: 0,
            next_id: 2,
            has_git_bash,
            event_driven_wake,
            measured_size: Arc::new(Mutex::new((INITIAL_ROWS, INITIAL_COLS))),
            wake_tx,
            render_cache: None,
            status_toast: None,
            focus: cx.focus_handle(),
            _wake_task: None,
        };
        if event_driven_wake {
            panel.start_wake_listener(wake_rx, cx);
        }
        panel
    }

    /// Opens a new terminal tab with `shell` in the workspace root.
    pub fn open_tab(&mut self, shell: ShellKind, cx: &mut Context<Self>) {
        let id = self.next_id;
        self.next_id += 1;
        let (rows, cols) = *self
            .measured_size
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let session = TerminalSession::spawn(
            id,
            shell,
            &self.root,
            rows,
            cols,
            self.event_driven_wake.then(|| self.wake_tx.clone()),
        );
        self.sessions.push(session);
        self.active = self.sessions.len() - 1;
        self.status_toast = None;
        cx.notify();
    }

    /// Closes tab at `idx`; if it was the last tab, opens a fresh PowerShell tab.
    pub fn close_tab(&mut self, idx: usize, cx: &mut Context<Self>) {
        if idx >= self.sessions.len() {
            return;
        }
        let mut removed = self.sessions.remove(idx);
        removed.terminate();
        if self.sessions.is_empty() {
            self.open_tab(ShellKind::PowerShell, cx);
            return;
        }
        if self.active >= self.sessions.len() {
            self.active = self.sessions.len() - 1;
        }
        cx.notify();
    }

    /// Restarts the currently active tab's shell in the project root.
    pub fn restart_active(&mut self, cx: &mut Context<Self>) {
        let Some(current) = self.sessions.get(self.active) else {
            return;
        };
        let id = current.id;
        let shell = current.shell;
        let cwd = current.cwd.clone();
        let (rows, cols) = *self
            .measured_size
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let wake_tx = self.event_driven_wake.then(|| self.wake_tx.clone());
        if let Some(old) = self.sessions.get_mut(self.active) {
            old.terminate();
            *old = TerminalSession::spawn(id, shell, &cwd, rows, cols, wake_tx);
        }
        self.status_toast = Some("Terminal restarted.".into());
        cx.notify();
    }

    /// Sends raw text into the active terminal (e.g. from external actions or tests).
    pub fn send_input(&self, text: &str) {
        if let Some(session) = self.sessions.get(self.active) {
            session.write_bytes(text.as_bytes());
        }
    }

    /// Number of open terminal tabs.
    #[must_use]
    pub fn tab_count(&self) -> usize {
        self.sessions.len()
    }

    fn start_wake_listener(
        &mut self,
        wake_rx: async_channel::Receiver<()>,
        cx: &mut Context<Self>,
    ) {
        self._wake_task = Some(cx.spawn(async move |this, cx| {
            let mut last_notify = Instant::now()
                .checked_sub(BURST_COALESCE)
                .unwrap_or_else(Instant::now);
            while wake_rx.recv().await.is_ok() {
                // Keep single keystrokes at 0ms latency; coalesce high-throughput output bursts
                // to ~60fps so `cargo build` or `dir` never floods GPUI with hundreds of redraws/sec.
                let elapsed = last_notify.elapsed();
                if elapsed < BURST_COALESCE {
                    cx.background_executor()
                        .timer(BURST_COALESCE - elapsed)
                        .await;
                    while wake_rx.try_recv().is_ok() {}
                }
                last_notify = Instant::now();
                let ok = this.update(cx, |panel, cx| {
                    let (rows, cols) = *panel
                        .measured_size
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    let mut any_dirty = false;
                    for session in &mut panel.sessions {
                        session.resize(rows, cols);
                        if session.dirty.swap(false, Ordering::AcqRel) {
                            any_dirty = true;
                        }
                    }
                    if any_dirty {
                        cx.notify();
                    }
                });
                if ok.is_err() {
                    break;
                }
            }
        }));
    }

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ks = &event.keystroke;
        let m = &ks.modifiers;

        // Allow Alt+F12 to bubble up so the workspace toggles the terminal window.
        if m.alt && !m.control && !m.shift && ks.key.eq_ignore_ascii_case("f12") {
            return;
        }

        let Some(session) = self.sessions.get(self.active) else {
            return;
        };

        // Ctrl+Shift+C: Copy visible terminal contents
        if m.control && m.shift && !m.alt && ks.key.eq_ignore_ascii_case("c") {
            let text = session.visible_text();
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            self.status_toast = Some("Copied terminal output to clipboard.".into());
            cx.stop_propagation();
            cx.notify();
            return;
        }

        // Ctrl+V or Ctrl+Shift+V: Paste text from clipboard
        if m.control && !m.alt && ks.key.eq_ignore_ascii_case("v") {
            if let Some(item) = cx.read_from_clipboard()
                && let Some(text) = item.text()
            {
                let bracketed = session
                    .parser
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .screen()
                    .bracketed_paste();
                if bracketed {
                    session.write_bytes(b"\x1b[200~");
                    session.write_bytes(text.as_bytes());
                    session.write_bytes(b"\x1b[201~");
                } else {
                    session.write_bytes(text.replace('\n', "\r").as_bytes());
                }
            }
            cx.stop_propagation();
            return;
        }

        // Shift+PageUp / Shift+PageDown: Scroll terminal history
        if m.shift && !m.control && !m.alt {
            if ks.key == "pageup" {
                session.scroll_by(10);
                cx.stop_propagation();
                cx.notify();
                return;
            }
            if ks.key == "pagedown" {
                session.scroll_by(-10);
                cx.stop_propagation();
                cx.notify();
                return;
            }
        }

        let app_cursor = session
            .parser
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .screen()
            .application_cursor();

        if let Some(bytes) = encode_keystroke(ks, app_cursor) {
            self.status_toast = None;
            session.write_bytes(&bytes);
            cx.stop_propagation();
        }
    }

    fn handle_scroll_wheel(
        &mut self,
        event: &ScrollEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.sessions.get(self.active) else {
            return;
        };
        let delta_y: f32 = match event.delta {
            ScrollDelta::Lines(pt) => pt.y * 3.0,
            ScrollDelta::Pixels(pt) => f32::from(pt.y) / CELL_HEIGHT_PX,
        };
        #[allow(clippy::cast_possible_truncation)]
        let lines = delta_y.round() as isize;
        if lines != 0 {
            session.scroll_by(lines);
            cx.notify();
        }
    }
}

/// Converts a GPUI keystroke to VT100/xterm bytes for the PTY.
fn encode_keystroke(ks: &gpui_kit::Keystroke, app_cursor: bool) -> Option<Vec<u8>> {
    let m = &ks.modifiers;
    let key = ks.key.as_str();

    // Ctrl+<key> control codes
    if m.control && !m.alt && !m.platform {
        if key.len() == 1 {
            let b = key.as_bytes()[0].to_ascii_lowercase();
            if b.is_ascii_lowercase() {
                return Some(vec![b - b'a' + 1]);
            }
            match b {
                b'[' => return Some(vec![0x1b]),
                b'\\' => return Some(vec![0x1c]),
                b']' => return Some(vec![0x1d]),
                b' ' | b'@' => return Some(vec![0x00]),
                _ => {}
            }
        }
        return match key {
            "backspace" => Some(vec![0x17]),
            "left" => Some(b"\x1b[1;5D".to_vec()),
            "right" => Some(b"\x1b[1;5C".to_vec()),
            "up" => Some(b"\x1b[1;5A".to_vec()),
            "down" => Some(b"\x1b[1;5B".to_vec()),
            _ => None,
        };
    }

    // Special named keys
    let special: Option<&[u8]> = match key {
        "enter" => Some(b"\r"),
        "backspace" => Some(b"\x7f"),
        "tab" => Some(if m.shift { b"\x1b[Z" } else { b"\t" }),
        "escape" => Some(b"\x1b"),
        "space" => Some(b" "),
        "up" => Some(if app_cursor { b"\x1bOA" } else { b"\x1b[A" }),
        "down" => Some(if app_cursor { b"\x1bOB" } else { b"\x1b[B" }),
        "right" => Some(if app_cursor { b"\x1bOC" } else { b"\x1b[C" }),
        "left" => Some(if app_cursor { b"\x1bOD" } else { b"\x1b[D" }),
        "home" => Some(if app_cursor { b"\x1bOH" } else { b"\x1b[H" }),
        "end" => Some(if app_cursor { b"\x1bOF" } else { b"\x1b[F" }),
        "delete" => Some(b"\x1b[3~"),
        "insert" => Some(b"\x1b[2~"),
        "pageup" => Some(b"\x1b[5~"),
        "pagedown" => Some(b"\x1b[6~"),
        "f1" => Some(b"\x1bOP"),
        "f2" => Some(b"\x1bOQ"),
        "f3" => Some(b"\x1bOR"),
        "f4" => Some(b"\x1bOS"),
        "f5" => Some(b"\x1b[15~"),
        "f6" => Some(b"\x1b[17~"),
        "f7" => Some(b"\x1b[18~"),
        "f8" => Some(b"\x1b[19~"),
        "f9" => Some(b"\x1b[20~"),
        "f10" => Some(b"\x1b[21~"),
        "f11" => Some(b"\x1b[23~"),
        "f12" => Some(b"\x1b[24~"),
        _ => None,
    };
    if let Some(seq) = special {
        return Some(seq.to_vec());
    }

    // Printable UTF-8 character (including Shift symbols)
    if !m.control && !m.platform {
        if let Some(ch_str) = &ks.key_char
            && !ch_str.is_empty()
        {
            if m.alt {
                let mut out = Vec::with_capacity(1 + ch_str.len());
                out.push(0x1b);
                out.extend_from_slice(ch_str.as_bytes());
                return Some(out);
            }
            return Some(ch_str.as_bytes().to_vec());
        }
        if key.chars().count() == 1 && !m.alt {
            return Some(key.as_bytes().to_vec());
        }
    }

    None
}

/// JetBrains New UI Dark ANSI 16-color + 256-color + TrueColor resolver.
fn resolve_color(color: VtColor, is_fg: bool) -> Option<Hsla> {
    let hex = match color {
        VtColor::Default => return None,
        VtColor::Rgb(r, g, b) => {
            let packed = (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b);
            return Some(Hsla::from(Rgba::from(rgb(packed))));
        }
        VtColor::Idx(idx) => match idx {
            // Standard ANSI 0..15 tuned for JetBrains Dark Island (#1E1F22 canvas)
            0 => if is_fg { 0x4E_51_57 } else { 0x1E_1F_22 },
            1 => 0xF7_54_64,
            2 => 0x6A_AB_73,
            3 => 0xE0_A4_4B,
            4 => 0x56_A8_F5,
            5 => 0xC7_7D_BB,
            6 => 0x2A_AC_B8,
            7 => 0xBC_BE_C4,
            8 => 0x6F_73_7A,
            9 => 0xFF_7B_89,
            10 => 0x85_C9_8E,
            11 => 0xF5_C7_6A,
            12 => 0x7C_C0_FF,
            13 => 0xE2_9B_E0,
            14 => 0x56_D4_DE,
            15 => 0xDF_E1_E5,
            // 6x6x6 xterm color cube (16..=231)
            16..=231 => {
                let n = idx - 16;
                let r = n / 36;
                let g = (n % 36) / 6;
                let b = n % 6;
                let lvl = |v: u8| if v == 0 { 0u32 } else { u32::from(v) * 40 + 55 };
                (lvl(r) << 16) | (lvl(g) << 8) | lvl(b)
            }
            // 24-step grayscale ramp (232..=255)
            232..=255 => {
                let g = u32::from(idx - 232) * 10 + 8;
                (g << 16) | (g << 8) | g
            }
        },
    };
    Some(Hsla::from(Rgba::from(rgb(hex))))
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct CellStyleKey {
    fg: VtColor,
    bg: VtColor,
    bold: bool,
    dim: bool,
    italic: bool,
    underline: bool,
    inverse: bool,
    is_cursor: bool,
}

fn style_key_to_highlight(key: CellStyleKey, focused: bool) -> Option<HighlightStyle> {
    let default_fg = Hsla::from(Rgba::from(rgb(TEXT_PRIMARY)));
    let default_bg = Hsla::from(Rgba::from(rgb(BG_EDITOR)));

    let mut fg = resolve_color(key.fg, true);
    let mut bg = resolve_color(key.bg, false);

    if key.inverse {
        let eff_fg = fg.unwrap_or(default_fg);
        let eff_bg = bg.unwrap_or(default_bg);
        fg = Some(eff_bg);
        bg = Some(eff_fg);
    }

    if key.is_cursor {
        if focused {
            fg = Some(Hsla::from(Rgba::from(rgb(BG_EDITOR))));
            bg = Some(Hsla::from(Rgba::from(rgb(TEXT_BRIGHT))));
        } else {
            bg = Some(Hsla::from(Rgba::from(rgb(0x4E_51_57))));
        }
    }

    if key.dim
        && let Some(mut c) = fg.or(Some(default_fg))
    {
        c.a *= 0.65;
        fg = Some(c);
    }

    let font_weight = key.bold.then_some(FontWeight::BOLD);
    let font_style = key.italic.then_some(FontStyle::Italic);
    let underline = key.underline.then_some(UnderlineStyle {
        thickness: px(1.),
        color: fg,
        wavy: false,
    });

    if fg.is_none()
        && bg.is_none()
        && font_weight.is_none()
        && font_style.is_none()
        && underline.is_none()
    {
        return None;
    }

    Some(HighlightStyle {
        color: fg,
        font_weight,
        font_style,
        background_color: bg,
        underline,
        ..HighlightStyle::default()
    })
}

/// Renders every row of a [`vt100::Screen`] into compact `(line, highlights)` pairs.
fn snapshot_screen_rows(
    screen: &vt100::Screen,
    focused: bool,
) -> Vec<(SharedString, Vec<(Range<usize>, HighlightStyle)>)> {
    let (rows_nz, cols_nz) = screen.size();
    let rows = rows_nz.get();
    let cols = cols_nz.get();
    let (cur_row, cur_col) = screen.cursor_position();
    let show_cursor = screen.scrollback() == 0 && !screen.hide_cursor();

    let mut out = Vec::with_capacity(usize::from(rows));
    for r in 0..rows {
        let mut line = String::with_capacity(usize::from(cols));
        let mut highlights: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
        let mut run_start: usize = 0;
        let mut run_key: Option<CellStyleKey> = None;

        // Find last non-default cell (or cursor col) so empty trailing columns stay lightweight.
        let mut last_col: u16 = 0;
        for c in (0..cols).rev() {
            let is_cursor = show_cursor && r == cur_row && c == cur_col;
            if is_cursor {
                last_col = c + 1;
                break;
            }
            if let Some(cell) = screen.cell(r, c)
                && (cell.has_contents()
                    || cell.bgcolor() != VtColor::Default
                    || cell.inverse())
            {
                last_col = c + 1;
                break;
            }
        }

        for c in 0..last_col {
            let Some(cell) = screen.cell(r, c) else {
                continue;
            };
            if cell.is_wide_continuation() {
                continue;
            }
            let is_cursor = show_cursor && r == cur_row && c == cur_col;
            let key = CellStyleKey {
                fg: cell.fgcolor(),
                bg: cell.bgcolor(),
                bold: cell.bold(),
                dim: cell.dim(),
                italic: cell.italic(),
                underline: cell.underline(),
                inverse: cell.inverse(),
                is_cursor,
            };

            let byte_pos = line.len();
            if run_key != Some(key) {
                if let Some(prev) = run_key
                    && run_start < byte_pos
                    && let Some(style) = style_key_to_highlight(prev, focused)
                {
                    highlights.push((run_start..byte_pos, style));
                }
                run_start = byte_pos;
                run_key = Some(key);
            }

            let text = cell.contents();
            if text.is_empty() {
                line.push(' ');
            } else {
                line.push_str(text);
            }
        }

        if let Some(prev) = run_key
            && run_start < line.len()
            && let Some(style) = style_key_to_highlight(prev, focused)
        {
            highlights.push((run_start..line.len(), style));
        }

        if line.is_empty() {
            line.push(' ');
        }
        out.push((SharedString::from(line), highlights));
    }
    out
}

impl EventEmitter<TerminalPanelEvent> for TerminalPanel {}
impl EventEmitter<PanelEvent> for TerminalPanel {}

impl BasePanel for TerminalPanel {
    fn panel_name(&self) -> &'static str {
        "Terminal"
    }

    fn closable(&self, _: &App) -> bool {
        false
    }
}

impl Panel for TerminalPanel {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        "Terminal"
    }
}

impl Focusable for TerminalPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for TerminalPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus.is_focused(window);
        let active_idx = self.active.min(self.sessions.len().saturating_sub(1));

        let (rows_rendered, scrollback_offset, active_exited, active_err) =
            if let Some(session) = self.sessions.get(active_idx) {
                let generation = session.generation.load(Ordering::Acquire);
                let cache_hit = self.render_cache.as_ref().is_some_and(|c| {
                    c.session_id == session.id && c.generation == generation && c.focused == focused
                });
                if !cache_hit {
                    let guard = session
                        .parser
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    let screen = guard.screen();
                    let rendered = snapshot_screen_rows(screen, focused);
                    let sb = screen.scrollback();
                    drop(guard);
                    self.render_cache = Some(RenderCache {
                        session_id: session.id,
                        generation,
                        focused,
                        rows: rendered,
                        scrollback: sb,
                    });
                }
                let (rows, sb) = self
                    .render_cache
                    .as_ref()
                    .map_or_else(|| (Vec::new(), 0), |c| (c.rows.clone(), c.scrollback));
                (
                    rows,
                    sb,
                    session.exited.load(Ordering::Acquire),
                    session.error.clone(),
                )
            } else {
                (Vec::new(), 0, false, None)
            };

        // Top flat JetBrains tab & action strip
        let mut tab_strip = div().flex().items_center().gap(px(4.));
        for (idx, sess) in self.sessions.iter().enumerate() {
            let is_active = idx == active_idx;
            let exited = sess.exited.load(Ordering::Acquire);
            let title = SharedString::from(sess.title.clone());
            let dot_color = if exited { ACCENT_RED } else { ACCENT_GREEN };

            let mut pill = div()
                .id(SharedString::from(format!("term-tab:{idx}")))
                .test_support()
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.active = idx;
                    window.focus(&this.focus, cx);
                    cx.notify();
                }))
                .pl(px(8.))
                .pr(px(4.))
                .py(px(3.))
                .rounded(px(4.))
                .cursor_pointer()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(div().w(px(6.)).h(px(6.)).rounded(px(3.)).bg(rgb(dot_color)))
                .child(title);

            if is_active {
                pill = pill
                    .bg(rgb(BG_EDITOR))
                    .text_color(rgb(TEXT_BRIGHT))
                    .border_b(px(2.))
                    .border_color(rgb(ACCENT_BLUE));
            } else {
                pill = pill
                    .text_color(rgb(TEXT_MUTED))
                    .hover(|s| s.bg(rgb(BG_CONTROL)).text_color(rgb(TEXT_BRIGHT)));
            }

            pill = pill.child(
                div()
                    .id(SharedString::from(format!("term-close:{idx}")))
                    .test_support()
                    .px(px(4.))
                    .rounded(px(3.))
                    .text_color(rgb(TEXT_MUTED))
                    .hover(|s| s.bg(rgb(BG_CONTROL)).text_color(rgb(TEXT_BRIGHT)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.close_tab(idx, cx);
                    }))
                    .child("×"),
            );
            tab_strip = tab_strip.child(pill);
        }

        // Shell launchers
        tab_strip = tab_strip
            .child(ghost_button(
                "term-new-ps",
                "+ PS",
                cx.listener(|this, _, window, cx| {
                    this.open_tab(ShellKind::PowerShell, cx);
                    window.focus(&this.focus, cx);
                }),
            ))
            .child(ghost_button(
                "term-new-cmd",
                "+ CMD",
                cx.listener(|this, _, window, cx| {
                    this.open_tab(ShellKind::Cmd, cx);
                    window.focus(&this.focus, cx);
                }),
            ));
        if self.has_git_bash {
            tab_strip = tab_strip.child(ghost_button(
                "term-new-bash",
                "+ Bash",
                cx.listener(|this, _, window, cx| {
                    this.open_tab(ShellKind::GitBash, cx);
                    window.focus(&this.focus, cx);
                }),
            ));
        }

        let mut actions = div().flex().items_center().gap(px(4.));
        if scrollback_offset > 0 {
            actions = actions.child(button(
                "term-scroll-bottom",
                format!("↑ {scrollback_offset} lines • Bottom"),
                cx.listener(|this, _, window, cx| {
                    if let Some(s) = this.sessions.get(this.active) {
                        s.scroll_to_bottom();
                    }
                    window.focus(&this.focus, cx);
                    cx.notify();
                }),
            ));
        }
        if active_exited {
            actions = actions.child(
                div()
                    .text_color(rgb(ACCENT_RED))
                    .pr(px(4.))
                    .child("Exited"),
            );
        }
        actions = actions
            .child(
                div()
                    .id("term-send-ai")
                    .aria_label("Send recent terminal output to AI")
                    .test_support()
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(s) = this.sessions.get(this.active) {
                            let output = s.recent_output_for_ai();
                            if !output.trim().is_empty() {
                                cx.emit(TerminalPanelEvent::SendToAi {
                                    title: s.title.clone(),
                                    output,
                                });
                            }
                        }
                    }))
                    .pl(px(7.))
                    .pr(px(8.))
                    .py(px(3.))
                    .rounded(px(3.))
                    .bg(rgb(BG_CONTROL))
                    .border_l(px(3.))
                    .border_color(rgb(ACCENT_AI))
                    .text_color(rgb(TEXT_BRIGHT))
                    .hover(|s| s.bg(rgb(0x43_45_4A)))
                    .cursor_pointer()
                    .child("Send to AI"),
            )
            .child(ghost_button(
                "term-copy",
                "Copy",
                cx.listener(|this, _, _, cx| {
                    if let Some(s) = this.sessions.get(this.active) {
                        cx.write_to_clipboard(ClipboardItem::new_string(s.visible_text()));
                        this.status_toast = Some("Copied terminal screen.".into());
                        cx.notify();
                    }
                }),
            ))
            .child(ghost_button(
                "term-clear",
                "Clear",
                cx.listener(|this, _, window, cx| {
                    if let Some(s) = this.sessions.get(this.active) {
                        s.clear_screen();
                    }
                    window.focus(&this.focus, cx);
                    cx.notify();
                }),
            ))
            .child(ghost_button(
                "term-restart",
                "Restart",
                cx.listener(|this, _, window, cx| {
                    this.restart_active(cx);
                    window.focus(&this.focus, cx);
                }),
            ));

        let toolbar = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .px(px(8.))
            .py(px(4.))
            .bg(rgb(BG_CHROME))
            .border_b_1()
            .border_color(rgb(BORDER_SUBTLE))
            .child(tab_strip)
            .child(actions);

        // Bounds observer canvas so ConPTY automatically tracks dock resize
        let measured = Arc::clone(&self.measured_size);
        let resize_wake = self.wake_tx.clone();
        let resize_probe = canvas(
            move |bounds, _, _| {
                let w = (f32::from(bounds.size.width) - 16.0).max(160.0);
                let h = (f32::from(bounds.size.height) - 12.0).max(68.0);
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let cols = ((w / CELL_WIDTH_PX).floor() as u16).clamp(20, 400);
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let rows = ((h / CELL_HEIGHT_PX).floor() as u16).clamp(4, 200);
                let mut guard = measured.lock().unwrap_or_else(PoisonError::into_inner);
                if *guard != (rows, cols) {
                    *guard = (rows, cols);
                    let _ = resize_wake.try_send(());
                }
            },
            |_, (), _, _| {},
        )
        .absolute()
        .inset_0()
        .size_full();

        // Render VT100 rows using StyledText highlights
        let mut grid = div()
            .id("terminal-viewport")
            .test_support()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .px(px(8.))
            .py(px(6.))
            .bg(rgb(BG_EDITOR))
            .font_family("Consolas")
            .text_size(px(13.))
            .line_height(px(CELL_HEIGHT_PX))
            .whitespace_nowrap()
            .overflow_hidden()
            .cursor_text()
            .flex()
            .flex_col()
            .on_mouse_down(
                gpui_kit::MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, window, cx| {
                    window.focus(&this.focus, cx);
                    cx.notify();
                }),
            )
            .on_scroll(cx.listener(Self::handle_scroll_wheel))
            .child(resize_probe);

        for (line, highlights) in rows_rendered {
            let styled = if highlights.is_empty() {
                StyledText::new(line)
            } else {
                StyledText::new(line).with_highlights(highlights)
            };
            grid = grid.child(div().h(px(CELL_HEIGHT_PX)).child(styled));
        }

        let mut root = div()
            .id("terminal-panel")
            .test_support()
            .track_focus(&self.focus)
            .key_context("Terminal")
            .on_key_down(cx.listener(Self::handle_key_down))
            .on_mouse_down(
                gpui_kit::MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, window, cx| {
                    if !this.focus.is_focused(window) {
                        window.focus(&this.focus, cx);
                        cx.notify();
                    }
                }),
            )
            .size_full()
            .bg(rgb(BG_EDITOR))
            .text_color(rgb(TEXT_PRIMARY))
            .text_xs()
            .flex()
            .flex_col()
            .child(toolbar);

        if let Some(err) = active_err {
            root = root.child(
                div()
                    .px(px(10.))
                    .py(px(4.))
                    .bg(rgb(0x35_20_23))
                    .border_l(px(3.))
                    .border_color(rgb(ACCENT_RED))
                    .text_color(rgb(TEXT_BRIGHT))
                    .child(SharedString::from(format!("Terminal error: {err}"))),
            );
        } else if let Some(toast) = &self.status_toast {
            root = root.child(
                div()
                    .px(px(10.))
                    .py(px(3.))
                    .bg(rgb(0x22_29_38))
                    .border_l(px(3.))
                    .border_color(rgb(ACCENT_BLUE))
                    .text_color(rgb(TEXT_PRIMARY))
                    .child(SharedString::from(toast.clone())),
            );
        }

        root.child(grid)
    }
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn conpty_powershell_and_cmd_echo_works() {
        let cwd = std::env::current_dir().expect("cwd");
        let (tx, _rx) = async_channel::bounded(8);
        let mut ps = TerminalSession::spawn(1, ShellKind::PowerShell, &cwd, 24, 100, Some(tx.clone()));
        std::thread::sleep(Duration::from_millis(1200));
        ps.write_bytes(b"echo CHIMP_PS_OK\r");
        std::thread::sleep(Duration::from_millis(1000));
        let ps_out = ps.visible_text();
        ps.terminate();
        assert!(
            ps_out.contains("CHIMP_PS_OK"),
            "PowerShell did not echo CHIMP_PS_OK:\n{ps_out}"
        );

        let mut cmd = TerminalSession::spawn(2, ShellKind::Cmd, &cwd, 24, 100, Some(tx));
        std::thread::sleep(Duration::from_millis(600));
        cmd.write_bytes(b"echo CHIMP_CMD_OK\r");
        std::thread::sleep(Duration::from_millis(600));
        let cmd_out = cmd.visible_text();
        cmd.terminate();
        assert!(
            cmd_out.contains("CHIMP_CMD_OK"),
            "CMD did not echo CHIMP_CMD_OK:\n{cmd_out}"
        );
    }
}
