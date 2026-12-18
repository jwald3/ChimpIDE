//! Action table and keymap (contracts/ui-commands.md). Pure data and rules; `actions.rs` turns
//! the result into GPUI key bindings.
//!
//! User overrides live in `%APPDATA%\ChimpIDE\keymap.toml` as `"<action id>" = "<keys>"`.
//! An override replaces that action's default keys; `""` unbinds it. An override whose keys are
//! already bound to another action is reported and not applied.

use std::collections::BTreeMap;

/// One IDE action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActionInfo {
    /// Stable id used in keymap files and Search Everywhere.
    pub id: &'static str,
    /// Name shown to the user.
    pub title: &'static str,
    /// Default keys (JetBrains Windows keymap), in `Ctrl+Shift+N` notation.
    pub default_keys: &'static [&'static str],
}

const fn action(
    id: &'static str,
    title: &'static str,
    default_keys: &'static [&'static str],
) -> ActionInfo {
    ActionInfo {
        id,
        title,
        default_keys,
    }
}

/// Every action, in contract order.
pub const ACTIONS: &[ActionInfo] = &[
    action("search.everywhere", "Search Everywhere", &["Shift Shift"]),
    action("search.file", "Go to File", &["Ctrl+Shift+N"]),
    action("search.symbol", "Go to Symbol", &["Ctrl+Alt+Shift+N"]),
    action("search.action", "Find Action", &["Ctrl+Shift+A"]),
    action("search.in_files", "Find in Files", &["Ctrl+Shift+F"]),
    action("nav.definition", "Go to Declaration", &["Ctrl+B"]),
    action("nav.usages", "Find Usages", &["Alt+F7"]),
    action("refactor.rename", "Rename", &["Shift+F6"]),
    action("nav.recent_files", "Recent Files", &["Ctrl+E"]),
    action("nav.back", "Back", &["Ctrl+Alt+Left"]),
    action("nav.forward", "Forward", &["Ctrl+Alt+Right"]),
    action("window.project", "Project", &["Alt+1"]),
    action("window.commit", "Commit", &["Alt+0"]),
    action("window.git", "Git", &["Alt+9"]),
    action("window.run", "Run", &["Alt+4"]),
    action("window.terminal", "Terminal", &["Alt+F12"]),
    action("window.ai", "AI Assistant", &["Ctrl+Shift+Space"]),
    action("window.my_work", "My Work", &["Alt+W"]),
    action("window.pull_requests", "Pull Requests", &["Alt+P"]),
    action("build.build", "Build Project", &["Ctrl+F9"]),
    action("test.run_context", "Run Tests", &["Ctrl+Shift+F10"]),
    action("git.commit", "Commit", &["Ctrl+K"]),
    action("git.push", "Push", &["Ctrl+Shift+K"]),
    action("git.update", "Update Project", &["Ctrl+T"]),
    action(
        "ai.ask_selection",
        "Ask AI about Selection",
        &["Ctrl+Shift+Enter"],
    ),
    action("ai.fix_error", "Fix with AI", &["Alt+Shift+Enter"]),
    action("ai.stop_run", "Stop AI Run", &["Ctrl+F2"]),
    action("work.start", "Start Work on Work Item", &[]),
    action("pr.create", "Create Pull Request", &[]),
    action("editor.close_tab", "Close Tab", &["Ctrl+F4"]),
    action("settings.open", "Settings", &["Ctrl+Alt+S"]),
    action(
        "editor.context_actions",
        "Show Context Actions",
        &["Alt+Enter"],
    ),
];

/// A key combination.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Chord {
    /// Modifiers plus one key.
    Keys {
        /// Ctrl held.
        ctrl: bool,
        /// Alt held.
        alt: bool,
        /// Shift held.
        shift: bool,
        /// Lower-case key name (`n`, `f7`, `left`, `enter`, ...).
        key: String,
    },
    /// Shift pressed twice (Search Everywhere); detected by the app, not by GPUI bindings.
    DoubleShift,
}

impl Chord {
    /// GPUI keystroke syntax, e.g. `ctrl-shift-n`.
    #[must_use]
    pub fn to_gpui(&self) -> String {
        match self {
            Self::DoubleShift => "shift shift".into(),
            Self::Keys {
                ctrl,
                alt,
                shift,
                key,
            } => {
                let mut out = String::new();
                for (held, name) in [(ctrl, "ctrl-"), (alt, "alt-"), (shift, "shift-")] {
                    if *held {
                        out.push_str(name);
                    }
                }
                out.push_str(key);
                out
            }
        }
    }
}

const NAMED_KEYS: &[&str] = &[
    "left",
    "right",
    "up",
    "down",
    "enter",
    "space",
    "tab",
    "escape",
    "backspace",
    "delete",
    "home",
    "end",
    "pageup",
    "pagedown",
    "insert",
];

fn valid_key(key: &str) -> bool {
    let single = key.len() == 1
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-=[];',./\\`".contains(c));
    let function = key
        .strip_prefix('f')
        .and_then(|n| n.parse::<u8>().ok())
        .is_some_and(|n| (1..=24).contains(&n));
    single || function || NAMED_KEYS.contains(&key)
}

/// Parses `Ctrl+Shift+N`-style keys (case-insensitive, any modifier order) or `Shift Shift`.
///
/// # Errors
/// Empty input, unknown modifiers or keys, a missing key, or mouse gestures.
pub fn parse_keys(text: &str) -> Result<Chord, String> {
    let text = text.trim();
    if text.eq_ignore_ascii_case("shift shift") {
        return Ok(Chord::DoubleShift);
    }
    let (mut ctrl, mut alt, mut shift, mut key) = (false, false, false, None);
    for part in text.split('+').map(|p| p.trim().to_ascii_lowercase()) {
        match part.as_str() {
            "ctrl" | "control" => ctrl = true,
            "alt" => alt = true,
            "shift" => shift = true,
            "" => return Err(format!("`{text}` has an empty key")),
            other if key.is_none() && valid_key(other) => key = Some(other.to_owned()),
            other => return Err(format!("`{other}` is not a key")),
        }
    }
    let key = key.ok_or_else(|| format!("`{text}` names no key"))?;
    Ok(Chord::Keys {
        ctrl,
        alt,
        shift,
        key,
    })
}

/// Something wrong in the user's keymap file; shown in the problems list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeymapProblem {
    /// The file is not valid TOML; defaults are used.
    Unreadable(String),
    /// No action has this id.
    UnknownAction(String),
    /// The keys could not be parsed; the default is kept.
    InvalidKeys {
        /// Action id.
        action: String,
        /// What the user wrote.
        keys: String,
        /// Why it was rejected.
        message: String,
    },
    /// The keys are already bound; the default is kept.
    Conflict {
        /// Action the override was for.
        action: String,
        /// Keys in GPUI syntax.
        keys: String,
        /// Action that keeps the keys.
        bound_to: String,
    },
}

/// Effective bindings after applying user overrides.
#[derive(Debug, Clone)]
pub struct Keymap {
    keys: BTreeMap<&'static str, Vec<Chord>>,
    problems: Vec<KeymapProblem>,
}

impl Keymap {
    /// Defaults plus the user's `keymap.toml` text, if any.
    #[must_use]
    pub fn load(user_toml: Option<&str>) -> Self {
        let mut keys: BTreeMap<&'static str, Vec<Chord>> = ACTIONS
            .iter()
            .map(|a| {
                (
                    a.id,
                    a.default_keys
                        .iter()
                        .filter_map(|k| parse_keys(k).ok())
                        .collect(),
                )
            })
            .collect();
        let mut problems = Vec::new();
        let overrides = user_toml.map_or_else(Vec::new, |text| read_overrides(text, &mut problems));

        // Release every overridden action's defaults first, so overrides can swap keys.
        let defaults: BTreeMap<_, _> = overrides
            .iter()
            .map(|(id, _)| (*id, keys.insert(id, Vec::new()).unwrap_or_default()))
            .collect();
        for (id, chord) in overrides {
            let Some(chord) = chord else { continue };
            match owner(&keys, &chord) {
                Some(other) => {
                    problems.push(KeymapProblem::Conflict {
                        action: id.into(),
                        keys: chord.to_gpui(),
                        bound_to: other.into(),
                    });
                    let restored: Vec<_> = defaults[id]
                        .iter()
                        .filter(|c| owner(&keys, c).is_none())
                        .cloned()
                        .collect();
                    keys.insert(id, restored);
                }
                None => {
                    keys.insert(id, vec![chord]);
                }
            }
        }
        Self { keys, problems }
    }

    /// Keys bound to an action (empty for unknown or unbound actions).
    #[must_use]
    pub fn keys_for(&self, action_id: &str) -> &[Chord] {
        self.keys.get(action_id).map_or(&[], Vec::as_slice)
    }

    /// The action bound to keys.
    #[must_use]
    pub fn action_for(&self, chord: &Chord) -> Option<&'static str> {
        owner(&self.keys, chord)
    }

    /// Every `(action id, keys)` pair.
    #[must_use]
    pub fn bindings(&self) -> Vec<(&'static str, Chord)> {
        self.keys
            .iter()
            .flat_map(|(id, chords)| chords.iter().map(|c| (*id, c.clone())))
            .collect()
    }

    /// Problems found in the user's file.
    #[must_use]
    pub fn problems(&self) -> &[KeymapProblem] {
        &self.problems
    }
}

fn owner(keys: &BTreeMap<&'static str, Vec<Chord>>, chord: &Chord) -> Option<&'static str> {
    keys.iter()
        .find(|(_, chords)| chords.contains(chord))
        .map(|(id, _)| *id)
}

/// `(action id, Some(keys) | None for unbind)` for every valid entry.
fn read_overrides(
    text: &str,
    problems: &mut Vec<KeymapProblem>,
) -> Vec<(&'static str, Option<Chord>)> {
    let table: toml::Table = match text.parse() {
        Ok(t) => t,
        Err(e) => {
            problems.push(KeymapProblem::Unreadable(e.message().to_owned()));
            return Vec::new();
        }
    };
    let mut out = Vec::new();
    for (id, value) in &table {
        let Some(info) = ACTIONS.iter().find(|a| a.id == id) else {
            problems.push(KeymapProblem::UnknownAction(id.clone()));
            continue;
        };
        let invalid = |keys: String, message: String| KeymapProblem::InvalidKeys {
            action: id.clone(),
            keys,
            message,
        };
        match value.as_str() {
            None => problems.push(invalid(value.to_string(), "expected a string".into())),
            Some(keys) if keys.trim().is_empty() => out.push((info.id, None)),
            Some(keys) => match parse_keys(keys) {
                Ok(chord) => out.push((info.id, Some(chord))),
                Err(message) => problems.push(invalid(keys.into(), message)),
            },
        }
    }
    out
}
