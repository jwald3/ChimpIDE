# Contract: AI Agent Tools, Policy, and Run Events

**Owner crate**: `chimp_ai` | **Requirements**: FR-007 – FR-015, FR-032 | **Research**: R3

This contract defines (1) the tools the IDE exposes to the model, (2) the policy that decides
whether each call runs, pauses for approval, or is blocked, and (3) the event stream the UI
consumes. Contract tests MUST cover every tool's schema, every policy row, and every event type.

---

## 1. Model request shape (per turn)

| Setting | Value |
|---|---|
| Endpoint | `POST https://api.anthropic.com/v1/messages` (streaming SSE) |
| Model | `ProjectConfig.model`, default `claude-opus-5-5` |
| Thinking | `{type: "adaptive"}` |
| Effort | `output_config.effort`: `high` for runs, `low` for quick asks |
| Task budget | `output_config.task_budget: {type: "tokens", total: run_budget.max_tokens}` (beta `task-budgets-2026-03-13`) |
| Fallbacks | `fallbacks: "default"` (beta `server-side-fallback-2026-07-01`) |
| Caching | top-level `cache_control: {type: "ephemeral"}`; prefix order: tools → system → messages |
| Compaction | beta `compact-2026-01-12` on runs; full `response.content` appended every turn |
| `max_tokens` | 64000 (streaming) |
| Auth header | `x-api-key` (API key) or `Authorization: Bearer` (OAuth access token) |

**System prompt composition** (stable; no timestamps or IDs): product role and rules → project AI
instructions (FR-015) → tool-usage rules (paths are relative to the worktree root; prefer
`edit_file` over `write_file`; run tests before finishing). Volatile context (work item, selected
files, errors) is sent in the first user message, after the cache breakpoint.

**Stop-reason handling** (checked before any tool runs): `end_turn` → run complete;
`tool_use` → execute tools; `max_tokens` → re-request continuation, never execute a truncated
tool input; `refusal` → stop run with `stop_reason = refused` and show `stop_details`;
`pause_turn` → resend to continue.

---

## 2. Tools

All client tools declare `strict: true` and `eager_input_streaming: true`. Parsed inputs are
validated against the schema before execution; invalid input returns `tool_result` with
`is_error: true` and a message. All `path` values are relative to the run's worktree root;
absolute paths, `..` escapes, and symlinks leaving the root are rejected (FR-013).

| Tool | Input | Output | Side effects |
|---|---|---|---|
| `list_files` | `{path?: string, glob?: string, max_results?: int ≤ 2000}` | Paths (gitignore-aware) | none |
| `search_code` | `{pattern: string, is_regex: bool, glob?: string, max_results?: int ≤ 500}` | `path:line: text` matches | none |
| `read_file` | `{path: string, start_line?: int, end_line?: int}` | File text with line numbers; files > 2,000 lines return a requested range only | none |
| `edit_file` | `{path: string, old_text: string, new_text: string}` | `ok` or error (`not_found`, `not_unique`) | Writes in worktree |
| `write_file` | `{path: string, content: string}` | `ok` | Creates/overwrites in worktree |
| `delete_file` | `{path: string}` | `ok` | Deletes in worktree |
| `run_command` | `{program: string, args: string[], timeout_s?: int ≤ 1800}` | exit code, stdout/stderr tail (≤ 30 KB, middle elided), parsed test summary if recognized | Runs in worktree |
| `get_work_item` | `{id: int}` | Work item fields as Markdown | none (read-only ADO) |
| `get_pr_threads` | `{pr_id: int}` | Threads with file/line anchors | none (read-only ADO) |
| `get_pipeline_failure` | `{build_id: int}` | Failed steps + error lines | none (read-only ADO) |
| `report_plan` | `{steps: PlanStep[], unmapped_criteria: string[]}` | `approved` / `edited: <plan>` / `rejected` | Emits plan to UI |
| `finish_run` | `{summary: string}` | `ok` | Ends the run → `ready_for_review` |

The model has **no** tool to push, commit, change work items, post comments, or create PRs.
Those are developer-initiated UI actions (Stories 2–5) that may use AI-drafted text, which
satisfies "pushes and Azure DevOps writes MUST NOT be pre-approvable" by construction.

---

## 3. Policy decisions

Evaluated for every `run_command`, file tool, and context read. Decision ∈ {`allow`, `ask`,
`block`}.

| # | Condition | `autonomous` | `approve_commands` | `approve_everything` |
|---|---|---|---|---|
| P1 | File read/list/search inside worktree, path not excluded | allow | allow | allow |
| P2 | File read of an excluded path (secrets patterns) | block | block | block |
| P3 | Any path outside worktree root | ask (shown as out-of-project read) | ask | ask |
| P4 | File write/edit/delete inside worktree | allow | allow | ask |
| P5 | `run_command` matching `allowed_commands` | allow | ask | ask |
| P6 | `run_command` not matching `allowed_commands` | ask | ask | ask |
| P7 | `run_command` matching a destructive pattern | ask (red warning) | ask | ask |
| P8 | Network tools in commands (`curl`, `Invoke-WebRequest`, `git push`, `git remote`) | ask | ask | ask |

**Command matching**: rules match on `program` (exact, case-insensitive, `.exe` optional) plus an
optional argument prefix, e.g. `{program: "dotnet", args_prefix: ["test"]}`. Shell interpreters
(`cmd`, `powershell`, `pwsh`, `bash`, `sh`) never match an allow rule; they always fall under
P6 so a shell cannot launder a disallowed command.

**Destructive patterns** (P7, not overridable): `git push`, `git reset --hard`, `git clean`,
`git checkout -- .` outside worktree, `git branch -D`, `rm`/`del`/`Remove-Item` with recursive
flags, `format`, `rmdir /s`, any command whose working directory resolves outside the worktree.

**Approval UX**: an `ask` pauses the run (`awaiting_approval`) and shows the exact program,
args, and working directory. Options: Approve once / Approve for this run (same program + args
prefix) / Deny (returns `is_error` result "denied by developer" to the model).

---

## 4. Run events (UI contract)

The run engine publishes ordered events on a channel the UI subscribes to; the same events are
appended to the session JSONL (FR-014).

| Event | Payload |
|---|---|
| `RunStarted` | run_id, plan, budget, worktree_path |
| `ModelText` | run_id, markdown delta (streamed) |
| `ToolCallStarted` | run_id, step, tool, input summary |
| `ToolCallFinished` | run_id, step, is_error, result summary, duration |
| `FileChanged` | run_id, path, change kind |
| `ApprovalRequested` | run_id, ApprovalRequest |
| `ApprovalResolved` | run_id, decision |
| `BudgetWarning` | run_id, which budget, % used (at 80%) |
| `RunStopped` | run_id, stop_reason, summary? |
| `RunReadyForReview` | run_id, summary, diff stats, last build/test result |

**Guarantees**: events for one run are delivered in order; `RunStopped` or `RunReadyForReview`
is always the final event; Stop (FR-010b) takes effect within 2 s (in-flight HTTP request is
cancelled, running child process tree is terminated).
