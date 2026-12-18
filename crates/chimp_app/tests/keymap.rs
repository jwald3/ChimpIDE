//! Keymap model (contracts/ui-commands.md): defaults, user overrides, conflicts.

use chimp_app::keymap::{ACTIONS, Chord, Keymap, KeymapProblem, parse_keys};

fn chord(keys: &str) -> Chord {
    parse_keys(keys).unwrap_or_else(|e| panic!("{keys}: {e}"))
}

#[test]
fn every_contract_action_is_defined_once() {
    let ids: Vec<_> = ACTIONS.iter().map(|a| a.id).collect();
    for id in [
        "search.everywhere",
        "search.file",
        "search.symbol",
        "search.action",
        "search.in_files",
        "nav.definition",
        "nav.usages",
        "refactor.rename",
        "nav.recent_files",
        "nav.back",
        "nav.forward",
        "window.project",
        "window.commit",
        "window.git",
        "window.run",
        "window.terminal",
        "window.ai",
        "window.my_work",
        "window.pull_requests",
        "build.build",
        "test.run_context",
        "git.commit",
        "git.push",
        "git.update",
        "ai.ask_selection",
        "ai.fix_error",
        "ai.stop_run",
        "work.start",
        "pr.create",
        "editor.close_tab",
        "settings.open",
        "editor.context_actions",
    ] {
        assert_eq!(ids.iter().filter(|i| **i == id).count(), 1, "{id}");
    }
}

#[test]
fn key_parsing_normalizes_to_gpui_syntax() {
    assert_eq!(chord("Ctrl+Shift+N").to_gpui(), "ctrl-shift-n");
    assert_eq!(
        chord("shift+ctrl+n").to_gpui(),
        "ctrl-shift-n",
        "modifier order is canonical"
    );
    assert_eq!(chord("Ctrl+Alt+Left").to_gpui(), "ctrl-alt-left");
    assert_eq!(chord("Alt+F7").to_gpui(), "alt-f7");
    assert_eq!(chord("Alt+1").to_gpui(), "alt-1");
    assert_eq!(chord("Ctrl+Shift+Space").to_gpui(), "ctrl-shift-space");
    assert_eq!(chord("Alt+Shift+Enter").to_gpui(), "alt-shift-enter");
    assert_eq!(chord("Shift Shift"), Chord::DoubleShift);
    for bad in [
        "",
        "Ctrl+",
        "Ctrl+Shift",
        "Hyper+X",
        "Ctrl+Click",
        "Ctrl+NotAKey",
    ] {
        assert!(parse_keys(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn defaults_follow_jetbrains_windows_keymap() {
    let km = Keymap::load(None);
    assert_eq!(km.problems(), &[] as &[KeymapProblem]);
    let keys = |id: &str| {
        km.keys_for(id)
            .iter()
            .map(Chord::to_gpui)
            .collect::<Vec<_>>()
    };
    assert_eq!(keys("search.file"), vec!["ctrl-shift-n"]);
    assert_eq!(
        keys("nav.definition"),
        vec!["ctrl-b"],
        "Ctrl+Click is a mouse gesture, not a key"
    );
    assert_eq!(keys("window.project"), vec!["alt-1"]);
    assert_eq!(keys("git.commit"), vec!["ctrl-k"]);
    assert_eq!(keys("editor.context_actions"), vec!["alt-enter"]);
    assert_eq!(km.keys_for("search.everywhere"), &[Chord::DoubleShift]);
    assert!(km.keys_for("work.start").is_empty(), "menu-only action");
}

#[test]
fn defaults_have_no_duplicate_bindings() {
    let km = Keymap::load(None);
    let mut seen = std::collections::HashMap::new();
    for (action, chord) in km.bindings() {
        if let Some(other) = seen.insert(chord.clone(), action) {
            panic!("{chord:?} bound to both {other} and {action}");
        }
    }
}

#[test]
fn user_override_replaces_default() {
    let km = Keymap::load(Some("\"search.file\" = \"Ctrl+Alt+O\"\n"));
    assert_eq!(km.problems(), &[] as &[KeymapProblem]);
    assert_eq!(km.keys_for("search.file"), &[chord("Ctrl+Alt+O")]);
    assert_eq!(km.action_for(&chord("Ctrl+Alt+O")), Some("search.file"));
    assert_eq!(
        km.action_for(&chord("Ctrl+Shift+N")),
        None,
        "old binding released"
    );
}

#[test]
fn empty_override_unbinds() {
    let km = Keymap::load(Some("\"git.push\" = \"\"\n"));
    assert!(km.keys_for("git.push").is_empty());
    assert_eq!(km.problems(), &[] as &[KeymapProblem]);
}

#[test]
fn conflicting_override_is_reported_and_not_applied() {
    let km = Keymap::load(Some("\"git.push\" = \"Ctrl+K\"\n"));
    assert_eq!(
        km.keys_for("git.push"),
        &[chord("Ctrl+Shift+K")],
        "default kept"
    );
    assert_eq!(km.action_for(&chord("Ctrl+K")), Some("git.commit"));
    assert_eq!(
        km.problems(),
        &[KeymapProblem::Conflict {
            action: "git.push".into(),
            keys: "ctrl-k".into(),
            bound_to: "git.commit".into(),
        }]
    );
}

#[test]
fn override_may_take_keys_released_by_another_override() {
    // git.commit moves away from Ctrl+K, so git.push may take it.
    let km = Keymap::load(Some(
        "\"git.commit\" = \"Ctrl+Alt+K\"\n\"git.push\" = \"Ctrl+K\"\n",
    ));
    assert_eq!(km.problems(), &[] as &[KeymapProblem]);
    assert_eq!(km.action_for(&chord("Ctrl+K")), Some("git.push"));
}

#[test]
fn bad_entries_are_reported() {
    let km = Keymap::load(Some(
        "\"no.such\" = \"Ctrl+Q\"\n\"git.push\" = \"Ctrl+\"\n\"git.update\" = 5\n",
    ));
    let problems = km.problems();
    assert_eq!(problems.len(), 3, "{problems:?}");
    assert!(problems.contains(&KeymapProblem::UnknownAction("no.such".into())));
    assert_eq!(km.keys_for("git.push"), &[chord("Ctrl+Shift+K")]);
    assert_eq!(km.keys_for("git.update"), &[chord("Ctrl+T")]);
}

#[test]
fn unreadable_file_is_one_problem_and_defaults() {
    let km = Keymap::load(Some("not = [toml"));
    assert_eq!(km.problems().len(), 1);
    assert_eq!(km.keys_for("search.file"), &[chord("Ctrl+Shift+N")]);
}
