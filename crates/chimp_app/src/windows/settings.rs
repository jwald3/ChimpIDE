//! Settings tab (FR-010c, FR-014, FR-016, FR-028, FR-029):
//! - AI Settings: Claude API key (Windows Credential Manager), model, mode, budgets, exclusions,
//!   clear session history.
//! - Azure DevOps Settings: Organization/Project/Repository link, Entra ID browser sign-in or PAT
//!   (Windows Credential Manager), sign out.

use chimp_ado::auth::{EntraConfig, sign_in_entra_interactive};
use chimp_ai::claude::api_key_ref;
use chimp_ai::claude_code::find_claude_cli;
use chimp_core::config::{AiMode, AiProvider};
use chimp_core::project::{AdoProjectRef, Project};
use chimp_core::secrets::{SecretStore, SecretString};
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent};
use gpui_kit::base::StyledExt;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Task,
    Window, div, px, rgb,
};

use super::{button, card, primary_button};
use crate::ado_state::SharedAdo;
use crate::runtime::runtime;
use crate::theme::{BG_EDITOR, TEXT_BRIGHT, TEXT_PRIMARY};

/// Events emitted by [`SettingsPanel`].
pub enum SettingsEvent {
    /// Updated project AI/ADO config in memory.
    ProjectUpdated(Project),
    /// Request clearing the active AI session's history JSONL.
    ClearAiHistory,
    /// Azure DevOps connection changed (refresh My Work & PRs).
    AdoChanged,
}

/// Center Settings tab for AI and Azure DevOps configuration.
pub struct SettingsPanel {
    project: Project,
    ado: SharedAdo,
    claude_key_input: Entity<InputState>,
    model_input: Entity<InputState>,
    max_steps_input: Entity<InputState>,
    max_minutes_input: Entity<InputState>,
    max_tokens_input: Entity<InputState>,
    ado_org_input: Entity<InputState>,
    ado_project_input: Entity<InputState>,
    ado_repo_input: Entity<InputState>,
    ado_pat_input: Entity<InputState>,
    claude_cli_note: String,
    status: Option<String>,
    _task: Option<Task<()>>,
    focus: FocusHandle,
}

impl SettingsPanel {
    /// Opens the Settings tab initialized from `project` and `ado`.
    pub fn new(
        project: Project,
        ado: SharedAdo,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let claude_key_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("sk-ant-... (stored in Windows Credential Manager)"));
        let model_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("claude-opus-5-5");
            s.set_value(project.config.ai.model.clone(), window, cx);
            s
        });
        let max_steps_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx);
            s.set_value(project.config.ai.budget.max_steps.to_string(), window, cx);
            s
        });
        let max_minutes_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx);
            s.set_value(project.config.ai.budget.max_minutes.to_string(), window, cx);
            s
        });
        let max_tokens_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx);
            s.set_value(project.config.ai.budget.max_tokens.to_string(), window, cx);
            s
        });

        let link = ado.link().or_else(|| project.ado_link.clone());
        let ado_org_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("organization");
            if let Some(l) = &link {
                s.set_value(l.organization.clone(), window, cx);
            }
            s
        });
        let ado_project_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("project");
            if let Some(l) = &link {
                s.set_value(l.project.clone(), window, cx);
            }
            s
        });
        let ado_repo_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("repository");
            if let Some(l) = &link {
                s.set_value(l.repository.clone(), window, cx);
            }
            s
        });
        let ado_pat_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Personal Access Token (stored in Windows Credential Manager)")
        });

        let claude_cli_note = find_claude_cli().map_or_else(
            || "Claude Code CLI not found on PATH".to_owned(),
            |p| format!("Detected CLI: {}", p.display()),
        );

        Self {
            project,
            ado,
            claude_key_input,
            model_input,
            max_steps_input,
            max_minutes_input,
            max_tokens_input,
            ado_org_input,
            ado_project_input,
            ado_repo_input,
            ado_pat_input,
            claude_cli_note,
            status: None,
            _task: None,
            focus: cx.focus_handle(),
        }
    }

    fn save_claude_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let key = self.claude_key_input.read(cx).value().trim().to_owned();
        if key.is_empty() {
            self.status = Some("Enter a Claude API key first.".into());
            cx.notify();
            return;
        }
        match SecretStore::default().set(&api_key_ref(), &SecretString::new(key)) {
            Ok(()) => {
                self.claude_key_input
                    .update(cx, |i, cx| i.set_value("", window, cx));
                self.status = Some("Claude API key saved in Windows Credential Manager.".into());
            }
            Err(e) => self.status = Some(format!("Credential store error: {e}")),
        }
        cx.notify();
    }

    fn save_ai_settings(&mut self, cx: &mut Context<Self>) {
        let model = self.model_input.read(cx).value().trim().to_owned();
        if !model.is_empty() {
            self.project.config.ai.model = model;
        }
        if let Ok(steps) = self.max_steps_input.read(cx).value().trim().parse::<u64>()
            && steps > 0
        {
            self.project.config.ai.budget.max_steps = steps;
        }
        if let Ok(mins) = self.max_minutes_input.read(cx).value().trim().parse::<u64>()
            && mins > 0
        {
            self.project.config.ai.budget.max_minutes = mins;
        }
        if let Ok(toks) = self.max_tokens_input.read(cx).value().trim().parse::<u64>()
            && toks >= 20_000
        {
            self.project.config.ai.budget.max_tokens = toks;
        }
        self.status = Some("AI settings applied.".into());
        cx.emit(SettingsEvent::ProjectUpdated(self.project.clone()));
        cx.notify();
    }

    fn set_mode(&mut self, mode: AiMode, cx: &mut Context<Self>) {
        self.project.config.ai.mode = mode;
        self.status = Some(format!("AI mode set to {mode:?}."));
        cx.emit(SettingsEvent::ProjectUpdated(self.project.clone()));
        cx.notify();
    }

    fn set_provider(&mut self, provider: AiProvider, cx: &mut Context<Self>) {
        self.project.config.ai.provider = provider;
        self.status = Some(match provider {
            AiProvider::ClaudeCode => {
                "AI backend set to local Claude Code CLI (uses your Claude subscription, MCP servers, and skills).".into()
            }
            AiProvider::AnthropicApi => {
                "AI backend set to direct Anthropic Messages API.".into()
            }
        });
        cx.emit(SettingsEvent::ProjectUpdated(self.project.clone()));
        cx.notify();
    }

    fn connect_ado_pat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let org = self.ado_org_input.read(cx).value().trim().to_owned();
        let proj = self.ado_project_input.read(cx).value().trim().to_owned();
        let repo = self.ado_repo_input.read(cx).value().trim().to_owned();
        let pat = self.ado_pat_input.read(cx).value().trim().to_owned();
        if org.is_empty() || pat.is_empty() {
            self.status = Some("Organization and PAT are required.".into());
            cx.notify();
            return;
        }
        if !proj.is_empty() && !repo.is_empty() {
            self.ado.set_link(AdoProjectRef {
                organization: org.clone(),
                project: proj,
                repository: repo,
            });
        }
        match self.ado.connect_pat(org.clone(), pat) {
            Ok(()) => {
                self.ado_pat_input
                    .update(cx, |i, cx| i.set_value("", window, cx));
                self.status = Some(format!(
                    "Connected to Azure DevOps org `{org}` (PAT stored in Windows Credential Manager)."
                ));
                cx.emit(SettingsEvent::AdoChanged);
            }
            Err(e) => self.status = Some(e),
        }
        cx.notify();
    }

    fn sign_in_entra(&mut self, cx: &mut Context<Self>) {
        let org = self.ado_org_input.read(cx).value().trim().to_owned();
        let proj = self.ado_project_input.read(cx).value().trim().to_owned();
        let repo = self.ado_repo_input.read(cx).value().trim().to_owned();
        if org.is_empty() {
            self.status = Some("Enter your Azure DevOps organization first.".into());
            cx.notify();
            return;
        }
        if !proj.is_empty() && !repo.is_empty() {
            self.ado.set_link(AdoProjectRef {
                organization: org.clone(),
                project: proj,
                repository: repo,
            });
        }
        let ado = self.ado.clone();
        self.status = Some("Opening system browser for Entra ID sign-in...".into());
        self._task = Some(cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    runtime().block_on(sign_in_entra_interactive(&EntraConfig::default()))
                })
                .await;
            let _ = this.update(cx, |panel, cx| {
                match res {
                    Ok(auth) => match ado.connect_with_auth(org.clone(), auth) {
                        Ok(()) => {
                            panel.status = Some(format!("Signed in to `{org}` via Entra ID."));
                            cx.emit(SettingsEvent::AdoChanged);
                        }
                        Err(e) => panel.status = Some(e),
                    },
                    Err(e) => panel.status = Some(e.to_string()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl EventEmitter<SettingsEvent> for SettingsPanel {}
impl EventEmitter<PanelEvent> for SettingsPanel {}

impl BasePanel for SettingsPanel {
    fn panel_name(&self) -> &'static str {
        "Settings"
    }

    fn closable(&self, _: &App) -> bool {
        true
    }
}

impl Panel for SettingsPanel {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        "Settings"
    }
}

impl Focusable for SettingsPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for SettingsPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mode = self.project.config.ai.mode;
        let provider = self.project.config.ai.provider;
        let claude_cli_note = self.claude_cli_note.clone();
        let exclusions = {
            let mut all: Vec<&str> = chimp_core::config::BUILTIN_EXCLUSIONS.to_vec();
            for ex in self.project.config.ai.exclusions() {
                all.push(ex.as_str());
            }
            all.join(", ")
        };
        let ado_conn = self.ado.connection();

        let mut root = div()
            .id("settings-panel")
            .track_focus(&self.focus)
            .size_full()
            .bg(rgb(BG_EDITOR))
            .text_color(rgb(TEXT_PRIMARY))
            .flex()
            .flex_col()
            .gap(px(12.))
            .p(px(16.))
            .text_xs()
            .overflow_y_scroll();

        if let Some(status) = &self.status {
            root = root.child(card().text_color(rgb(TEXT_BRIGHT)).child(SharedString::from(status.clone())));
        }

        // Section 1: AI Settings
        let ai_sec = card()
            .child(div().font_bold().text_sm().text_color(rgb(TEXT_BRIGHT)).child("AI Assistant Settings"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap_2()
                    .child("Backend:")
                    .child(button(
                        "provider-claude-code",
                        if provider == AiProvider::ClaudeCode {
                            "[*] Claude Code (CLI)"
                        } else {
                            "[ ] Claude Code (CLI)"
                        },
                        cx.listener(|this, _, _, cx| this.set_provider(AiProvider::ClaudeCode, cx)),
                    ))
                    .child(button(
                        "provider-anthropic-api",
                        if provider == AiProvider::AnthropicApi {
                            "[*] Anthropic API Key"
                        } else {
                            "[ ] Anthropic API Key"
                        },
                        cx.listener(|this, _, _, cx| this.set_provider(AiProvider::AnthropicApi, cx)),
                    ))
                    .child(div().text_color(rgb(0x86_8A_91)).child(SharedString::from(claude_cli_note))),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child("Claude API Key:")
                    .child(div().flex_1().child(Input::new(&self.claude_key_input)))
                    .child(primary_button(
                        "settings-save-key",
                        "Save API Key",
                        cx.listener(|this, _, window, cx| this.save_claude_key(window, cx)),
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child("Model:")
                    .child(div().w(px(220.)).child(Input::new(&self.model_input)))
                    .child("Steps:")
                    .child(div().w(px(64.)).child(Input::new(&self.max_steps_input)))
                    .child("Min:")
                    .child(div().w(px(56.)).child(Input::new(&self.max_minutes_input)))
                    .child("Tokens:")
                    .child(div().w(px(90.)).child(Input::new(&self.max_tokens_input)))
                    .child(button(
                        "settings-save-ai",
                        "Apply",
                        cx.listener(|this, _, _, cx| this.save_ai_settings(cx)),
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child("Operating Mode:")
                    .child(button(
                        "mode-auto",
                        if mode == AiMode::Autonomous {
                            "[*] Autonomous"
                        } else {
                            "[ ] Autonomous"
                        },
                        cx.listener(|this, _, _, cx| this.set_mode(AiMode::Autonomous, cx)),
                    ))
                    .child(button(
                        "mode-cmd",
                        if mode == AiMode::ApproveCommands {
                            "[*] Approve Commands"
                        } else {
                            "[ ] Approve Commands"
                        },
                        cx.listener(|this, _, _, cx| this.set_mode(AiMode::ApproveCommands, cx)),
                    ))
                    .child(button(
                        "mode-all",
                        if mode == AiMode::ApproveEverything {
                            "[*] Approve Everything"
                        } else {
                            "[ ] Approve Everything"
                        },
                        cx.listener(|this, _, _, cx| this.set_mode(AiMode::ApproveEverything, cx)),
                    )),
            )
            .child(SharedString::from(format!(
                "AI Exclusions (never sent to AI): {exclusions}"
            )))
            .child(button(
                "settings-clear-history",
                "Clear AI Session History",
                cx.listener(|this, _, _, cx| {
                    this.status = Some("AI session history cleared.".into());
                    cx.emit(SettingsEvent::ClearAiHistory);
                    cx.notify();
                }),
            ));

        // Section 2: Azure DevOps Settings
        let conn_summary = match ado_conn {
            Some(c) => format!(
                "Connected to `{}` via {:?} (status: {:?})",
                c.organization, c.auth_kind, c.status
            ),
            None => "Not connected to Azure DevOps.".into(),
        };
        let ado_sec = card()
            .child(div().font_bold().text_sm().text_color(rgb(TEXT_BRIGHT)).child("Azure DevOps Settings"))
            .child(SharedString::from(conn_summary))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child("Org:")
                    .child(div().w(px(140.)).child(Input::new(&self.ado_org_input)))
                    .child("Project:")
                    .child(div().w(px(140.)).child(Input::new(&self.ado_project_input)))
                    .child("Repo:")
                    .child(div().w(px(140.)).child(Input::new(&self.ado_repo_input))),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child("PAT:")
                    .child(div().flex_1().child(Input::new(&self.ado_pat_input)))
                    .child(button(
                        "settings-ado-pat",
                        "Connect with PAT",
                        cx.listener(|this, _, window, cx| this.connect_ado_pat(window, cx)),
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(button(
                        "settings-ado-entra",
                        "Sign in with Entra ID (Browser)",
                        cx.listener(|this, _, _, cx| this.sign_in_entra(cx)),
                    ))
                    .child(button(
                        "settings-ado-disconnect",
                        "Sign Out",
                        cx.listener(|this, _, _, cx| {
                            this.ado.disconnect();
                            this.status = Some("Signed out of Azure DevOps.".into());
                            cx.emit(SettingsEvent::AdoChanged);
                            cx.notify();
                        }),
                    )),
            );

        root.child(ai_sec).child(ado_sec)
    }
}
