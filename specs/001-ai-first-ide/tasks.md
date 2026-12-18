---

description: "Task list for ChimpIDE — AI-First IDE with Azure DevOps Workflow"
---

# Tasks: AI-First IDE with Azure DevOps Workflow

**Input**: Design documents from `specs/001-ai-first-ide/`

**Prerequisites**: [plan.md](./plan.md), [spec.md](./spec.md), [research.md](./research.md),
[data-model.md](./data-model.md), [contracts/](./contracts/), [quickstart.md](./quickstart.md)

**Tests**: INCLUDED. The constitution makes test-first development non-negotiable
(Principle II): every test task below MUST be written and observed failing before the
implementation tasks that follow it in the same phase.

**Organization**: Tasks are grouped by user story so each story can be implemented, tested, and
demonstrated independently.

## Format: `[ID] [P?] [Story] Description`

- **[P]**: Can run in parallel (different files, no dependency on an incomplete task)
- **[Story]**: User story the task belongs to (US1–US6)
- Paths are relative to the repository root and follow the workspace layout in plan.md
  (`crates/<crate>/src`, `crates/<crate>/tests`, `fixtures/`)

---

## Phase 1: Setup (Shared Infrastructure)

**Purpose**: Workspace, toolchain, CI gates, fixtures, and the GPUI de-risking spike (research R12)

- [X] T001 Create Cargo workspace with members `chimp_core`, `chimp_git`, `chimp_ado`, `chimp_ai`, `chimp_lsp`, `chimp_app` and workspace-level lints (`unsafe_code = "deny"` except `chimp_app`, `clippy::unwrap_used = "deny"` outside tests, `clippy::pedantic` on domain crates) in Cargo.toml
- [X] T002 [P] Pin the Rust toolchain (stable, MSVC target, components rustfmt/clippy/llvm-tools) in rust-toolchain.toml and add rustfmt.toml
- [X] T003 [P] Create crate skeletons with `lib.rs`/`main.rs`, per-crate `thiserror` error enum, and empty `tests/` folders in crates/chimp_core/src/lib.rs, crates/chimp_git/src/lib.rs, crates/chimp_ado/src/lib.rs, crates/chimp_ai/src/lib.rs, crates/chimp_lsp/src/lib.rs, crates/chimp_app/src/main.rs
- [X] T004 [P] Add exact-version pins for `gpui` and `gpui-kit` and shared dependency versions (`serde`, `serde_json`, `toml`, `reqwest` with rustls, `tokio`, `tracing`, `thiserror`, `ulid`, `similar`, `ignore`, `notify`, `nucleo`, `grep-searcher`, `grep-regex`, `lsp-types`, `keyring`, `tree-sitter` + grammars; dev: `wiremock`, `insta`, `tempfile`) under `[workspace.dependencies]` in Cargo.toml
- [ ] T005 [P] Create the CI pipeline (Windows runner): build → `cargo fmt --check` → `cargo clippy --workspace --all-targets -D warnings` → `cargo nextest run` → `cargo llvm-cov` with an 80%-changed-lines gate → footprint tests → artifact size check (≤ 25 MB) in azure-pipelines.yml
- [X] T006 [P] Create the C# fixture solution (library with `SampleLoader` + xUnit test project) in fixtures/dotnet-sample/
- [X] T007 [P] Create the TypeScript fixture project (module + test script emitting JUnit XML) in fixtures/ts-sample/
- [X] T008 [P] Write a generator for the ~5,000-file medium repo fixture (mixed C#/TS/JSON, `.gitignore`, nested folders) in fixtures/generate-medium-repo.ps1
- [X] T009 Spike (research R12): GPUI window with gpui-component dock, virtualized project tree over fixtures/medium-repo, and code editor on a 10,000-line C# file with tree-sitter highlighting in crates/chimp_app/examples/spike.rs
- [X] T010 Spike (research R12): connect the Roslyn language server over stdio for hover and go-to-definition, and record idle private working set, CPU, process count, and cold start against the research R2 budget in crates/chimp_app/examples/spike_lsp.rs and specs/001-ai-first-ide/spike-results.md (if the budget is missed, stop and amend plan.md to the Tauri fallback before Phase 2)

---

## Phase 2: Foundational (Blocking Prerequisites)

**Purpose**: Domain types, config, persistence, redaction, Git basics, LSP plumbing, and the app
shell that every story builds on

**⚠️ CRITICAL**: No user story work can begin until this phase is complete

### Tests for Foundation (write first, must fail)

- [X] T011 [P] Contract tests for `.chimpide/project.toml` parsing: defaults, schema version, unknown-key warning, invalid-value fallback, per-user override merge (exclusions union) per contracts/project-config.md in crates/chimp_core/tests/project_config_contract.rs
- [X] T012 [P] Unit tests for redaction of secrets (API keys, bearer tokens, PATs, connection strings) in log fields and strings in crates/chimp_core/tests/redaction.rs
- [X] T013 [P] Unit tests for append-only JSONL history writer/reader (ordering, partial-line recovery, clear) in crates/chimp_core/tests/history.rs
- [X] T014 [P] Integration tests on real temporary repos for status, diff, stage, commit, branch create/checkout, stash, pull/push against a local bare remote, and `git check-ref-format` validation in crates/chimp_git/tests/basic_ops.rs
- [X] T015 [P] Integration tests for LSP client: initialize/shutdown handshake, hover, definition, lazy start on first file, idle shutdown after the configured timeout (injected clock) using a scripted stub server in crates/chimp_lsp/tests/client.rs
- [X] T016 [P] UI tests (GPUI `TestAppContext`): open fixture project shows tree and editor tab; keymap file override applies; conflicting binding reported per contracts/ui-commands.md in crates/chimp_app/tests/shell.rs
- [X] T017 [P] Footprint/perf test harness (ignored by default, run in CI): launch release binary on fixtures/medium-repo, assert research R2 budgets (≤ 70 MB idle shell / ≤ 100 MB with a 10K-line file open, ≤ 0.5% CPU, 1 process, ≤ 1.2 s to window, ≤ 10 s ready to search) in crates/chimp_app/tests/footprint.rs (first run: window 0.57 s median, idle shell 61.0 MB, 10K-line file 76.2 MB, CPU ≤ 0.04%, 1 process; language servers off via `CHIMPIDE_LANGUAGE_SERVERS=off`; "ready to search" budget added with Search Everywhere)

### Implementation for Foundation

- [X] T018 [P] Implement `ProjectConfig` with validation and defaults for data-model.md `ProjectConfig.branch_naming`, `ProjectConfig.allowed_commands`, `ProjectConfig.run_budget`, `ProjectConfig.ai_mode`, `ProjectConfig.ai_exclusions`, `ProjectConfig.commit_link_style`, `ProjectConfig.model` (TOML layout per contracts/project-config.md; built-in secrets globs always merged into `ai_exclusions`) in crates/chimp_core/src/config.rs
- [X] T019 [P] Implement `Project` discovery for data-model.md `Project.root_path`, `Project.is_git_repo`, `Project.default_branch`, `Project.ado_link` (Azure Repos URL parsing of `origin`), `Project.ai_instructions` (load first existing file of `instructions_files`) in crates/chimp_core/src/project.rs
- [X] T020 [P] Implement user settings (TOML in `%APPDATA%\ChimpIDE`) and app directories (`%LOCALAPPDATA%\ChimpIDE\{sessions,runs,cache}`) in crates/chimp_core/src/settings.rs
- [X] T021 [P] Implement redaction filter and `tracing` subscriber layer that applies it to every field in crates/chimp_core/src/redact.rs
- [X] T022 [P] Implement append-only JSONL history store in crates/chimp_core/src/history.rs
- [X] T023 [P] Implement Windows Credential Manager secret store wrapper (`keyring`) with `credential_ref` keys in crates/chimp_core/src/secrets.rs
- [X] T024 Implement typed Git CLI runner (spawn, timeout, error mapping, no shell) and basic operations from T014 in crates/chimp_git/src/lib.rs and crates/chimp_git/src/ops.rs
- [X] T025 Implement LSP JSON-RPC stdio transport, server registry (one per language per project), lazy start, idle stop (10 min), and memory reporting in crates/chimp_lsp/src/client.rs and crates/chimp_lsp/src/registry.rs
- [X] T026 [P] Implement language-server acquisition (download to cache on first use, version pin, checksum) for Roslyn LS and `tsgo` with `typescript-language-server` fallback in crates/chimp_lsp/src/servers.rs
- [X] T027 Implement app shell: GPUI window, gpui-component dock with left/bottom/right tool-window areas and serialized layout, status bar (language servers + memory) in crates/chimp_app/src/main.rs and crates/chimp_app/src/workspace.rs (layout + open tabs saved per project in `window_state.rs`; bottom/right regions appear when their first tool window is added; the status bar's language-server entries are filled by T029, which starts the servers)
- [X] T028 Implement project tool window (virtualized tree, gitignore-aware, `notify` watcher) in crates/chimp_app/src/windows/project.rs
- [X] T029 Implement editor tabs over the gpui-component code editor with tree-sitter grammars for C#, TS/TSX, JS, JSON, XML, YAML, Markdown, TOML and LSP diagnostics/completion/hover wiring (FR-001, FR-030) in crates/chimp_app/src/editor/mod.rs (server sync and lifecycle in `language_servers.rs`; diagnostics are pulled when the server offers it (Roslyn) and pushed otherwise; servers install under short `cache\lsp\<cs|tsgo|tsls>` folders and long paths launch via their 8.3 form)
- [X] T030 Implement action registry and keymap loader with JetBrains defaults and user overrides per contracts/ui-commands.md in crates/chimp_app/src/actions.rs and crates/chimp_app/src/keymap.rs (defaults are a const table in keymap.rs rather than a TOML file: one source for ids, titles and keys; Double-Shift is parsed but dispatched by Search Everywhere, US-level)
- [X] T031 Implement Run/Test tool windows: run configured `build.build_command`/`build.test_command`, stream output, parse TRX and JUnit XML, link failures to source (FR-005) in crates/chimp_app/src/windows/run.rs and crates/chimp_core/src/test_results.rs (one Run window holds both: output, compiler problems and failed tests; Run Tests runs the whole `test_command` — per-context runs are not built yet; real `dotnet build`/`dotnet test` output checked by the ignored `test_results_live` test)
- [X] T032 Implement Commit and Git tool windows using chimp_git: status, diff viewer (side-by-side/unified via `similar`), stage, commit, branch switch, pull, push confirmation dialog, stash, rebase/merge conflict view (FR-006) in crates/chimp_app/src/windows/commit.rs and crates/chimp_app/src/windows/git.rs (also repo.rs, diff.rs, windows/diff_view.rs, chimp_git merge.rs; conflicts are resolved by keeping one whole side — no line-by-line merge editor yet; Git commands run in the background and open editors are saved before and re-read after)

**Checkpoint**: Fixture projects open, edit, build, test, and commit; quickstart V0 passes. User
stories can now start.

---

## Phase 3: User Story 1 - Implement a change with the AI agent (Priority: P1) 🎯 MVP

**Goal**: Autonomous AI runs on an isolated worktree with a live step log, approvals for
non-allowed/destructive actions, budgets, Stop, and a single review that merges accepted hunks.

**Independent Test**: Quickstart V1 — on fixtures/dotnet-sample, request a change, let the run
finish without prompts, review, accept, and confirm the build and tests pass on your branch.

### Tests for User Story 1 (write first, must fail)

- [ ] T033 [P] [US1] Contract tests for the Claude Messages client: request body (model, adaptive thinking, effort, task budget beta, fallbacks beta, cache control, compaction beta, `max_tokens`), auth headers (`x-api-key` vs `Authorization: Bearer`), SSE parsing incl. tool-use input deltas, stop reasons `end_turn`/`tool_use`/`max_tokens`/`refusal`/`pause_turn` per contracts/agent-tools.md §1 using wiremock in crates/chimp_ai/tests/claude_contract.rs
- [ ] T034 [P] [US1] Contract tests for every tool schema and input validation (strict schemas, path escape rejection, size limits, `edit_file` not_found/not_unique) per contracts/agent-tools.md §2 in crates/chimp_ai/tests/tools_contract.rs
- [ ] T035 [P] [US1] Table-driven tests for every policy row P1–P8 in each mode, shell-interpreter never matching, destructive patterns not overridable per contracts/agent-tools.md §3 in crates/chimp_ai/tests/policy.rs
- [ ] T036 [P] [US1] Integration tests for worktree lifecycle: create from HEAD on `ai/<id>/<n>`, developer branch untouched during run, apply selected hunks to developer working tree, remove on close, keep for 7 days on `ide_closed` in crates/chimp_git/tests/worktree.rs
- [ ] T037 [P] [US1] Integration tests for the run engine with a scripted fake model server: plan → tool calls → finish; approval pause/resume/deny; budget exceeded; no-progress detection (3 identical failing calls, 5 identical failing test runs); refusal; Stop within 2 s kills child process tree; event ordering and final event guarantee per contracts/agent-tools.md §4 in crates/chimp_ai/tests/run_engine.rs
- [ ] T038 [P] [US1] Unit tests for `AiRun` and `RunReview` state machines (all legal and illegal transitions) in crates/chimp_core/tests/run_state.rs
- [ ] T039 [P] [US1] UI tests: plan shown before start and auto-starts if untouched; live step log; approval dialog shows exact program/args/cwd; review view per-file/per-hunk accept; follow-up continues same run in crates/chimp_app/tests/ai_run_ui.rs

### Implementation for User Story 1

- [ ] T040 [P] [US1] Implement `AiPlan`/`PlanStep` with data-model.md `AiPlan.status` and `AiPlan.unmapped_criteria` in crates/chimp_core/src/plan.rs
- [ ] T041 [P] [US1] Implement `AiRun`, `RunStep`, `ApprovalRequest` with data-model.md `AiRun.status`, `AiRun.stop_reason`, `AiRun.budget`, `AiRun.mode`, `AiRun.run_branch`, `ApprovalRequest.kind`, `ApprovalRequest.decision` and the AiRun transition table in crates/chimp_core/src/run.rs
- [ ] T042 [P] [US1] Implement `RunReview`/`FileDiff` with data-model.md `RunReview.decisions`, `RunReview.conflicts`, `RunReview.outcome` in crates/chimp_core/src/review.rs
- [ ] T043 [P] [US1] Implement `TaskSession` and `ContextItem` with data-model.md `TaskSession.status` transitions and `ContextItem.kind` (excluded paths rejected per `ProjectConfig.ai_exclusions`) in crates/chimp_core/src/session.rs
- [ ] T044 [US1] Implement git worktree create/remove, run-branch naming, hunk-level apply to the developer working tree, and overlap/conflict detection in crates/chimp_git/src/worktree.rs and crates/chimp_git/src/apply.rs
- [ ] T045 [US1] Implement Claude Messages client over reqwest with SSE streaming, eager tool-input accumulation, schema validation of parsed inputs, beta headers, retries on 429/5xx, and credential sources (API key from secret store, or `ant auth print-credentials --access-token`) in crates/chimp_ai/src/claude.rs
- [ ] T046 [US1] Implement stable system-prompt builder (role → project instructions → tool rules; no volatile data) and first-message context renderer from `TaskSession.context_items`, with insta snapshots, in crates/chimp_ai/src/prompt.rs
- [ ] T047 [P] [US1] Implement file and search tools (`list_files`, `search_code`, `read_file`, `edit_file`, `write_file`, `delete_file`) confined to the worktree in crates/chimp_ai/src/tools/files.rs
- [ ] T048 [P] [US1] Implement `run_command` (no shell, structured program/args, timeout, process-tree kill, output tail with middle elision, TRX/JUnit summary) in crates/chimp_ai/src/tools/command.rs
- [ ] T049 [P] [US1] Implement `report_plan` and `finish_run` tools in crates/chimp_ai/src/tools/control.rs
- [ ] T050 [US1] Implement policy engine (P1–P8, allow-list matching on program + args prefix per `ProjectConfig.allowed_commands`, destructive patterns, per-run "approve for this run" grants) in crates/chimp_ai/src/policy.rs
- [ ] T051 [US1] Implement run engine: manual tool-use loop, parallel tool results in one message, budgets (`ProjectConfig.run_budget` steps/minutes/tokens), no-progress detection, Stop, approval pause/resume, compaction-safe history, event channel + JSONL persistence in crates/chimp_ai/src/engine.rs
- [ ] T052 [US1] Implement AI panel: prompt input, context chips (add/remove, FR-011), plan editor, live step log, budget meter, Stop action (`ai.stop_run`) in crates/chimp_app/src/windows/ai_panel.rs
- [ ] T053 [US1] Implement approval dialog (Approve once / Approve for this run / Deny) in crates/chimp_app/src/windows/approval.rs
- [ ] T054 [US1] Implement run review view: full diff against developer branch, per-file/per-hunk accept/reject, summary and build/test results, conflicts, Accept / Reject / Continue with follow-up in crates/chimp_app/src/windows/run_review.rs
- [ ] T055 [US1] Implement "Ask AI" entry points (`ai.ask_selection`, `ai.fix_error` on selection, diagnostic, failing test) and Alt+Enter context actions (FR-012) in crates/chimp_app/src/editor/ai_actions.rs
- [ ] T056 [US1] Implement Settings → AI: credential setup (browser sign-in via `ant auth login` or API key into secret store), model, mode (FR-010c), budgets, exclusions view (FR-029), session history clear (FR-014) in crates/chimp_app/src/windows/settings_ai.rs
- [ ] T057 [US1] Implement startup recovery: runs with `stop_reason = ide_closed` reappear for review; expired worktrees (> 7 days) are cleaned in crates/chimp_ai/src/recovery.rs

**Checkpoint**: Quickstart V1 passes. MVP is usable as an AI-assisted editor without Azure DevOps.

---

## Phase 4: User Story 2 - Start work from an Azure DevOps work item (Priority: P1)

**Goal**: Sign in to Azure DevOps, list assigned work items, "Start work" creates branch + sets
active state + loads the work item into AI context, and the plan maps acceptance criteria.

**Independent Test**: Quickstart V2 — with one assigned work item, Start work yields a correctly
named branch, active state in Azure DevOps, and a plan referencing each acceptance criterion.

### Tests for User Story 2 (write first, must fail)

- [ ] T058 [P] [US2] Contract tests for auth: Entra auth-code + PKCE loopback flow (token exchange, refresh), PAT basic auth, 401 → `expired`, 403 message surfacing per contracts/azure-devops.md in crates/chimp_ado/tests/auth_contract.rs
- [ ] T059 [P] [US2] Contract tests for profile, projects, WIQL query, batch get work items with relations, work item type states, PATCH state with `test /rev`, comments GET/POST, branch artifact link, repositories per contracts/azure-devops.md in crates/chimp_ado/tests/work_items_contract.rs
- [ ] T060 [P] [US2] Integration test for Start work orchestration: dirty working tree prompts stash/commit/cancel; existing branch name offers checkout/rename; work item update before branch create with revert on branch failure; no partial state on 403 in crates/chimp_app/tests/start_work.rs
- [ ] T061 [P] [US2] Unit tests for branch name rendering from `ProjectConfig.branch_naming` / bug template (slug rules, ref validity) and plan↔criteria mapping (unmapped flagged) in crates/chimp_core/tests/start_work_rules.rs

### Implementation for User Story 2

- [ ] T062 [P] [US2] Implement `AzureDevOpsConnection` with data-model.md `AzureDevOpsConnection.auth_kind`, `AzureDevOpsConnection.status`, `AzureDevOpsConnection.credential_ref` (secret only in the secret store, FR-028) in crates/chimp_ado/src/connection.rs
- [ ] T063 [P] [US2] Implement `WorkItem` read model with data-model.md `WorkItem.state_category` (from type states), `WorkItem.description`/`WorkItem.acceptance_criteria` HTML→Markdown, `WorkItem.rev` in crates/chimp_ado/src/models/work_item.rs
- [ ] T064 [US2] Implement Entra ID auth-code + PKCE flow with system browser and loopback listener, token refresh, and PAT fallback in crates/chimp_ado/src/auth.rs
- [ ] T065 [US2] Implement HTTP client (retries/backoff, error mapping per contracts/azure-devops.md error contract) and work item endpoints (WIQL, get, states, PATCH, comments, artifact link, projects, repositories, profile) in crates/chimp_ado/src/client.rs and crates/chimp_ado/src/work_items.rs
- [ ] T066 [US2] Implement Start work orchestration (state change → branch from default → artifact link → session with pinned work item context) and branch-name rendering in crates/chimp_core/src/start_work.rs and crates/chimp_app/src/workflows/start_work.rs
- [ ] T067 [US2] Implement My Work tool window (`window.my_work`): grouped by state, filters by project/team/iteration/state/type, open by ID, Start work action in crates/chimp_app/src/windows/my_work.rs
- [ ] T068 [US2] Implement work item detail view: fields, description, acceptance criteria, comments, links, post comment, change state (FR-019) in crates/chimp_app/src/windows/work_item.rs
- [ ] T069 [US2] Add read-only ADO agent tool `get_work_item` and plan↔criteria mapping in `report_plan` handling (unmapped criteria flagged; ask clarifying questions when no description/criteria) in crates/chimp_ai/src/tools/ado.rs and crates/chimp_ai/src/engine.rs
- [ ] T070 [US2] Implement Settings → Azure DevOps (connect organizations, sign in/out, PAT entry, project link override) in crates/chimp_app/src/windows/settings_ado.rs

**Checkpoint**: Quickstart V2 passes; US1 still passes on its own.

---

## Phase 5: User Story 3 - Open a pull request linked to the work item (Priority: P2)

**Goal**: AI-drafted commit messages and PR title/description, push-with-preview, PR creation
linked to the work item.

**Independent Test**: Quickstart V3 — create a PR from the IDE and verify target branch and work
item link in Azure DevOps.

### Tests for User Story 3 (write first, must fail)

- [ ] T071 [P] [US3] Contract tests for create PR (`workItemRefs`, `reviewers`, `isDraft`) and repository lookup per contracts/azure-devops.md in crates/chimp_ado/tests/pr_create_contract.rs
- [ ] T072 [P] [US3] Snapshot tests (insta) for commit message and PR description prompts and renderers, including `#<id>` link per `ProjectConfig.commit_link_style` in crates/chimp_ai/tests/drafting.rs
- [ ] T073 [P] [US3] UI tests: nothing submitted until Confirm; unpushed branch shows push preview first; success shows PR link in crates/chimp_app/tests/create_pr_ui.rs

### Implementation for User Story 3

- [ ] T074 [P] [US3] Implement `PullRequest` read model and local `PullRequestDraft` with data-model.md `PullRequest.status`, `PullRequest.is_draft`, `PullRequest.work_items`, `PullRequest.reviewers`, `PullRequest.merge_status`, `PullRequest.policy_status` in crates/chimp_ado/src/models/pull_request.rs
- [ ] T075 [US3] Implement create-PR and repository endpoints in crates/chimp_ado/src/pull_requests.rs
- [ ] T076 [US3] Implement single-shot drafting calls (commit message from staged diff + work item; PR title/description: summary, changes, testing, linked item; reviewer suggestions from recent file authors) at effort `low` in crates/chimp_ai/src/drafting.rs
- [ ] T077 [US3] Add AI-drafted commit message to the Commit tool window with `commit_link_style` handling (FR-020) in crates/chimp_app/src/windows/commit.rs
- [ ] T078 [US3] Implement Create Pull Request dialog (`pr.create`): commits and diff vs target, editable draft, reviewers, draft toggle, push preview, submit, link to session (TaskSession → `in_review`) in crates/chimp_app/src/windows/create_pr.rs

**Checkpoint**: Quickstart V3 passes; US1 and US2 still pass.

---

## Phase 6: User Story 4 - Respond to PR feedback and pipeline results (Priority: P2)

**Goal**: PR list with status, inline comment threads in the editor, AI-addressed comments via
runs, pipeline failure details with AI explanation, and notifications within 2 minutes.

**Independent Test**: Quickstart V4 — on a PR with a comment and a failed pipeline, address the
comment via AI and view the failure explanation without leaving the IDE.

### Tests for User Story 4 (write first, must fail)

- [ ] T079 [P] [US4] Contract tests for list PRs (creator/reviewer), threads GET/POST/PATCH, comments POST, policy evaluations, builds by branch/PR, build timeline, log tail per contracts/azure-devops.md in crates/chimp_ado/tests/pr_feedback_contract.rs
- [ ] T080 [P] [US4] Unit tests for the poller: 60 s cadence, 5-min backoff after 15 min unfocused, immediate refresh on focus, change detection since data-model.md `PullRequest.last_seen_at` (injected clock) in crates/chimp_ado/tests/poller.rs
- [ ] T081 [P] [US4] UI tests: thread rendered at its line with author/status; reply/resolve; "Fix with AI" starts a run and the draft reply is posted only on confirm; pipeline failure panel shows step and log lines in crates/chimp_app/tests/pr_feedback_ui.rs

### Implementation for User Story 4

- [ ] T082 [P] [US4] Implement `CommentThread` model with data-model.md `CommentThread.status`, `CommentThread.line_range`, `CommentThread.file_path` in crates/chimp_ado/src/models/thread.rs
- [ ] T083 [P] [US4] Implement `PipelineRun` model with data-model.md `PipelineRun.status`, `PipelineRun.result`, `PipelineRun.failed_steps` (timeline issues + last 400 log lines) in crates/chimp_ado/src/models/pipeline.rs
- [ ] T084 [US4] Implement PR list, threads, policy evaluation, builds, timeline, and log endpoints in crates/chimp_ado/src/pull_requests.rs and crates/chimp_ado/src/builds.rs
- [ ] T085 [US4] Implement poller with notifications (FR-026) in crates/chimp_ado/src/poller.rs and crates/chimp_app/src/notifications.rs
- [ ] T086 [US4] Implement Pull Requests tool window (`window.pull_requests`): my PRs with votes, unresolved count, policy/pipeline status in crates/chimp_app/src/windows/pull_requests.rs
- [ ] T087 [US4] Implement inline thread rendering, reply, resolve, new thread in editor and diff viewer (FR-023) in crates/chimp_app/src/editor/pr_threads.rs
- [ ] T088 [US4] Add read-only agent tools `get_pr_threads` and `get_pipeline_failure`; "Fix with AI" on a thread or pipeline failure starts a run with that context item and drafts a reply in crates/chimp_ai/src/tools/ado.rs and crates/chimp_app/src/workflows/address_feedback.rs
- [ ] T089 [US4] Implement pipeline failure panel with AI explanation (single call, effort `low`) in crates/chimp_app/src/windows/pipeline.rs
- [ ] T090 [US4] Implement PR conflict detection and local rebase/merge offer when the target branch moved in crates/chimp_app/src/workflows/update_pr_branch.rs

**Checkpoint**: Quickstart V4 passes; earlier stories still pass.

---

## Phase 7: User Story 5 - Review a teammate's pull request with AI assistance (Priority: P3)

**Goal**: Reviewer inbox, PR diff with AI summary and risks, inline comments (AI-drafted only
on confirm), and votes.

**Independent Test**: Quickstart V5 — post one inline comment and one vote from the IDE and see
both in Azure DevOps.

### Tests for User Story 5 (write first, must fail)

- [ ] T091 [P] [US5] Contract tests for PR iterations/changes and reviewer vote PUT with values per data-model.md `PullRequest.reviewers` in crates/chimp_ado/tests/review_contract.rs
- [ ] T092 [P] [US5] UI tests: AI summary lists purpose, changes by file, risks; an unedited/unapproved AI-drafted comment is never posted; vote reflected after refresh in crates/chimp_app/tests/review_ui.rs

### Implementation for User Story 5

- [ ] T093 [US5] Implement iterations/changes and vote endpoints, and local fetch of the PR source ref for full-file diffs in crates/chimp_ado/src/pull_requests.rs and crates/chimp_git/src/ops.rs
- [ ] T094 [US5] Implement PR review summary drafting (purpose, per-file changes, risks) in crates/chimp_ai/src/drafting.rs
- [ ] T095 [US5] Implement reviewer inbox section and PR review view: diff viewer, summary panel, linked work item, inline comment composer with AI draft, vote control (FR-024) in crates/chimp_app/src/windows/pr_review.rs

**Checkpoint**: Quickstart V5 passes; earlier stories still pass.

---

## Phase 8: User Story 6 - JetBrains-style navigation and editing ergonomics (Priority: P3)

**Goal**: Search Everywhere over files, symbols, actions, work items, and PRs; go-to-definition,
find usages, rename for C# and TypeScript; keymap parity checks.

**Independent Test**: Quickstart V6 — keyboard-only: find a symbol, jump to definition, list
usages, rename, ask AI about the selection.

### Tests for User Story 6 (write first, must fail)

- [ ] T096 [P] [US6] Integration tests for file index (gitignore, watcher updates), fuzzy ranking, and full-text search over fixtures/medium-repo, including ≤ 100 ms results after keystroke in crates/chimp_core/tests/search.rs
- [ ] T097 [P] [US6] Integration tests (real servers, CI only) for definition, references, rename on fixtures/dotnet-sample and fixtures/ts-sample in crates/chimp_lsp/tests/navigation.rs
- [ ] T098 [P] [US6] Keymap parity test: every default binding checked against an exported JetBrains Windows default keymap; fail when a new action shadows an implemented JetBrains action per contracts/ui-commands.md in crates/chimp_app/tests/keymap_parity.rs

### Implementation for User Story 6

- [ ] T099 [P] [US6] Implement file index (`ignore` + `notify`), fuzzy matcher (`nucleo`), and full-text search (`grep-searcher`) in crates/chimp_core/src/search.rs
- [ ] T100 [P] [US6] Implement LSP definition, references, rename (workspace edits applied through the editor with undo), and workspace symbols in crates/chimp_lsp/src/features.rs
- [ ] T101 [US6] Implement Search Everywhere popup (Shift Shift) with tabs for all, files, symbols, actions, work items, PRs (FR-002) in crates/chimp_app/src/windows/search_everywhere.rs
- [ ] T102 [US6] Wire navigation actions (`nav.definition`, `nav.usages`, `refactor.rename`, `nav.recent_files`, `nav.back`/`nav.forward`, `search.in_files`) and find-usages results window in crates/chimp_app/src/editor/navigation.rs

**Checkpoint**: All six stories pass their quickstart scenarios independently.

---

## Phase 9: Polish & Cross-Cutting Concerns

**Purpose**: Resilience, privacy, footprint, packaging, documentation

- [ ] T103 [P] Offline tests and handling: Azure DevOps and Claude unreachable → local features keep working, clear offline/retry states, nothing queued silently (FR-027) in crates/chimp_app/tests/offline.rs
- [ ] T104 [P] Secret-leak test: fake secrets in `.env` and `appsettings.Development.json`; run AI task, then scan request recordings, session JSONL, and logs for secret values (SC-009) in crates/chimp_ai/tests/secret_leak.rs
- [ ] T105 [P] Large-context guard: AI context selection stays within limits and reports unread files (edge case) in crates/chimp_ai/src/context_budget.rs
- [ ] T106 Footprint pass: profile idle allocations, trim tree-sitter grammars loaded at startup (load on demand), verify T017 budgets on CI in crates/chimp_app/src/main.rs
- [ ] T107 [P] Windows packaging: portable zip and per-user installer ≤ 25 MB, code signing hook, first-run setup (Git presence check, credentials) in packaging/windows/
- [ ] T108 [P] User documentation: README (install, sign-in, first run), configuration reference linking contracts/project-config.md, keymap reference in README.md and docs/
- [ ] T109 Run every quickstart.md scenario V0–V7 on a clean Windows 11 machine and record results in specs/001-ai-first-ide/validation-results.md

---

## Dependencies & Execution Order

### Phase Dependencies

- **Setup (Phase 1)**: No dependencies. T009–T010 (spike) gate everything after them: if the
  budget is missed, plan.md is amended before Phase 2.
- **Foundational (Phase 2)**: Depends on Setup. BLOCKS all user stories.
- **User stories (Phases 3–8)**: Depend on Foundational.
- **Polish (Phase 9)**: Depends on the stories being shipped.

### User Story Dependencies

- **US1 (P1)**: After Foundational. No story dependencies. MVP.
- **US2 (P1)**: After Foundational. Uses `TaskSession` (T043) and the run engine (T051) to show
  the plan; testable on its own because Start work (branch, state, context) works without a run.
- **US3 (P2)**: After Foundational; uses commit window (T032). The work-item link uses US2's ADO
  client (T065). Without US2, PRs can still be created unlinked.
- **US4 (P2)**: After US3's PR model/client (T074–T075). "Fix with AI" uses US1's run engine.
- **US5 (P3)**: After US3's PR model/client (T074–T075).
- **US6 (P3)**: After Foundational only. Work item/PR result tabs light up once US2/US3 exist.

### Within Each Story

- Tests first, and they must fail before implementation (Constitution II).
- Models → clients/services → orchestration → UI.
- Commit after each task or logical group; story checkpoint before moving on.

### Parallel Opportunities

- Setup: T002–T008 in parallel after T001.
- Foundational: all test tasks T011–T017 in parallel; T018–T023 in parallel; T026 in parallel
  with T024/T025.
- US1: T033–T039 in parallel; T040–T043 in parallel; T047–T049 in parallel.
- After Foundational, US1, US2 (ADO client parts T058–T065), and US6 can proceed in parallel by
  different developers.

---

## Parallel Example: User Story 1

```text
# Tests first, all together:
Task: "T033 Contract tests for the Claude Messages client in crates/chimp_ai/tests/claude_contract.rs"
Task: "T034 Contract tests for every tool schema in crates/chimp_ai/tests/tools_contract.rs"
Task: "T035 Policy table tests in crates/chimp_ai/tests/policy.rs"
Task: "T036 Worktree lifecycle tests in crates/chimp_git/tests/worktree.rs"
Task: "T037 Run engine tests with fake model in crates/chimp_ai/tests/run_engine.rs"
Task: "T038 Run/review state machine tests in crates/chimp_core/tests/run_state.rs"

# Then domain models together:
Task: "T040 AiPlan in crates/chimp_core/src/plan.rs"
Task: "T041 AiRun in crates/chimp_core/src/run.rs"
Task: "T042 RunReview in crates/chimp_core/src/review.rs"
Task: "T043 TaskSession in crates/chimp_core/src/session.rs"

# Then tools together:
Task: "T047 File tools in crates/chimp_ai/src/tools/files.rs"
Task: "T048 run_command in crates/chimp_ai/src/tools/command.rs"
Task: "T049 Control tools in crates/chimp_ai/src/tools/control.rs"
```

---

## Implementation Strategy

### MVP First (User Story 1 Only)

1. Phase 1 Setup, including the spike decision (T009–T010).
2. Phase 2 Foundational (quickstart V0 passes).
3. Phase 3 User Story 1.
4. **STOP and VALIDATE** with quickstart V1; use it daily on real repositories.

### Incremental Delivery

1. Setup + Foundational → a light editor with Git, build, and test.
2. + US1 → autonomous AI runs (MVP).
3. + US2 → work-item-driven start (the requester's core loop begins in the IDE).
4. + US3 → PRs from the IDE (full delivery loop).
5. + US4 → feedback and pipelines.
6. + US5, US6 → reviewing and JetBrains ergonomics.
7. Polish → packaging and the full quickstart run.

---

## Notes

- [P] = different files, no dependency on an incomplete task.
- Data-model constraints are cited as `data-model.md` `Entity.field`; data-model.md is the
  canonical source for those rules.
- No task may weaken the footprint budgets in research R2 without amending plan.md.
- Live tests against real Claude/Azure DevOps cost money and are opt-in (`CHIMP_LIVE_TESTS=1`).
