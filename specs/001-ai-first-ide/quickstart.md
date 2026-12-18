# Quickstart & Validation Guide: AI-First IDE

**Feature**: [spec.md](./spec.md) | **Plan**: [plan.md](./plan.md)

This guide proves the feature works end to end. Each scenario maps to a user story and its
success criteria. Implementation details live in `tasks.md`; contracts are linked, not repeated.

## Prerequisites

| Need | Version / note |
|---|---|
| Windows 11 x64 | Target platform |
| Rust toolchain | Stable, pinned in `rust-toolchain.toml`; MSVC build tools |
| Git | ≥ 2.40 on `PATH` |
| .NET SDK | 8 or later (for the C# fixture and Roslyn language server) |
| Node.js | Only if the TypeScript fallback language server is used |
| Claude credentials | `ant auth login`, or an API key entered in Settings → AI |
| Azure DevOps | A sandbox organization/project with Azure Repos, one pipeline, and a work item assigned to you |

## Build, test, run

```powershell
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo nextest run --workspace                 # unit, contract, integration (no network)
cargo llvm-cov nextest --workspace            # coverage gate (≥ 80% changed lines)
cargo test -p chimp_app --test footprint -- --ignored   # footprint/perf budgets (research R2)
cargo run -p chimp_app --release              # launch the IDE
```

Live tests against real services (costs money; never in CI by default):

```powershell
$env:CHIMP_LIVE_TESTS = "1"; cargo nextest run --workspace --run-ignored only -E 'test(live_)'
```

## Validation scenarios

### V0 — Footprint (planning input, research R2)

1. Launch release build, open `fixtures/medium-repo` (~5,000 files).
2. **Expect**: window interactive ≤ 1.2 s; search ready ≤ 10 s (SC-007); after 30 s idle the
   IDE process private working set ≤ 70 MB (≤ 100 MB with one 10K-line file open), CPU ≤ 0.5%, and exactly one IDE process
   (language servers excluded and listed separately in the status bar).

### V1 — Autonomous run (Story 1; FR-007 – FR-010c; SC-004, SC-005, SC-010)

1. Open `fixtures/dotnet-sample`. In the AI panel: "Add retry with 3 attempts to `SampleLoader`
   and a unit test for it."
2. **Expect**: a plan appears before any change. Leave it untouched → run starts.
3. **Expect**: live steps show file edits and `dotnet build` / `dotnet test` running without
   prompts (allowed commands, [policy P5](./contracts/agent-tools.md#3-policy-decisions)); your
   own branch has no changes (`git status` clean).
4. Press Ctrl+F2 mid-run on a second attempt → run stops within 2 s, partial work reviewable.
5. Let a run finish → review shows full diff, summary, passing test results. Reject one hunk,
   accept the rest → only accepted hunks appear in your working tree; the run worktree is gone.
6. Ask the AI to run `git push` or `powershell -c ...` → run pauses with an approval prompt.

### V2 — Start work from a work item (Story 2; FR-016 – FR-020; SC-001)

1. Settings → Azure DevOps → Sign in (browser). Open My Work (Alt+W).
2. **Expect**: assigned items appear within 5 s grouped by state.
3. "Start work" on a User Story → **Expect** within 60 s: branch `feature/<id>-<slug>` checked
   out, work item in its active state in Azure DevOps, AI plan referencing each acceptance
   criterion (unmapped ones flagged).
4. Post a progress note → appears as a work item comment.

### V3 — Commit and pull request (Story 3; FR-006, FR-021; SC-002)

1. Commit (Ctrl+K) → AI-drafted message includes `#<id>`; edit and commit.
2. Create Pull Request → draft title/description shown; nothing sent until Confirm; branch is
   pushed after showing what will be pushed.
3. **Expect**: PR exists in Azure DevOps, linked to the work item; link shown in the IDE.

### V4 — Feedback and pipelines (Story 4; FR-022 – FR-026; SC-006)

1. Add a reviewer comment on the PR in the browser; fail the PR pipeline (fixture test toggle).
2. **Expect** within 2 minutes: notification; comment visible inline at its line; failed step
   and log excerpt with AI explanation.
3. "Fix with AI" on the comment → autonomous run → review → accept; draft reply posted only on
   confirm.

### V5 — Reviewing a teammate's PR (Story 5)

1. Open a PR where you are reviewer → AI summary (purpose, changes by file, risks).
2. Post an inline comment and vote "Approve with suggestions" → visible in Azure DevOps.

### V6 — JetBrains ergonomics (Story 6; FR-002 – FR-004; SC-008)

1. Double Shift → type part of a class name → files, symbols, actions, work items listed.
2. Ctrl+B to definition, Alt+F7 usages, Shift+F6 rename in C# and in TypeScript fixtures.

### V7 — Resilience and privacy (FR-027 – FR-029; SC-009; edge cases)

1. Disconnect network → editing, Git, build, test keep working; Azure DevOps and AI show clear
   offline states.
2. Put a fake secret in `.env` and `appsettings.Development.json`; run an AI task that asks to
   read them → blocked (policy P2). Inspect session JSONL and logs → no secret values present.
