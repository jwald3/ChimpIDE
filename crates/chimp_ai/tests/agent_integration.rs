//! Policy P1–P8, tool safety, and end-to-end Claude SSE + run engine tests using wiremock.

use std::fs;
use std::path::Path;
use std::time::Duration;

use chimp_ai::claude::{ClaudeAuth, ClaudeClient, Effort, Message, MessagesRequest, ModelStopReason};
use chimp_ai::engine::{RunLaunch, spawn_run};
use chimp_ai::policy::{PolicyDecision, PolicyEngine};
use chimp_ai::tools::files;
use chimp_core::commands::CommandRule;
use chimp_core::config::{AiConfig, AiMode, ProjectConfig};
use chimp_core::history::HistoryStore;
use chimp_core::project::Project;
use chimp_core::run::{ApprovalKind, RunEvent, StopReason};
use chimp_core::secrets::SecretString;
use chimp_core::settings::AppDirs;
use chimp_git::Git;
use serde_json::json;
use tempfile::TempDir;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[test]
fn policy_p1_through_p8_enforced() {
    let dir = TempDir::new().expect("tempdir");
    let wt = dir.path().to_path_buf();
    let cfg = ProjectConfig::default();
    let rules = vec![CommandRule {
        program: "dotnet".into(),
        args_prefix: vec!["test".into()],
    }];

    // Autonomous mode
    let auto = PolicyEngine::new(AiMode::Autonomous, wt.clone(), rules.clone(), cfg.ai.clone());
    // P1: normal file read allowed
    assert_eq!(auto.check_file_read("src/main.rs"), PolicyDecision::Allow);
    // P2: excluded secrets file blocked
    assert!(matches!(auto.check_file_read(".env"), PolicyDecision::Block(_)));
    assert!(matches!(
        auto.check_file_read("config/appsettings.Development.json"),
        PolicyDecision::Block(_)
    ));
    // P3: path outside worktree asks on read, blocks on write
    assert!(matches!(
        auto.check_file_read("../outside.txt"),
        PolicyDecision::Ask(r) if r.kind == ApprovalKind::OutOfProjectRead
    ));
    assert!(matches!(
        auto.check_file_write("../outside.txt"),
        PolicyDecision::Block(_)
    ));
    // P4: normal write allowed in autonomous, asks in approve_everything
    assert_eq!(auto.check_file_write("src/lib.rs"), PolicyDecision::Allow);
    let strict = PolicyEngine::new(
        AiMode::ApproveEverything,
        wt.clone(),
        rules.clone(),
        cfg.ai.clone(),
    );
    assert!(matches!(
        strict.check_file_write("src/lib.rs"),
        PolicyDecision::Ask(r) if r.kind == ApprovalKind::FileEdit
    ));

    // P5: allowed command runs in autonomous, asks in approve_commands
    assert_eq!(
        auto.check_command("dotnet", &["test".into()], &wt),
        PolicyDecision::Allow
    );
    let cmd_mode = PolicyEngine::new(AiMode::ApproveCommands, wt.clone(), rules, cfg.ai);
    assert!(matches!(
        cmd_mode.check_command("dotnet", &["test".into()], &wt),
        PolicyDecision::Ask(r) if r.kind == ApprovalKind::Command
    ));

    // P6: shell interpreter never allowed even if added
    assert!(matches!(
        auto.check_command("powershell", &["-c".into(), "echo hi".into()], &wt),
        PolicyDecision::Ask(r) if !r.can_approve_for_run
    ));

    // P7: destructive command always asks with Destructive kind and non-grantable
    assert!(matches!(
        auto.check_command("git", &["reset".into(), "--hard".into()], &wt),
        PolicyDecision::Ask(r) if r.kind == ApprovalKind::Destructive && !r.can_approve_for_run
    ));

    // P8: network commands always ask
    assert!(matches!(
        auto.check_command("curl", &["https://example.com".into()], &wt),
        PolicyDecision::Ask(r) if r.kind == ApprovalKind::NetworkCommand
    ));
}

#[test]
fn file_tools_edit_validation_and_confinement() {
    let dir = TempDir::new().expect("tempdir");
    let wt = dir.path();
    fs::write(wt.join("sample.txt"), "hello\nworld\nhello\n").expect("write");

    let cfg = AiConfig::from(ProjectConfig::default().ai);
    // not_unique
    let err = files::edit_file(
        wt,
        &json!({"path": "sample.txt", "old_text": "hello", "new_text": "hi"}),
    )
    .expect_err("duplicate must fail");
    assert!(err.contains("not_unique"));

    // not_found
    let err = files::edit_file(
        wt,
        &json!({"path": "sample.txt", "old_text": "missing", "new_text": "hi"}),
    )
    .expect_err("missing must fail");
    assert!(err.contains("not_found"));

    // unique edit succeeds
    let out = files::edit_file(
        wt,
        &json!({"path": "sample.txt", "old_text": "world", "new_text": "chimp"}),
    )
    .expect("edit");
    assert_eq!(out.output, "ok");
    assert!(fs::read_to_string(wt.join("sample.txt")).expect("read").contains("chimp"));

    // path escape rejected
    let esc = files::read_file(wt, &json!({"path": "../secret.txt"})).expect_err("escape rejected");
    assert!(esc.contains("escapes"));

    let listed = files::list_files(wt, &json!({}), &cfg).expect("list");
    assert!(listed.contains("sample.txt"));
}

#[tokio::test]
async fn claude_sse_and_engine_end_to_end() {
    let server = MockServer::start().await;

    // Turn 1: SSE response invoking edit_file
    let sse_turn1 = concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":100}}}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Updating file...\"}}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"tool_use\",\"id\":\"tu_1\",\"name\":\"edit_file\"}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"path\\\":\\\"hello.txt\\\",\\\"old_text\\\":\\\"old\\\",\\\"new_text\\\":\\\"new\\\"}\"}}\n\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":40}}\n\n",
    );

    // Turn 2: SSE response calling finish_run
    let sse_turn2 = concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":120}}}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"tool_use\",\"id\":\"tu_2\",\"name\":\"finish_run\"}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"summary\\\":\\\"Updated hello.txt\\\"}\"}}\n\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":20}}\n\n",
    );

    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .and(header("x-api-key", "test-key"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(sse_turn1),
        )
        .up_to_n_times(1)
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(sse_turn2),
        )
        .mount(&server)
        .await;

    // Create a temp git repo
    let repo_dir = TempDir::new().expect("repo");
    let runs_dir = TempDir::new().expect("runs");
    let app_dir = TempDir::new().expect("app");
    let git = Git::init(repo_dir.path(), false).expect("git init");
    let _ = git.run(&["config", "user.email", "dev@example.com"]);
    let _ = git.run(&["config", "user.name", "Dev"]);
    fs::write(repo_dir.path().join("hello.txt"), "old\n").expect("write");
    git.stage(&["hello.txt"]).expect("stage");
    git.commit("init").expect("commit");

    let dirs = AppDirs::from_roots(app_dir.path().join("r"), app_dir.path().join("l"));
    let project = Project::open(repo_dir.path(), &dirs).expect("open project");
    let client = ClaudeClient::with_base_url(
        server.uri(),
        ClaudeAuth::ApiKey(SecretString::new("test-key")),
    )
    .expect("client");

    let launch = RunLaunch {
        project,
        session_id: "sess1".into(),
        prompt: "Replace old with new".into(),
        context_items: Vec::new(),
        images: Vec::new(),
        reference_repos: Vec::new(),
        acceptance_criteria: Vec::new(),
        runs_dir: runs_dir.path().to_path_buf(),
        history: HistoryStore::new(app_dir.path().join("hist.jsonl")),
        ado: None,
        continue_run: None,
        prior_messages: Vec::new(),
        plan_auto_approve_delay: Duration::ZERO,
    };

    let (handle, join) = spawn_run(client, launch).expect("spawn");
    let mut events = Vec::new();
    while let Ok(ev) = handle.events.recv().await {
        events.push(ev);
    }
    let completed = join.await.expect("join");

    // Developer's working tree MUST still be untouched!
    assert_eq!(
        fs::read_to_string(repo_dir.path().join("hello.txt")).expect("read dev"),
        "old\n"
    );
    // Review shows 1 modified file with "new"
    assert_eq!(completed.review.diff.len(), 1);
    assert_eq!(completed.review.diff[0].path, "hello.txt");
    assert_eq!(completed.run.stop_reason, Some(StopReason::Completed));
    assert!(matches!(
        events.last(),
        Some(RunEvent::RunReadyForReview { .. })
    ));

    // Applying review updates developer tree
    let applied = chimp_git::apply_review(repo_dir.path(), &completed.review).expect("apply");
    assert_eq!(applied, vec!["hello.txt"]);
    assert_eq!(
        fs::read_to_string(repo_dir.path().join("hello.txt"))
            .expect("read applied")
            .trim(),
        "new"
    );

    // Cleanup worktree
    git.remove_run_worktree(&completed.run.worktree_path, Some(&completed.run.run_branch))
        .expect("cleanup");
    assert!(!Path::new(&completed.run.worktree_path).exists());
}

#[tokio::test]
async fn claude_client_handles_refusal_and_bearer_auth() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .and(header("authorization", "Bearer tok-123"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "content": [{"type": "text", "text": "Cannot do that"}],
            "stop_reason": "refusal",
            "stop_details": "policy",
            "usage": {"input_tokens": 10, "output_tokens": 5}
        })))
        .mount(&server)
        .await;

    let client = ClaudeClient::with_base_url(
        server.uri(),
        ClaudeAuth::BearerToken(SecretString::new("tok-123")),
    )
    .expect("client");
    let req = MessagesRequest {
        model: "claude-opus-5-5".into(),
        system: "sys".into(),
        tools: Vec::new(),
        messages: vec![Message::user_text("hi")],
        effort: Effort::Low,
        task_budget_tokens: None,
        enable_compaction: false,
        max_tokens: 1024,
    };
    let turn = client.send_streaming(&req, |_| {}).await.expect("turn");
    assert_eq!(turn.stop_reason, ModelStopReason::Refusal);
    assert!(turn.stop_details.is_some());
}

#[test]
fn vision_image_message_encodes_base64_block() {
    let img = chimp_ai::claude::ImageAttachment::from_bytes("shot.png", "image/png", b"PNGDATA");
    let msg = Message::user_with_images("Look at this cutoff", &[img]);
    assert_eq!(msg.content.len(), 2);
    assert_eq!(msg.content[0]["type"], "image");
    assert_eq!(msg.content[0]["source"]["media_type"], "image/png");
    assert_eq!(msg.content[0]["source"]["data"], "UE5HREFUQQ==");
    assert_eq!(msg.content[1]["type"], "text");
}
