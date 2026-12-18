//! Classic JetBrains top menu bar ribbon (`File`, `Edit`, `View`, `Navigate`, `Refactor`,
//! `Build`, `Git`, `AI`, `Azure DevOps`, `Help`) built over `gpui_kit::component::menu::AppMenuBar`.

use gpui_kit::component::GlobalState;
use gpui_kit::{App, Menu, MenuItem};

use crate::actions::{
    AskAiSelection, Build, CloseTab, Commit, ContextActions, CreatePullRequest, FindUsages,
    FixWithAi, GoToDefinition, NavBack, NavForward, OpenFilePicker, OpenFolder, OpenSettings, Push,
    QuitApp, RecentFiles, Rename, RunTests, RunUnified, SaveAll, SearchAction, SearchEverywhere,
    SearchFile, SearchInFiles, SearchSymbol, StartWork, StopAiRun, ToggleAi, ToggleCommit,
    ToggleFeedback, ToggleGit, ToggleMyWork, ToggleProject, TogglePullRequests, ToggleRun,
    ToggleTerminal, UpdateProject,
};

/// Registers the full JetBrains-style application menus into `GlobalState` for `AppMenuBar`.
pub fn install_menus(cx: &mut App) {
    let menus = vec![
        Menu {
            name: "File".into(),
            items: vec![
                MenuItem::action("Open Folder...", OpenFolder),
                MenuItem::action("Open File...", OpenFilePicker),
                MenuItem::action("Recent Files", RecentFiles),
                MenuItem::separator(),
                MenuItem::action("Save All", SaveAll),
                MenuItem::action("Close Active Tab", CloseTab),
                MenuItem::separator(),
                MenuItem::action("Settings / Preferences...", OpenSettings),
                MenuItem::separator(),
                MenuItem::action("Exit", QuitApp),
            ],
            disabled: false,
        },
        Menu {
            name: "Edit".into(),
            items: vec![
                MenuItem::action("Search Everywhere", SearchEverywhere),
                MenuItem::action("Find in Files...", SearchInFiles),
                MenuItem::action("Find Action...", SearchAction),
                MenuItem::separator(),
                MenuItem::action("Show Context Actions", ContextActions),
            ],
            disabled: false,
        },
        Menu {
            name: "View".into(),
            items: vec![
                MenuItem::submenu(Menu {
                    name: "Tool Windows".into(),
                    items: vec![
                        MenuItem::action("Project", ToggleProject),
                        MenuItem::action("Commit", ToggleCommit),
                        MenuItem::action("Run", ToggleRun),
                        MenuItem::action("Terminal", ToggleTerminal),
                        MenuItem::action("Git", ToggleGit),
                        MenuItem::separator(),
                        MenuItem::action("AI Assistant", ToggleAi),
                        MenuItem::action("Feedback Inbox", ToggleFeedback),
                        MenuItem::action("My Work", ToggleMyWork),
                        MenuItem::action("Pull Requests", TogglePullRequests),
                    ],
                    disabled: false,
                }),
                MenuItem::separator(),
                MenuItem::action("Recent Files", RecentFiles),
            ],
            disabled: false,
        },
        Menu {
            name: "Navigate".into(),
            items: vec![
                MenuItem::action("Search Everywhere", SearchEverywhere),
                MenuItem::action("File...", SearchFile),
                MenuItem::action("Symbol...", SearchSymbol),
                MenuItem::action("Action...", SearchAction),
                MenuItem::separator(),
                MenuItem::action("Declaration or Usages", GoToDefinition),
                MenuItem::action("Find Usages", FindUsages),
                MenuItem::separator(),
                MenuItem::action("Back", NavBack),
                MenuItem::action("Forward", NavForward),
            ],
            disabled: false,
        },
        Menu {
            name: "Refactor".into(),
            items: vec![
                MenuItem::action("Rename...", Rename),
                MenuItem::separator(),
                MenuItem::action("Fix Error with AI", FixWithAi),
            ],
            disabled: false,
        },
        Menu {
            name: "Build".into(),
            items: vec![
                MenuItem::action("Build Project", Build),
                MenuItem::action("Run Tests", RunTests),
                MenuItem::action("Run Unified App (API + UI)", RunUnified),
                MenuItem::separator(),
                MenuItem::action("Run Tool Window", ToggleRun),
                MenuItem::action("Terminal", ToggleTerminal),
            ],
            disabled: false,
        },
        Menu {
            name: "Git".into(),
            items: vec![
                MenuItem::action("Commit...", Commit),
                MenuItem::action("Push...", Push),
                MenuItem::action("Update Project (Pull)", UpdateProject),
                MenuItem::separator(),
                MenuItem::action("Create Pull Request...", CreatePullRequest),
                MenuItem::action("Git Tool Window", ToggleGit),
            ],
            disabled: false,
        },
        Menu {
            name: "AI".into(),
            items: vec![
                MenuItem::action("AI Assistant", ToggleAi),
                MenuItem::action("Feedback Inbox", ToggleFeedback),
                MenuItem::action("Ask AI about Selection", AskAiSelection),
                MenuItem::action("Fix Error with AI", FixWithAi),
                MenuItem::separator(),
                MenuItem::action("Stop Active AI Run", StopAiRun),
                MenuItem::separator(),
                MenuItem::action("AI Settings...", OpenSettings),
            ],
            disabled: false,
        },
        Menu {
            name: "Azure DevOps".into(),
            items: vec![
                MenuItem::action("My Work (Work Items)", ToggleMyWork),
                MenuItem::action("Start Work on Item...", StartWork),
                MenuItem::separator(),
                MenuItem::action("Pull Requests", TogglePullRequests),
                MenuItem::action("Create Pull Request...", CreatePullRequest),
                MenuItem::separator(),
                MenuItem::action("Azure DevOps Settings...", OpenSettings),
            ],
            disabled: false,
        },
        Menu {
            name: "Help".into(),
            items: vec![
                MenuItem::action("Find Action...", SearchAction),
                MenuItem::action("Settings / Preferences...", OpenSettings),
            ],
            disabled: false,
        },
    ];

    let owned = menus.into_iter().map(Menu::owned).collect();
    GlobalState::global_mut(cx).set_app_menus(owned);
}
