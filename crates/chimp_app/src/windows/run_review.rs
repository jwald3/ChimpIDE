//! Run Review tab (FR-009, Story 1 scenario 4 & 5):
//! full diff against developer branch with per-file and per-hunk Accept/Reject, conflict warnings,
//! summary, build/test results, Apply Accepted, Reject All, and Continue with Follow-up.

use chimp_core::review::{HunkDecision, ReviewOutcome, RunReview};
use chimp_core::run::AiRun;
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent};
use gpui_kit::base::StyledExt;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled,
    Window, div, rgb,
};

use super::{accent_strip, button, card, danger_button, primary_button};
use crate::theme::{
    ACCENT_BLUE, ACCENT_RED, BG_EDITOR, BG_ERROR_TINT, BG_INFO_TINT, BORDER_SUBTLE, TEXT_BRIGHT,
    TEXT_PRIMARY,
};

/// Actions emitted by [`RunReviewPanel`] back to [`crate::workspace::Workspace`].
pub enum RunReviewEvent {
    /// Apply accepted hunks to the developer's working tree and remove the run worktree.
    Apply {
        /// Run being reviewed.
        run: AiRun,
        /// Final review with per-hunk decisions.
        review: RunReview,
    },
    /// Reject all changes and remove the run worktree.
    Reject {
        /// Run being discarded.
        run: AiRun,
    },
    /// Keep the worktree and continue the run with follow-up instructions.
    FollowUp {
        /// Follow-up prompt.
        instructions: String,
    },
}

/// Center tab showing the single review for a completed or stopped AI run.
pub struct RunReviewPanel {
    run: AiRun,
    review: RunReview,
    followup_input: Entity<InputState>,
    status_message: Option<String>,
    focus: FocusHandle,
}

impl RunReviewPanel {
    /// Creates a review tab for `run` and `review`.
    pub fn new(
        run: AiRun,
        review: RunReview,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let followup_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Follow-up instructions..."));
        Self {
            run,
            review,
            followup_input,
            status_message: None,
            focus: cx.focus_handle(),
        }
    }

    /// The reviewed run id.
    #[must_use]
    pub fn run_id(&self) -> &str {
        &self.run.id
    }

    /// Shows a status/error message inside the review header.
    pub fn set_message(&mut self, msg: impl Into<String>, cx: &mut Context<Self>) {
        self.status_message = Some(msg.into());
        cx.notify();
    }
}

impl EventEmitter<RunReviewEvent> for RunReviewPanel {}
impl EventEmitter<PanelEvent> for RunReviewPanel {}

impl BasePanel for RunReviewPanel {
    fn panel_name(&self) -> &'static str {
        "RunReview"
    }

    fn closable(&self, _: &App) -> bool {
        true
    }
}

impl Panel for RunReviewPanel {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        format!("Review: {}", self.run.run_branch)
    }
}

impl Focusable for RunReviewPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for RunReviewPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut root = div()
            .id("run-review-panel")
            .track_focus(&self.focus)
            .size_full()
            .bg(rgb(BG_EDITOR))
            .text_color(rgb(TEXT_PRIMARY))
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .text_xs();

        // Top action bar
        let outcome_preview = self.review.computed_apply_outcome();
        let apply_label = match outcome_preview {
            ReviewOutcome::Accepted => "Accept All & Apply",
            ReviewOutcome::PartiallyAccepted => "Apply Accepted Hunks",
            _ => "Apply (0 accepted)",
        };
        root = root.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().font_bold().child(SharedString::from(format!(
                    "AI Run Review — {} ({} files)",
                    self.run.run_branch,
                    self.review.diff.len()
                ))))
                .child(primary_button(
                    "review-apply",
                    apply_label,
                    cx.listener(|this, _, _, cx| {
                        let mut review = this.review.clone();
                        review.finalize(review.computed_apply_outcome());
                        cx.emit(RunReviewEvent::Apply {
                            run: this.run.clone(),
                            review,
                        });
                    }),
                ))
                .child(danger_button(
                    "review-reject",
                    "Reject & Discard",
                    cx.listener(|this, _, _, cx| {
                        cx.emit(RunReviewEvent::Reject {
                            run: this.run.clone(),
                        });
                    }),
                )),
        );

        if let Some(msg) = &self.status_message {
            root = root.child(
                accent_strip(ACCENT_BLUE, BG_INFO_TINT).child(SharedString::from(msg.clone())),
            );
        }

        // Conflicts warning (edge case: developer edited overlapping files during run)
        if !self.review.conflicts.is_empty() {
            root = root.child(
                accent_strip(ACCENT_RED, BG_ERROR_TINT).child(SharedString::from(format!(
                    "Overlapping edits detected on your branch in: {} — inspect hunks carefully or send a follow-up to rebase.",
                    self.review.conflicts.join(", ")
                ))),
            );
        }

        // Summary & build/test outcome
        if !self.run.summary.trim().is_empty() {
            root = root.child(
                card()
                    .child(div().font_semibold().text_color(rgb(TEXT_BRIGHT)).child("Summary"))
                    .child(SharedString::from(self.run.summary.clone())),
            );
        }
        if let Some(test_res) = &self.review.test_result {
            root = root.child(div().child(SharedString::from(format!("Last build/test: {test_res}"))));
        }

        // Follow-up bar
        root = root.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().flex_1().child(Input::new(&self.followup_input)))
                .child(button(
                    "review-followup",
                    "Continue with Follow-up",
                    cx.listener(|this, _, _, cx| {
                        let text = this.followup_input.read(cx).value().trim().to_owned();
                        if !text.is_empty() {
                            cx.emit(RunReviewEvent::FollowUp { instructions: text });
                        }
                    }),
                )),
        );

        // Diff body with per-file and per-hunk toggles
        let mut diff_list = div()
            .id("review-diff-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_2();

        if self.review.diff.is_empty() {
            diff_list = diff_list.child("No file changes produced by this run.");
        }

        for file in &self.review.diff {
            let p_acc = file.path.clone();
            let p_rej = file.path.clone();
            let mut file_card = card().child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().font_semibold().text_color(rgb(TEXT_BRIGHT)).child(
                        SharedString::from(format!("[{:?}] {}", file.change, file.path)),
                    ))
                    .child(button(
                        format!("file-accept:{}", file.path),
                        "Accept File",
                        cx.listener(move |this, _, _, cx| {
                            this.review
                                .set_file_decision(&p_acc, HunkDecision::Accept);
                            cx.notify();
                        }),
                    ))
                    .child(button(
                        format!("file-reject:{}", file.path),
                        "Reject File",
                        cx.listener(move |this, _, _, cx| {
                            this.review
                                .set_file_decision(&p_rej, HunkDecision::Reject);
                            cx.notify();
                        }),
                    )),
            );

            for hunk in &file.hunks {
                let decision = self.review.decision_for(&hunk.id);
                let accepted = decision == HunkDecision::Accept;
                let hid = hunk.id.clone();
                let mut hunk_box = div()
                    .py_1()
                    .border_t_1()
                    .border_color(rgb(BORDER_SUBTLE))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(button(
                                format!("hunk-toggle:{}", hunk.id),
                                if accepted { "[Accept]" } else { "[Reject]" },
                                cx.listener(move |this, _, _, cx| {
                                    this.review.toggle_hunk(&hid);
                                    cx.notify();
                                }),
                            ))
                            .child(SharedString::from(format!(
                                "@@ -{},{} +{},{} @@",
                                hunk.old_start, hunk.old_count, hunk.new_start, hunk.new_count
                            ))),
                    );

                for line in &hunk.lines {
                    let row = div().px_1().child(SharedString::from(format!(
                        "{} {}",
                        line.tag, line.content
                    )));
                    let row = match line.tag {
                        '+' => row.bg(rgb(0x16331e)),
                        '-' => row.bg(rgb(0x3b1818)),
                        _ => row,
                    };
                    hunk_box = hunk_box.child(row);
                }
                file_card = file_card.child(hunk_box);
            }
            diff_list = diff_list.child(file_card);
        }

        root.child(diff_list)
    }
}
