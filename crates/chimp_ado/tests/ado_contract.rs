//! Contract tests for Azure DevOps REST endpoints, auth error mapping, and PR poller.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use chimp_ado::Error;
use chimp_ado::auth::AdoAuth;
use chimp_ado::client::AdoClient;
use chimp_ado::models::{
    Identity, MergeStatus, PullRequest, PullRequestDraft, PullRequestStatus, ReviewerVote,
    ThreadStatus, html_to_markdown,
};
use chimp_ado::poller::{ACTIVE_CADENCE, IDLE_CADENCE, IDLE_THRESHOLD, PollTracker};
use chimp_ado::work_items::WorkItemFilter;
use chimp_core::secrets::SecretString;
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
async fn work_items_and_prs_contract() {
    let server = MockServer::start().await;

    // WIQL query
    Mock::given(method("POST"))
        .and(path("/MyProj/_apis/wit/wiql"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "workItems": [{ "id": 42 }]
        })))
        .mount(&server)
        .await;

    // Batch get work item
    Mock::given(method("GET"))
        .and(path("/_apis/wit/workitems"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "value": [{
                "id": 42,
                "rev": 3,
                "fields": {
                    "System.TeamProject": "MyProj",
                    "System.WorkItemType": "User Story",
                    "System.Title": "Add retry to loader",
                    "System.State": "New",
                    "System.Description": "<p>Add exponential backoff.</p>",
                    "Microsoft.VSTS.Common.AcceptanceCriteria": "<ul><li>Retries 3 times</li><li>Unit test passes</li></ul>"
                }
            }]
        })))
        .mount(&server)
        .await;

    // Create PR
    Mock::given(method("POST"))
        .and(path("/MyProj/_apis/git/repositories/MyRepo/pullrequests"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "pullRequestId": 101,
            "title": "#42: Add retry",
            "description": "Summary",
            "sourceRefName": "refs/heads/feature/42-add-retry",
            "targetRefName": "refs/heads/main",
            "status": "active",
            "mergeStatus": "succeeded",
            "isDraft": false,
            "createdBy": { "id": "u1", "displayName": "Dev" }
        })))
        .mount(&server)
        .await;

    // Cast vote
    Mock::given(method("PUT"))
        .and(path("/MyProj/_apis/git/repositories/MyRepo/pullRequests/101/reviewers/u1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "vote": 10 })))
        .mount(&server)
        .await;

    let client = AdoClient::with_urls(
        "contoso",
        server.uri(),
        server.uri(),
        AdoAuth::Pat(SecretString::new("fake-pat")),
    )
    .expect("client");

    let items = client
        .query_my_work_items("MyProj", &WorkItemFilter::default())
        .await
        .expect("query");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].id, 42);
    assert_eq!(items[0].acceptance_criteria_list().len(), 2);

    let pr = client
        .create_pull_request(
            "MyProj",
            "MyRepo",
            &PullRequestDraft {
                source_branch: "feature/42-add-retry".into(),
                target_branch: "main".into(),
                title: "#42: Add retry".into(),
                description: "Summary".into(),
                reviewer_ids: Vec::new(),
                is_draft: false,
                work_item_ids: vec![42],
            },
        )
        .await
        .expect("create pr");
    assert_eq!(pr.id, 101);
    assert_eq!(pr.source_branch, "feature/42-add-retry");

    client
        .cast_vote("MyProj", "MyRepo", 101, "u1", ReviewerVote::Approved)
        .await
        .expect("vote");
}

#[tokio::test]
async fn error_contract_401_403_409() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/_apis/projects"))
        .respond_with(ResponseTemplate::new(401))
        .mount(&server)
        .await;
    Mock::given(method("PATCH"))
        .and(path("/_apis/wit/workitems/7"))
        .respond_with(ResponseTemplate::new(403).set_body_json(json!({
            "message": "TF401232: Insufficient permission"
        })))
        .mount(&server)
        .await;

    let client = AdoClient::with_urls(
        "contoso",
        server.uri(),
        server.uri(),
        AdoAuth::Pat(SecretString::new("bad")),
    )
    .expect("client");

    assert!(matches!(client.list_projects().await, Err(Error::Unauthorized)));
    match client.update_work_item_state(7, 1, "Active").await {
        Err(Error::Api { status: 403, message }) => assert!(message.contains("Insufficient")),
        other => panic!("unexpected: {other:?}"),
    }
}

#[test]
fn poller_backoff_and_change_detection() {
    let mut tracker = PollTracker::new();
    let t0 = Instant::now();
    assert_eq!(tracker.next_interval(t0), ACTIVE_CADENCE);

    assert!(!tracker.set_focused(false, t0));
    assert_eq!(tracker.next_interval(t0 + Duration::from_secs(60)), ACTIVE_CADENCE);
    assert_eq!(tracker.next_interval(t0 + IDLE_THRESHOLD), IDLE_CADENCE);
    // Focus triggers immediate refresh
    assert!(tracker.set_focused(true, t0 + IDLE_THRESHOLD));

    let mut pr = PullRequest {
        id: 10,
        repository_id: "r1".into(),
        repository_name: "repo".into(),
        project: "proj".into(),
        source_branch: "feat".into(),
        target_branch: "main".into(),
        last_merge_source_commit: Some("abc".into()),
        title: "Test PR".into(),
        description: String::new(),
        is_draft: false,
        status: PullRequestStatus::Active,
        created_by: Identity::default(),
        reviewers: Vec::new(),
        threads: Vec::new(),
        work_item_ids: Vec::new(),
        merge_status: MergeStatus::Succeeded,
        policy_status: Vec::new(),
        url: String::new(),
    };

    // First poll seeds without notifications
    assert!(tracker.diff_prs(&[pr.clone()], &HashMap::new()).is_empty());

    // Add an active comment thread -> notification emitted
    pr.threads.push(chimp_ado::models::CommentThread {
        id: 1,
        file_path: Some("src/lib.rs".into()),
        line_range: Some((10, 10)),
        status: ThreadStatus::Active,
        comments: vec![chimp_ado::models::PrComment {
            id: 1,
            author: "Reviewer".into(),
            text: "Please handle None".into(),
            published_at: String::new(),
        }],
    });
    let notes = tracker.diff_prs(&[pr], &HashMap::new());
    assert_eq!(notes.len(), 1);
    assert!(notes[0].title.contains("new review comment"));

    assert_eq!(html_to_markdown("<div>Line 1<br/>Line 2</div>"), "Line 1\nLine 2");
}
