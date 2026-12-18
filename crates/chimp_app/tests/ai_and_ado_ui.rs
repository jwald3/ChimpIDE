#![allow(clippy::expect_used)]
//! Headless UI tests verifying the new AI, Azure DevOps, Search Everywhere, and Settings panels
//! open and render cleanly inside Workspace via contract actions.

use std::fs;
use std::path::Path;

use chimp_app::actions::{
    self, CreatePullRequest, OpenSettings, SearchEverywhere, ToggleAi, ToggleFeedback,
    ToggleMyWork, TogglePullRequests, ToggleTerminal,
};
use chimp_app::keymap::Keymap;
use chimp_app::workspace::{Workspace, WorkspaceOptions};
use chimp_core::project::{Project, canonical_root};
use chimp_core::settings::AppDirs;
use gpui_kit::base::Root;
use gpui_kit::component::dock::DockPlacement;
use gpui_kit::{AppContext, TestAppContext, px, size};

fn sample_project(tmp: &Path) -> Project {
    let root = tmp.join("Demo");
    fs::create_dir_all(root.join(".git")).expect("git");
    fs::write(root.join("Program.cs"), "class Program {}\n").expect("cs");
    let root = canonical_root(&root).expect("canonical");
    let dirs = AppDirs::from_roots(tmp.join("r"), tmp.join("l"));
    Project::open(&root, &dirs).expect("open")
}

#[gpui_kit::test]
fn opens_ai_my_work_prs_search_and_settings_panels(cx: &mut TestAppContext) {
    let tmp = tempfile::tempdir().expect("tempdir");
    let project = sample_project(tmp.path());
    let keymap = Keymap::load(None);
    cx.update(|cx| {
        gpui_kit::init(cx);
        actions::bind(&keymap, cx);
    });

    let options = WorkspaceOptions {
        watch_files: false,
        memory_refresh: None,
        runs_dir: Some(tmp.path().join("runs")),
        sessions_dir: Some(tmp.path().join("sessions")),
        ..WorkspaceOptions::default()
    };

    let mut ws = None;
    let window = cx.open_window(size(px(1400.), px(900.)), |window, cx| {
        let entity = cx.new(|cx| Workspace::new(project, &keymap, options, window, cx));
        ws = Some(entity.clone());
        Root::new(entity, window, cx)
    });
    cx.run_until_parked();
    let ws = ws.expect("workspace");

    // Toggle AI panel -> right dock opens
    window
        .update(cx, |_, window, cx| {
            window.dispatch_action(Box::new(ToggleAi), cx);
        })
        .expect("dispatch ToggleAi");
    cx.run_until_parked();
    assert!(ws.read_with(cx, |w, cx| w.dock().read(cx).is_dock_open(DockPlacement::Right)));

    // Open My Work, Pull Requests, Search Everywhere, Create PR, Settings without panics
    window
        .update(cx, |_, window, cx| {
            window.dispatch_action(Box::new(ToggleMyWork), cx);
            window.dispatch_action(Box::new(ToggleFeedback), cx);
            window.dispatch_action(Box::new(TogglePullRequests), cx);
            window.dispatch_action(Box::new(ToggleTerminal), cx);
            window.dispatch_action(Box::new(SearchEverywhere), cx);
            window.dispatch_action(Box::new(CreatePullRequest), cx);
            window.dispatch_action(Box::new(OpenSettings), cx);
        })
        .expect("dispatch actions");
    cx.run_until_parked();
    assert!(ws.read_with(cx, |w, cx| w.dock().read(cx).is_dock_open(DockPlacement::Bottom)));
}
