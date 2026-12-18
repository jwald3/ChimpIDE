//! Unit tests for AiPlan, AiRun state machine, RunReview decisions, TaskSession exclusions,
//! and FileIndex / search_text.

use std::fs;
use std::path::PathBuf;

use chimp_core::config::{AiMode, ProjectConfig};
use chimp_core::plan::{AiPlan, PlanStatus, PlanStep, PlanStepKind};
use chimp_core::review::{ChangeKind, DiffHunk, DiffLine, FileDiff, HunkDecision, ReviewOutcome, RunReview};
use chimp_core::run::{AiRun, ApprovalDecision, ApprovalKind, ApprovalRequest, RunStatus, StopReason};
use chimp_core::search::{FileIndex, search_text};
use chimp_core::session::{ContextError, ContextItem, ContextItemKind, TaskSession};
use tempfile::TempDir;

#[test]
fn plan_maps_and_flags_unmapped_criteria() {
    let criteria = vec![
        "Retry up to 3 times".to_owned(),
        "Add unit tests".to_owned(),
        "Log backoff duration".to_owned(),
    ];
    let steps = vec![
        PlanStep {
            description: "Implement retry loop".into(),
            files: vec!["src/loader.cs".into()],
            criteria: vec!["Retry up to 3 times".into()],
            kind: PlanStepKind::Change,
        },
        PlanStep {
            description: "Add retry tests".into(),
            files: vec!["tests/loader_tests.cs".into()],
            criteria: vec!["Add unit tests".into()],
            kind: PlanStepKind::Test,
        },
    ];
    let mut plan = AiPlan::proposed(steps, &criteria);
    assert_eq!(plan.status, PlanStatus::Proposed);
    assert_eq!(plan.unmapped_criteria, vec!["Log backoff duration"]);
    plan.approve();
    assert_eq!(plan.status, PlanStatus::Approved);
}

#[test]
fn run_and_review_state_machines() {
    let cfg = ProjectConfig::default();
    let plan = AiPlan::proposed(Vec::new(), &[]);
    let mut run = AiRun::new(
        "s1",
        plan,
        PathBuf::from("wt"),
        "ai/s1/1",
        "deadbeef",
        AiMode::Autonomous,
        cfg.ai.budget,
    );
    assert_eq!(run.status, RunStatus::Planned);
    // Cannot finish before starting
    assert!(run.finish("nope").is_err());

    run.start().expect("start");
    assert_eq!(run.status, RunStatus::Running);

    let req = ApprovalRequest {
        id: "a1".into(),
        kind: ApprovalKind::Command,
        detail: "cargo publish".into(),
        program: Some("cargo".into()),
        args_prefix: vec!["publish".into()],
        cwd: None,
        can_approve_for_run: true,
        requested_at_ms: 0,
        decision: None,
        decided_at_ms: None,
    };
    run.request_approval(req).expect("pause");
    assert_eq!(run.status, RunStatus::AwaitingApproval);
    run.resolve_approval(ApprovalDecision::ApprovedOnce).expect("resume");
    assert_eq!(run.status, RunStatus::Running);

    run.finish("All done").expect("finish");
    assert_eq!(run.status, RunStatus::ReadyForReview);
    assert_eq!(run.stop_reason, Some(StopReason::Completed));

    // Follow-up transitions back to Running
    run.continue_followup().expect("followup");
    assert_eq!(run.status, RunStatus::Running);
    run.stop(StopReason::StoppedByUser, None).expect("stop");
    assert_eq!(run.status, RunStatus::Stopped);
    run.close().expect("close");
    assert_eq!(run.status, RunStatus::Closed);

    // RunReview per-hunk decisions
    let diff = vec![FileDiff {
        path: "a.rs".into(),
        change: ChangeKind::Modified,
        old_content: Some("a\nb\n".into()),
        new_content: Some("a2\nb2\n".into()),
        hunks: vec![
            DiffHunk {
                id: "a.rs#0".into(),
                old_start: 1,
                old_count: 1,
                new_start: 1,
                new_count: 1,
                lines: vec![DiffLine { tag: '+', content: "a2".into() }],
            },
            DiffHunk {
                id: "a.rs#1".into(),
                old_start: 2,
                old_count: 1,
                new_start: 2,
                new_count: 1,
                lines: vec![DiffLine { tag: '+', content: "b2".into() }],
            },
        ],
    }];
    let mut review = RunReview::new("r1", diff, Vec::new(), None, None);
    assert_eq!(review.computed_apply_outcome(), ReviewOutcome::Accepted);
    review.toggle_hunk("a.rs#1");
    assert_eq!(review.decision_for("a.rs#1"), HunkDecision::Reject);
    assert_eq!(review.computed_apply_outcome(), ReviewOutcome::PartiallyAccepted);
    review.set_file_decision("a.rs", HunkDecision::Reject);
    assert_eq!(review.computed_apply_outcome(), ReviewOutcome::Rejected);
}

#[test]
fn session_blocks_excluded_secret_files() {
    let dir = TempDir::new().expect("dir");
    let cfg = ProjectConfig::default();
    let mut session = TaskSession::new(dir.path().to_path_buf(), "main", dir.path());

    let bad = ContextItem {
        kind: ContextItemKind::File,
        reference: ".env.local".into(),
        label: ".env.local".into(),
        content: None,
        pinned: true,
    };
    assert!(matches!(
        session.add_context(bad, &cfg.ai),
        Err(ContextError::ExcludedPath(_))
    ));

    let ok = ContextItem {
        kind: ContextItemKind::File,
        reference: "src/lib.rs".into(),
        label: "src/lib.rs".into(),
        content: None,
        pinned: true,
    };
    session.add_context(ok, &cfg.ai).expect("allowed");
    assert_eq!(session.context_items.len(), 1);
}

#[test]
fn search_index_and_full_text_search() {
    let dir = TempDir::new().expect("dir");
    fs::create_dir_all(dir.path().join("src")).expect("mkdir");
    fs::write(
        dir.path().join("src/priceFormatter.ts"),
        "export function formatPrice(n: number) {\n  return `$${n.toFixed(2)}`;\n}\n",
    )
    .expect("write");
    fs::write(dir.path().join("README.md"), "# ChimpIDE\n").expect("write");

    let index = FileIndex::build(dir.path());
    let hits = index.search_files("priceFmt", 10);
    assert!(!hits.is_empty());
    assert_eq!(hits[0].item, "src/priceFormatter.ts");

    let matches = search_text(dir.path(), "formatPrice", false, Some("*.ts"), 20, |_| false)
        .expect("search");
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0].line, 1);
}
