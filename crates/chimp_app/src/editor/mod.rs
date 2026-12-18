//! Editor tabs (T029): one dock panel per open file over the gpui-component code editor.
//! Text is read off the UI thread after the tab appears (keeps first frame fast, research R2),
//! and edits are saved automatically shortly after typing stops, as in JetBrains IDEs.
//! C# and TypeScript/JavaScript tabs are connected to their language server: diagnostics after
//! a short pause in typing, hover, and completion.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent};
use gpui_kit::component::input::{
    CompletionProvider, Editor, EditorState, HoverProvider, InputEvent, Position, Rope, RopeExt,
};
use gpui_kit::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, Styled, Task, TestSupportExt, Window, div,
};
use lsp_types::{CompletionContext, CompletionResponse, Hover};

use crate::language_servers::{Document, LanguageServers, is_completion_trigger};
use crate::languages::editor_language;

/// Idle time after the last edit before the file is written.
const AUTOSAVE_DELAY: Duration = Duration::from_millis(1000);
/// Idle time after the last edit before the language server is sent the new text.
const SYNC_DELAY: Duration = Duration::from_millis(300);

/// Load progress of an editor tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadState {
    /// Reading the file.
    Loading,
    /// Text is in the editor.
    Ready,
    /// The file could not be read (message shown in the tab).
    Failed(String),
}

/// Emitted by an editor tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorEvent {
    /// The tab became the shown tab of its group.
    Activated,
    /// The language server received this file (it may push diagnostics from now on).
    Synced,
}

/// One open file.
pub struct EditorPanel {
    path: PathBuf,
    title: SharedString,
    editor: Entity<EditorState>,
    state: LoadState,
    dirty: bool,
    save_error: Option<String>,
    document: Option<Arc<Document>>,
    /// Where to put the cursor once the text has loaded.
    pending_cursor: Option<Position>,
    _load: Task<()>,
    autosave: Option<Task<()>>,
    sync: Option<Task<()>>,
}

impl EditorPanel {
    /// Opens `path`; the text arrives asynchronously. With `servers`, C# and TS/JS files get
    /// diagnostics, hover and completion.
    pub fn new(
        path: PathBuf,
        servers: Option<&Arc<LanguageServers>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let language = editor_language(&path);
        let document = servers.and_then(|s| Document::new(&path, s));
        let editor = cx.new(|cx| {
            let mut state = EditorState::new(window, cx).language(language);
            if let Some(document) = &document {
                let provider = Rc::new(LspProvider(Arc::clone(document)));
                let lsp = state.lsp_mut();
                lsp.hover_provider = Some(provider.clone());
                lsp.completion_provider = Some(provider);
            }
            state
        });
        cx.subscribe_in(&editor, window, Self::on_editor_event)
            .detach();
        let title = path.file_name().map_or_else(
            || "untitled".into(),
            |n| n.to_string_lossy().into_owned().into(),
        );
        let load = Self::load(path.clone(), window, cx);
        Self {
            path,
            title,
            editor,
            state: LoadState::Loading,
            dirty: false,
            save_error: None,
            document,
            pending_cursor: None,
            _load: load,
            autosave: None,
            sync: None,
        }
    }

    fn load(path: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn_in(window, async move |this, cx| {
            let text = cx
                .background_executor()
                .spawn(async move { std::fs::read_to_string(&path) })
                .await;
            // The tab may already be closed; nothing to do then.
            let _ = this.update_in(cx, |panel, window, cx| {
                match text {
                    Ok(text) => {
                        if let Some(document) = &panel.document {
                            document.set_text(&text);
                        }
                        panel
                            .editor
                            .update(cx, |e, cx| e.set_value(text, window, cx));
                        panel.state = LoadState::Ready;
                        if let Some(position) = panel.pending_cursor.take() {
                            panel
                                .editor
                                .update(cx, |e, cx| e.set_cursor_position(position, window, cx));
                        }
                        panel.sync_now(cx);
                    }
                    Err(e) => panel.state = LoadState::Failed(e.to_string()),
                }
                cx.notify();
            });
        })
    }

    /// File shown in this tab.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Load progress.
    #[must_use]
    pub fn load_state(&self) -> &LoadState {
        &self.state
    }

    /// Unsaved edits exist.
    #[must_use]
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// Last save failure, if any (shown in the tab).
    #[must_use]
    pub fn save_error(&self) -> Option<&str> {
        self.save_error.as_deref()
    }

    /// The editor state (cursor, text, diagnostics).
    #[must_use]
    pub fn editor(&self) -> &Entity<EditorState> {
        &self.editor
    }

    /// Moves the cursor to a 1-based line and column (now, or once the text has loaded).
    pub fn go_to(
        &mut self,
        line: u32,
        column: Option<u32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let position = Position::new(
            line.saturating_sub(1),
            column.map_or(0, |c| c.saturating_sub(1)),
        );
        if self.state == LoadState::Ready {
            self.editor
                .update(cx, |e, cx| e.set_cursor_position(position, window, cx));
        } else {
            self.pending_cursor = Some(position);
        }
    }

    /// The language-server view of this file, for C# and TS/JS tabs.
    #[must_use]
    pub fn document(&self) -> Option<&Arc<Document>> {
        self.document.as_ref()
    }

    /// Replaces the shown diagnostics (from a pull, or pushed by the server for `version`).
    /// Diagnostics for an older version than the editor's text are dropped.
    pub fn apply_diagnostics(
        &mut self,
        version: Option<i32>,
        diagnostics: Vec<lsp_types::Diagnostic>,
        cx: &mut Context<Self>,
    ) {
        let current = self.document.as_ref().map(|d| d.version());
        if let (Some(version), Some(current)) = (version, current)
            && version < current
        {
            return;
        }
        self.editor.update(cx, |state, cx| {
            if let Some(set) = state.diagnostics_mut() {
                set.clear();
                set.extend(diagnostics);
            }
            cx.notify();
        });
    }

    /// Sends the current text to the language server and refreshes pulled diagnostics.
    fn sync_now(&mut self, cx: &mut Context<Self>) {
        let Some(document) = self.document.clone() else {
            return;
        };
        let version = document.version();
        self.sync = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { document.sync_and_pull() })
                .await;
            let _ = this.update(cx, |panel, cx| {
                // A server that is missing or failed to start leaves the tab a plain editor.
                if let Ok(pulled) = result {
                    cx.emit(EditorEvent::Synced);
                    if let Some(items) = pulled {
                        panel.apply_diagnostics(Some(version), items, cx);
                    }
                }
            });
        }));
    }

    /// Re-reads the file after something else changed it (a Git command), keeping the cursor.
    /// Unsaved edits are never thrown away: callers save first.
    pub fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dirty || self.state != LoadState::Ready {
            return;
        }
        match std::fs::read_to_string(&self.path) {
            Ok(text) if text == self.editor.read(cx).value().as_ref() => {}
            Ok(_) => {
                self.pending_cursor = Some(self.editor.read(cx).cursor_position());
                self.state = LoadState::Loading;
                self._load = Self::load(self.path.clone(), window, cx);
            }
            Err(e) => {
                self.state = LoadState::Failed(e.to_string());
                cx.notify();
            }
        }
    }

    /// Writes the editor text to disk now.
    pub fn save(&mut self, cx: &mut Context<Self>) {
        if self.state != LoadState::Ready || !self.dirty {
            return;
        }
        let text = self.editor.read(cx).value();
        match std::fs::write(&self.path, text.as_bytes()) {
            Ok(()) => {
                self.dirty = false;
                self.save_error = None;
            }
            Err(e) => self.save_error = Some(e.to_string()),
        }
        cx.notify();
    }

    fn on_editor_event(
        &mut self,
        _: &Entity<EditorState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Change if self.state == LoadState::Ready => {
                self.dirty = true;
                if self.document.is_some() {
                    self.sync = Some(cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(SYNC_DELAY).await;
                        let _ = this.update(cx, |panel, cx| {
                            let text = panel.editor.read(cx).value();
                            if let Some(document) = &panel.document {
                                document.set_text(&text);
                            }
                            panel.sync_now(cx);
                        });
                    }));
                }
                self.autosave = Some(cx.spawn_in(window, async move |this, cx| {
                    cx.background_executor().timer(AUTOSAVE_DELAY).await;
                    let _ = this.update(cx, |panel, cx| panel.save(cx));
                }));
            }
            InputEvent::Blur => self.save(cx),
            _ => {}
        }
    }
}

impl EventEmitter<PanelEvent> for EditorPanel {}
impl EventEmitter<EditorEvent> for EditorPanel {}

impl BasePanel for EditorPanel {
    fn panel_name(&self) -> &'static str {
        "Editor"
    }

    fn set_active(&mut self, active: bool, _: &mut Window, cx: &mut Context<Self>) {
        if active {
            cx.emit(EditorEvent::Activated);
        }
    }

    /// Closing a tab saves it first, so the last second of typing is never lost.
    fn on_removed(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.save(cx);
        if let Some(document) = self.document.clone() {
            cx.background_executor()
                .spawn(async move { document.close() })
                .detach();
        }
    }
}

impl Panel for EditorPanel {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        if self.dirty {
            format!("{} •", self.title)
        } else {
            self.title.to_string()
        }
    }
}

impl Focusable for EditorPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.editor.focus_handle(cx)
    }
}

impl Render for EditorPanel {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let id = SharedString::from(format!("editor:{}", self.path.display()));
        let body = match &self.state {
            LoadState::Failed(message) => div()
                .p_4()
                .child(format!("Could not open file: {message}"))
                .into_any_element(),
            _ => Editor::new(&self.editor).size_full().into_any_element(),
        };
        div()
            .id(id)
            .test_support()
            .size_full()
            .flex()
            .flex_col()
            .children(
                self.save_error
                    .as_ref()
                    .map(|e| div().p_1().child(format!("Not saved: {e}"))),
            )
            .child(body)
    }
}

/// Hover and completion for one document, answered by its language server.
struct LspProvider(Arc<Document>);

impl LspProvider {
    /// Runs `request` against the server after sending it `text`, off the UI thread.
    fn request<T: Send + 'static>(
        &self,
        text: &Rope,
        offset: usize,
        cx: &App,
        request: impl FnOnce(&chimp_lsp::LspClient, &Path, lsp_types::Position) -> chimp_lsp::Result<T>
        + Send
        + 'static,
    ) -> Task<gpui_kit::Result<T>> {
        let document = Arc::clone(&self.0);
        document.set_text(&text.to_string());
        let position = text.offset_to_position(offset);
        cx.background_executor().spawn(async move {
            let client = document.sync()?;
            Ok(request(&client, document.path(), position)?)
        })
    }
}

impl HoverProvider for LspProvider {
    fn hover(
        &self,
        text: &Rope,
        offset: usize,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<gpui_kit::Result<Option<Hover>>> {
        self.request(text, offset, cx, |client, path, at| client.hover(path, at))
    }
}

impl CompletionProvider for LspProvider {
    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        _: CompletionContext,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<gpui_kit::Result<CompletionResponse>> {
        self.request(text, offset, cx, |client, path, at| {
            client.completion(path, at)
        })
    }

    fn is_completion_trigger(&self, _: usize, new_text: &str, _: &mut App) -> bool {
        is_completion_trigger(new_text)
    }
}
