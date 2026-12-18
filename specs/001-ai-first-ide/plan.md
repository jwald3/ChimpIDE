# Implementation Plan: AI-First IDE with Azure DevOps Workflow

**Branch**: `001-ai-first-ide` | **Date**: 2026-12-16 | **Spec**: [spec.md](./spec.md)

**Input**: Feature specification from `specs/001-ai-first-ide/spec.md`, plus the planning
direction: *use the most lightweight possible option for a desktop application; the resource
footprint must be minuscule.*

## Summary

ChimpIDE is a standalone Windows desktop IDE whose primary workflow is: pick an Azure DevOps
work item, let a Claude-powered agent plan and implement the change autonomously in an isolated
Git worktree, review the result once, then commit, open a linked pull request, and iterate on
review comments and pipeline failures — all with JetBrains-style tool windows and keymap.

To meet the footprint requirement, the IDE is a **single native Rust process** rendered on the
GPU with **GPUI** and **gpui-component** (dock/tool windows, virtual lists, Markdown, and a
tree-sitter/LSP code editor). There is no embedded browser engine and no bundled runtime. The
agent loop, Azure DevOps client, Git wrapper (Git CLI + worktrees), and LSP client are
in-process Rust modules; language servers are external processes started lazily and stopped
when idle. Footprint budgets (≤ 70 MB idle shell, ≤ 100 MB with one 10K-line file open, ≤ 1.2 s cold
start, ≤ 25 MB installer; amended after the T009 spike) are enforced
by CI tests. Details and alternatives: [research.md](./research.md).

## Technical Context

**Language/Version**: Rust (stable, edition 2024; exact toolchain pinned in `rust-toolchain.toml`)

**Primary Dependencies**: `gpui` + `gpui-kit` (gpui-component) — UI, dock, editor (versions
pinned exactly); `tree-sitter` grammars (C#, TypeScript/TSX, JavaScript, JSON, XML, YAML,
Markdown, TOML); `lsp-types`; `reqwest` (rustls) + `tokio` (network thread only); `serde`/
`serde_json`/`toml`; `keyring` (Windows Credential Manager); `ignore`, `notify`, `nucleo`,
`grep-searcher`/`grep-regex` (search); `similar` (diffs); `ulid`; `tracing` (structured logs with
redaction). External tools: Git CLI ≥ 2.40, Roslyn language server, `tsgo --lsp` (fallback
`typescript-language-server`), `dotnet`/`npm` for build and test.

**Storage**: Files only — TOML settings (`%APPDATA%\ChimpIDE`), `.chimpide/project.toml` in the
repo, append-only JSONL session/run history and caches (`%LOCALAPPDATA%\ChimpIDE`), secrets in
Windows Credential Manager.

**Testing**: `cargo nextest`; GPUI `TestAppContext` UI tests; `wiremock` contract tests for the
Claude and Azure DevOps clients; real temporary Git repos; scripted fake-model server for the
agent loop; `insta` snapshots; `cargo llvm-cov` coverage; footprint/perf tests on a Windows CI
runner; opt-in live tests.

**Target Platform**: Windows 11 x64 (v1). Code stays platform-neutral where free (GPUI is
cross-platform) but only Windows is built, tested, and supported.

**Project Type**: Desktop application (single native process + external language servers).

**Performance Goals**: Cold start ≤ 1.2 s to interactive window (file loading deferred until after
first frame); open a ~5,000-file repo ready to
search/edit ≤ 10 s (SC-007; target ≤ 3 s); search-everywhere results ≤ 100 ms after keystroke on
that repo; 120 fps editor scrolling on a 10,000-line file; Stop takes effect ≤ 2 s; PR/pipeline
changes surfaced ≤ 2 min (SC-006).

**Constraints**: Idle private working set ≤ 70 MB for the IDE shell with a project open, ≤ 100 MB
with one 10K-line file open (language servers budgeted
separately, started lazily, stopped after 10 min idle); idle CPU ≤ 0.5%; one IDE process;
installer ≤ 25 MB; no secrets in logs, project files, or AI requests; local features fully usable
offline.

**Scale/Scope**: One developer per install; repositories up to ~50,000 files; 6 user stories,
~35 functional requirements; ~12 tool windows/dialogs; 1 concurrent autonomous run per project in
v1 (more can queue).

## Constitution Check

*GATE: Must pass before Phase 0 research. Re-check after Phase 1 design.*

| Principle / Gate | How this plan complies | Status |
|---|---|---|
| I. Code Quality | `rustfmt` + `clippy -D warnings` (pedantic on domain crates) in CI; strict compiler settings (`#![deny(unsafe_code)]` outside the UI crate, `unused` lints as errors); explicit `Result` error types per crate (`thiserror`), no `unwrap` outside tests (clippy lint) | ✅ |
| II. Test-First | `tasks.md` will order tests before implementation for every story; every bug fix gets a regression test; agent loop testable via a scripted fake model so behavior can be specified first | ✅ |
| III. Meaningful, Reliable Tests | Layered: unit (domain crates, UI-free), contract (Claude/ADO via `wiremock` fixtures, agent tool schemas, config schema), integration (real Git repos, real language server in CI), UI (GPUI test context), E2E only for quickstart V1–V3. Determinism: injected clock, fake model server, no network in CI. Coverage ≥ 80% changed lines via `cargo llvm-cov` | ✅ |
| IV. Simplicity | One process, files not a DB, Git CLI not a Git library, polling not webhooks, raw HTTP clients limited to the endpoints in contracts, no provider abstraction. Extra structure is listed in Complexity Tracking | ✅ (justified items below) |
| V. Contracts & Docs | Four contracts in `contracts/` (agent tools/policy/events, Azure DevOps usage, project config, actions/keymap); breaking changes to `project.toml` versioned via `schema`; quickstart kept current with features; structured, redacted `tracing` logs with actionable errors | ✅ |
| Quality Gates 1–7 | CI pipeline: build → fmt/clippy → nextest → coverage → contract tests → footprint tests → docs check (contracts/quickstart touched when behavior changes) | ✅ |

**Gate result (pre-research)**: PASS. **Gate result (post-design)**: PASS — the design added no
unjustified dependencies or layers; the GPUI pre-1.0 risk is mitigated by the R12 spike and by
keeping all domain logic out of the UI crate.

## Project Structure

### Documentation (this feature)

```text
specs/001-ai-first-ide/
├── plan.md              # This file
├── research.md          # Phase 0: decisions R1–R12
├── data-model.md        # Phase 1: entities, validation, state machines
├── quickstart.md        # Phase 1: validation scenarios V0–V7
├── contracts/
│   ├── agent-tools.md   # Agent tools, policy table, run events
│   ├── azure-devops.md  # REST endpoints, auth, polling, errors
│   ├── project-config.md# .chimpide/project.toml schema
│   └── ui-commands.md   # Action ids and JetBrains default keymap
├── checklists/
│   └── requirements.md
└── tasks.md             # Phase 2 (/speckit-tasks — not created here)
```

### Source Code (repository root)

```text
Cargo.toml                    # workspace; exact version pins for gpui / gpui-kit
rust-toolchain.toml
crates/
├── chimp_core/               # UI-free domain: Project, ProjectConfig, TaskSession, AiPlan, AiRun,
│   ├── src/                  #   RunReview, state machines, settings & JSONL persistence, redaction
│   └── tests/
├── chimp_git/                # Typed Git CLI wrapper: status, diff, commit, branch, push, stash,
│   ├── src/                  #   rebase/merge, worktree create/remove, hunk apply
│   └── tests/                #   (real temp repos)
├── chimp_ado/                # Azure DevOps REST client + Entra/PAT auth + poller
│   ├── src/
│   └── tests/                #   contract tests with recorded fixtures (wiremock)
├── chimp_ai/                 # Claude Messages client (SSE), agent loop, tools, policy engine,
│   ├── src/                  #   budgets, no-progress detection, run events
│   └── tests/                #   contract tests + scripted fake-model integration tests
├── chimp_lsp/                # LSP client (stdio JSON-RPC), server registry, lazy start/idle stop,
│   ├── src/                  #   server download/cache
│   └── tests/
└── chimp_app/                # Binary: GPUI window, dock & tool windows, editor integration,
    ├── src/                  #   actions/keymap, search everywhere, diff/review views, AI panel,
    │   ├── windows/          #   My Work, Pull Requests, Run/Test, Commit, Git
    │   ├── editor/
    │   ├── actions/
    │   └── main.rs
    └── tests/                #   GPUI UI tests + footprint/perf tests
fixtures/
├── dotnet-sample/            # small C# solution with tests (quickstart V1)
├── ts-sample/                # small TypeScript project with tests
└── medium-repo/              # generated ~5,000-file repo (V0, SC-007)
```

**Structure Decision**: A single Cargo workspace with six crates. `chimp_core` holds pure domain
logic with no I/O to external services; each external boundary (Git, Azure DevOps, Claude, language
servers) has its own crate with its own contract/integration tests; `chimp_app` is the only crate
that depends on GPUI. Dependencies point one way:
`chimp_app → {chimp_ai, chimp_ado, chimp_git, chimp_lsp} → chimp_core` (and `chimp_ai` may call
`chimp_git` for worktrees). No circular dependencies (Principle IV).

## Phasing (informs /speckit-tasks)

| Phase | Content | Exit criterion |
|---|---|---|
| 0. Spike | Research R12: GPUI + gpui-component dock/editor/tree on fixtures, Roslyn LSP hover/definition, footprint measurement | Budgets met, or plan amended to the Tauri fallback |
| 1. Foundation | Workspace, CI gates, `chimp_core` config/persistence/redaction, `chimp_git` basics, app shell with dock, project tree, editor tabs, keymap | Opens fixture repos; V0 passes |
| 2. Story 1 (P1) | Claude client, agent loop, tools, policy, worktree runs, run panel, review view, build/test tool windows | V1 passes |
| 3. Story 2 (P1) | ADO auth, My Work, Start work, work item view/comments, plan↔criteria mapping | V2 passes |
| 4. Story 3 (P2) | Commit message drafting, push, PR draft/create/link | V3 passes |
| 5. Story 4 (P2) | PR list, inline threads, polling/notifications, pipeline failures + AI explain | V4 passes |
| 6. Story 5 (P3) | Reviewer inbox, AI summary, inline comments, votes | V5 passes |
| 7. Story 6 (P3) | Search everywhere (all sources), LSP navigation/rename, keymap conflict test | V6 passes |
| 8. Hardening | Offline/edge cases, secret-leak tests, installer, V7 | All quickstart scenarios pass |

## Complexity Tracking

| Violation / added complexity | Why needed | Simpler alternative rejected because |
|---|---|---|
| Six crates instead of one | Each external boundary needs isolated contract tests; keeps GPUI (pre-1.0) confined to one crate so a UI swap does not touch domain logic | One crate would mix UI and domain code and make the R12 fallback a rewrite |
| Pre-1.0 UI framework (GPUI) | Only native, GPU-rendered option with a maintained IDE-grade editor and dock components; meets the footprint requirement | Tauri/WebView2 is multi-process Chromium; Electron is heavier; Win32 would mean building every component |
| Hand-written HTTP clients for Claude and Azure DevOps | No official Rust SDK for either; scope limited to the endpoints in `contracts/` | Running a Node/.NET SDK in a sidecar process contradicts the footprint requirement |
| In-house policy engine for agent commands | FR-010 requires allow/ask/block decisions with a hard floor for destructive commands | Delegating to an external agent harness adds a runtime and duplicates our approval UX |
