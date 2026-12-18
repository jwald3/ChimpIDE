//! GPUI actions for every contract action id, and key binding from the effective [`Keymap`].

use gpui_kit::{Action, App, KeyBinding, actions};

use crate::keymap::{ACTIONS, Chord, Keymap};

actions!(
    chimp,
    [
        SearchEverywhere,
        SearchFile,
        SearchSymbol,
        SearchAction,
        SearchInFiles,
        GoToDefinition,
        FindUsages,
        Rename,
        RecentFiles,
        NavBack,
        NavForward,
        ToggleProject,
        ToggleCommit,
        ToggleGit,
        ToggleRun,
        ToggleTerminal,
        ToggleAi,
        ToggleMyWork,
        ToggleFeedback,
        TogglePullRequests,
        Build,
        RunTests,
        RunUnified,
        Commit,
        Push,
        UpdateProject,
        AskAiSelection,
        FixWithAi,
        StopAiRun,
        StartWork,
        CreatePullRequest,
        CloseTab,
        OpenSettings,
        ContextActions,
        OpenFolder,
        OpenFilePicker,
        SaveAll,
        QuitApp,
    ]
);

/// The GPUI action for a contract action id.
#[must_use]
pub fn action_for_id(id: &str) -> Option<Box<dyn Action>> {
    Some(match id {
        "search.everywhere" => Box::new(SearchEverywhere),
        "search.file" => Box::new(SearchFile),
        "search.symbol" => Box::new(SearchSymbol),
        "search.action" => Box::new(SearchAction),
        "search.in_files" => Box::new(SearchInFiles),
        "nav.definition" => Box::new(GoToDefinition),
        "nav.usages" => Box::new(FindUsages),
        "refactor.rename" => Box::new(Rename),
        "nav.recent_files" => Box::new(RecentFiles),
        "nav.back" => Box::new(NavBack),
        "nav.forward" => Box::new(NavForward),
        "window.project" => Box::new(ToggleProject),
        "window.commit" => Box::new(ToggleCommit),
        "window.git" => Box::new(ToggleGit),
        "window.run" => Box::new(ToggleRun),
        "window.terminal" => Box::new(ToggleTerminal),
        "window.ai" => Box::new(ToggleAi),
        "window.my_work" => Box::new(ToggleMyWork),
        "window.pull_requests" => Box::new(TogglePullRequests),
        "build.build" => Box::new(Build),
        "test.run_context" => Box::new(RunTests),
        "git.commit" => Box::new(Commit),
        "git.push" => Box::new(Push),
        "git.update" => Box::new(UpdateProject),
        "ai.ask_selection" => Box::new(AskAiSelection),
        "ai.fix_error" => Box::new(FixWithAi),
        "ai.stop_run" => Box::new(StopAiRun),
        "work.start" => Box::new(StartWork),
        "pr.create" => Box::new(CreatePullRequest),
        "editor.close_tab" => Box::new(CloseTab),
        "settings.open" => Box::new(OpenSettings),
        "editor.context_actions" => Box::new(ContextActions),
        _ => return None,
    })
}

/// Adds the keymap's bindings (component bindings such as editor keys stay in place). Double-Shift is handled by the
/// workspace's modifier tracking, not by a key binding. Returns ids that could not be bound.
pub fn bind(keymap: &Keymap, cx: &mut App) -> Vec<String> {
    crate::windows::project::init(cx);
    let mut bindings = Vec::new();
    let mut failed = Vec::new();
    for (id, chord) in keymap.bindings() {
        if chord == Chord::DoubleShift {
            continue;
        }
        let binding = action_for_id(id).ok_or(()).and_then(|action| {
            KeyBinding::load(&chord.to_gpui(), action, None, false, None, cx).map_err(drop)
        });
        match binding {
            Ok(b) => bindings.push(b),
            Err(()) => failed.push(id.to_owned()),
        }
    }
    debug_assert_eq!(
        ACTIONS.len(),
        ACTIONS
            .iter()
            .filter(|a| action_for_id(a.id).is_some())
            .count()
    );
    cx.bind_keys([
        KeyBinding::new("ctrl-s", SaveAll, None),
        KeyBinding::new("ctrl-o", OpenFilePicker, None),
    ]);
    cx.bind_keys(bindings);
    failed
}
