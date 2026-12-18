//! Pipeline Failure tab (FR-025, Story 4 scenario 3):
//! shows failing job/step, extracted log tail, AI explanation of likely root cause, and "Fix with AI".

use chimp_ado::models::{FailedStep, PipelineRun};
use chimp_ai::claude::{ClaudeAuth, ClaudeClient};
use chimp_ai::drafting::explain_pipeline_failure;
use chimp_core::project::Project;
use chimp_core::secrets::SecretStore;
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent};
use gpui_kit::base::StyledExt;
use gpui_kit::{
    App, Context, EventEmitter, FocusHandle, Focusable, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Task,
    Window, div, rgb,
};

use super::{accent_strip, button, card};
use crate::ado_state::SharedAdo;
use crate::runtime::runtime;
use crate::theme::{
    ACCENT_AI, ACCENT_BLUE, ACCENT_RED, BG_EDITOR, BG_INFO_TINT, TEXT_BRIGHT, TEXT_PRIMARY,
};

/// Events emitted by [`PipelinePanel`].
pub enum PipelinePanelEvent {
    /// Start an AI run with this pipeline failure attached as context.
    FixWithAi {
        /// Build id.
        build_id: u64,
        /// Pipeline name.
        pipeline_name: String,
        /// Failure excerpt.
        excerpt: String,
    },
}

/// Center tab showing failed steps and logs of one Azure Pipelines build.
pub struct PipelinePanel {
    project: Project,
    ado: SharedAdo,
    run: PipelineRun,
    failed_steps: Vec<FailedStep>,
    ai_analysis: Option<String>,
    status: Option<String>,
    _task: Option<Task<()>>,
    focus: FocusHandle,
}

impl PipelinePanel {
    /// Opens a pipeline failure tab and loads timeline + log tails.
    pub fn new(project: Project, ado: SharedAdo, run: PipelineRun, cx: &mut Context<Self>) -> Self {
        let mut panel = Self {
            project,
            ado,
            run,
            failed_steps: Vec::new(),
            ai_analysis: None,
            status: Some("Loading build timeline and failure logs...".into()),
            _task: None,
            focus: cx.focus_handle(),
        };
        panel.load_failures(cx);
        panel
    }

    fn load_failures(&mut self, cx: &mut Context<Self>) {
        let Some(client) = self.ado.client() else {
            self.status = Some("Azure DevOps not connected.".into());
            return;
        };
        let Some(link) = self.ado.link() else {
            self.status = Some("No Azure DevOps project linked.".into());
            return;
        };
        let build_id = self.run.id;
        let ado = self.ado.clone();
        self._task = Some(cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    runtime().block_on(client.get_build_failures(&link.project, build_id))
                })
                .await;
            let _ = this.update(cx, |panel, cx| {
                match res {
                    Ok(steps) => {
                        panel.failed_steps = steps;
                        panel.status = None;
                    }
                    Err(e) => {
                        ado.record_error(&e);
                        panel.status = Some(e.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    fn analyze_with_ai(&mut self, cx: &mut Context<Self>) {
        let auth = match ClaudeAuth::resolve(&SecretStore::default()) {
            Ok(a) => a,
            Err(e) => {
                self.status = Some(e.to_string());
                cx.notify();
                return;
            }
        };
        let client = match ClaudeClient::new(auth) {
            Ok(c) => c,
            Err(e) => {
                self.status = Some(e.to_string());
                cx.notify();
                return;
            }
        };
        let model = self.project.config.ai.model.clone();
        let name = self.run.definition_name.clone();
        let step = self
            .failed_steps
            .first()
            .map(|s| format!("{} / {}", s.job, s.step))
            .unwrap_or_else(|| "Build".into());
        let logs = self.combined_excerpt();

        self.status = Some("Analyzing pipeline failure with AI...".into());
        self._task = Some(cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    runtime().block_on(explain_pipeline_failure(&client, &model, &name, &step, &logs))
                })
                .await;
            let _ = this.update(cx, |panel, cx| {
                match res {
                    Ok(analysis) => {
                        panel.ai_analysis = Some(analysis);
                        panel.status = None;
                    }
                    Err(e) => panel.status = Some(format!("AI analysis failed: {e}")),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn combined_excerpt(&self) -> String {
        self.failed_steps
            .iter()
            .map(|s| format!("=== {} / {} ===\n{}", s.job, s.step, s.error_lines.join("\n")))
            .collect::<Vec<_>>()
            .join("\n\n")
    }
}

impl EventEmitter<PipelinePanelEvent> for PipelinePanel {}
impl EventEmitter<PanelEvent> for PipelinePanel {}

impl BasePanel for PipelinePanel {
    fn panel_name(&self) -> &'static str {
        "Pipeline"
    }

    fn closable(&self, _: &App) -> bool {
        true
    }
}

impl Panel for PipelinePanel {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        format!("Pipeline #{}", self.run.id)
    }
}

impl Focusable for PipelinePanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for PipelinePanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut root = div()
            .id(SharedString::from(format!("pipeline:{}", self.run.id)))
            .track_focus(&self.focus)
            .size_full()
            .bg(rgb(BG_EDITOR))
            .text_color(rgb(TEXT_PRIMARY))
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .text_xs()
            .overflow_y_scroll();

        root = root.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(div().font_bold().child(SharedString::from(format!(
                    "{} — Build #{} ({} / {})",
                    self.run.definition_name, self.run.id, self.run.status, self.run.result
                ))))
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(button(
                            "pipeline-ai-explain",
                            "Explain Failure with AI",
                            cx.listener(|this, _, _, cx| this.analyze_with_ai(cx)),
                        ))
                        .child(button(
                            "pipeline-ai-fix",
                            "Fix with AI Agent",
                            cx.listener(|this, _, _, cx| {
                                cx.emit(PipelinePanelEvent::FixWithAi {
                                    build_id: this.run.id,
                                    pipeline_name: this.run.definition_name.clone(),
                                    excerpt: this.combined_excerpt(),
                                });
                            }),
                        )),
                ),
        );

        if let Some(status) = &self.status {
            root = root.child(
                accent_strip(ACCENT_BLUE, BG_INFO_TINT)
                    .child(SharedString::from(status.clone())),
            );
        }

        if let Some(analysis) = &self.ai_analysis {
            root = root.child(
                accent_strip(ACCENT_AI, BG_INFO_TINT)
                    .child(
                        div()
                            .font_semibold()
                            .text_color(rgb(TEXT_BRIGHT))
                            .child("AI Failure Analysis"),
                    )
                    .child(SharedString::from(analysis.clone())),
            );
        }

        if self.failed_steps.is_empty() && self.status.is_none() {
            root = root.child("No failed steps reported on this build.");
        }

        for step in &self.failed_steps {
            let tail = step
                .error_lines
                .iter()
                .rev()
                .take(80)
                .rev()
                .cloned()
                .collect::<Vec<_>>()
                .join("\n");
            root = root.child(
                card()
                    .child(
                        div()
                            .font_semibold()
                            .text_color(rgb(ACCENT_RED))
                            .child(SharedString::from(format!(
                                "Failed: {} / {}",
                                step.job, step.step
                            ))),
                    )
                    .child(SharedString::from(tail)),
            );
        }

        root
    }
}
