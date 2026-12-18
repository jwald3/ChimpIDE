//! Feedback Inbox tool window:
//! connects to an application's feedback API (auto-detected for Survey Intelligence or configured
//! via `.chimpide/project.toml` / inline setup), lets you browse/filter user feedback across
//! Dev / Test / Prod, select 1, 2, N, or all items with checkboxes or quick pickers (`Top 2/3/5`,
//! `All`), fix them in Claude Code with one click, and close single or multiple items inline.

use std::collections::BTreeSet;

use chimp_core::config::{EnvKind, FeedbackAuth, FeedbackConfig, FeedbackEnvironment};
use gpui_kit::base::StyledExt;
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Task,
    TestSupportExt, Window, div, px, rgb,
};

use super::{accent_strip, badge, button, env_action_button, ghost_button, primary_button};
use crate::feedback_client::{
    FeedbackCounts, FeedbackItem, fetch_feedback, update_feedback_status,
};
use crate::theme::{
    ACCENT_AI, ACCENT_AMBER, ACCENT_BLUE, ACCENT_GREEN, ACCENT_RED, BG_CHROME, BG_CONTROL,
    BG_EDITOR, BG_ERROR_TINT, BG_HOVER, BG_INFO_TINT, BG_SELECTION, BG_WARN_TINT, BORDER_CONTROL,
    BORDER_SUBTLE, TEXT_BRIGHT, TEXT_MUTED, TEXT_PRIMARY, TEXT_SUBTLE,
};

/// Events emitted by [`FeedbackPanel`] to [`crate::workspace::Workspace`].
pub enum FeedbackPanelEvent {
    /// Attach 1..N (or all) feedback items to AI Assistant with a tailored prompt.
    /// When `auto_start` is true, launches Claude Code immediately; otherwise stages the prompt for editing.
    FixBatchWithAi {
        /// Environment name (`dev`, `test`, `prod`).
        env_name: String,
        /// Ordered feedback items to fix.
        items: Vec<FeedbackItem>,
        /// Immediately launch the AI run when true.
        auto_start: bool,
    },
    /// User updated the feedback connection config from inside the panel.
    ConfigUpdated(FeedbackConfig),
}

/// Docked Feedback Inbox panel.
pub struct FeedbackPanel {
    config: FeedbackConfig,
    active_env: String,
    status_filter: &'static str,
    kind_filter: &'static str,
    search_input: Entity<InputState>,
    closing_note_input: Entity<InputState>,
    config_open: bool,
    cfg_env_input: Entity<InputState>,
    cfg_url_input: Entity<InputState>,
    cfg_endpoint_input: Entity<InputState>,
    items: Vec<FeedbackItem>,
    counts: FeedbackCounts,
    open_total: usize,
    available: bool,
    /// Currently inspected row shown in the detail preview footer.
    focused_id: Option<u64>,
    /// Multi-selected feedback IDs for batch AI fix or bulk status update (1, 2, N, or All).
    checked_ids: BTreeSet<u64>,
    loading: bool,
    error: Option<String>,
    toast: Option<String>,
    _task: Option<Task<()>>,
    focus: FocusHandle,
}

impl FeedbackPanel {
    /// Creates the Feedback Inbox panel from `config` and automatically loads if an environment is set.
    pub fn new(config: FeedbackConfig, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let active_env = if config
            .environments
            .iter()
            .any(|e| e.name.eq_ignore_ascii_case(&config.default_env))
        {
            config.default_env.clone()
        } else {
            config
                .environments
                .first()
                .map_or_else(|| "dev".into(), |e| e.name.clone())
        };
        let initial_url = config
            .environments
            .iter()
            .find(|e| e.name.eq_ignore_ascii_case(&active_env))
            .map(|e| e.base_url.clone())
            .unwrap_or_default();
        let config_open = config.environments.is_empty();

        let search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Filter by #id, note, area, file, user...")
        });
        let closing_note_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Closing note (what was fixed or why not)...")
        });
        let cfg_env_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("dev / test / prod / local");
            s.set_value(active_env.clone(), window, cx);
            s
        });
        let cfg_url_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx)
                .placeholder("https://apis-dev.ica.com/SurveyIntelligence");
            s.set_value(initial_url, window, cx);
            s
        });
        let cfg_endpoint_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("api/feedback");
            s.set_value(config.endpoint.clone(), window, cx);
            s
        });

        let mut panel = Self {
            config,
            active_env,
            status_filter: "open",
            kind_filter: "all",
            search_input,
            closing_note_input,
            config_open,
            cfg_env_input,
            cfg_url_input,
            cfg_endpoint_input,
            items: Vec::new(),
            counts: FeedbackCounts::default(),
            open_total: 0,
            available: true,
            focused_id: None,
            checked_ids: BTreeSet::new(),
            loading: false,
            error: None,
            toast: None,
            _task: None,
            focus: cx.focus_handle(),
        };
        if !panel.config.environments.is_empty() {
            panel.refresh(cx);
        }
        panel
    }

    /// Updates config when the user edits project settings externally.
    pub fn update_config(&mut self, config: FeedbackConfig, cx: &mut Context<Self>) {
        self.config = config;
        if !self
            .config
            .environments
            .iter()
            .any(|e| e.name.eq_ignore_ascii_case(&self.active_env))
            && let Some(first) = self.config.environments.first()
        {
            self.active_env = first.name.clone();
        }
        if !self.config.environments.is_empty() {
            self.config_open = false;
            self.refresh(cx);
        } else {
            cx.notify();
        }
    }

    fn current_env(&self) -> Option<&FeedbackEnvironment> {
        self.config
            .environments
            .iter()
            .find(|e| e.name.eq_ignore_ascii_case(&self.active_env))
            .or_else(|| self.config.environments.first())
    }

    /// Fetches the current feedback list from the active environment API.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(env) = self.current_env().cloned() else {
            self.config_open = true;
            self.error = Some("Configure a Feedback API URL first.".into());
            cx.notify();
            return;
        };
        let endpoint = self.config.endpoint.clone();
        let auth = self.config.auth;
        let status = self.status_filter.to_owned();
        let kind = (self.kind_filter != "all").then(|| self.kind_filter.to_owned());

        self.loading = true;
        self.error = None;
        self._task = Some(cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    fetch_feedback(&env.base_url, &endpoint, auth, &status, kind.as_deref(), 200)
                })
                .await;
            let _ = this.update(cx, |panel, cx| {
                panel.loading = false;
                match res {
                    Ok(resp) => {
                        panel.available = resp.available;
                        panel.open_total = resp.open;
                        panel.counts = resp.counts;
                        panel.items = resp.feedback;
                        panel.error = None;
                        // Prune checked IDs that are no longer in the loaded list.
                        panel
                            .checked_ids
                            .retain(|id| panel.items.iter().any(|i| i.feedback_id == *id));
                        if let Some(sel) = panel.focused_id
                            && !panel.items.iter().any(|i| i.feedback_id == sel)
                        {
                            panel.focused_id = panel.items.first().map(|i| i.feedback_id);
                        } else if panel.focused_id.is_none() {
                            panel.focused_id = panel.items.first().map(|i| i.feedback_id);
                        }
                    }
                    Err(e) => {
                        panel.error = Some(e);
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn save_inline_config(&mut self, cx: &mut Context<Self>) {
        let env_name = self.cfg_env_input.read(cx).value().trim().to_owned();
        let url = self
            .cfg_url_input
            .read(cx)
            .value()
            .trim()
            .trim_end_matches('/')
            .to_owned();
        let endpoint = self.cfg_endpoint_input.read(cx).value().trim().to_owned();
        if url.is_empty() {
            self.error = Some(
                "Enter the API Base URL (e.g. https://apis-dev.ica.com/SurveyIntelligence).".into(),
            );
            cx.notify();
            return;
        }
        let env_name = if env_name.is_empty() {
            "dev".into()
        } else {
            env_name
        };
        if !endpoint.is_empty() {
            self.config.endpoint = endpoint;
        }
        let env_kind = infer_env_kind(&env_name);
        if let Some(existing) = self
            .config
            .environments
            .iter_mut()
            .find(|e| e.name.eq_ignore_ascii_case(&env_name))
        {
            existing.base_url = url;
            existing.env = env_kind;
        } else {
            self.config.environments.push(FeedbackEnvironment {
                name: env_name.clone(),
                env: env_kind,
                base_url: url,
            });
        }
        self.config.default_env = env_name.clone();
        self.active_env = env_name;
        self.config_open = false;
        self.toast = Some("Feedback endpoint connected.".into());
        cx.emit(FeedbackPanelEvent::ConfigUpdated(self.config.clone()));
        self.refresh(cx);
    }

    fn apply_survey_preset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.config = FeedbackConfig {
            default_env: "dev".into(),
            endpoint: "api/feedback".into(),
            auth: FeedbackAuth::Negotiate,
            environments: vec![
                FeedbackEnvironment {
                    name: "dev".into(),
                    env: EnvKind::Dev,
                    base_url: "https://apis-dev.ica.com/SurveyIntelligence".into(),
                },
                FeedbackEnvironment {
                    name: "test".into(),
                    env: EnvKind::Test,
                    base_url: "https://apis-test.ica.com/SurveyIntelligence".into(),
                },
                FeedbackEnvironment {
                    name: "prod".into(),
                    env: EnvKind::Prod,
                    base_url: "https://apis.ica.com/SurveyIntelligence".into(),
                },
            ],
        };
        self.active_env = "dev".into();
        self.cfg_env_input
            .update(cx, |i, cx| i.set_value("dev", window, cx));
        self.cfg_url_input.update(cx, |i, cx| {
            i.set_value("https://apis-dev.ica.com/SurveyIntelligence", window, cx);
        });
        self.cfg_endpoint_input
            .update(cx, |i, cx| i.set_value("api/feedback", window, cx));
        self.config_open = false;
        self.toast = Some("Connected to Survey Intelligence Feedback (Dev / Test / Prod).".into());
        cx.emit(FeedbackPanelEvent::ConfigUpdated(self.config.clone()));
        self.refresh(cx);
    }

    /// Updates 1 or many feedback items' status in one batch (`done`, `wontDo`, `notFixed`, `open`).
    fn update_items_status(
        &mut self,
        feedback_ids: Vec<u64>,
        new_status: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if feedback_ids.is_empty() {
            return;
        }
        let Some(env) = self.current_env().cloned() else {
            return;
        };
        let endpoint = self.config.endpoint.clone();
        let auth = self.config.auth;
        let note = self.closing_note_input.read(cx).value().trim().to_owned();
        let note_opt = (!note.is_empty()).then_some(note);
        let count = feedback_ids.len();
        self.loading = true;
        self.error = None;
        self.toast = Some(if count == 1 {
            format!("Updating feedback #{} -> {new_status}...", feedback_ids[0])
        } else {
            format!("Updating {count} feedback items -> {new_status}...")
        });
        self.closing_note_input
            .update(cx, |i, cx| i.set_value("", window, cx));

        self._task = Some(cx.spawn(async move |this, cx| {
            let res: Result<usize, String> = cx
                .background_executor()
                .spawn(async move {
                    let mut updated = 0usize;
                    for id in feedback_ids {
                        update_feedback_status(
                            &env.base_url,
                            &endpoint,
                            auth,
                            id,
                            new_status,
                            note_opt.as_deref(),
                        )?;
                        updated += 1;
                    }
                    Ok(updated)
                })
                .await;
            let _ = this.update(cx, |panel, cx| {
                panel.loading = false;
                match res {
                    Ok(n) => {
                        panel.checked_ids.clear();
                        panel.toast = Some(if n == 1 {
                            format!("1 feedback item marked `{new_status}`.")
                        } else {
                            format!("{n} feedback items marked `{new_status}`.")
                        });
                        panel.refresh(cx);
                    }
                    Err(e) => {
                        panel.error = Some(e);
                        cx.notify();
                    }
                }
            });
        }));
        cx.notify();
    }

    fn toggle_checked(&mut self, id: u64, cx: &mut Context<Self>) {
        if !self.checked_ids.remove(&id) {
            self.checked_ids.insert(id);
        }
        self.focused_id = Some(id);
        cx.notify();
    }

    fn select_top_n(&mut self, visible_ids: &[u64], n: usize, cx: &mut Context<Self>) {
        self.checked_ids.clear();
        for &id in visible_ids.iter().take(n) {
            self.checked_ids.insert(id);
        }
        if let Some(&first) = visible_ids.first() {
            self.focused_id = Some(first);
        }
        cx.notify();
    }

    fn filtered_items(&self, cx: &App) -> Vec<FeedbackItem> {
        let needle = self.search_input.read(cx).value().trim().to_lowercase();
        self.items
            .iter()
            .filter(|item| {
                if needle.is_empty() {
                    return true;
                }
                let hay = format!(
                    "#{} {} {} {} {} {} {}",
                    item.feedback_id,
                    item.kind,
                    item.location_label(),
                    item.note,
                    item.pointed.as_deref().unwrap_or(""),
                    item.document_name.as_deref().unwrap_or(""),
                    item.given_by,
                )
                .to_lowercase();
                hay.contains(&needle)
            })
            .cloned()
            .collect()
    }
}

fn infer_env_kind(name: &str) -> EnvKind {
    match name.to_lowercase().as_str() {
        "dev" | "development" => EnvKind::Dev,
        "test" | "qa" => EnvKind::Test,
        "staging" | "stage" | "uat" => EnvKind::Staging,
        "prod" | "production" => EnvKind::Prod,
        _ => EnvKind::Local,
    }
}

fn env_stripe_color(env: EnvKind) -> u32 {
    match env {
        EnvKind::Dev => ACCENT_GREEN,
        EnvKind::Test => ACCENT_AMBER,
        EnvKind::Staging | EnvKind::Local => ACCENT_BLUE,
        EnvKind::Prod => ACCENT_RED,
    }
}

fn kind_stripe_color(kind: &str, status: &str) -> u32 {
    if status.eq_ignore_ascii_case("notFixed") {
        return ACCENT_RED;
    }
    if status.eq_ignore_ascii_case("done") {
        return ACCENT_GREEN;
    }
    match kind.to_lowercase().as_str() {
        "broken" => ACCENT_RED,
        "unclear" | "looks" => ACCENT_AMBER,
        "easier" | "missing" => ACCENT_BLUE,
        _ => TEXT_MUTED,
    }
}

fn short_user(given_by: &str) -> &str {
    given_by.rsplit('\\').next().unwrap_or(given_by)
}

fn short_date(iso: &str) -> &str {
    iso.get(..10).unwrap_or(iso)
}

impl EventEmitter<FeedbackPanelEvent> for FeedbackPanel {}
impl EventEmitter<PanelEvent> for FeedbackPanel {}

impl BasePanel for FeedbackPanel {
    fn panel_name(&self) -> &'static str {
        "Feedback"
    }

    fn closable(&self, _: &App) -> bool {
        false
    }
}

impl Panel for FeedbackPanel {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        if self.open_total > 0 {
            format!("Feedback ({})", self.open_total)
        } else {
            "Feedback".into()
        }
    }
}

impl Focusable for FeedbackPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for FeedbackPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let filtered = self.filtered_items(cx);
        let visible_ids: Vec<u64> = filtered.iter().map(|i| i.feedback_id).collect();
        let checked_items: Vec<FeedbackItem> = filtered
            .iter()
            .filter(|i| self.checked_ids.contains(&i.feedback_id))
            .cloned()
            .collect();
        let checked_count = checked_items.len();
        let visible_count = filtered.len();
        let all_checked = visible_count > 0 && checked_count == visible_count;

        let focused_item = self
            .focused_id
            .and_then(|id| self.items.iter().find(|i| i.feedback_id == id))
            .cloned();

        let mut root = div()
            .id("feedback-panel")
            .test_support()
            .track_focus(&self.focus)
            .size_full()
            .bg(rgb(BG_CHROME))
            .text_color(rgb(TEXT_PRIMARY))
            .flex()
            .flex_col()
            .text_xs();

        // Top flat header: Title + Open Count + Env switcher + Refresh + Setup
        let mut env_bar = div().flex().items_center().flex_wrap().gap(px(4.));
        for env in &self.config.environments {
            let name = env.name.clone();
            let active = name.eq_ignore_ascii_case(&self.active_env);
            let label = if active {
                format!("[{}]", name.to_uppercase())
            } else {
                name.to_uppercase()
            };
            let stripe = env_stripe_color(env.env);
            env_bar = env_bar.child(env_action_button(
                format!("fb-env:{name}"),
                label,
                stripe,
                cx.listener(move |this, _, _, cx| {
                    this.active_env = name.clone();
                    this.checked_ids.clear();
                    this.toast = None;
                    this.refresh(cx);
                }),
            ));
        }

        root = root.child(
            div()
                .px(px(10.))
                .py(px(7.))
                .border_b_1()
                .border_color(rgb(BORDER_SUBTLE))
                .flex()
                .flex_col()
                .gap(px(6.))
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
                                .child(
                                    div()
                                        .font_bold()
                                        .text_color(rgb(TEXT_BRIGHT))
                                        .child("Feedback Inbox"),
                                )
                                .child(badge(
                                    format!("{} open", self.open_total),
                                    if self.open_total > 0 {
                                        0x38_1E_1E
                                    } else {
                                        BG_CONTROL
                                    },
                                    if self.open_total > 0 {
                                        ACCENT_RED
                                    } else {
                                        TEXT_MUTED
                                    },
                                )),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .child(ghost_button(
                                    "fb-refresh",
                                    if self.loading { "..." } else { "Refresh" },
                                    cx.listener(|this, _, _, cx| this.refresh(cx)),
                                ))
                                .child(ghost_button(
                                    "fb-config-toggle",
                                    if self.config_open { "Hide Setup" } else { "Setup" },
                                    cx.listener(|this, _, _, cx| {
                                        this.config_open = !this.config_open;
                                        cx.notify();
                                    }),
                                )),
                        ),
                )
                .child(env_bar),
        );

        // Inline setup/configuration drawer
        if self.config_open {
            let auth = self.config.auth;
            root = root.child(
                div()
                    .px(px(10.))
                    .py(px(8.))
                    .bg(rgb(BG_EDITOR))
                    .border_b_1()
                    .border_color(rgb(BORDER_SUBTLE))
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .font_semibold()
                                    .text_color(rgb(TEXT_BRIGHT))
                                    .child("Connect Feedback API"),
                            )
                            .child(ghost_button(
                                "fb-preset-survey",
                                "Use Survey Intelligence (Dev/Test/Prod)",
                                cx.listener(|this, _, window, cx| {
                                    this.apply_survey_preset(window, cx);
                                }),
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(div().w(px(76.)).child(Input::new(&self.cfg_env_input)))
                            .child(div().flex_1().child(Input::new(&self.cfg_url_input))),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(div().w(px(130.)).child(Input::new(&self.cfg_endpoint_input)))
                            .child(button(
                                "fb-auth-toggle",
                                match auth {
                                    FeedbackAuth::Negotiate => "Auth: Windows Negotiate",
                                    FeedbackAuth::None => "Auth: None",
                                },
                                cx.listener(|this, _, _, cx| {
                                    this.config.auth = match this.config.auth {
                                        FeedbackAuth::Negotiate => FeedbackAuth::None,
                                        FeedbackAuth::None => FeedbackAuth::Negotiate,
                                    };
                                    cx.notify();
                                }),
                            ))
                            .child(primary_button(
                                "fb-save-connect",
                                "Save & Connect",
                                cx.listener(|this, _, _, cx| this.save_inline_config(cx)),
                            )),
                    ),
            );
        }

        // Banners
        if let Some(err) = &self.error {
            root = root.child(
                accent_strip(ACCENT_RED, BG_ERROR_TINT)
                    .text_color(rgb(0xF7_A8_A8))
                    .child(SharedString::from(err.clone())),
            );
        } else if !self.available {
            root = root.child(
                accent_strip(ACCENT_AMBER, BG_WARN_TINT)
                    .child("Feedback table is not set up on this environment yet (migration not applied)."),
            );
        } else if let Some(toast) = &self.toast {
            root = root.child(
                accent_strip(ACCENT_BLUE, BG_INFO_TINT)
                    .child(SharedString::from(toast.clone())),
            );
        }

        // Status + Kind filters + Search bar
        let status_tabs: [(&str, String); 5] = [
            (
                "open",
                format!("Open ({})", self.counts.open + self.counts.not_fixed),
            ),
            ("notFixed", format!("Not Fixed ({})", self.counts.not_fixed)),
            ("done", format!("Done ({})", self.counts.done)),
            ("wontDo", format!("Won't Do ({})", self.counts.wont_do)),
            ("all", "All".into()),
        ];
        let mut status_row = div().flex().items_center().flex_wrap().gap(px(3.));
        for (key, label) in status_tabs {
            let active = self.status_filter == key;
            let mut pill = div()
                .id(SharedString::from(format!("fb-status:{key}")))
                .test_support()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.status_filter = key;
                    this.checked_ids.clear();
                    this.refresh(cx);
                }))
                .px(px(6.))
                .py(px(2.))
                .rounded(px(3.))
                .cursor_pointer()
                .child(SharedString::from(label));
            if active {
                pill = pill.bg(rgb(BG_SELECTION)).text_color(rgb(TEXT_BRIGHT));
            } else {
                pill = pill
                    .text_color(rgb(TEXT_MUTED))
                    .hover(|s| s.bg(rgb(BG_CONTROL)).text_color(rgb(TEXT_BRIGHT)));
            }
            status_row = status_row.child(pill);
        }

        let kinds = ["all", "broken", "easier", "unclear", "missing", "looks", "other"];
        let mut kind_row = div().flex().items_center().flex_wrap().gap(px(3.));
        for k in kinds {
            let active = self.kind_filter == k;
            let mut pill = div()
                .id(SharedString::from(format!("fb-kind:{k}")))
                .test_support()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.kind_filter = k;
                    this.checked_ids.clear();
                    this.refresh(cx);
                }))
                .px(px(5.))
                .py(px(1.))
                .rounded(px(3.))
                .cursor_pointer()
                .child(SharedString::from(k));
            if active {
                pill = pill.bg(rgb(BG_CONTROL)).text_color(rgb(TEXT_BRIGHT));
            } else {
                pill = pill
                    .text_color(rgb(TEXT_SUBTLE))
                    .hover(|s| s.bg(rgb(BG_CONTROL)).text_color(rgb(TEXT_PRIMARY)));
            }
            kind_row = kind_row.child(pill);
        }

        root = root.child(
            div()
                .px(px(10.))
                .py(px(6.))
                .border_b_1()
                .border_color(rgb(BORDER_SUBTLE))
                .flex()
                .flex_col()
                .gap(px(5.))
                .child(status_row)
                .child(kind_row)
                .child(Input::new(&self.search_input)),
        );

        // Batch Selection & One-Click Fix Toolbar (fix 1, 2, N, or All!)
        if visible_count > 0 {
            let ids_all = visible_ids.clone();
            let ids_2 = visible_ids.clone();
            let ids_3 = visible_ids.clone();
            let ids_5 = visible_ids.clone();

            let batch_targets: Vec<FeedbackItem> = if checked_count > 0 {
                checked_items.clone()
            } else {
                filtered.clone()
            };
            let batch_env_run = self.active_env.clone();
            let batch_env_stage = self.active_env.clone();
            let batch_for_run = batch_targets.clone();
            let batch_for_stage = batch_targets.clone();

            let fix_label = if checked_count == 0 {
                format!("Fix All ({visible_count}) with AI")
            } else if checked_count == 1 {
                format!("Fix #{} with AI", checked_items[0].feedback_id)
            } else if all_checked {
                format!("Fix All ({checked_count}) with AI")
            } else {
                format!("Fix {checked_count} Selected with AI")
            };
            let stage_label = if checked_count == 0 {
                format!("Stage All ({visible_count})")
            } else {
                format!("Stage {checked_count}")
            };

            let mut pick_row = div()
                .flex()
                .items_center()
                .flex_wrap()
                .gap(px(3.))
                .child(ghost_button(
                    "fb-sel-all",
                    if all_checked {
                        "None".to_owned()
                    } else {
                        format!("All ({visible_count})")
                    },
                    cx.listener(move |this, _, _, cx| {
                        if all_checked {
                            this.checked_ids.clear();
                        } else {
                            for &id in &ids_all {
                                this.checked_ids.insert(id);
                            }
                        }
                        cx.notify();
                    }),
                ));
            if visible_count >= 2 {
                pick_row = pick_row.child(ghost_button(
                    "fb-sel-top2",
                    "Top 2",
                    cx.listener(move |this, _, _, cx| this.select_top_n(&ids_2, 2, cx)),
                ));
            }
            if visible_count >= 3 {
                pick_row = pick_row.child(ghost_button(
                    "fb-sel-top3",
                    "Top 3",
                    cx.listener(move |this, _, _, cx| this.select_top_n(&ids_3, 3, cx)),
                ));
            }
            if visible_count >= 5 {
                pick_row = pick_row.child(ghost_button(
                    "fb-sel-top5",
                    "Top 5",
                    cx.listener(move |this, _, _, cx| this.select_top_n(&ids_5, 5, cx)),
                ));
            }
            if checked_count > 0 && !all_checked {
                pick_row = pick_row.child(ghost_button(
                    "fb-sel-clear",
                    "Clear",
                    cx.listener(|this, _, _, cx| {
                        this.checked_ids.clear();
                        cx.notify();
                    }),
                ));
            }

            root = root.child(
                div()
                    .px(px(10.))
                    .py(px(6.))
                    .bg(rgb(BG_EDITOR))
                    .border_b_1()
                    .border_color(rgb(BORDER_SUBTLE))
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .child(pick_row)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap(px(5.))
                            .child(primary_button(
                                "fb-batch-fix",
                                fix_label,
                                cx.listener(move |_, _, _, cx| {
                                    if !batch_for_run.is_empty() {
                                        cx.emit(FeedbackPanelEvent::FixBatchWithAi {
                                            env_name: batch_env_run.clone(),
                                            items: batch_for_run.clone(),
                                            auto_start: true,
                                        });
                                    }
                                }),
                            ))
                            .child(env_action_button(
                                "fb-batch-stage",
                                stage_label,
                                ACCENT_AI,
                                cx.listener(move |_, _, _, cx| {
                                    if !batch_for_stage.is_empty() {
                                        cx.emit(FeedbackPanelEvent::FixBatchWithAi {
                                            env_name: batch_env_stage.clone(),
                                            items: batch_for_stage.clone(),
                                            auto_start: false,
                                        });
                                    }
                                }),
                            )),
                    ),
            );
        }

        // Scrollable feedback list (flat rows with checkbox + subtle 3px left kind/status stripe)
        let mut list = div()
            .id("feedback-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col();

        if filtered.is_empty() && !self.loading {
            list = list.child(
                div()
                    .p(px(12.))
                    .text_color(rgb(TEXT_MUTED))
                    .child(if self.config.environments.is_empty() {
                        "Click 'Use Survey Intelligence' or enter your app's Feedback API URL above."
                    } else {
                        "No feedback items match the current filter."
                    }),
            );
        }

        for item in &filtered {
            let id = item.feedback_id;
            let is_focused = self.focused_id == Some(id);
            let is_checked = self.checked_ids.contains(&id);
            let stripe = kind_stripe_color(&item.kind, &item.status);
            let loc = item.location_label();
            let env_for_fix = self.active_env.clone();
            let item_for_fix = item.clone();

            let mut row = div()
                .id(SharedString::from(format!("fb-item:{id}")))
                .test_support()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.focused_id = Some(id);
                    cx.notify();
                }))
                .pl(px(8.))
                .pr(px(10.))
                .py(px(7.))
                .border_b_1()
                .border_l(px(3.))
                .border_color(rgb(BORDER_SUBTLE))
                .cursor_pointer()
                .flex()
                .items_start()
                .gap(px(8.));

            row = if is_checked {
                row.bg(rgb(0x23_31_4A)).border_color(rgb(ACCENT_BLUE))
            } else if is_focused {
                row.bg(rgb(BG_SELECTION)).border_color(rgb(stripe))
            } else {
                row.hover(|s| s.bg(rgb(BG_HOVER)))
            };

            let checkbox = div()
                .id(SharedString::from(format!("fb-check:{id}")))
                .test_support()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.toggle_checked(id, cx);
                    cx.stop_propagation();
                }))
                .mt(px(1.))
                .w(px(16.))
                .h(px(16.))
                .rounded(px(3.))
                .border_1()
                .border_color(rgb(if is_checked { ACCENT_BLUE } else { BORDER_CONTROL }))
                .bg(rgb(if is_checked { ACCENT_BLUE } else { BG_EDITOR }))
                .text_color(rgb(0xFF_FF_FF))
                .flex()
                .items_center()
                .justify_center()
                .font_bold()
                .cursor_pointer()
                .child(if is_checked { "✓" } else { "" });

            let status_tag = if item.status.eq_ignore_ascii_case("notFixed") {
                Some(badge("NOT FIXED", 0x4A_1F_1F, ACCENT_RED))
            } else if !item.status.eq_ignore_ascii_case("open") {
                Some(badge(item.status.clone(), BG_CONTROL, TEXT_MUTED))
            } else {
                None
            };

            let mut body = div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .flex_wrap()
                                .gap(px(5.))
                                .child(
                                    div()
                                        .font_bold()
                                        .text_color(rgb(TEXT_BRIGHT))
                                        .child(SharedString::from(format!("#{id}"))),
                                )
                                .child(badge(item.kind.clone(), BG_CONTROL, stripe))
                                .children(status_tag)
                                .child(
                                    div()
                                        .text_color(rgb(TEXT_MUTED))
                                        .child(SharedString::from(loc)),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .child(
                                    div()
                                        .text_color(rgb(TEXT_SUBTLE))
                                        .child(SharedString::from(format!(
                                            "{} · {}",
                                            short_user(&item.given_by),
                                            short_date(&item.given_on)
                                        ))),
                                )
                                .child(ghost_button(
                                    format!("fb-quick-fix:{id}"),
                                    "Fix",
                                    cx.listener(move |_, _, _, cx| {
                                        cx.emit(FeedbackPanelEvent::FixBatchWithAi {
                                            env_name: env_for_fix.clone(),
                                            items: vec![item_for_fix.clone()],
                                            auto_start: true,
                                        });
                                        cx.stop_propagation();
                                    }),
                                )),
                        ),
                )
                .child(
                    div()
                        .text_color(rgb(TEXT_BRIGHT))
                        .child(SharedString::from(item.note.clone())),
                );

            if let Some(doc) = &item.document_name {
                let place = item
                    .file_place
                    .as_deref()
                    .map_or_else(String::new, |p| format!(" @ {p}"));
                body = body.child(
                    div()
                        .text_color(rgb(TEXT_SUBTLE))
                        .child(SharedString::from(format!("{doc}{place}"))),
                );
            }

            row = row.child(checkbox).child(body);
            list = list.child(row);
        }

        root = root.child(list);

        // Bottom footer: Bulk Close when 2+ items checked, OR single-item detail & triage footer
        if checked_count >= 2 {
            let bulk_ids_done: Vec<u64> = checked_items.iter().map(|i| i.feedback_id).collect();
            let bulk_ids_wontdo = bulk_ids_done.clone();
            let bulk_ids_reopen = bulk_ids_done.clone();
            let id_preview: String = checked_items
                .iter()
                .take(6)
                .map(|i| format!("#{}", i.feedback_id))
                .collect::<Vec<_>>()
                .join(", ");
            let extra = if checked_count > 6 {
                format!(" +{} more", checked_count - 6)
            } else {
                String::new()
            };

            root = root.child(
                div()
                    .px(px(10.))
                    .py(px(8.))
                    .bg(rgb(BG_EDITOR))
                    .border_t_1()
                    .border_color(rgb(BORDER_SUBTLE))
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .font_semibold()
                            .text_color(rgb(TEXT_BRIGHT))
                            .child(SharedString::from(format!(
                                "{checked_count} selected ({id_preview}{extra}) — Bulk Update Status"
                            ))),
                    )
                    .child(Input::new(&self.closing_note_input))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap(px(4.))
                            .child(env_action_button(
                                "fb-bulk-done",
                                format!("Mark {checked_count} Done"),
                                ACCENT_GREEN,
                                cx.listener(move |this, _, window, cx| {
                                    this.update_items_status(
                                        bulk_ids_done.clone(),
                                        "done",
                                        window,
                                        cx,
                                    );
                                }),
                            ))
                            .child(button(
                                "fb-bulk-wontdo",
                                format!("Mark {checked_count} Won't Do"),
                                cx.listener(move |this, _, window, cx| {
                                    this.update_items_status(
                                        bulk_ids_wontdo.clone(),
                                        "wontDo",
                                        window,
                                        cx,
                                    );
                                }),
                            ))
                            .child(ghost_button(
                                "fb-bulk-reopen",
                                "Reopen",
                                cx.listener(move |this, _, window, cx| {
                                    this.update_items_status(
                                        bulk_ids_reopen.clone(),
                                        "open",
                                        window,
                                        cx,
                                    );
                                }),
                            )),
                    ),
            );
        } else if let Some(sel) = focused_item {
            let sel_id = sel.feedback_id;
            let env_fix = self.active_env.clone();
            let env_stage = self.active_env.clone();
            let item_fix = sel.clone();
            let item_stage = sel.clone();
            let is_open = sel.status.eq_ignore_ascii_case("open")
                || sel.status.eq_ignore_ascii_case("notFixed");

            let mut detail = div()
                .px(px(10.))
                .py(px(8.))
                .bg(rgb(BG_EDITOR))
                .border_t_1()
                .border_color(rgb(BORDER_SUBTLE))
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .font_semibold()
                                .text_color(rgb(TEXT_BRIGHT))
                                .child(SharedString::from(format!(
                                    "Feedback #{sel_id} • {} ({})",
                                    sel.location_label(),
                                    self.active_env
                                ))),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .child(env_action_button(
                                    "fb-attach-ai",
                                    "Stage in AI",
                                    ACCENT_AI,
                                    cx.listener(move |_, _, _, cx| {
                                        cx.emit(FeedbackPanelEvent::FixBatchWithAi {
                                            env_name: env_stage.clone(),
                                            items: vec![item_stage.clone()],
                                            auto_start: false,
                                        });
                                    }),
                                ))
                                .child(primary_button(
                                    "fb-fix-ai",
                                    "Fix with AI",
                                    cx.listener(move |_, _, _, cx| {
                                        cx.emit(FeedbackPanelEvent::FixBatchWithAi {
                                            env_name: env_fix.clone(),
                                            items: vec![item_fix.clone()],
                                            auto_start: true,
                                        });
                                    }),
                                )),
                        ),
                );

            if let Some(pointed) = &sel.pointed
                && !pointed.trim().is_empty()
            {
                let clipped: String = pointed.chars().take(240).collect();
                detail = detail.child(
                    div()
                        .pl(px(8.))
                        .border_l(px(2.))
                        .border_color(rgb(BORDER_SUBTLE))
                        .text_color(rgb(TEXT_MUTED))
                        .child(SharedString::from(format!("\"{clipped}\""))),
                );
            }
            if let Some(q) = &sel.question
                && !q.trim().is_empty()
            {
                detail = detail.child(
                    div()
                        .text_color(rgb(TEXT_MUTED))
                        .child(SharedString::from(format!("Question: {q}"))),
                );
            }
            if let Some(cn) = &sel.closing_note
                && !cn.trim().is_empty()
            {
                detail = detail.child(
                    div()
                        .text_color(rgb(ACCENT_AMBER))
                        .child(SharedString::from(format!(
                            "Previous note ({}): {cn}",
                            sel.closed_by.as_deref().unwrap_or("admin")
                        ))),
                );
            }

            let mut status_actions = div().flex().items_center().flex_wrap().gap(px(4.));
            if is_open {
                status_actions = status_actions
                    .child(env_action_button(
                        "fb-mark-done",
                        "Mark Done",
                        ACCENT_GREEN,
                        cx.listener(move |this, _, window, cx| {
                            this.update_items_status(vec![sel_id], "done", window, cx);
                        }),
                    ))
                    .child(button(
                        "fb-mark-wontdo",
                        "Won't Do",
                        cx.listener(move |this, _, window, cx| {
                            this.update_items_status(vec![sel_id], "wontDo", window, cx);
                        }),
                    ));
            } else {
                status_actions = status_actions
                    .child(env_action_button(
                        "fb-mark-notfixed",
                        "Not Fixed",
                        ACCENT_RED,
                        cx.listener(move |this, _, window, cx| {
                            this.update_items_status(vec![sel_id], "notFixed", window, cx);
                        }),
                    ))
                    .child(button(
                        "fb-reopen",
                        "Reopen",
                        cx.listener(move |this, _, window, cx| {
                            this.update_items_status(vec![sel_id], "open", window, cx);
                        }),
                    ));
            }

            detail = detail
                .child(Input::new(&self.closing_note_input))
                .child(status_actions);
            root = root.child(detail);
        }

        root
    }
}
