//! The IDE window: dock with the Project tool window on the left, editor/review/PR/settings tabs
//! in the center, AI/My Work on the right, Run/Git/PRs/Usages at the bottom, top toolbar,
//! notification/confirmation banners, and status bar.

use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chimp_ado::models::{PipelineRun, PullRequest, StateCategory, WorkItem};
use chimp_ado::poller::{ACTIVE_CADENCE, ActivityNotification, PollTracker, poll_once};
use chimp_ai::drafting::{DraftBackend, draft_commit_message};
use chimp_ai::recovery::recover_on_startup;
use chimp_core::project::Project;
use chimp_core::review::RunReview;
use chimp_core::run::AiRun;
use chimp_core::session::{ContextItem, ContextItemKind, PullRequestRef, WorkItemRef};
use chimp_git::{DiffTarget, Git, apply_review, compute_run_diff};
use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt;
use gpui_kit::component::Icon;
use gpui_kit::component::dock::{DockArea, DockEvent, DockPlacement, DockSkin, PanelId};
use gpui_kit::component::menu::AppMenuBar;
use gpui_kit::{
    App, AppContext, Context, Entity, EntityId, FocusHandle, Focusable, InteractiveElement,
    IntoElement, ModifiersChangedEvent, ParentElement, PathPromptOptions, Render, SharedString,
    StatefulInteractiveElement, Styled, Task, TestSupportExt, Window, div, px, rgb,
};

use crate::actions::{
    AskAiSelection, Build, CloseTab, Commit, ContextActions, CreatePullRequest, FindUsages,
    FixWithAi, GoToDefinition, NavBack, NavForward, OpenFilePicker, OpenFolder, OpenSettings, Push,
    QuitApp, RecentFiles, Rename, RunTests, RunUnified, SaveAll, SearchAction, SearchEverywhere,
    SearchFile, SearchInFiles, SearchSymbol, StartWork, StopAiRun, ToggleAi, ToggleCommit,
    ToggleFeedback, ToggleGit, ToggleMyWork, ToggleProject, TogglePullRequests, ToggleRun,
    ToggleTerminal, UpdateProject,
};
use crate::ado_state::SharedAdo;
use crate::editor::{EditorEvent, EditorPanel};
use crate::keymap::{Keymap, KeymapProblem};
use crate::language_servers::{LanguageServers, ServerSource, display_name};
use crate::memory::private_bytes;
use crate::project_tree::TreeModel;
use crate::repo::{GitOp, PushPlan, Repo, RepoEvent, VcsRequest};
use crate::runtime::runtime;
use crate::status::StatusInfo;
use crate::theme::{
    ACCENT_AI, ACCENT_AMBER, ACCENT_BLUE, ACCENT_GREEN, BG_CARD, BG_CHROME, BG_CONTROL, BG_EDITOR,
    BORDER_DARK, BORDER_SUBTLE, TEXT_BRIGHT, TEXT_MUTED, TEXT_PRIMARY, TEXT_SUBTLE,
};
use crate::window_state::{DockLayout, Side, WindowState};
use crate::windows::ai_panel::{AiPanel, AiPanelEvent};
use crate::windows::commit::{CommitPanel, DraftCommitMessage};
use crate::windows::create_pr::{CreatePrEvent, CreatePrPanel};
use crate::windows::diff_view::{DiffContent, DiffView};
use crate::windows::feedback::{FeedbackPanel, FeedbackPanelEvent};
use crate::windows::git::GitPanel;
use crate::windows::my_work::{MyWorkEvent, MyWorkPanel};
use crate::windows::pipeline::{PipelinePanel, PipelinePanelEvent};
use crate::windows::pr_review::{PrReviewEvent, PrReviewPanel};
use crate::windows::project::{OpenFile, ProjectPanel};
use crate::windows::pull_requests::{PullRequestsEvent, PullRequestsPanel};
use crate::windows::run::{FixFailuresWithAi, OpenLocation, RunKind, RunPanel};
use crate::windows::run_review::{RunReviewEvent, RunReviewPanel};
use crate::windows::search_everywhere::{SearchEverywhereEvent, SearchEverywherePanel, SearchTab};
use crate::windows::settings::{SettingsEvent, SettingsPanel};
use crate::windows::terminal::{TerminalPanel, TerminalPanelEvent};
use crate::windows::usages::{UsageLocation, UsagesPanel, UsagesPanelEvent};
use crate::windows::welcome::{WelcomeAction, WelcomePanel};
use crate::windows::work_item::{WorkItemPanel, WorkItemPanelEvent};

const LAYOUT_VERSION: usize = 1;
const SAVE_DELAY: Duration = Duration::from_millis(500);
const PROJECT_WIDTH: f32 = 280.;
const RIGHT_WIDTH: f32 = 420.;
const RUN_HEIGHT: f32 = 260.;
const DIAGNOSTICS_POLL: Duration = Duration::from_millis(250);
const DOUBLE_SHIFT_WINDOW: Duration = Duration::from_millis(400);
const SIDES: [(Side, DockPlacement); 3] = [
    (Side::Left, DockPlacement::Left),
    (Side::Bottom, DockPlacement::Bottom),
    (Side::Right, DockPlacement::Right),
];

/// Construction options.
#[derive(Debug, Clone)]
pub struct WorkspaceOptions {
    /// Live-update the project tree from file-system events.
    pub watch_files: bool,
    /// Where layout and open tabs are saved and restored from; `None` keeps nothing.
    pub state_file: Option<PathBuf>,
    /// Where isolated AI run worktrees live; `None` uses a temp subdirectory.
    pub runs_dir: Option<PathBuf>,
    /// Where task-session JSONL history lives; `None` uses a temp subdirectory.
    pub sessions_dir: Option<PathBuf>,
    /// How often the status bar re-reads memory use (and idle language servers are stopped);
    /// `None` hides it.
    pub memory_refresh: Option<Duration>,
    /// Language servers for C# and TS/JS files; `None` opens every file as plain text.
    pub language_servers: Option<ServerSource>,
    /// Open the AI Assistant right dock and Welcome tab on initial launch (enabled in the desktop
    /// binary; off in tests so layout-only tests see an empty center).
    pub open_ai_on_start: bool,
}

impl Default for WorkspaceOptions {
    fn default() -> Self {
        Self {
            watch_files: true,
            state_file: None,
            runs_dir: None,
            sessions_dir: None,
            memory_refresh: Some(Duration::from_secs(5)),
            language_servers: None,
            open_ai_on_start: false,
        }
    }
}

/// Pending "Start Work" confirmation when working tree is dirty or branch exists.
#[derive(Debug, Clone)]
enum StartWorkPrompt {
    DirtyTree {
        item: WorkItem,
        branch: String,
    },
    BranchExists {
        item: WorkItem,
        branch: String,
    },
}

/// One project window.
pub struct Workspace {
    project: Project,
    ado: SharedAdo,
    watch_files: bool,
    runs_dir: PathBuf,
    sessions_dir: PathBuf,
    menu_bar: Entity<AppMenuBar>,
    dock: Entity<DockArea>,
    _skin: Rc<DockSkin>,
    project_panel: Entity<ProjectPanel>,
    run_panel: Option<Entity<RunPanel>>,
    terminal_panel: Option<Entity<TerminalPanel>>,
    repo: Entity<Repo>,
    commit_panel: Option<Entity<CommitPanel>>,
    git_panel: Option<Entity<GitPanel>>,
    ai_panel: Option<Entity<AiPanel>>,
    feedback_panel: Option<Entity<FeedbackPanel>>,
    my_work_panel: Option<Entity<MyWorkPanel>>,
    pr_panel: Option<Entity<PullRequestsPanel>>,
    usages_panel: Option<Entity<UsagesPanel>>,
    search_panel: Option<Entity<SearchEverywherePanel>>,
    settings_panel: Option<Entity<SettingsPanel>>,
    welcome_panel: Option<Entity<WelcomePanel>>,
    diff_views: Vec<Entity<DiffView>>,
    review_panels: Vec<Entity<RunReviewPanel>>,
    work_item_panels: Vec<Entity<WorkItemPanel>>,
    create_pr_panel: Option<Entity<CreatePrPanel>>,
    pr_review_panels: Vec<Entity<PrReviewPanel>>,
    pipeline_panels: Vec<Entity<PipelinePanel>>,
    /// A push waiting for the developer's yes (FR-006).
    push_plan: Option<PushPlan>,
    /// Start-work conflict prompt (dirty working tree or existing branch).
    start_work_prompt: Option<StartWorkPrompt>,
    /// Dismissible toast notification (PR updates, start-work results, recovered runs).
    notification: Option<String>,
    /// Interrupted runs recovered from disk on startup.
    recovered_runs: Vec<AiRun>,
    vcs_task: Option<Task<()>>,
    bg_task: Option<Task<()>>,
    editors: Vec<Entity<EditorPanel>>,
    active_file: Option<PathBuf>,
    recent_files: Vec<PathBuf>,
    nav_history: Vec<(PathBuf, u32, u32)>,
    nav_index: usize,
    last_shift_tap: Option<Instant>,
    shift_was_down: bool,
    problems: Vec<String>,
    status: StatusInfo,
    focus: FocusHandle,
    state_file: Option<PathBuf>,
    save_task: Option<Task<()>>,
    servers: Option<Arc<LanguageServers>>,
    diagnostics_poll: Option<Task<()>>,
    polling: bool,
    _memory_task: Option<Task<()>>,
    _ado_poll_task: Option<Task<()>>,
}

impl Workspace {
    /// Builds the window contents for an opened project.
    pub fn new(
        project: Project,
        keymap: &Keymap,
        options: WorkspaceOptions,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (dock, skin) = DockSkin::dock_area("chimpide-main", Some(LAYOUT_VERSION), window, cx);
        dock.update(cx, |d, cx| d.set_center_emptiable(true, window, cx));
        crate::menu_bar::install_menus(cx);
        let menu_bar = AppMenuBar::new(cx);

        let runs_dir = options
            .runs_dir
            .clone()
            .unwrap_or_else(|| std::env::temp_dir().join("chimpide-runs"));
        let sessions_dir = options
            .sessions_dir
            .clone()
            .unwrap_or_else(|| std::env::temp_dir().join("chimpide-sessions"));
        let ado = SharedAdo::new(project.ado_link.clone());

        let mut problems: Vec<String> = project
            .diagnostics
            .iter()
            .map(|d| format!("project.toml {}: {}", d.key, d.message))
            .collect();
        problems.extend(keymap.problems().iter().map(describe_keymap_problem));

        let model = TreeModel::open(&project.root_path).unwrap_or_else(|e| {
            problems.push(format!("Could not read the project folder: {e}"));
            TreeModel::empty(&project.root_path)
        });
        let project_panel = cx.new(|cx| ProjectPanel::new(model, options.watch_files, cx));
        cx.subscribe_in(
            &project_panel,
            window,
            |this, _, OpenFile(path), window, cx| {
                this.open_file(path.clone(), window, cx);
            },
        )
        .detach();
        dock.update(cx, |d, cx| {
            d.add_panel(
                project_panel.clone(),
                DockPlacement::Left,
                Some(px(PROJECT_WIDTH)),
                window,
                cx,
            );
        });

        let saved = options.state_file.as_deref().and_then(WindowState::load);
        let has_saved_files = saved
            .as_ref()
            .is_some_and(|s| !s.restorable_files(&project.root_path).is_empty());
        if let Some(saved) = &saved {
            apply_docks(&dock, &saved.docks, window, cx);
            let files = saved.restorable_files(&project.root_path);
            let active = saved
                .active_file
                .as_ref()
                .map(|rel| project.root_path.join(rel));
            cx.spawn_in(window, async move |this, cx| {
                let _ = this.update_in(cx, |ws, window, cx| {
                    ws.restore_tabs(files, active, window, cx)
                });
            })
            .detach();
        }
        if options.open_ai_on_start {
            cx.spawn_in(window, async move |this, cx| {
                let _ = this.update_in(cx, |ws, window, cx| {
                    let _ = ws.show_ai_panel(window, cx);
                    if !has_saved_files {
                        ws.open_welcome_tab(window, cx);
                    }
                });
            })
            .detach();
        }
        cx.subscribe_in(&dock, window, |this, _, event: &DockEvent, _, cx| {
            if matches!(event, DockEvent::LayoutChanged) {
                this.schedule_save(cx);
            }
        })
        .detach();
        let servers = options
            .language_servers
            .as_ref()
            .map(|source| LanguageServers::new(&project.root_path, source));
        cx.on_release(|this: &mut Self, cx| {
            this.save_now(cx);
            if let Some(ai) = &this.ai_panel {
                ai.update(cx, |p, _| p.on_ide_closing());
            }
            if let Some(servers) = this.servers.clone() {
                cx.background_executor()
                    .spawn(async move { servers.shutdown_all() })
                    .detach();
            }
        })
        .detach();
        cx.on_app_quit(|this: &mut Self, cx| {
            if let Some(ai) = &this.ai_panel {
                ai.update(cx, |p, _| p.on_ide_closing());
            }
            let servers = this.servers.clone();
            async move {
                if let Some(servers) = servers {
                    servers.shutdown_all();
                }
            }
        })
        .detach();
        let weak = cx.entity().downgrade();
        window.on_window_should_close(cx, move |_, cx| {
            let _ = weak.update(cx, |ws, cx| {
                ws.save_now(cx);
                if let Some(ai) = &ws.ai_panel {
                    ai.update(cx, |p, _| p.on_ide_closing());
                }
            });
            true
        });

        let name = project
            .root_path
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        window.set_window_title(&format!("{name} – ChimpIDE"));
        let status = StatusInfo {
            project: name,
            default_branch: project.default_branch.clone(),
            problems: problems.len(),
            ..StatusInfo::default()
        };
        let memory_task = options.memory_refresh.map(|every| {
            cx.spawn(async move |this, cx| {
                loop {
                    let bytes = private_bytes(std::process::id());
                    let alive = this.update(cx, |ws, cx| {
                        let before = ws.status.text();
                        ws.status.memory_bytes = bytes;
                        if let Some(servers) = ws.servers.clone() {
                            if let Some(running) = servers.running() {
                                ws.status.language_servers = running
                                    .into_iter()
                                    .map(|(l, pid)| {
                                        (display_name(l).to_owned(), private_bytes(pid))
                                    })
                                    .collect();
                            }
                            cx.background_executor()
                                .spawn(async move { servers.stop_idle() })
                                .detach();
                        }
                        if ws.status.text() != before {
                            cx.notify();
                        }
                    });
                    if alive.is_err() {
                        break;
                    }
                    cx.background_executor().timer(every).await;
                }
            })
        });

        // Background ADO poller (FR-026: 60s cadence when signed in).
        let ado_for_poll = ado.clone();
        let ado_poll_task = options.memory_refresh.map(|_| {
            cx.spawn(async move |this, cx| {
                let mut tracker = PollTracker::new();
                loop {
                    cx.background_executor().timer(ACTIVE_CADENCE).await;
                    let (Some(client), Some(link)) = (ado_for_poll.client(), ado_for_poll.link())
                    else {
                        continue;
                    };
                    let my_id = ado_for_poll
                        .connection()
                        .map(|c| c.identity.id)
                        .unwrap_or_default();
                    let ado_bg = ado_for_poll.clone();
                    let polled = cx
                        .background_executor()
                        .spawn(async move {
                            runtime().block_on(poll_once(
                                &client,
                                &link.project,
                                &link.repository,
                                &my_id,
                            ))
                        })
                        .await;
                    let Ok((mine, review, builds)) = polled else {
                        continue;
                    };
                    let notes: Vec<ActivityNotification> = tracker.diff_prs(&mine, &builds);
                    ado_bg.set_prs(mine, review, builds);
                    if !notes.is_empty() {
                        let text = notes
                            .iter()
                            .map(|n| format!("{}: {}", n.title, n.body))
                            .collect::<Vec<_>>()
                            .join(" | ");
                        if this
                            .update(cx, |ws, cx| {
                                ws.notification = Some(text);
                                cx.notify();
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                }
            })
        });

        // Startup recovery for interrupted runs (only when real runs_dir was configured).
        let recovered_runs = if options.runs_dir.is_some() {
            recover_on_startup(&project.root_path, &runs_dir)
        } else {
            Vec::new()
        };
        let initial_notification = if recovered_runs.is_empty() {
            None
        } else {
            Some(format!(
                "Recovered {} unfinished AI run(s) from a previous session — click Review to inspect.",
                recovered_runs.len()
            ))
        };

        let repo = cx.new(|_| Repo::new(chimp_git::Git::new(&project.root_path)));
        cx.subscribe_in(&repo, window, |this, _, event, window, cx| {
            if *event == RepoEvent::FilesChanged {
                this.reload_editors(window, cx);
            }
        })
        .detach();

        let focus = cx.focus_handle();
        window.focus(&focus, cx);

        Self {
            project,
            ado,
            watch_files: options.watch_files,
            runs_dir,
            sessions_dir,
            menu_bar,
            dock,
            _skin: skin,
            project_panel,
            run_panel: None,
            terminal_panel: None,
            repo,
            commit_panel: None,
            git_panel: None,
            ai_panel: None,
            feedback_panel: None,
            my_work_panel: None,
            pr_panel: None,
            usages_panel: None,
            search_panel: None,
            settings_panel: None,
            welcome_panel: None,
            diff_views: Vec::new(),
            review_panels: Vec::new(),
            work_item_panels: Vec::new(),
            create_pr_panel: None,
            pr_review_panels: Vec::new(),
            pipeline_panels: Vec::new(),
            push_plan: None,
            start_work_prompt: None,
            notification: initial_notification,
            recovered_runs,
            vcs_task: None,
            bg_task: None,
            editors: Vec::new(),
            active_file: None,
            recent_files: Vec::new(),
            nav_history: Vec::new(),
            nav_index: 0,
            last_shift_tap: None,
            shift_was_down: false,
            problems,
            status,
            focus,
            state_file: options.state_file,
            save_task: None,
            servers,
            diagnostics_poll: None,
            polling: false,
            _memory_task: memory_task,
            _ado_poll_task: ado_poll_task,
        }
    }

    fn ensure_diagnostics_poll(&mut self, cx: &mut Context<Self>) {
        let Some(servers) = self.servers.clone() else {
            return;
        };
        if self.polling {
            return;
        }
        self.polling = true;
        self.diagnostics_poll = Some(cx.spawn(async move |this, cx| {
            while servers.has_diagnostic_channels() {
                cx.background_executor().timer(DIAGNOSTICS_POLL).await;
                let batch = servers.take_pushed_diagnostics();
                if batch.is_empty() {
                    continue;
                }
                if this
                    .update(cx, |ws, cx| ws.route_diagnostics(batch, cx))
                    .is_err()
                {
                    return;
                }
            }
            let _ = this.update(cx, |ws, _| ws.polling = false);
        }));
    }

    fn route_diagnostics(
        &mut self,
        batch: Vec<lsp_types::PublishDiagnosticsParams>,
        cx: &mut Context<Self>,
    ) {
        for params in batch {
            let Some(path) = chimp_lsp::uri_to_path(&params.uri) else {
                continue;
            };
            let target = self
                .editors
                .iter()
                .find(|e| same_file(e.read(cx).path(), &path))
                .cloned();
            if let Some(editor) = target {
                editor.update(cx, |panel, cx| {
                    panel.apply_diagnostics(params.version, params.diagnostics, cx);
                });
            }
        }
    }

    /// The project's language servers, when enabled.
    #[must_use]
    pub fn language_servers(&self) -> Option<&Arc<LanguageServers>> {
        self.servers.as_ref()
    }

    fn restore_tabs(
        &mut self,
        files: Vec<PathBuf>,
        active: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for file in files {
            self.open_file(file, window, cx);
        }
        if let Some(active) = active {
            self.open_file(active, window, cx);
        }
    }

    /// The layout and tabs as they are now.
    #[must_use]
    pub fn window_state(&self, cx: &App) -> WindowState {
        let dock = self.dock.read(cx);
        let docks = SIDES
            .iter()
            .filter(|(_, placement)| dock.has_dock(*placement))
            .filter_map(|(side, placement)| {
                Some(DockLayout {
                    side: *side,
                    open: dock.is_dock_open(*placement),
                    size: f32::from(dock.dock_size(*placement)?),
                })
            })
            .collect();
        let root = &self.project.root_path;
        let open_files = self
            .editors
            .iter()
            .filter(|e| dock.panel(panel_id(e.entity_id())).is_some())
            .filter_map(|e| WindowState::relative(root, e.read(cx).path()))
            .collect::<Vec<_>>();
        let active_file = self
            .active_file
            .as_deref()
            .and_then(|p| WindowState::relative(root, p))
            .filter(|rel| open_files.contains(rel));
        WindowState {
            docks,
            open_files,
            active_file,
        }
    }

    fn schedule_save(&mut self, cx: &mut Context<Self>) {
        if self.state_file.is_none() {
            return;
        }
        self.save_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_DELAY).await;
            let _ = this.update(cx, |ws, cx| ws.save_now(cx));
        }));
    }

    fn save_now(&mut self, cx: &App) {
        if let Some(path) = &self.state_file {
            let _ = self.window_state(cx).save(path);
        }
    }

    /// The opened project.
    #[must_use]
    pub fn project(&self) -> &Project {
        &self.project
    }

    /// The dock (tests inspect which regions are open).
    #[must_use]
    pub fn dock(&self) -> &Entity<DockArea> {
        &self.dock
    }

    /// The Project tool window.
    #[must_use]
    pub fn project_panel(&self) -> &Entity<ProjectPanel> {
        &self.project_panel
    }

    /// Config and keymap problems to show.
    #[must_use]
    pub fn problems(&self) -> &[String] {
        &self.problems
    }

    /// Editor tabs still in the dock, in the order they were opened.
    pub fn editors(&mut self, cx: &mut Context<Self>) -> Vec<Entity<EditorPanel>> {
        let dock = self.dock.read(cx);
        self.editors
            .retain(|e| dock.panel(panel_id(e.entity_id())).is_some());
        self.editors.clone()
    }

    /// Paths of open editor tabs.
    pub fn open_files(&mut self, cx: &mut Context<Self>) -> Vec<PathBuf> {
        self.editors(cx)
            .iter()
            .map(|e| e.read(cx).path().to_path_buf())
            .collect()
    }

    fn record_recent(&mut self, path: &PathBuf) {
        self.recent_files.retain(|p| p != path);
        self.recent_files.insert(0, path.clone());
        self.recent_files.truncate(30);
    }

    fn record_nav(&mut self, path: PathBuf, line: u32, col: u32) {
        if self.nav_index < self.nav_history.len() {
            self.nav_history.truncate(self.nav_index);
        }
        self.nav_history.push((path, line, col));
        if self.nav_history.len() > 100 {
            self.nav_history.remove(0);
        }
        self.nav_index = self.nav_history.len();
    }

    /// Opens a file in a new tab, or shows its existing tab.
    pub fn open_file(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(welcome) = self.welcome_panel.take() {
            self.dock
                .update(cx, |d, cx| d.remove_panel(welcome, window, cx));
        }
        self.record_recent(&path);
        if let Some(existing) = self
            .editors(cx)
            .into_iter()
            .find(|e| e.read(cx).path() == path)
        {
            self.active_file = Some(path);
            self.dock.update(cx, |d, cx| {
                d.select_panel(panel_id(existing.entity_id()), window, cx)
            });
            let handle = existing.focus_handle(cx);
            window.focus(&handle, cx);
            return;
        }
        if let Some(rel) = WindowState::relative(&self.project.root_path, &path) {
            self.project_panel.update(cx, |p, cx| p.reveal(&rel, cx));
        }
        self.active_file = Some(path.clone());
        let servers = self.servers.clone();
        let editor = cx.new(|cx| EditorPanel::new(path, servers.as_ref(), window, cx));
        cx.subscribe(
            &editor,
            |this, editor, event: &EditorEvent, cx| match event {
                EditorEvent::Activated => {
                    this.active_file = Some(editor.read(cx).path().to_path_buf());
                    this.schedule_save(cx);
                }
                EditorEvent::Synced => this.ensure_diagnostics_poll(cx),
            },
        )
        .detach();
        self.dock.update(cx, |d, cx| {
            d.add_panel(editor.clone(), DockPlacement::Center, None, window, cx)
        });
        editor
            .read(cx)
            .editor()
            .clone()
            .update(cx, |_, cx| cx.notify());
        let handle = editor.focus_handle(cx);
        window.focus(&handle, cx);
        self.editors.push(editor);
        cx.notify();
    }

    /// Opens `location`'s file with the cursor on its line (from the Run window).
    pub fn open_location(
        &mut self,
        location: &chimp_core::test_results::SourceLocation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.record_nav(
            location.path.clone(),
            location.line,
            location.column.unwrap_or(1),
        );
        self.open_file(location.path.clone(), window, cx);
        let editor = self
            .editors(cx)
            .into_iter()
            .find(|e| e.read(cx).path() == location.path);
        if let Some(editor) = editor {
            editor.update(cx, |panel, cx| {
                panel.go_to(location.line, location.column, window, cx);
            });
        }
    }

    /// The Run tool window, once it has been opened.
    #[must_use]
    pub fn run_panel(&self) -> Option<&Entity<RunPanel>> {
        self.run_panel.as_ref()
    }

    fn show_run_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<RunPanel> {
        if let Some(panel) = self.run_panel.clone() {
            self.dock.update(cx, |d, cx| {
                if !d.is_dock_open(DockPlacement::Bottom) {
                    d.toggle_dock(DockPlacement::Bottom, window, cx);
                }
                d.select_panel(panel_id(panel.entity_id()), window, cx);
            });
            return panel;
        }
        let root = self.project.root_path.clone();
        let build = self.project.config.build.clone();
        let panel = cx.new(|cx| RunPanel::new(&root, build, cx));
        cx.subscribe_in(
            &panel,
            window,
            |this, _, OpenLocation(location), window, cx| {
                this.open_location(location, window, cx);
            },
        )
        .detach();
        cx.subscribe_in(
            &panel,
            window,
            |this, _, FixFailuresWithAi(excerpt), window, cx| {
                let ctx_item = ContextItem {
                    kind: ContextItemKind::TestFailure,
                    reference: "run:output".into(),
                    label: "Build / Test Output".into(),
                    content: Some(excerpt.clone()),
                    pinned: true,
                };
                let ai = this.show_ai_panel(window, cx);
                ai.update(cx, |p, cx| {
                    p.add_context_item(ctx_item, cx);
                    p.prefill_prompt(
                        "Fix the build/test failures shown in the attached output and verify tests pass.".into(),
                        false,
                        window,
                        cx,
                    );
                });
            },
        )
        .detach();
        self.dock.update(cx, |d, cx| {
            d.add_panel(
                panel.clone(),
                DockPlacement::Bottom,
                Some(px(RUN_HEIGHT)),
                window,
                cx,
            );
        });
        self.run_panel = Some(panel.clone());
        panel
    }

    fn run(&mut self, kind: RunKind, window: &mut Window, cx: &mut Context<Self>) {
        let panel = self.show_run_panel(window, cx);
        panel.update(cx, |p, cx| p.start(kind, cx));
    }

    fn build(&mut self, _: &Build, window: &mut Window, cx: &mut Context<Self>) {
        self.run(RunKind::Build, window, cx);
    }

    fn run_tests(&mut self, _: &RunTests, window: &mut Window, cx: &mut Context<Self>) {
        self.run(RunKind::Test, window, cx);
    }

    fn toggle_run(&mut self, _: &ToggleRun, window: &mut Window, cx: &mut Context<Self>) {
        if self.run_panel.is_some() {
            self.dock
                .update(cx, |d, cx| d.toggle_dock(DockPlacement::Bottom, window, cx));
        } else {
            self.show_run_panel(window, cx);
        }
    }

    fn terminal_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<TerminalPanel> {
        if let Some(panel) = &self.terminal_panel {
            return panel.clone();
        }
        let root = self.project.root_path.clone();
        let live_wake = self.watch_files;
        let panel = cx.new(|cx| TerminalPanel::new(root, live_wake, cx));
        cx.subscribe_in(
            &panel,
            window,
            |this, _, event: &TerminalPanelEvent, window, cx| match event {
                TerminalPanelEvent::SendToAi { title, output } => {
                    let ctx_item = ContextItem {
                        kind: ContextItemKind::TestFailure,
                        reference: format!("terminal:{title}"),
                        label: format!("Terminal ({title})"),
                        content: Some(output.clone()),
                        pinned: true,
                    };
                    let ai = this.show_ai_panel(window, cx);
                    ai.update(cx, |p, cx| {
                        p.add_context_item(ctx_item, cx);
                        p.prefill_prompt(
                            "Inspect this terminal output and help diagnose or fix any issues: "
                                .into(),
                            false,
                            window,
                            cx,
                        );
                    });
                }
            },
        )
        .detach();
        self.dock.update(cx, |d, cx| {
            d.add_panel(
                panel.clone(),
                DockPlacement::Bottom,
                Some(px(RUN_HEIGHT)),
                window,
                cx,
            );
        });
        self.terminal_panel = Some(panel.clone());
        panel
    }

    fn toggle_terminal(&mut self, _: &ToggleTerminal, window: &mut Window, cx: &mut Context<Self>) {
        let panel = self.terminal_panel(window, cx);
        self.toggle_tool(&panel, DockPlacement::Bottom, window, cx);
    }

    /// The project's repository model (Commit and Git windows).
    #[must_use]
    pub fn repo(&self) -> &Entity<Repo> {
        &self.repo
    }

    /// The push waiting for confirmation, if any.
    #[must_use]
    pub fn push_plan(&self) -> Option<&PushPlan> {
        self.push_plan.as_ref()
    }

    /// Diff tabs still in the dock.
    pub fn diff_views(&mut self, cx: &mut Context<Self>) -> Vec<Entity<DiffView>> {
        let dock = self.dock.read(cx);
        self.diff_views
            .retain(|v| dock.panel(panel_id(v.entity_id())).is_some());
        self.diff_views.clone()
    }

    /// Writes every open editor's unsaved text to disk (before Git touches the files).
    pub fn save_editors(&mut self, cx: &mut Context<Self>) {
        for editor in self.editors(cx) {
            editor.update(cx, |e, cx| e.save(cx));
        }
    }

    fn reload_editors(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for editor in self.editors(cx) {
            editor.update(cx, |e, cx| e.reload(window, cx));
        }
        self.refresh_open_diffs(window, cx);
    }

    fn refresh_open_diffs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for view in self.diff_views(cx) {
            let (path, conflict) = {
                let v = view.read(cx);
                (v.path().to_owned(), v.is_conflict())
            };
            if !conflict {
                self.open_diff(path, false, window, cx);
            }
        }
    }

    fn on_vcs_request(
        &mut self,
        request: &VcsRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match request {
            VcsRequest::Run(op) => self.run_git(op.clone(), window, cx),
            VcsRequest::OpenDiff(path) => self.open_diff(path.clone(), false, window, cx),
            VcsRequest::OpenConflict(path) => self.open_diff(path.clone(), true, window, cx),
            VcsRequest::Push => self.prepare_push(cx),
        }
    }

    fn run_git(&mut self, op: GitOp, window: &mut Window, cx: &mut Context<Self>) {
        if op.touches_files() {
            self.save_editors(cx);
        }
        if let GitOp::Resolve(path, _) = &op {
            for view in self.diff_views(cx) {
                if view.read(cx).is_conflict() && view.read(cx).path() == path {
                    self.dock
                        .update(cx, |d, cx| d.remove_panel(view, window, cx));
                }
            }
        }
        self.repo.update(cx, |r, cx| r.perform(op, cx));
    }

    fn open_diff(
        &mut self,
        path: String,
        conflict: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let git = self.repo.read(cx).git().clone();
        let file = self.project.root_path.join(&path);
        let rel = path.clone();
        self.vcs_task = Some(cx.spawn_in(window, async move |this, cx| {
            let content = cx
                .background_executor()
                .spawn(async move {
                    if conflict {
                        git.conflict_versions(&rel).ok().map(DiffContent::Conflict)
                    } else {
                        let old = git.show("HEAD", &rel).ok().flatten().unwrap_or_default();
                        let new = std::fs::read_to_string(&file).unwrap_or_default();
                        Some(DiffContent::Change { old, new })
                    }
                })
                .await;
            let _ = this.update_in(cx, |ws, window, cx| {
                if let Some(content) = content {
                    ws.show_diff(path, conflict, content, window, cx);
                }
            });
        }));
    }

    fn show_diff(
        &mut self,
        path: String,
        conflict: bool,
        content: DiffContent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let existing = self.diff_views(cx).into_iter().find(|v| {
            let v = v.read(cx);
            v.path() == path && v.is_conflict() == conflict
        });
        if let Some(view) = existing {
            view.update(cx, |v, cx| v.set_content(content, cx));
            self.dock.update(cx, |d, cx| {
                d.select_panel(panel_id(view.entity_id()), window, cx);
            });
            return;
        }
        let view = cx.new(|cx| DiffView::new(path, content, cx));
        cx.subscribe_in(
            &view,
            window,
            |this, _, request: &VcsRequest, window, cx| {
                this.on_vcs_request(request, window, cx);
            },
        )
        .detach();
        self.dock.update(cx, |d, cx| {
            d.add_panel(view.clone(), DockPlacement::Center, None, window, cx);
        });
        self.diff_views.push(view);
        cx.notify();
    }

    fn prepare_push(&mut self, cx: &mut Context<Self>) {
        let git = self.repo.read(cx).git().clone();
        self.vcs_task = Some(cx.spawn(async move |this, cx| {
            let plan = cx
                .background_executor()
                .spawn(async move { PushPlan::read(&git) })
                .await;
            let _ = this.update(cx, |ws, cx| {
                match plan {
                    Ok(plan) => ws.push_plan = Some(plan),
                    Err(message) => ws.repo.update(cx, |r, cx| r.set_message(message, cx)),
                }
                cx.notify();
            });
        }));
    }

    fn confirm_push(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(plan) = self.push_plan.take() {
            self.run_git(plan.op(), window, cx);
        }
        cx.notify();
    }

    fn cancel_push(&mut self, cx: &mut Context<Self>) {
        self.push_plan = None;
        cx.notify();
    }

    fn toggle_tool<T: gpui_kit::component::dock::Panel + Focusable>(
        &mut self,
        panel: &Entity<T>,
        placement: DockPlacement,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let focused = panel.focus_handle(cx).contains_focused(window, cx);
        let open = self.dock.read(cx).is_dock_open(placement);
        if focused && open {
            self.dock
                .update(cx, |d, cx| d.toggle_dock(placement, window, cx));
            let handle = self.focus.clone();
            window.focus(&handle, cx);
            return;
        }
        self.dock.update(cx, |d, cx| {
            if !open {
                d.toggle_dock(placement, window, cx);
            }
            d.select_panel(panel_id(panel.entity_id()), window, cx);
        });
        let handle = panel.focus_handle(cx);
        window.focus(&handle, cx);
        self.repo.update(cx, |r, cx| r.refresh(cx));
    }

    fn commit_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<CommitPanel> {
        if let Some(panel) = self.commit_panel.clone() {
            return panel;
        }
        let repo = self.repo.clone();
        let panel = cx.new(|cx| CommitPanel::new(repo, window, cx));
        cx.subscribe_in(
            &panel,
            window,
            |this, _, request: &VcsRequest, window, cx| {
                this.on_vcs_request(request, window, cx);
            },
        )
        .detach();
        cx.subscribe_in(
            &panel,
            window,
            |this, _, _: &DraftCommitMessage, window, cx| {
                this.draft_commit_message(window, cx);
            },
        )
        .detach();
        self.dock.update(cx, |d, cx| {
            d.add_panel(
                panel.clone(),
                DockPlacement::Left,
                Some(px(PROJECT_WIDTH)),
                window,
                cx,
            );
        });
        self.commit_panel = Some(panel.clone());
        panel
    }

    fn draft_commit_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let git = self.repo.read(cx).git().clone();
        let provider = self.project.config.ai.provider;
        let model = self.project.config.ai.model.clone();
        let root = self.project.root_path.clone();
        let link_style = self.project.config.git.commit_link_style;
        let wi = self
            .ai_panel
            .as_ref()
            .and_then(|p| p.read(cx).session().work_item.clone());
        let repo = self.repo.clone();
        repo.update(cx, |r, cx| r.set_message("Drafting commit message with AI...", cx));

        self.bg_task = Some(cx.spawn_in(window, async move |this, cx| {
            let res: Result<String, String> = cx
                .background_executor()
                .spawn(async move {
                    let diff = git
                        .diff(&DiffTarget::Staged)
                        .map_err(|e| e.to_string())?;
                    if diff.trim().is_empty() {
                        return Err("Stage at least one file before drafting a commit message.".into());
                    }
                    let backend = DraftBackend::resolve(provider, &model, &root)
                        .map_err(|e| e.to_string())?;
                    runtime()
                        .block_on(draft_commit_message(
                            &backend,
                            &diff,
                            wi.as_ref(),
                            link_style,
                        ))
                        .map_err(|e| e.to_string())
                })
                .await;
            let _ = this.update_in(cx, |ws, window, cx| match res {
                Ok(msg) => {
                    if let Some(panel) = &ws.commit_panel {
                        panel.update(cx, |p, cx| p.set_message_text(msg, window, cx));
                    }
                    ws.repo.update(cx, |r, cx| r.set_message("AI commit message ready.", cx));
                }
                Err(e) => ws.repo.update(cx, |r, cx| r.set_message(e, cx)),
            });
        }));
    }

    fn git_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<GitPanel> {
        if let Some(panel) = self.git_panel.clone() {
            return panel;
        }
        let repo = self.repo.clone();
        let panel = cx.new(|cx| GitPanel::new(repo, window, cx));
        cx.subscribe_in(
            &panel,
            window,
            |this, _, request: &VcsRequest, window, cx| {
                this.on_vcs_request(request, window, cx);
            },
        )
        .detach();
        self.dock.update(cx, |d, cx| {
            d.add_panel(
                panel.clone(),
                DockPlacement::Bottom,
                Some(px(RUN_HEIGHT)),
                window,
                cx,
            );
        });
        self.git_panel = Some(panel.clone());
        panel
    }

    // ── AI Panel & Review ────────────────────────────────────────────────────────────────────────

    fn ai_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<AiPanel> {
        if let Some(panel) = self.ai_panel.clone() {
            return panel;
        }
        let branch = self
            .repo
            .read(cx)
            .git()
            .current_branch()
            .ok()
            .flatten()
            .unwrap_or_else(|| "main".into());
        let project = self.project.clone();
        let ado = self.ado.clone();
        let runs_dir = self.runs_dir.clone();
        let sessions_dir = self.sessions_dir.clone();
        let panel = cx.new(|cx| {
            AiPanel::new(project, ado, runs_dir, sessions_dir, branch, window, cx)
        });
        cx.subscribe_in(
            &panel,
            window,
            |this, _, event: &AiPanelEvent, window, cx| match event {
                AiPanelEvent::OpenReview { run, review } => {
                    this.open_run_review(run.clone(), review.clone(), window, cx);
                }
                AiPanelEvent::AttachActiveFile => {
                    this.attach_active_file_to_ai(window, cx);
                }
                AiPanelEvent::OpenSettings => {
                    this.open_settings_panel(window, cx);
                }
            },
        )
        .detach();
        self.dock.update(cx, |d, cx| {
            d.add_panel(
                panel.clone(),
                DockPlacement::Right,
                Some(px(RIGHT_WIDTH)),
                window,
                cx,
            );
        });
        self.ai_panel = Some(panel.clone());
        panel
    }

    fn show_ai_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<AiPanel> {
        let panel = self.ai_panel(window, cx);
        self.dock.update(cx, |d, cx| {
            if !d.is_dock_open(DockPlacement::Right) {
                d.toggle_dock(DockPlacement::Right, window, cx);
            }
            d.select_panel(panel_id(panel.entity_id()), window, cx);
        });
        panel
    }

    fn attach_active_file_to_ai(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.active_file.clone() else {
            return;
        };
        let rel = WindowState::relative(&self.project.root_path, &path)
            .unwrap_or_else(|| path.display().to_string());
        let item = ContextItem {
            kind: ContextItemKind::File,
            reference: rel.clone(),
            label: rel,
            content: None,
            pinned: true,
        };
        let panel = self.show_ai_panel(window, cx);
        panel.update(cx, |p, cx| p.add_context_item(item, cx));
    }

    fn open_run_review(
        &mut self,
        run: AiRun,
        review: RunReview,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let panel = cx.new(|cx| RunReviewPanel::new(run, review, window, cx));
        cx.subscribe_in(
            &panel,
            window,
            |this, review_entity, event: &RunReviewEvent, window, cx| match event {
                RunReviewEvent::Apply { run, review } => {
                    this.apply_ai_review(
                        review_entity.clone(),
                        run.clone(),
                        review.clone(),
                        window,
                        cx,
                    );
                }
                RunReviewEvent::Reject { run } => {
                    this.reject_ai_review(review_entity.clone(), run.clone(), window, cx);
                }
                RunReviewEvent::FollowUp { instructions } => {
                    let ai = this.show_ai_panel(window, cx);
                    ai.update(cx, |p, cx| {
                        p.continue_with_followup(instructions.clone(), window, cx)
                    });
                }
            },
        )
        .detach();
        self.dock.update(cx, |d, cx| {
            d.add_panel(panel.clone(), DockPlacement::Center, None, window, cx);
        });
        self.review_panels.push(panel);
        cx.notify();
    }

    fn apply_ai_review(
        &mut self,
        review_entity: Entity<RunReviewPanel>,
        run: AiRun,
        review: RunReview,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.save_editors(cx);
        let root = self.project.root_path.clone();
        match apply_review(&root, &review) {
            Ok(applied) => {
                let git = Git::new(&root);
                let _ = git.remove_run_worktree(&run.worktree_path, Some(&run.run_branch));
                if let Some(ai) = &self.ai_panel {
                    ai.update(cx, |p, cx| p.mark_run_closed(&run.id, cx));
                }
                self.dock
                    .update(cx, |d, cx| d.remove_panel(review_entity, window, cx));
                self.reload_editors(window, cx);
                self.repo.update(cx, |r, cx| r.refresh(cx));
                self.notification = Some(format!(
                    "Applied AI changes to {} file(s) and cleaned up isolated branch {}.",
                    applied.len(),
                    run.run_branch
                ));
                cx.notify();
            }
            Err(e) => {
                review_entity.update(cx, |p, cx| p.set_message(format!("Apply failed: {e}"), cx));
            }
        }
    }

    fn reject_ai_review(
        &mut self,
        review_entity: Entity<RunReviewPanel>,
        run: AiRun,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let git = Git::new(&self.project.root_path);
        let _ = git.remove_run_worktree(&run.worktree_path, Some(&run.run_branch));
        if let Some(ai) = &self.ai_panel {
            ai.update(cx, |p, cx| p.mark_run_closed(&run.id, cx));
        }
        self.dock
            .update(cx, |d, cx| d.remove_panel(review_entity, window, cx));
        self.notification = Some(format!(
            "Discarded AI run {} (your branch was never modified).",
            run.run_branch
        ));
        cx.notify();
    }

    fn open_recovered_run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(run) = self.recovered_runs.pop() {
            let dev_git = Git::new(&self.project.root_path);
            let wt_git = Git::new(&run.worktree_path);
            let (diffs, conflicts) =
                compute_run_diff(&dev_git, &wt_git, &run.base_commit).unwrap_or_default();
            let review = RunReview::new(run.id.clone(), diffs, conflicts, None, None);
            self.open_run_review(run, review, window, cx);
        }
    }

    // ── My Work & Start Work Workflow ────────────────────────────────────────────────────────────

    fn my_work_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<MyWorkPanel> {
        if let Some(panel) = self.my_work_panel.clone() {
            return panel;
        }
        let ado = self.ado.clone();
        let panel = cx.new(|cx| MyWorkPanel::new(ado, window, cx));
        cx.subscribe_in(
            &panel,
            window,
            |this, _, event: &MyWorkEvent, window, cx| match event {
                MyWorkEvent::OpenWorkItem(wi) => this.open_work_item_tab(wi.clone(), window, cx),
                MyWorkEvent::StartWork(wi) => this.begin_start_work(wi.clone(), window, cx),
                MyWorkEvent::OpenSettings => this.open_settings_panel(window, cx),
            },
        )
        .detach();
        self.dock.update(cx, |d, cx| {
            d.add_panel(
                panel.clone(),
                DockPlacement::Right,
                Some(px(RIGHT_WIDTH)),
                window,
                cx,
            );
        });
        self.my_work_panel = Some(panel.clone());
        panel
    }

    fn open_work_item_tab(
        &mut self,
        item: WorkItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let existing = self
            .work_item_panels
            .iter()
            .find(|p| p.read(cx).work_item_id() == item.id)
            .cloned();
        if let Some(panel) = existing {
            self.dock.update(cx, |d, cx| {
                d.select_panel(panel_id(panel.entity_id()), window, cx);
            });
            return;
        }
        let ado = self.ado.clone();
        let panel = cx.new(|cx| WorkItemPanel::new(ado, item, window, cx));
        cx.subscribe_in(
            &panel,
            window,
            |this, _, event: &WorkItemPanelEvent, window, cx| match event {
                WorkItemPanelEvent::StartWork(wi) => this.begin_start_work(wi.clone(), window, cx),
            },
        )
        .detach();
        self.dock.update(cx, |d, cx| {
            d.add_panel(panel.clone(), DockPlacement::Center, None, window, cx);
        });
        self.work_item_panels.push(panel);
        cx.notify();
    }

    /// Initiates "Start Work" (Story 2, FR-018): checks for dirty working tree and existing branch.
    fn begin_start_work(&mut self, item: WorkItem, window: &mut Window, cx: &mut Context<Self>) {
        self.save_editors(cx);
        let branch = self
            .project
            .config
            .git
            .render_branch(item.is_bug(), item.id, &item.title);
        let git = Git::new(&self.project.root_path);
        if let Ok(st) = git.status()
            && !st.entries.is_empty()
        {
            self.start_work_prompt = Some(StartWorkPrompt::DirtyTree { item, branch });
            cx.notify();
            return;
        }
        if let Ok(branches) = git.branches()
            && branches.iter().any(|b| b == &branch)
        {
            self.start_work_prompt = Some(StartWorkPrompt::BranchExists { item, branch });
            cx.notify();
            return;
        }
        self.execute_start_work(item, branch, false, false, window, cx);
    }

    /// Executes the atomic Start Work sequence:
    /// 1. Update ADO work item state -> first `in_progress` state (no partial local state on 403)
    /// 2. Optionally stash, then create & checkout branch from default branch (reverting ADO state on failure)
    /// 3. Link branch artifact to work item
    /// 4. Pin work item into AI context and prompt AI to propose a plan mapped to acceptance criteria.
    fn execute_start_work(
        &mut self,
        item: WorkItem,
        branch: String,
        stash_first: bool,
        checkout_existing: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.start_work_prompt = None;
        let git = Git::new(&self.project.root_path);
        let default_branch = self.project.default_branch.clone();
        let ado = self.ado.clone();
        let item_bg = item.clone();
        let branch_bg = branch.clone();
        self.notification = Some(format!(
            "Starting work on #{} (branch `{branch}`)...",
            item.id
        ));
        cx.notify();

        self.bg_task = Some(cx.spawn_in(window, async move |this, cx| {
            let res: Result<WorkItem, String> = cx
                .background_executor()
                .spawn(async move {
                    let mut updated_item = item_bg.clone();
                    let original_state = item_bg.state.clone();
                    let mut changed_ado_state = false;

                    // Step 1: Move work item to active state FIRST (contracts/azure-devops.md error contract).
                    if let Some(client) = ado.client() {
                        let states = runtime()
                            .block_on(client.get_work_item_type_states(
                                &item_bg.project,
                                &item_bg.work_item_type,
                            ))
                            .unwrap_or_default();
                        let active_state = states
                            .iter()
                            .find(|s| s.category == StateCategory::InProgress)
                            .map_or("Active", |s| s.name.as_str());
                        if !item_bg.state.eq_ignore_ascii_case(active_state) {
                            match runtime().block_on(client.update_work_item_state(
                                item_bg.id,
                                item_bg.rev,
                                active_state,
                            )) {
                                Ok(u) => {
                                    updated_item = u;
                                    changed_ado_state = true;
                                }
                                Err(e) => {
                                    ado.record_error(&e);
                                    return Err(format!(
                                        "Could not update work item state (branch not created): {e}"
                                    ));
                                }
                            }
                        }
                    }

                    // Step 2: Optional stash + branch create/checkout.
                    if stash_first {
                        let _ = git.stash_push(Some(&format!("Before work item #{}", item_bg.id)));
                    }
                    let branch_res = if checkout_existing {
                        git.checkout(&branch_bg)
                    } else {
                        let start = default_branch.as_deref();
                        git.create_branch(&branch_bg, start)
                            .and_then(|()| git.checkout(&branch_bg))
                    };

                    if let Err(git_err) = branch_res {
                        // Revert ADO state change so no partial state is left behind.
                        if changed_ado_state
                            && let Some(client) = ado.client()
                        {
                            let _ = runtime().block_on(client.update_work_item_state(
                                updated_item.id,
                                updated_item.rev,
                                &original_state,
                            ));
                        }
                        return Err(format!("Git branch creation failed: {git_err}"));
                    }

                    // Step 3: Link branch artifact in ADO (best effort).
                    if let (Some(client), Some(link)) = (ado.client(), ado.link())
                        && let Ok(repos) =
                            runtime().block_on(client.list_repositories(&link.project))
                        && let Some(repo) = repos
                            .iter()
                            .find(|r| r.name.eq_ignore_ascii_case(&link.repository))
                    {
                        let _ = runtime().block_on(client.link_branch_to_work_item(
                            updated_item.id,
                            &repo.project_id,
                            &repo.id,
                            &branch_bg,
                        ));
                    }

                    Ok(updated_item)
                })
                .await;

            let _ = this.update_in(cx, |ws, window, cx| match res {
                Ok(wi) => {
                    ws.reload_editors(window, cx);
                    ws.repo.update(cx, |r, cx| r.refresh(cx));
                    let criteria = wi.acceptance_criteria_list();
                    let wi_ref = WorkItemRef {
                        id: wi.id,
                        work_item_type: wi.work_item_type.clone(),
                        title: wi.title.clone(),
                        organization: wi.organization.clone(),
                        project: wi.project.clone(),
                    };
                    let ctx_item = ContextItem {
                        kind: ContextItemKind::WorkItem,
                        reference: format!("wi:{}", wi.id),
                        label: format!("#{} {}", wi.id, wi.title),
                        content: Some(wi.to_markdown()),
                        pinned: true,
                    };
                    let prompt = if wi.description.trim().is_empty()
                        && wi.acceptance_criteria.trim().is_empty()
                    {
                        format!(
                            "Work item #{} ({}) has no description or acceptance criteria. Ask clarifying questions before proposing a plan.",
                            wi.id, wi.title
                        )
                    } else {
                        format!(
                            "Implement work item #{} ({}). Inspect the codebase and propose a plan mapping every acceptance criterion to concrete changes and tests.",
                            wi.id, wi.title
                        )
                    };
                    let ai = ws.show_ai_panel(window, cx);
                    ai.update(cx, |p, cx| {
                        p.session_mut().work_item = Some(wi_ref);
                        p.session_mut().branch = branch.clone();
                        p.session_mut().activate();
                        p.set_acceptance_criteria(criteria);
                        p.add_context_item(ctx_item, cx);
                        p.prefill_prompt(prompt, false, window, cx);
                    });
                    ws.notification = Some(format!(
                        "Started work on #{}: checked out `{branch}` and loaded into AI context.",
                        wi.id
                    ));
                    cx.notify();
                }
                Err(e) => {
                    ws.notification = Some(e);
                    cx.notify();
                }
            });
        }));
    }

    // ── Pull Requests & Pipelines ────────────────────────────────────────────────────────────────

    fn pr_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<PullRequestsPanel> {
        if let Some(panel) = self.pr_panel.clone() {
            return panel;
        }
        let ado = self.ado.clone();
        let panel = cx.new(|cx| PullRequestsPanel::new(ado, cx));
        cx.subscribe_in(
            &panel,
            window,
            |this, _, event: &PullRequestsEvent, window, cx| match event {
                PullRequestsEvent::CreatePr => this.open_create_pr_tab(window, cx),
                PullRequestsEvent::OpenPr { pr, is_reviewer } => {
                    this.open_pr_review_tab(pr.clone(), *is_reviewer, window, cx);
                }
                PullRequestsEvent::OpenPipeline(run) => {
                    this.open_pipeline_tab(run.clone(), window, cx);
                }
                PullRequestsEvent::OpenSettings => this.open_settings_panel(window, cx),
            },
        )
        .detach();
        self.dock.update(cx, |d, cx| {
            d.add_panel(
                panel.clone(),
                DockPlacement::Bottom,
                Some(px(RUN_HEIGHT)),
                window,
                cx,
            );
        });
        self.pr_panel = Some(panel.clone());
        panel
    }

    fn open_create_pr_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let project = self.project.clone();
        let ado = self.ado.clone();
        let wi = self
            .ai_panel
            .as_ref()
            .and_then(|p| p.read(cx).session().work_item.clone());
        let panel = cx.new(|cx| CreatePrPanel::new(project, ado, wi, window, cx));
        cx.subscribe_in(
            &panel,
            window,
            |this, _, CreatePrEvent::Created(pr), _, cx| {
                if let Some(ai) = &this.ai_panel {
                    let pr_ref = PullRequestRef {
                        id: pr.id,
                        title: pr.title.clone(),
                        url: pr.url.clone(),
                    };
                    ai.update(cx, |p, _| p.session_mut().attach_pull_request(pr_ref));
                }
                this.notification = Some(format!("Created PR !{}: {}", pr.id, pr.url));
                if let Some(pr_panel) = &this.pr_panel {
                    pr_panel.update(cx, |p, cx| p.refresh(cx));
                }
                cx.notify();
            },
        )
        .detach();
        self.dock.update(cx, |d, cx| {
            d.add_panel(panel.clone(), DockPlacement::Center, None, window, cx);
        });
        self.create_pr_panel = Some(panel);
        cx.notify();
    }

    fn open_pr_review_tab(
        &mut self,
        pr: PullRequest,
        is_reviewer: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let existing = self
            .pr_review_panels
            .iter()
            .find(|p| p.read(cx).pr_id() == pr.id)
            .cloned();
        if let Some(panel) = existing {
            self.dock.update(cx, |d, cx| {
                d.select_panel(panel_id(panel.entity_id()), window, cx);
            });
            return;
        }
        let project = self.project.clone();
        let ado = self.ado.clone();
        let panel = cx.new(|cx| PrReviewPanel::new(project, ado, pr, is_reviewer, window, cx));
        cx.subscribe_in(
            &panel,
            window,
            |this, _, event: &PrReviewEvent, window, cx| match event {
                PrReviewEvent::FixThreadWithAi { pr_id, thread } => {
                    let loc = match (&thread.file_path, thread.line_range) {
                        (Some(f), Some((s, _))) => format!("{f}:{s}"),
                        (Some(f), None) => f.clone(),
                        _ => "PR-level".into(),
                    };
                    let body = thread
                        .comments
                        .iter()
                        .map(|c| format!("{}: {}", c.author, c.text))
                        .collect::<Vec<_>>()
                        .join("\n");
                    let ctx_item = ContextItem {
                        kind: ContextItemKind::PrThread,
                        reference: format!("pr:{pr_id}:thread:{}", thread.id),
                        label: format!("PR !{pr_id} ({loc})"),
                        content: Some(body),
                        pinned: true,
                    };
                    let ai = this.show_ai_panel(window, cx);
                    ai.update(cx, |p, cx| {
                        p.add_context_item(ctx_item, cx);
                        p.prefill_prompt(
                            format!(
                                "Address PR !{pr_id} review comment at {loc}. Make the requested fix and run tests."
                            ),
                            false,
                            window,
                            cx,
                        );
                    });
                }
                PrReviewEvent::OpenFileAt { path, line } => {
                    let full = this.project.root_path.join(path);
                    this.open_file(full.clone(), window, cx);
                    if let Some(l) = line
                        && let Some(ed) = this
                            .editors(cx)
                            .into_iter()
                            .find(|e| e.read(cx).path() == full)
                    {
                        ed.update(cx, |e, cx| e.go_to(*l, None, window, cx));
                    }
                }
                PrReviewEvent::RebaseOntoTarget(target) => {
                    this.run_git(GitOp::Rebase(target.clone()), window, cx);
                }
            },
        )
        .detach();
        self.dock.update(cx, |d, cx| {
            d.add_panel(panel.clone(), DockPlacement::Center, None, window, cx);
        });
        self.pr_review_panels.push(panel);
        cx.notify();
    }

    fn open_pipeline_tab(
        &mut self,
        run: PipelineRun,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let project = self.project.clone();
        let ado = self.ado.clone();
        let panel = cx.new(|cx| PipelinePanel::new(project, ado, run, cx));
        cx.subscribe_in(
            &panel,
            window,
            |this, _, event: &PipelinePanelEvent, window, cx| match event {
                PipelinePanelEvent::FixWithAi {
                    build_id,
                    pipeline_name,
                    excerpt,
                } => {
                    let ctx_item = ContextItem {
                        kind: ContextItemKind::PipelineFailure,
                        reference: format!("build:{build_id}"),
                        label: format!("Build #{build_id} ({pipeline_name})"),
                        content: Some(excerpt.clone()),
                        pinned: true,
                    };
                    let ai = this.show_ai_panel(window, cx);
                    ai.update(cx, |p, cx| {
                        p.add_context_item(ctx_item, cx);
                        p.prefill_prompt(
                            format!(
                                "Fix the CI failure in pipeline `{pipeline_name}` (build #{build_id}) and verify tests pass."
                            ),
                            false,
                            window,
                            cx,
                        );
                    });
                }
            },
        )
        .detach();
        self.dock.update(cx, |d, cx| {
            d.add_panel(panel.clone(), DockPlacement::Center, None, window, cx);
        });
        self.pipeline_panels.push(panel);
        cx.notify();
    }

    // ── Search Everywhere, LSP Navigation & Settings ─────────────────────────────────────────────

    fn open_search(&mut self, tab: SearchTab, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(panel) = self.search_panel.clone()
            && self
                .dock
                .read(cx)
                .panel(panel_id(panel.entity_id()))
                .is_some()
        {
            let recent = self.recent_files.clone();
            panel.update(cx, |p, cx| {
                p.set_recent_files(recent, cx);
                p.set_tab(tab, window, cx);
            });
            self.dock.update(cx, |d, cx| {
                d.select_panel(panel_id(panel.entity_id()), window, cx);
            });
            return;
        }
        let root = self.project.root_path.clone();
        let ado = self.ado.clone();
        let servers = self.servers.clone();
        let recent = self.recent_files.clone();
        let panel = cx.new(|cx| {
            SearchEverywherePanel::new(root, tab, ado, servers, recent, window, cx)
        });
        cx.subscribe_in(
            &panel,
            window,
            |this, _, event: &SearchEverywhereEvent, window, cx| match event {
                SearchEverywhereEvent::OpenFile(path, line) => {
                    this.open_file(path.clone(), window, cx);
                    if let Some(l) = line
                        && let Some(ed) = this
                            .editors(cx)
                            .into_iter()
                            .find(|e| e.read(cx).path() == path)
                    {
                        ed.update(cx, |e, cx| e.go_to(*l, None, window, cx));
                    }
                }
                SearchEverywhereEvent::RunAction(id) => {
                    if let Some(action) = crate::actions::action_for_id(id) {
                        window.dispatch_action(action, cx);
                    }
                }
                SearchEverywhereEvent::OpenWorkItem(wi) => {
                    this.open_work_item_tab(wi.clone(), window, cx);
                }
                SearchEverywhereEvent::OpenPullRequest(pr) => {
                    this.open_pr_review_tab(pr.clone(), false, window, cx);
                }
            },
        )
        .detach();
        self.dock.update(cx, |d, cx| {
            d.add_panel(panel.clone(), DockPlacement::Center, None, window, cx);
        });
        self.search_panel = Some(panel);
        cx.notify();
    }

    fn usages_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<UsagesPanel> {
        if let Some(panel) = self.usages_panel.clone() {
            return panel;
        }
        let panel = cx.new(|cx| UsagesPanel::new(window, cx));
        cx.subscribe_in(
            &panel,
            window,
            |this, _, event: &UsagesPanelEvent, window, cx| match event {
                UsagesPanelEvent::OpenLocation(path, line, col) => {
                    this.open_location(
                        &chimp_core::test_results::SourceLocation {
                            path: path.clone(),
                            line: *line,
                            column: Some(*col),
                        },
                        window,
                        cx,
                    );
                }
                UsagesPanelEvent::PerformRename(new_name) => {
                    this.perform_lsp_rename(new_name.clone(), window, cx);
                }
            },
        )
        .detach();
        self.dock.update(cx, |d, cx| {
            d.add_panel(
                panel.clone(),
                DockPlacement::Bottom,
                Some(px(RUN_HEIGHT)),
                window,
                cx,
            );
        });
        self.usages_panel = Some(panel.clone());
        panel
    }

    fn active_editor(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<Entity<EditorPanel>> {
        let editors = self.editors(cx);
        editors
            .iter()
            .find(|e| e.focus_handle(cx).contains_focused(window, cx))
            .or_else(|| {
                self.active_file
                    .as_ref()
                    .and_then(|p| editors.iter().find(|e| e.read(cx).path() == p))
            })
            .cloned()
    }

    fn go_to_definition(&mut self, _: &GoToDefinition, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.active_editor(window, cx) else {
            return;
        };
        let (doc, pos) = {
            let ed = editor.read(cx);
            let Some(doc) = ed.document().cloned() else {
                return;
            };
            let p = ed.editor().read(cx).cursor_position();
            (doc, lsp_types::Position::new(p.line, p.character))
        };
        self.bg_task = Some(cx.spawn_in(window, async move |this, cx| {
            let locs = cx
                .background_executor()
                .spawn(async move {
                    let client = doc.sync().ok()?;
                    client.definition(doc.path(), pos).ok()
                })
                .await
                .unwrap_or_default();
            let _ = this.update_in(cx, |ws, window, cx| {
                if let Some(first) = locs.first()
                    && let Some(path) = chimp_lsp::uri_to_path(&first.uri)
                {
                    ws.open_location(
                        &chimp_core::test_results::SourceLocation {
                            path,
                            line: first.range.start.line + 1,
                            column: Some(first.range.start.character + 1),
                        },
                        window,
                        cx,
                    );
                }
            });
        }));
    }

    fn find_usages(&mut self, _: &FindUsages, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.active_editor(window, cx) else {
            return;
        };
        let (doc, pos) = {
            let ed = editor.read(cx);
            let Some(doc) = ed.document().cloned() else {
                self.notification = Some("No language server active for this file.".into());
                cx.notify();
                return;
            };
            let p = ed.editor().read(cx).cursor_position();
            (doc, lsp_types::Position::new(p.line, p.character))
        };
        let root = self.project.root_path.clone();
        let usages_panel = self.usages_panel(window, cx);
        self.dock.update(cx, |d, cx| {
            if !d.is_dock_open(DockPlacement::Bottom) {
                d.toggle_dock(DockPlacement::Bottom, window, cx);
            }
            d.select_panel(panel_id(usages_panel.entity_id()), window, cx);
        });

        self.bg_task = Some(cx.spawn(async move |_, cx| {
            let items = cx
                .background_executor()
                .spawn(async move {
                    let client = doc.sync().ok()?;
                    let locs = client.references(doc.path(), pos, true).ok()?;
                    let mut out = Vec::new();
                    for loc in locs {
                        let Some(path) = chimp_lsp::uri_to_path(&loc.uri) else {
                            continue;
                        };
                        let line = loc.range.start.line + 1;
                        let col = loc.range.start.character + 1;
                        let preview = std::fs::read_to_string(&path)
                            .ok()
                            .and_then(|t| t.lines().nth(loc.range.start.line as usize).map(str::to_owned))
                            .unwrap_or_default();
                        let display_path = path
                            .strip_prefix(&root)
                            .unwrap_or(&path)
                            .display()
                            .to_string();
                        out.push(UsageLocation {
                            path,
                            display_path,
                            line,
                            column: col,
                            preview,
                        });
                    }
                    Some(out)
                })
                .await
                .unwrap_or_default();
            let _ = usages_panel.update(cx, |p, cx| {
                p.set_usages("Usages".into(), items, cx);
            });
        }));
    }

    fn rename_symbol(&mut self, _: &Rename, window: &mut Window, cx: &mut Context<Self>) {
        let panel = self.usages_panel(window, cx);
        self.dock.update(cx, |d, cx| {
            if !d.is_dock_open(DockPlacement::Bottom) {
                d.toggle_dock(DockPlacement::Bottom, window, cx);
            }
            d.select_panel(panel_id(panel.entity_id()), window, cx);
        });
        panel.update(cx, |p, cx| p.open_rename(window, cx));
    }

    fn perform_lsp_rename(
        &mut self,
        new_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.save_editors(cx);
        let Some(editor) = self.active_editor(window, cx) else {
            return;
        };
        let (doc, pos) = {
            let ed = editor.read(cx);
            let Some(doc) = ed.document().cloned() else {
                return;
            };
            let p = ed.editor().read(cx).cursor_position();
            (doc, lsp_types::Position::new(p.line, p.character))
        };

        self.bg_task = Some(cx.spawn_in(window, async move |this, cx| {
            let count = cx
                .background_executor()
                .spawn(async move {
                    let client = doc.sync().map_err(|e| e.to_string())?;
                    let edit = client
                        .rename(doc.path(), pos, new_name)
                        .map_err(|e| e.to_string())?;
                    let Some(ws_edit) = edit else {
                        return Ok::<usize, String>(0);
                    };
                    apply_workspace_edit(&ws_edit)
                })
                .await;
            let _ = this.update_in(cx, |ws, window, cx| match count {
                Ok(files) => {
                    ws.reload_editors(window, cx);
                    if let Some(p) = &ws.usages_panel {
                        p.update(cx, |u, cx| {
                            u.set_status(format!("Renamed across {files} file(s)."), cx)
                        });
                    }
                }
                Err(e) => {
                    if let Some(p) = &ws.usages_panel {
                        p.update(cx, |u, cx| u.set_status(format!("Rename failed: {e}"), cx));
                    }
                }
            });
        }));
    }

    fn nav_back(&mut self, _: &NavBack, window: &mut Window, cx: &mut Context<Self>) {
        if self.nav_index > 1 {
            self.nav_index -= 1;
            let (path, line, col) = self.nav_history[self.nav_index - 1].clone();
            self.open_file(path.clone(), window, cx);
            if let Some(ed) = self
                .editors(cx)
                .into_iter()
                .find(|e| e.read(cx).path() == path)
            {
                ed.update(cx, |e, cx| e.go_to(line, Some(col), window, cx));
            }
        }
    }

    fn nav_forward(&mut self, _: &NavForward, window: &mut Window, cx: &mut Context<Self>) {
        if self.nav_index < self.nav_history.len() {
            let (path, line, col) = self.nav_history[self.nav_index].clone();
            self.nav_index += 1;
            self.open_file(path.clone(), window, cx);
            if let Some(ed) = self
                .editors(cx)
                .into_iter()
                .find(|e| e.read(cx).path() == path)
            {
                ed.update(cx, |e, cx| e.go_to(line, Some(col), window, cx));
            }
        }
    }

    fn open_welcome_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.welcome_panel.is_some() || !self.editors.is_empty() {
            return;
        }
        let name = self.status.project.clone();
        let panel = cx.new(|cx| WelcomePanel::new(name, cx));
        cx.subscribe_in(
            &panel,
            window,
            |this, _, action: &WelcomeAction, window, cx| match action {
                WelcomeAction::SearchEverywhere => this.open_search(SearchTab::All, window, cx),
                WelcomeAction::OpenAi => {
                    let _ = this.show_ai_panel(window, cx);
                }
                WelcomeAction::OpenMyWork => {
                    let p = this.my_work_panel(window, cx);
                    this.toggle_tool(&p, DockPlacement::Right, window, cx);
                }
                WelcomeAction::OpenSettings => this.open_settings_panel(window, cx),
            },
        )
        .detach();
        self.dock.update(cx, |d, cx| {
            d.add_panel(panel.clone(), DockPlacement::Center, None, window, cx);
        });
        self.welcome_panel = Some(panel);
    }

    fn open_settings_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(panel) = self.settings_panel.clone()
            && self
                .dock
                .read(cx)
                .panel(panel_id(panel.entity_id()))
                .is_some()
        {
            self.dock.update(cx, |d, cx| {
                d.select_panel(panel_id(panel.entity_id()), window, cx);
            });
            return;
        }
        let project = self.project.clone();
        let ado = self.ado.clone();
        let panel = cx.new(|cx| SettingsPanel::new(project, ado, window, cx));
        cx.subscribe_in(
            &panel,
            window,
            |this, _, event: &SettingsEvent, _, cx| match event {
                SettingsEvent::ProjectUpdated(p) => {
                    this.project = p.clone();
                    if let Some(ai) = &this.ai_panel {
                        ai.update(cx, |panel, cx| panel.update_project(p.clone(), cx));
                    }
                }
                SettingsEvent::ClearAiHistory => {
                    if let Some(ai) = &this.ai_panel {
                        ai.update(cx, |panel, cx| panel.clear_history(cx));
                    }
                }
                SettingsEvent::AdoChanged => {
                    if let Some(mw) = &this.my_work_panel {
                        mw.update(cx, |p, cx| p.refresh(cx));
                    }
                    if let Some(pr) = &this.pr_panel {
                        pr.update(cx, |p, cx| p.refresh(cx));
                    }
                }
            },
        )
        .detach();
        self.dock.update(cx, |d, cx| {
            d.add_panel(panel.clone(), DockPlacement::Center, None, window, cx);
        });
        self.settings_panel = Some(panel);
        cx.notify();
    }

    // ── Action handlers ──────────────────────────────────────────────────────────────────────────

    fn toggle_commit(&mut self, _: &ToggleCommit, window: &mut Window, cx: &mut Context<Self>) {
        let panel = self.commit_panel(window, cx);
        self.toggle_tool(&panel, DockPlacement::Left, window, cx);
    }

    fn toggle_git(&mut self, _: &ToggleGit, window: &mut Window, cx: &mut Context<Self>) {
        let panel = self.git_panel(window, cx);
        self.toggle_tool(&panel, DockPlacement::Bottom, window, cx);
    }

    fn toggle_ai(&mut self, _: &ToggleAi, window: &mut Window, cx: &mut Context<Self>) {
        let panel = self.ai_panel(window, cx);
        self.toggle_tool(&panel, DockPlacement::Right, window, cx);
    }

    fn toggle_my_work(&mut self, _: &ToggleMyWork, window: &mut Window, cx: &mut Context<Self>) {
        let panel = self.my_work_panel(window, cx);
        self.toggle_tool(&panel, DockPlacement::Right, window, cx);
    }

    fn feedback_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<FeedbackPanel> {
        if let Some(panel) = &self.feedback_panel {
            return panel.clone();
        }
        let cfg = self.project.config.feedback.clone();
        let panel = cx.new(|cx| FeedbackPanel::new(cfg, window, cx));
        cx.subscribe_in(
            &panel,
            window,
            |this, _, event: &FeedbackPanelEvent, window, cx| match event {
                FeedbackPanelEvent::FixBatchWithAi {
                    env_name,
                    items,
                    auto_start,
                } => {
                    if items.is_empty() {
                        return;
                    }
                    let prompt =
                        crate::feedback_client::suggested_batch_ai_prompt(items, env_name);
                    let ctx_items: Vec<ContextItem> = items
                        .iter()
                        .map(|item| ContextItem {
                            kind: ContextItemKind::Feedback,
                            reference: format!("feedback:{env_name}:{}", item.feedback_id),
                            label: format!(
                                "#{} [{}] {}",
                                item.feedback_id,
                                item.kind,
                                item.location_label()
                            ),
                            content: Some(item.to_ai_context(env_name)),
                            pinned: true,
                        })
                        .collect();
                    let ai = this.show_ai_panel(window, cx);
                    ai.update(cx, |p, cx| {
                        for ctx_item in ctx_items {
                            p.add_context_item(ctx_item, cx);
                        }
                        p.prefill_prompt(prompt, *auto_start, window, cx);
                    });
                }
                FeedbackPanelEvent::ConfigUpdated(cfg) => {
                    this.project.config.feedback = cfg.clone();
                    this.notification = Some("Feedback API configuration updated.".into());
                    cx.notify();
                }
            },
        )
        .detach();
        self.dock.update(cx, |d, cx| {
            d.add_panel(
                panel.clone(),
                DockPlacement::Right,
                Some(px(RIGHT_WIDTH)),
                window,
                cx,
            );
        });
        self.feedback_panel = Some(panel.clone());
        panel
    }

    fn toggle_feedback(&mut self, _: &ToggleFeedback, window: &mut Window, cx: &mut Context<Self>) {
        let panel = self.feedback_panel(window, cx);
        self.toggle_tool(&panel, DockPlacement::Right, window, cx);
    }

    fn toggle_pull_requests(
        &mut self,
        _: &TogglePullRequests,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let panel = self.pr_panel(window, cx);
        self.toggle_tool(&panel, DockPlacement::Bottom, window, cx);
    }

    fn stop_ai_run(&mut self, _: &StopAiRun, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(ai) = &self.ai_panel {
            ai.update(cx, |p, cx| p.stop_run(cx));
        }
    }

    fn ask_ai_selection(&mut self, _: &AskAiSelection, window: &mut Window, cx: &mut Context<Self>) {
        let ctx_item = self.active_editor(window, cx).map(|ed| {
            let path = ed.read(cx).path().to_path_buf();
            let rel = WindowState::relative(&self.project.root_path, &path)
                .unwrap_or_else(|| path.display().to_string());
            let cursor = ed.read(cx).editor().read(cx).cursor_position();
            let line = cursor.line + 1;
            let text = ed.read(cx).editor().read(cx).value().to_string();
            let lines: Vec<&str> = text.lines().collect();
            let start = cursor.line.saturating_sub(15) as usize;
            let end = ((cursor.line + 15) as usize).min(lines.len());
            let snippet = lines.get(start..end).map(|s| s.join("\n")).unwrap_or_default();
            ContextItem {
                kind: ContextItemKind::Selection,
                reference: format!("{rel}:{line}"),
                label: format!("{rel}:{line}"),
                content: Some(snippet),
                pinned: true,
            }
        });
        let ai = self.show_ai_panel(window, cx);
        ai.update(cx, |p, cx| {
            if let Some(item) = ctx_item {
                p.add_context_item(item, cx);
            }
            p.prefill_prompt("Explain or improve the attached code selection: ".into(), false, window, cx);
        });
    }

    fn fix_with_ai(&mut self, _: &FixWithAi, window: &mut Window, cx: &mut Context<Self>) {
        self.attach_active_file_to_ai(window, cx);
        let ai = self.show_ai_panel(window, cx);
        ai.update(cx, |p, cx| {
            p.prefill_prompt(
                "Diagnose and fix the errors in the attached file and verify the build and tests pass.".into(),
                false,
                window,
                cx,
            );
        });
    }

    fn context_actions(&mut self, _: &ContextActions, window: &mut Window, cx: &mut Context<Self>) {
        self.fix_with_ai(&FixWithAi, window, cx);
    }

    fn start_work_action(&mut self, _: &StartWork, window: &mut Window, cx: &mut Context<Self>) {
        let panel = self.my_work_panel(window, cx);
        self.toggle_tool(&panel, DockPlacement::Right, window, cx);
    }

    fn create_pr_action(
        &mut self,
        _: &CreatePullRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_create_pr_tab(window, cx);
    }

    fn search_everywhere(
        &mut self,
        _: &SearchEverywhere,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_search(SearchTab::All, window, cx);
    }

    fn search_file(&mut self, _: &SearchFile, window: &mut Window, cx: &mut Context<Self>) {
        self.open_search(SearchTab::Files, window, cx);
    }

    fn search_symbol(&mut self, _: &SearchSymbol, window: &mut Window, cx: &mut Context<Self>) {
        self.open_search(SearchTab::Symbols, window, cx);
    }

    fn search_action(&mut self, _: &SearchAction, window: &mut Window, cx: &mut Context<Self>) {
        self.open_search(SearchTab::Actions, window, cx);
    }

    fn search_in_files(&mut self, _: &SearchInFiles, window: &mut Window, cx: &mut Context<Self>) {
        self.open_search(SearchTab::InFiles, window, cx);
    }

    fn recent_files(&mut self, _: &RecentFiles, window: &mut Window, cx: &mut Context<Self>) {
        self.open_search(SearchTab::Recent, window, cx);
    }

    fn open_settings(&mut self, _: &OpenSettings, window: &mut Window, cx: &mut Context<Self>) {
        self.open_settings_panel(window, cx);
    }

    fn run_unified(&mut self, _: &RunUnified, window: &mut Window, cx: &mut Context<Self>) {
        let panel = self.show_run_panel(window, cx);
        panel.update(cx, |p, cx| p.start_unified_app(cx));
    }

    fn open_folder(&mut self, _: &OpenFolder, _: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Open Project Folder".into()),
        });
        self.bg_task = Some(cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            let Some(folder) = paths.into_iter().next() else {
                return;
            };
            if let Ok(exe) = std::env::current_exe() {
                let _ = std::process::Command::new(exe).arg(&folder).spawn();
                let _ = this.update(cx, |ws, cx| {
                    ws.notification = Some(format!("Opened project window for {}", folder.display()));
                    cx.notify();
                });
            }
        }));
    }

    fn open_file_picker(&mut self, _: &OpenFilePicker, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Open File".into()),
        });
        self.bg_task = Some(cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            let _ = this.update_in(cx, |ws, window, cx| {
                for path in paths {
                    ws.open_file(path, window, cx);
                }
            });
        }));
    }

    fn save_all(&mut self, _: &SaveAll, _: &mut Window, cx: &mut Context<Self>) {
        self.save_editors(cx);
        self.notification = Some("All open files saved.".into());
        cx.notify();
    }

    fn quit_app(&mut self, _: &QuitApp, _: &mut Window, cx: &mut Context<Self>) {
        self.save_editors(cx);
        self.save_now(cx);
        cx.quit();
    }

    fn commit(&mut self, _: &Commit, window: &mut Window, cx: &mut Context<Self>) {
        let panel = self.commit_panel(window, cx);
        self.dock.update(cx, |d, cx| {
            if !d.is_dock_open(DockPlacement::Left) {
                d.toggle_dock(DockPlacement::Left, window, cx);
            }
            d.select_panel(panel_id(panel.entity_id()), window, cx);
        });
        let message = panel.read(cx).message_focus(cx);
        window.focus(&message, cx);
        self.repo.update(cx, |r, cx| r.refresh(cx));
    }

    fn push(&mut self, _: &Push, _: &mut Window, cx: &mut Context<Self>) {
        self.prepare_push(cx);
    }

    fn update_project(&mut self, _: &UpdateProject, window: &mut Window, cx: &mut Context<Self>) {
        self.run_git(GitOp::Pull, window, cx);
    }

    /// Closes the focused editor tab (or the most recent one if none has focus).
    pub fn close_active_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let editors = self.editors(cx);
        let target = editors
            .iter()
            .find(|e| e.focus_handle(cx).contains_focused(window, cx))
            .or_else(|| editors.last())
            .cloned();
        if let Some(editor) = target {
            self.dock
                .update(cx, |d, cx| d.remove_panel(editor, window, cx));
            cx.notify();
        }
    }

    fn toggle_project(&mut self, _: &ToggleProject, window: &mut Window, cx: &mut Context<Self>) {
        self.dock
            .update(cx, |d, cx| d.toggle_dock(DockPlacement::Left, window, cx));
    }

    fn close_tab(&mut self, _: &CloseTab, window: &mut Window, cx: &mut Context<Self>) {
        self.close_active_editor(window, cx);
    }

    fn on_modifiers_changed(
        &mut self,
        event: &ModifiersChangedEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let m = event.modifiers;
        let only_shift = m.shift && !m.control && !m.alt && !m.platform;
        if only_shift && !self.shift_was_down {
            let now = Instant::now();
            if let Some(prev) = self.last_shift_tap
                && now.duration_since(prev) <= DOUBLE_SHIFT_WINDOW
            {
                self.last_shift_tap = None;
                self.open_search(SearchTab::All, window, cx);
            } else {
                self.last_shift_tap = Some(now);
            }
        } else if m.control || m.alt || m.platform {
            self.last_shift_tap = None;
        }
        self.shift_was_down = m.shift;
    }

    /// What the status bar shows.
    #[must_use]
    pub fn status(&self) -> &StatusInfo {
        &self.status
    }
}

/// Applies an LSP `WorkspaceEdit` to files on disk (FR-003 Rename Symbol).
fn apply_workspace_edit(edit: &lsp_types::WorkspaceEdit) -> Result<usize, String> {
    let mut by_file: HashMap<PathBuf, Vec<lsp_types::TextEdit>> = HashMap::new();
    if let Some(changes) = &edit.changes {
        for (uri, edits) in changes {
            if let Some(path) = chimp_lsp::uri_to_path(uri) {
                by_file.entry(path).or_default().extend(edits.clone());
            }
        }
    }
    if let Some(lsp_types::DocumentChanges::Edits(doc_edits)) = &edit.document_changes {
        for de in doc_edits {
            if let Some(path) = chimp_lsp::uri_to_path(&de.text_document.uri) {
                let entry = by_file.entry(path).or_default();
                for e in &de.edits {
                    match e {
                        lsp_types::OneOf::Left(te) => entry.push(te.clone()),
                        lsp_types::OneOf::Right(ae) => entry.push(ae.text_edit.clone()),
                    }
                }
            }
        }
    }

    let mut count = 0;
    for (path, mut edits) in by_file {
        let text = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
        // Sort reverse so byte offsets remain valid as we replace from bottom up.
        edits.sort_by(|a, b| {
            b.range
                .start
                .line
                .cmp(&a.range.start.line)
                .then(b.range.start.character.cmp(&a.range.start.character))
        });
        let mut updated = text;
        for te in edits {
            if let (Some(start), Some(end)) = (
                lsp_pos_to_byte(&updated, te.range.start),
                lsp_pos_to_byte(&updated, te.range.end),
            ) && start <= end
            {
                updated.replace_range(start..end, &te.new_text);
            }
        }
        std::fs::write(&path, updated).map_err(|e| e.to_string())?;
        count += 1;
    }
    Ok(count)
}

fn lsp_pos_to_byte(text: &str, pos: lsp_types::Position) -> Option<usize> {
    let mut line = 0u32;
    let mut line_start = 0usize;
    for (idx, ch) in text.char_indices() {
        if line == pos.line {
            let mut col = 0u32;
            for (rel_idx, c) in text[line_start..].char_indices() {
                if col == pos.character || c == '\n' {
                    return Some(line_start + rel_idx);
                }
                col += u32::try_from(c.len_utf16()).unwrap_or(1);
            }
            return Some(text.len());
        }
        if ch == '\n' {
            line += 1;
            line_start = idx + 1;
        }
    }
    if line == pos.line {
        Some(text.len())
    } else {
        None
    }
}

fn apply_docks(dock: &Entity<DockArea>, layouts: &[DockLayout], window: &mut Window, cx: &mut App) {
    dock.update(cx, |d, cx| {
        for layout in layouts {
            let Some((_, placement)) = SIDES.iter().find(|(side, _)| *side == layout.side) else {
                continue;
            };
            if !d.has_dock(*placement) {
                continue;
            }
            if layout.size.is_finite() && layout.size > 0. {
                d.set_dock_size(*placement, px(layout.size), window, cx);
            }
            if d.is_dock_open(*placement) != layout.open {
                d.toggle_dock(*placement, window, cx);
            }
        }
    });
}

fn same_file(a: &std::path::Path, b: &std::path::Path) -> bool {
    if a == b {
        return true;
    }
    cfg!(windows)
        && a.components().count() == b.components().count()
        && a.components()
            .zip(b.components())
            .all(|(x, y)| x.as_os_str().eq_ignore_ascii_case(y.as_os_str()))
}

fn panel_id(entity: EntityId) -> PanelId {
    PanelId::from(entity)
}

fn describe_keymap_problem(problem: &KeymapProblem) -> String {
    match problem {
        KeymapProblem::Unreadable(e) => format!("keymap.toml could not be read: {e}"),
        KeymapProblem::UnknownAction(id) => format!("keymap.toml: unknown action `{id}`"),
        KeymapProblem::InvalidKeys {
            action,
            keys,
            message,
        } => {
            format!("keymap.toml: `{keys}` for `{action}`: {message}")
        }
        KeymapProblem::Conflict {
            action,
            keys,
            bound_to,
        } => {
            format!(
                "keymap.toml: `{keys}` for `{action}` is already bound to `{bound_to}`; not applied"
            )
        }
    }
}

impl Focusable for Workspace {
    fn focus_handle(&self, _: &gpui_kit::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Workspace {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let status = SharedString::from(self.status.text());
        let has_recovered = !self.recovered_runs.is_empty();
        let dock_ref = self.dock.read(cx);
        let left_open = dock_ref.is_dock_open(DockPlacement::Left);
        let right_open = dock_ref.is_dock_open(DockPlacement::Right);
        let bottom_open = dock_ref.is_dock_open(DockPlacement::Bottom);

        let project_name = self.status.project.clone();
        let monogram: String = project_name
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .take(2)
            .collect::<String>()
            .to_ascii_uppercase();
        let monogram = if monogram.is_empty() {
            "CH".into()
        } else {
            monogram
        };
        let branch_label = self
            .repo
            .read(cx)
            .snapshot()
            .ok()
            .and_then(|s| s.status.branch.clone())
            .or_else(|| self.project.default_branch.clone())
            .unwrap_or_else(|| "no branch".into());

        // Classic JetBrains Top Menu Ribbon (File | Edit | View | Navigate | Refactor | Build | Git | AI | Azure DevOps | Help)
        let menu_ribbon = div()
            .id("menu-ribbon")
            .h(px(28.))
            .px(px(6.))
            .bg(rgb(BG_CHROME))
            .border_b_1()
            .border_color(rgb(BORDER_SUBTLE))
            .flex()
            .items_center()
            .text_xs()
            .text_color(rgb(TEXT_PRIMARY))
            .child(self.menu_bar.clone());

        // JetBrains New UI Main Header Toolbar (40px, #2B2D30)
        let header = div()
            .id("top-toolbar")
            .h(px(40.))
            .px(px(10.))
            .bg(rgb(BG_CHROME))
            .border_b_1()
            .border_color(rgb(BORDER_DARK))
            .flex()
            .items_center()
            .justify_between()
            .text_xs()
            .text_color(rgb(TEXT_PRIMARY))
            .child(
                // Left: Project badge + Git branch pill + VCS icon cluster
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(7.))
                            .px(px(6.))
                            .py(px(3.))
                            .rounded(px(5.))
                            .child(
                                div()
                                    .w(px(22.))
                                    .h(px(22.))
                                    .rounded(px(5.))
                                    .bg(rgb(ACCENT_BLUE))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_color(rgb(0xFF_FF_FF))
                                    .font_bold()
                                    .text_xs()
                                    .child(SharedString::from(monogram)),
                            )
                            .child(
                                div()
                                    .font_bold()
                                    .text_sm()
                                    .text_color(rgb(TEXT_BRIGHT))
                                    .child(SharedString::from(project_name)),
                            ),
                    )
                    .child(
                        div()
                            .id("tb-branch-pill")
                            .on_click(cx.listener(|this, _, window, cx| {
                                let p = this.git_panel(window, cx);
                                this.toggle_tool(&p, DockPlacement::Bottom, window, cx);
                            }))
                            .px(px(8.))
                            .py(px(4.))
                            .rounded(px(5.))
                            .hover(|s| s.bg(rgb(BG_CONTROL)))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .text_color(rgb(TEXT_BRIGHT))
                            .child(
                                Icon::new(IconName::GitBranch)
                                    .size(px(14.))
                                    .text_color(rgb(TEXT_MUTED)),
                            )
                            .child(SharedString::from(branch_label)),
                    )
                    .child(div().w(px(1.)).h(px(16.)).bg(rgb(BORDER_SUBTLE)))
                    .child(crate::windows::toolbar_icon_button(
                        "tb-pull",
                        "Update Project (Ctrl+T)",
                        IconName::Download,
                        TEXT_PRIMARY,
                        cx.listener(|this, _, window, cx| this.run_git(GitOp::Pull, window, cx)),
                    ))
                    .child(crate::windows::toolbar_icon_button(
                        "tb-commit",
                        "Commit (Ctrl+K)",
                        IconName::GitCommitHorizontal,
                        TEXT_PRIMARY,
                        cx.listener(|this, _, window, cx| this.commit(&Commit, window, cx)),
                    ))
                    .child(crate::windows::toolbar_icon_button(
                        "tb-push",
                        "Push (Ctrl+Shift+K)",
                        IconName::Upload,
                        TEXT_PRIMARY,
                        cx.listener(|this, _, _, cx| this.prepare_push(cx)),
                    ))
                    .child(crate::windows::toolbar_icon_button(
                        "tb-create-pr",
                        "Create Pull Request (Ctrl+Alt+P)",
                        IconName::GitPullRequest,
                        ACCENT_BLUE,
                        cx.listener(|this, _, window, cx| this.open_create_pr_tab(window, cx)),
                    )),
            )
            .child(
                // Right: JetBrains Run Widget + Search Everywhere + AI Assistant + Settings
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(2.))
                            .px(px(6.))
                            .py(px(2.))
                            .rounded(px(6.))
                            .bg(rgb(BG_CARD))
                            .border_1()
                            .border_color(rgb(BORDER_SUBTLE))
                            .child(crate::windows::toolbar_icon_button(
                                "tb-build",
                                "Build Project (Ctrl+F9)",
                                IconName::Hammer,
                                ACCENT_GREEN,
                                cx.listener(|this, _, window, cx| {
                                    this.run(RunKind::Build, window, cx)
                                }),
                            ))
                            .child(crate::windows::toolbar_icon_button(
                                "tb-test",
                                "Run Tests (Ctrl+Shift+F10)",
                                IconName::Play,
                                ACCENT_GREEN,
                                cx.listener(|this, _, window, cx| {
                                    this.run(RunKind::Test, window, cx)
                                }),
                            )),
                    )
                    .child(div().w(px(1.)).h(px(16.)).bg(rgb(BORDER_SUBTLE)))
                    .child(
                        div()
                            .id("tb-search")
                            .aria_label("Search Everywhere")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_search(SearchTab::All, window, cx)
                            }))
                            .test_support()
                            .px(px(8.))
                            .py(px(4.))
                            .rounded(px(5.))
                            .bg(rgb(BG_CARD))
                            .border_1()
                            .border_color(rgb(BORDER_SUBTLE))
                            .hover(|s| s.bg(rgb(BG_CONTROL)))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                Icon::new(IconName::Search)
                                    .size(px(13.))
                                    .text_color(rgb(TEXT_MUTED)),
                            )
                            .child(div().text_color(rgb(TEXT_MUTED)).child("Search Everywhere"))
                            .child(
                                div()
                                    .text_color(rgb(TEXT_SUBTLE))
                                    .child("Shift×2"),
                            ),
                    )
                    .child(crate::windows::toolbar_icon_button(
                        "tb-ai",
                        "AI Assistant (Alt+A)",
                        IconName::Sparkles,
                        ACCENT_AI,
                        cx.listener(|this, _, window, cx| {
                            let p = this.ai_panel(window, cx);
                            this.toggle_tool(&p, DockPlacement::Right, window, cx);
                        }),
                    ))
                    .child(crate::windows::toolbar_icon_button(
                        "tb-settings",
                        "Settings (Ctrl+Alt+S)",
                        IconName::Settings,
                        TEXT_PRIMARY,
                        cx.listener(|this, _, window, cx| this.open_settings_panel(window, cx)),
                    )),
            );

        // JetBrains Left Vertical Tool-Window Stripe Rail (40px)
        let left_rail = div()
            .id("left-stripe-rail")
            .w(px(40.))
            .h_full()
            .bg(rgb(BG_CHROME))
            .border_r_1()
            .border_color(rgb(BORDER_DARK))
            .py(px(6.))
            .flex()
            .flex_col()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(6.))
                    .child(crate::windows::rail_button(
                        "rail-project",
                        "Project (Alt+1)",
                        IconName::Folder,
                        left_open,
                        ACCENT_BLUE,
                        cx.listener(|this, _, window, cx| {
                            let p = this.project_panel.clone();
                            this.toggle_tool(&p, DockPlacement::Left, window, cx);
                        }),
                    ))
                    .child(crate::windows::rail_button(
                        "rail-commit",
                        "Commit (Alt+0)",
                        IconName::GitCommitHorizontal,
                        false,
                        ACCENT_BLUE,
                        cx.listener(|this, _, window, cx| {
                            let p = this.commit_panel(window, cx);
                            this.toggle_tool(&p, DockPlacement::Left, window, cx);
                        }),
                    ))
                    .child(crate::windows::rail_button(
                        "rail-prs",
                        "Pull Requests (Alt+P)",
                        IconName::GitPullRequest,
                        false,
                        ACCENT_BLUE,
                        cx.listener(|this, _, window, cx| {
                            let p = this.pr_panel(window, cx);
                            this.toggle_tool(&p, DockPlacement::Bottom, window, cx);
                        }),
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(6.))
                    .child(crate::windows::rail_button(
                        "rail-git",
                        "Git (Alt+9)",
                        IconName::GitBranch,
                        bottom_open && self.git_panel.is_some(),
                        ACCENT_BLUE,
                        cx.listener(|this, _, window, cx| {
                            let p = this.git_panel(window, cx);
                            this.toggle_tool(&p, DockPlacement::Bottom, window, cx);
                        }),
                    ))
                    .child(crate::windows::rail_button(
                        "rail-run",
                        "Run (Alt+4)",
                        IconName::Play,
                        bottom_open && self.run_panel.is_some(),
                        ACCENT_GREEN,
                        cx.listener(|this, _, window, cx| {
                            let _ = this.show_run_panel(window, cx);
                        }),
                    ))
                    .child(crate::windows::rail_button(
                        "rail-terminal",
                        "Terminal (Alt+F12)",
                        IconName::SquareTerminal,
                        bottom_open && self.terminal_panel.is_some(),
                        TEXT_BRIGHT,
                        cx.listener(|this, _, window, cx| {
                            this.toggle_terminal(&ToggleTerminal, window, cx);
                        }),
                    ))
                    .child(crate::windows::rail_button(
                        "rail-usages",
                        "Find Usages (Alt+F7)",
                        IconName::Search,
                        false,
                        ACCENT_BLUE,
                        cx.listener(|this, _, window, cx| {
                            let p = this.usages_panel(window, cx);
                            this.toggle_tool(&p, DockPlacement::Bottom, window, cx);
                        }),
                    )),
            );

        // JetBrains Right Vertical Tool-Window Stripe Rail (40px)
        let right_rail = div()
            .id("right-stripe-rail")
            .w(px(40.))
            .h_full()
            .bg(rgb(BG_CHROME))
            .border_l_1()
            .border_color(rgb(BORDER_DARK))
            .py(px(6.))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(6.))
            .child(crate::windows::rail_button(
                "rail-ai",
                "AI Assistant (Alt+A)",
                IconName::Sparkles,
                right_open && self.ai_panel.is_some(),
                ACCENT_AI,
                cx.listener(|this, _, window, cx| {
                    let p = this.ai_panel(window, cx);
                    this.toggle_tool(&p, DockPlacement::Right, window, cx);
                }),
            ))
            .child(crate::windows::rail_button(
                "rail-my-work",
                "My Work (Alt+M)",
                IconName::ListTodo,
                right_open && self.my_work_panel.is_some(),
                ACCENT_BLUE,
                cx.listener(|this, _, window, cx| {
                    let p = this.my_work_panel(window, cx);
                    this.toggle_tool(&p, DockPlacement::Right, window, cx);
                }),
            ))
            .child(crate::windows::rail_button(
                "rail-feedback",
                "Feedback Inbox",
                IconName::MessageSquare,
                right_open && self.feedback_panel.is_some(),
                ACCENT_AMBER,
                cx.listener(|this, _, window, cx| {
                    this.toggle_feedback(&ToggleFeedback, window, cx);
                }),
            ))
            .child(crate::windows::rail_button(
                "rail-settings",
                "Settings (Ctrl+Alt+S)",
                IconName::Settings,
                false,
                TEXT_BRIGHT,
                cx.listener(|this, _, window, cx| this.open_settings_panel(window, cx)),
            ));

        div()
            .id("workspace")
            .key_context("Workspace")
            .track_focus(&self.focus)
            .bg(rgb(BG_EDITOR))
            .text_color(rgb(TEXT_PRIMARY))
            .on_modifiers_changed(cx.listener(Self::on_modifiers_changed))
            .on_action(cx.listener(Self::toggle_project))
            .on_action(cx.listener(Self::close_tab))
            .on_action(cx.listener(Self::build))
            .on_action(cx.listener(Self::run_tests))
            .on_action(cx.listener(Self::run_unified))
            .on_action(cx.listener(Self::toggle_run))
            .on_action(cx.listener(Self::toggle_terminal))
            .on_action(cx.listener(Self::toggle_commit))
            .on_action(cx.listener(Self::toggle_git))
            .on_action(cx.listener(Self::commit))
            .on_action(cx.listener(Self::push))
            .on_action(cx.listener(Self::update_project))
            .on_action(cx.listener(Self::toggle_ai))
            .on_action(cx.listener(Self::toggle_feedback))
            .on_action(cx.listener(Self::toggle_my_work))
            .on_action(cx.listener(Self::toggle_pull_requests))
            .on_action(cx.listener(Self::stop_ai_run))
            .on_action(cx.listener(Self::ask_ai_selection))
            .on_action(cx.listener(Self::fix_with_ai))
            .on_action(cx.listener(Self::context_actions))
            .on_action(cx.listener(Self::start_work_action))
            .on_action(cx.listener(Self::create_pr_action))
            .on_action(cx.listener(Self::search_everywhere))
            .on_action(cx.listener(Self::search_file))
            .on_action(cx.listener(Self::search_symbol))
            .on_action(cx.listener(Self::search_action))
            .on_action(cx.listener(Self::search_in_files))
            .on_action(cx.listener(Self::recent_files))
            .on_action(cx.listener(Self::go_to_definition))
            .on_action(cx.listener(Self::find_usages))
            .on_action(cx.listener(Self::rename_symbol))
            .on_action(cx.listener(Self::nav_back))
            .on_action(cx.listener(Self::nav_forward))
            .on_action(cx.listener(Self::open_settings))
            .on_action(cx.listener(Self::open_folder))
            .on_action(cx.listener(Self::open_file_picker))
            .on_action(cx.listener(Self::save_all))
            .on_action(cx.listener(Self::quit_app))
            .size_full()
            .flex()
            .flex_col()
            .child(menu_ribbon)
            .child(header)
            .children(self.notification.as_ref().map(|note| {
                let text = SharedString::from(note.clone());
                div()
                    .id("workspace-notification")
                    .test_support()
                    .px(px(12.))
                    .py(px(6.))
                    .bg(rgb(0x22_2D_42))
                    .border_b_1()
                    .border_color(rgb(ACCENT_BLUE))
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_xs()
                    .text_color(rgb(TEXT_BRIGHT))
                    .child(div().flex_1().child(text))
                    .children(has_recovered.then(|| {
                        crate::windows::primary_button(
                            "recover-run-btn",
                            "Review Recovered Run",
                            cx.listener(|this, _, window, cx| this.open_recovered_run(window, cx)),
                        )
                    }))
                    .child(crate::windows::ghost_button(
                        "dismiss-note",
                        "Dismiss",
                        cx.listener(|this, _, _, cx| {
                            this.notification = None;
                            cx.notify();
                        }),
                    ))
            }))
            .children(self.start_work_prompt.clone().map(|prompt| match prompt {
                StartWorkPrompt::DirtyTree { item, branch } => {
                    let wi_stash = item.clone();
                    let br_stash = branch.clone();
                    div()
                        .px(px(12.))
                        .py(px(6.))
                        .bg(rgb(0x3D_31_14))
                        .border_b_1()
                        .border_color(rgb(0x6E_55_20))
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_xs()
                        .text_color(rgb(0xF5_D0_7A))
                        .child(div().flex_1().child(SharedString::from(format!(
                            "Uncommitted changes found before starting #{}. Stash, commit, or cancel?",
                            item.id
                        ))))
                        .child(crate::windows::primary_button(
                            "sw-stash",
                            "Stash & Start",
                            cx.listener(move |this, _, window, cx| {
                                this.execute_start_work(
                                    wi_stash.clone(),
                                    br_stash.clone(),
                                    true,
                                    false,
                                    window,
                                    cx,
                                );
                            }),
                        ))
                        .child(crate::windows::button(
                            "sw-commit",
                            "Open Commit",
                            cx.listener(|this, _, window, cx| {
                                this.start_work_prompt = None;
                                this.commit(&Commit, window, cx);
                            }),
                        ))
                        .child(crate::windows::ghost_button(
                            "sw-cancel",
                            "Cancel",
                            cx.listener(|this, _, _, cx| {
                                this.start_work_prompt = None;
                                cx.notify();
                            }),
                        ))
                }
                StartWorkPrompt::BranchExists { item, branch } => {
                    let wi_co = item.clone();
                    let br_co = branch.clone();
                    let wi_new = item.clone();
                    let br_new = format!("{branch}-2");
                    div()
                        .px(px(12.))
                        .py(px(6.))
                        .bg(rgb(0x3D_31_14))
                        .border_b_1()
                        .border_color(rgb(0x6E_55_20))
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_xs()
                        .text_color(rgb(0xF5_D0_7A))
                        .child(div().flex_1().child(SharedString::from(format!(
                            "Branch `{branch}` already exists. Check it out or create `{br_new}`?"
                        ))))
                        .child(crate::windows::primary_button(
                            "sw-checkout-existing",
                            "Checkout Existing",
                            cx.listener(move |this, _, window, cx| {
                                this.execute_start_work(
                                    wi_co.clone(),
                                    br_co.clone(),
                                    false,
                                    true,
                                    window,
                                    cx,
                                );
                            }),
                        ))
                        .child(crate::windows::button(
                            "sw-create-alt",
                            "Create New Name",
                            cx.listener(move |this, _, window, cx| {
                                this.execute_start_work(
                                    wi_new.clone(),
                                    br_new.clone(),
                                    false,
                                    false,
                                    window,
                                    cx,
                                );
                            }),
                        ))
                        .child(crate::windows::ghost_button(
                            "sw-cancel-exists",
                            "Cancel",
                            cx.listener(|this, _, _, cx| {
                                this.start_work_prompt = None;
                                cx.notify();
                            }),
                        ))
                }
            }))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_row()
                    .child(left_rail)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .bg(rgb(BG_EDITOR))
                            .child(self.dock.clone()),
                    )
                    .child(right_rail),
            )
            .children(self.push_plan.as_ref().map(|plan| {
                let text = SharedString::from(plan.describe());
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px(px(12.))
                    .py(px(8.))
                    .bg(rgb(BG_CARD))
                    .border_t_1()
                    .border_color(rgb(ACCENT_BLUE))
                    .text_xs()
                    .text_color(rgb(TEXT_BRIGHT))
                    .child(
                        div()
                            .id("push-confirm")
                            .aria_label(text.clone())
                            .test_support()
                            .flex_1()
                            .child(text),
                    )
                    .child(crate::windows::primary_button(
                        "push-yes",
                        "Push",
                        cx.listener(|this, _, window, cx| this.confirm_push(window, cx)),
                    ))
                    .child(crate::windows::ghost_button(
                        "push-cancel",
                        "Cancel",
                        cx.listener(|this, _, _, cx| this.cancel_push(cx)),
                    ))
            }))
            .child(
                div()
                    .h(px(24.))
                    .px(px(10.))
                    .bg(rgb(BG_CHROME))
                    .border_t_1()
                    .border_color(rgb(BORDER_DARK))
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_xs()
                    .text_color(rgb(TEXT_MUTED))
                    .child(
                        div()
                            .id("status-bar")
                            .aria_label(status.clone())
                            .test_support()
                            .child(status),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .text_color(rgb(TEXT_SUBTLE))
                            .child("UTF-8")
                            .child("LF"),
                    ),
            )
    }
}
