# Contract: IDE Actions and Default Keymap

**Owner crate**: `chimp_app` | **Requirements**: FR-002 – FR-006, FR-012, Story 6 | **Research**: R10

Every user-facing operation is a named **action**. Actions appear in Search Everywhere
(FR-002), can be bound to keys, and are the unit tested by UI tests. The default keymap follows
the JetBrains Windows default keymap for equivalent actions. User overrides live in
`%APPDATA%\ChimpIDE\keymap.toml` as `"<action id>" = "<keys>"`.

| Action id | JetBrains equivalent | Default keys | Requirement |
|---|---|---|---|
| `search.everywhere` | Search Everywhere | Shift Shift | FR-002 |
| `search.file` | Go to File | Ctrl+Shift+N | FR-002 |
| `search.symbol` | Go to Symbol | Ctrl+Alt+Shift+N | FR-002 |
| `search.action` | Find Action | Ctrl+Shift+A | FR-002 |
| `search.in_files` | Find in Files | Ctrl+Shift+F | FR-002 |
| `nav.definition` | Go to Declaration | Ctrl+B / Ctrl+Click | FR-003 |
| `nav.usages` | Find Usages | Alt+F7 | FR-003 |
| `refactor.rename` | Rename | Shift+F6 | FR-003 |
| `nav.recent_files` | Recent Files | Ctrl+E | Story 6 |
| `nav.back` / `nav.forward` | Back / Forward | Ctrl+Alt+Left / Ctrl+Alt+Right | Story 6 |
| `window.project` | Project tool window | Alt+1 | FR-001 |
| `window.commit` | Commit tool window | Alt+0 | FR-006 |
| `window.git` | Git tool window | Alt+9 | FR-006 |
| `window.run` | Run tool window | Alt+4 | FR-005 |
| `window.terminal` | Terminal | Alt+F12 | — |
| `window.ai` | AI Assistant | Ctrl+Shift+Space* | FR-007 |
| `window.my_work` | (new) My Work | Alt+W | FR-017 |
| `window.pull_requests` | Pull Requests | Alt+P | FR-022 |
| `build.build` | Build Project | Ctrl+F9 | FR-005 |
| `test.run_context` | Run context configuration | Ctrl+Shift+F10 | FR-005 |
| `git.commit` | Commit | Ctrl+K | FR-006 |
| `git.push` | Push | Ctrl+Shift+K | FR-006 |
| `git.update` | Update Project (pull) | Ctrl+T | FR-006 |
| `ai.ask_selection` | (new) Ask AI about selection | Ctrl+Shift+Enter | FR-012 |
| `ai.fix_error` | (new) Fix with AI (on error, test failure, PR comment, pipeline failure) | Alt+Shift+Enter | FR-012 |
| `ai.stop_run` | (new) Stop AI run | Ctrl+F2 | FR-010b |
| `work.start` | (new) Start work on work item | — (context menu, My Work) | FR-018 |
| `pr.create` | Create Pull Request | — (Git menu, Commit window) | FR-021 |
| `editor.close_tab` | Close tab | Ctrl+F4 | FR-001 |
| `settings.open` | Settings | Ctrl+Alt+S | FR-004 |

**Rules**

- An override that duplicates another binding shows a conflict and does not apply silently.
- Alt+Enter keeps its JetBrains meaning, Show Context Actions (`editor.context_actions`), and
  lists the AI actions for the item under the caret.
- Bindings for actions marked "(new)" and those marked `*` are provisional. A keymap test MUST
  check every default binding against an export of the JetBrains Windows default keymap and fail
  if a new action shadows a JetBrains action that this IDE also implements; Story 6 muscle memory
  takes priority over new actions.
