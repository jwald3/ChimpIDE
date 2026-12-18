# Phase 0 Research: AI-First IDE with Azure DevOps Workflow

**Feature**: [spec.md](./spec.md) | **Plan**: [plan.md](./plan.md) | **Date**: 2026-12-16

Planning input from the requester: *"Use the most lightweight possible option for a desktop
application. I want its resource footprint to be minuscule."* Every decision below is weighed
first against footprint (idle memory, process count, install size, idle CPU), then against
delivery risk.

---

## R1. Desktop application technology

**Decision**: Native Rust application on **GPUI** (Apache-2.0, the GPU-rendered UI framework
from the Zed editor, released as a standalone crate on 2026-12-09) with **gpui-component**
(`gpui-kit`, Apache-2.0) for the dock layout, tool windows, virtual lists, Markdown rendering,
and code editor.

**Rationale**:

- One native process, no embedded browser engine. UI is drawn by the GPU (DirectX on Windows),
  so idle memory is the app's own data structures plus a small render pipeline.
- gpui-component already provides what a JetBrains-style shell needs: a dock with resizable
  panels, draggable tabs, nested splits, edge docks and serializable layout (= tool windows);
  virtual lists/tables for large trees and result lists; Markdown rendering for the AI panel;
  and a code editor with tree-sitter highlighting and LSP diagnostics/completion/hover that is
  stable at 200K-line files. This satisfies FR-031 ("built on an existing open-source editor
  core") without writing an editor.
- Proven at IDE scale: GPUI renders every pixel of Zed.
- Same language for UI and all back-end work (Git, Azure DevOps, AI agent, LSP), so there is no
  IPC bridge between a UI runtime and a core runtime.

**Alternatives considered**:

| Option | Footprint | Why not chosen |
|---|---|---|
| Tauri 2 + CodeMirror 6 (WebView2) | Small installer (~5–10 MB), but WebView2 is several Chromium processes; reports range from ~40 MB main-process to 150 MB+ once helper processes are summed | Multi-process browser engine contradicts "minuscule". **Kept as fallback** if the GPUI spike (R12) fails. |
| Electron + Monaco | 150–300 MB+ idle, 80 MB+ installer | Heaviest option. |
| Lapce (fork) on Floem | Native, light | Last stable release v0.4.6 (Jan 2026); community reports of hangs/crashes; forking a whole editor carries its maintenance. Floem's own status unconfirmed. |
| Fork of Zed | Native, light, very complete | GPL/AGPL editor crates; forking a large, fast-moving product is the opposite of "simplest design" (Principle IV). We take only its Apache-2.0 UI framework. |
| Win32 + Scintilla | Lightest of all (Notepad++-class) | Building docked tool windows, diff/merge views, and rich Markdown chat in raw Win32 is very costly; no reuse. |
| .NET Avalonia + AvaloniaEdit | ~100–300 MB idle (managed runtime) | Heavier than native Rust; diff/merge view and LSP client must be built anyway. |

**Risk**: GPUI is pre-1.0 with no stated API-stability promise. Mitigation: pin exact versions
of `gpui` / `gpui-kit`; keep all domain logic in UI-free crates (see plan structure) so a UI
toolkit swap would replace only `chimp_app`; run the R12 spike before committing.

---

## R2. Footprint budget and how it is enforced

**Decision**: Footprint is a tested, CI-enforced requirement:

| Metric | Budget | Measured by |
|---|---|---|
| Idle private working set, IDE process only, project open, no file open, no run active | ≤ 70 MB | Perf test: open fixture repo, wait 30 s, read process counters |
| Idle private working set, as above with one 10,000-line file open | ≤ 100 MB | Same perf test |
| Idle CPU | ≤ 0.5% averaged over 60 s | Same perf test |
| Process count while idle (excluding language servers and `git`) | 1 | Same perf test |
| Cold start to interactive window (file loading deferred until after first frame) | ≤ 1.2 s | Perf test timer |
| Installer / portable zip size | ≤ 25 MB | CI artifact size check |
| Open ~5,000-file repo, ready to search and edit (SC-007) | ≤ 10 s, target ≤ 3 s | Perf test on fixture repo |

**Amendment (2026-12-17, after the T009 spike, see [spike-results.md](./spike-results.md))**: the
original single ≤ 80 MB / ≤ 1 s budget was split into shell vs. open-content limits and cold start
relaxed to ≤ 1.2 s. Measured GPUI shell: 59–61 MB, 1.1–1.2 s; Tauri/Electron alternatives start
higher, so the stack is kept.

**Rationale**: "Minuscule" has to be measurable to be testable (Constitution Principle I/III).
Language servers dominate memory in any IDE (the C# server alone can take hundreds of MB), so
they are budgeted separately and controlled by lifecycle rules (R5) instead of being excluded
silently.

**Alternatives considered**: No budget, optimize later — rejected; footprint regressions are
cheap to prevent and expensive to remove.

---

## R3. AI agent: harness and Claude integration

**Decision**: Own the agent loop in Rust as a **manual Messages API tool-use loop** over raw
HTTPS (streaming SSE), executing every tool locally inside the run's Git worktree.

- **Model**: `claude-opus-5-5` by default (configurable per project in settings).
- **Thinking/effort**: adaptive thinking; `output_config.effort` set explicitly (`high` for
  autonomous runs, `low` for quick in-editor asks such as "explain this"). Opus 5.5's default
  effort is `medium`, so it is always set explicitly.
- **Streaming**: all agent requests stream; client-defined tools set `eager_input_streaming`,
  and every parsed tool input is validated against its schema before execution; `max_tokens`
  and `refusal` stop reasons are checked before running tools.
- **Run budget (FR-010a)**: the API's task budget (`output_config.task_budget`, beta
  `task-budgets-2026-03-13`) lets the model pace itself; the client also enforces hard step and
  wall-clock limits and repeated-failure detection.
- **Refusals**: server-side fallbacks enabled (`fallbacks: "default"`, beta
  `server-side-fallback-2026-07-01`); a refusal that still ends a run stops it with the reason.
- **Prompt caching**: top-level automatic caching; stable prefix order (tool list → system prompt
  with project instructions → conversation), no timestamps or IDs in the prefix.
- **Long runs**: server-side compaction (beta `compact-2026-01-12`) for runs that approach the
  threshold; full `response.content` is appended each turn so compaction blocks are preserved.
- **Tools**: a small fixed set defined in [contracts/agent-tools.md](./contracts/agent-tools.md):
  file view/edit/create, search, list, `run_command` with structured `{program, args}`, and
  read-only context tools (work item, PR threads, pipeline log). No raw shell string tool, so the
  allow-list policy (FR-010) is checked against a parsed program name and arguments.

**Rationale**:

- The spec requires a human-in-the-loop policy engine (pause for pushes, Azure DevOps writes,
  non-allowed or destructive commands), local execution in an isolated worktree, and a live step
  log. The manual loop is the documented choice when approvals, custom logging and conditional
  execution are needed.
- Footprint: an in-process loop adds only HTTP and JSON handling. The Claude Agent SDK or Claude
  Code headless mode would add a Node.js runtime process (tens of MB) during every run and a
  dependency on a separate install.
- Managed Agents run tools in an Anthropic-hosted container; this product must edit and build
  the developer's local checkout, so hosted execution does not fit v1.
- There is no official Rust SDK, so raw HTTP is the sanctioned path. The client is a thin,
  contract-tested module (`chimp_ai::claude`).

**Alternatives considered**: Claude Agent SDK / Claude Code headless subprocess (rejected:
footprint and external runtime, and its permission model would duplicate ours); Managed Agents
(rejected: remote execution); a provider-neutral abstraction layer (rejected: YAGNI; one
provider in v1, the client is isolated in one module).

---

## R4. Authentication and secrets

**Decision**:

- **Claude**: API key or OAuth access token stored in **Windows Credential Manager** (via the
  `keyring` crate). Setup offers two paths: browser sign-in (`ant auth login`, after which the IDE
  obtains short-lived access tokens with `ant auth print-credentials --access-token` and sends
  them as `Authorization: Bearer`) or pasting an API key (sent as `x-api-key`).
- **Azure DevOps**: Microsoft Entra ID sign-in with the authorization-code + PKCE flow in the
  system browser and a loopback redirect, scoped to the Azure DevOps resource; refresh token in
  Credential Manager. Personal access token as fallback (spec assumption).
- Secrets never enter logs, project files, or AI context (FR-028); log and context writers pass
  through a redaction filter that is unit-tested.

**Rationale**: OS credential store is the spec requirement; browser-based OAuth avoids handling
passwords; no extra auth runtime (MSAL) is needed for a public-client PKCE flow.

**Alternatives considered**: MSAL native libraries (heavier, C++/.NET dependency); storing tokens
in an encrypted file (reinvents the OS store).

---

## R5. Language support (FR-030) and language-server lifecycle

**Decision**: A small in-house LSP client (`chimp_lsp`, JSON-RPC over stdio using the
`lsp-types` crate) drives external servers:

- **C#/.NET**: the Roslyn language server (`Microsoft.CodeAnalysis.LanguageServer`, as shipped
  for the C# VS Code extension). `csharp-ls` is the configurable lighter alternative.
- **TypeScript/JavaScript**: the native TypeScript language server (`tsgo --lsp`, the Go port of
  the TypeScript compiler) when available; `typescript-language-server` (Node) as fallback.
- **Lifecycle**: servers start lazily on the first file of that language, one per language per
  project, and shut down after 10 minutes without use; a status-bar item shows running servers
  and their memory.
- **Build/test**: `dotnet build` / `dotnet test` (TRX results parsed) and the project's
  `package.json` scripts (test results parsed from JUnit XML where configured).
- **Other languages**: tree-sitter highlighting only (FR-030).

**Rationale**: Reuses mature language tooling (spec assumption) instead of writing analysis;
lazy start and idle shutdown keep memory low when the developer is only reviewing or chatting.

**Alternatives considered**: Bundling language servers in the installer (rejected: would
multiply installer size; servers are downloaded on first use into the user cache instead).

---

## R6. Git integration and run isolation

**Decision**: Use the installed **Git CLI** (≥ 2.40) through a typed wrapper (`chimp_git`) for
all operations. Each autonomous run gets its own **`git worktree`** on a branch
`ai/<work-item-id-or-session>/<run-n>` under `%LOCALAPPDATA%\ChimpIDE\runs\<run-id>`, created from
the developer's current HEAD. Accepting a run review applies the selected hunks to the
developer's branch as a working-tree change (then normal commit flow); the worktree is removed
after accept/reject (kept for 7 days if the IDE closed mid-run).

**Rationale**: Worktrees give true isolation with almost no disk cost (shared object store) and
satisfy FR-009 exactly. The Git CLI has complete feature parity (worktree, rebase, credential
helpers already configured for Azure Repos) and adds nothing to the binary.

**Alternatives considered**: `gix` / libgit2 (larger binary, incomplete rebase/worktree
coverage); copying the repo to a temp folder (slow, large).

---

## R7. Azure DevOps integration

**Decision**: Direct Azure DevOps REST API (v7.1) client in `chimp_ado` over HTTPS, covering only
the endpoints listed in [contracts/azure-devops.md](./contracts/azure-devops.md). Polling every
60 s (only while the IDE window is open, and only for the developer's active PRs) satisfies
the 2-minute notification target (FR-026, SC-006) without webhooks or a server component.

**Rationale**: No .NET client library in a Rust app; the REST surface needed is small and
stable; polling a handful of PRs is negligible load.

**Alternatives considered**: Service hooks / webhooks (needs a public endpoint — not possible for
a desktop app); the Azure DevOps MCP server (adds a Node process and an indirection).

---

## R8. Local storage

**Decision**: Plain files, no database:

- User settings and keymap: TOML in `%APPDATA%\ChimpIDE\`.
- Project settings (allowed commands, budgets, branch naming, exclusions, AI instructions):
  `.chimpide/project.toml` in the repository ([contracts/project-config.md](./contracts/project-config.md)).
  Project AI instructions are read from `CLAUDE.md` / `AGENTS.md` / `.chimpide/instructions.md`
  if present (FR-015).
- Session and run history (FR-014): append-only JSONL per task session in
  `%LOCALAPPDATA%\ChimpIDE\sessions\`.
- Caches (file index, language-server downloads): `%LOCALAPPDATA%\ChimpIDE\cache\`.

**Rationale**: Nothing here needs queries or concurrency beyond append; files are inspectable and
add no dependency (Principle IV).

**Alternatives considered**: SQLite (adds a dependency and ~1 MB; reconsider if history search is
needed later).

---

## R9. Search everywhere and code search

**Decision**: File index built with the `ignore` crate (respects `.gitignore`) and kept current
with a file watcher (`notify`); fuzzy matching with `nucleo`. Full-text search via the ripgrep
library crates (`grep-searcher`, `grep-regex`). Symbols come from LSP `workspace/symbol`.
Actions, work items and PRs come from in-memory registries/caches.

**Rationale**: Same engines as the fastest editors; no persistent index on disk to maintain.

---

## R10. Keymap

**Decision**: Ship a default keymap matching JetBrains' Windows default ("$default") bindings for
the supported actions (e.g., Double Shift = Search Everywhere, Ctrl+B = Go to Declaration,
Alt+F7 = Find Usages, Shift+F6 = Rename, Ctrl+E = Recent Files, Alt+1 = Project tool window,
Alt+9 = Git/Commit, Ctrl+K = Commit). Bindings live in a TOML file the user can override.
Full table: [contracts/ui-commands.md](./contracts/ui-commands.md).

---

## R11. Testing and quality tooling

**Decision**:

- Unit/integration: `cargo nextest`; GPUI's `TestAppContext` for UI behavior tests.
- Contract tests: recorded fixtures plus a local mock HTTP server (`wiremock`) for the Claude and
  Azure DevOps clients; JSON schema checks for every agent tool definition.
- Git tests: real temporary repositories (no mocking of Git).
- Agent loop tests: a scripted fake model server that returns canned tool-use sequences, so the
  policy engine, budgets, stop and failure detection are deterministic (Principle III).
- Snapshot tests for rendered prompts and PR descriptions: `insta`.
- Coverage: `cargo llvm-cov`, gate ≥ 80% on changed lines (Constitution Quality Gate 4).
- Lint/format: `cargo fmt --check`, `cargo clippy -- -D warnings` with `clippy::pedantic` on
  domain crates.
- Perf/footprint tests (R2) run in CI on a Windows runner.
- Optional, manual: live end-to-end tests against a sandbox Azure DevOps project and the real
  Claude API, gated behind an environment variable and never run in CI by default (cost).

---

## R12. De-risking spike (first task of implementation)

**Decision**: Before building features, a 2–3 day spike must show, on Windows 11:

1. A GPUI window with gpui-component dock, project tree (5,000-file fixture), and the code
   editor open on a 10,000-line C# file with tree-sitter highlighting.
2. A Roslyn language server connected via `chimp_lsp` with hover and go-to-definition.
3. Idle private working set measured against the R2 budget.

If (1)–(3) fail the budget or the components are not usable, switch to the fallback
(Tauri 2 + CodeMirror 6, R1) and amend this plan before continuing.

---

## Resolved unknowns

All Technical Context items in [plan.md](./plan.md) are resolved above; none remain marked
NEEDS CLARIFICATION.

## Sources

- [Zed: GPUI gets its own repository](https://zed.dev/blog/gpui-own-repository)
- [gpui-component (Longbridge)](https://github.com/longbridge/gpui-component)
- [Lapce releases](https://www.github.com/lapce/lapce/releases)
- [Tauri issue on WebView2 memory](https://github.com/tauri-apps/tauri/issues/5889)
- [Tauri vs Electron 2026 comparison](https://tech-insider.org/tauri-vs-electron-2026/)
