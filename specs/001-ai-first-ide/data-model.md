# Data Model: AI-First IDE with Azure DevOps Workflow

**Feature**: [spec.md](./spec.md) | **Plan**: [plan.md](./plan.md) | **Date**: 2026-12-16

Entities are listed with their fields, validation rules (traced to functional requirements), and
state transitions. Storage locations are defined in [research.md](./research.md) R8. Remote
entities (work items, PRs, threads, pipeline runs) are cached read models of Azure DevOps; Azure
DevOps stays the source of truth.

---

## Project

A local folder or Git repository opened in the IDE.

| Field | Type | Notes |
|---|---|---|
| root_path | absolute path | Unique key; must exist and be readable |
| is_git_repo | bool | Detected at open |
| default_branch | string? | From `origin/HEAD`; required for "Start work" |
| ado_link | AdoProjectRef? | Organization + project + repository; inferred from the `origin` remote URL when it is an Azure Repos URL, else set by the developer |
| config | ProjectConfig | From `.chimpide/project.toml` ([contract](./contracts/project-config.md)) merged over defaults |
| ai_instructions | text? | From `CLAUDE.md`, `AGENTS.md`, or `.chimpide/instructions.md` (FR-015) |

**ProjectConfig** (validated on load; invalid file → error banner, defaults used):

| Field | Type | Default | Rule |
|---|---|---|---|
| branch_naming | template | `feature/{id}-{slug}`; bugs `bugfix/{id}-{slug}` | Must contain `{id}`; result must be a valid Git ref name |
| allowed_commands | list of CommandRule | build, test, lint, format for detected stack | FR-010; destructive patterns can never be allowed |
| run_budget | {max_steps, max_minutes, max_tokens} | 200 steps, 45 min, 2M tokens | All > 0 (FR-010a) |
| ai_mode | enum `autonomous` \| `approve_commands` \| `approve_everything` | `autonomous` | FR-032, FR-010c |
| ai_exclusions | glob list | `.env*`, `**/*.pfx`, `**/*.key`, `**/secrets*.json`, `**/appsettings.*.json` | FR-013, FR-029; always includes the built-in secrets set |
| commit_link_style | enum `hash_id` \| `none` | `hash_id` (`#1234` in the message, which Azure Repos links to the work item) | FR-020 |
| model | string | `claude-opus-5-5` | Must be a model the account can use |

---

## AzureDevOpsConnection

| Field | Type | Notes |
|---|---|---|
| organization | string | e.g. `contoso` → `https://dev.azure.com/contoso`; unique key |
| identity | display name + id | From the signed-in profile |
| auth_kind | enum `entra` \| `pat` | FR-016 |
| credential_ref | string | Key into Windows Credential Manager; secret never stored elsewhere (FR-028) |
| status | enum `connected` \| `expired` \| `offline` | Drives the "sign in again" banner |

---

## WorkItem (cached read model)

| Field | Type | Notes |
|---|---|---|
| id | int | Unique within organization |
| organization, project | string | |
| type | string | User Story, Bug, Task, … (process-dependent) |
| title | string | |
| state | string | Raw ADO state |
| state_category | enum `proposed` \| `in_progress` \| `resolved` \| `completed` \| `removed` | From the work item type's state categories; used for "move to active" |
| assigned_to | identity? | |
| area_path, iteration_path | string | Filters (FR-017) |
| description, acceptance_criteria | rich text → Markdown | Converted from HTML for AI context |
| comments | list of {author, date, text} | |
| links | list of {kind, target} | Parent/child/related, branches, commits, PRs |
| rev | int | Used for optimistic concurrency on updates |

**Rules**: "Start work" requires a project linked to the same ADO project or an explicit choice
(FR-018). State change uses the first state in the `in_progress` category for that type.

---

## TaskSession

The developer's active unit of work (one per work item per project; ad-hoc sessions have no
work item).

| Field | Type | Notes |
|---|---|---|
| id | ULID | |
| project_root | path | |
| work_item | WorkItem ref? | |
| branch | string | Developer's branch for this work |
| context_items | list of ContextItem | Visible and editable by the developer (FR-011) |
| runs | list of AiRun ids | |
| commits | list of SHA | |
| pull_request | PullRequest ref? | |
| status | enum | See transitions |
| history_file | path | Append-only JSONL (FR-014) |

**State transitions**:

```text
created ──start work──▶ active ──PR created──▶ in_review ──PR completed──▶ done
   │                      │  ▲                     │
   │                      ▼  │                     └──PR abandoned──▶ active
   └──────────────────▶ abandoned (developer closes session; branch kept)
```

**ContextItem**: `{kind: file | selection | work_item | pr_thread | pipeline_failure | test_failure | error, ref, pinned: bool}`.
Items whose path matches `ai_exclusions` cannot be added (FR-013).

---

## AiPlan

| Field | Type | Notes |
|---|---|---|
| steps | ordered list of PlanStep | |
| unmapped_criteria | list of string | Acceptance criteria with no step (Story 2, scenario 5) |
| status | enum `proposed` \| `edited` \| `approved` \| `rejected` | Auto-approves if the developer does nothing (FR-008) |

**PlanStep**: `{description, files: [path], criteria: [criterion text], kind: change | test | investigate}`.

---

## AiRun

One autonomous execution of a plan.

| Field | Type | Notes |
|---|---|---|
| id | ULID | |
| session_id | TaskSession ref | |
| plan | AiPlan | |
| worktree_path | path | Under `%LOCALAPPDATA%\ChimpIDE\runs\` |
| run_branch | string | `ai/<work-item-id or session>/<n>` |
| base_commit | SHA | Developer HEAD at run start |
| mode | ai_mode | Copied from config at start |
| budget | {max_steps, max_minutes, max_tokens} | From config |
| usage | {steps, elapsed, input_tokens, output_tokens, cache_read_tokens} | Shown live |
| steps | list of RunStep | Live log (FR-010b) |
| pending_approval | ApprovalRequest? | Set while paused |
| status | enum | See transitions |
| stop_reason | enum `completed` \| `stopped_by_user` \| `budget_exceeded` \| `no_progress` \| `refused` \| `error` \| `ide_closed` | |
| summary | Markdown | Model-written summary for the review |

**State transitions**:

```text
planned ──start──▶ running ──needs approval──▶ awaiting_approval
                    │   ▲                          │ approve/deny
                    │   └──────────────────────────┘
                    ├──finished──────────────▶ ready_for_review
                    ├──stop / budget / no progress / refusal / error / IDE closed──▶ stopped
ready_for_review | stopped ──open review──▶ (RunReview)
RunReview outcome: accepted | partially_accepted | rejected ──▶ closed (worktree removed)
RunReview outcome: continued (follow-up) ──▶ running (same worktree)
```

**Rules**:

- No-progress detection: the same tool call with the same arguments failing 3 times, or 5
  consecutive build/test runs with an identical failure set → `stopped(no_progress)` (FR-010a).
- Destructive actions (see [contracts/agent-tools.md](./contracts/agent-tools.md) policy) always
  create an ApprovalRequest regardless of mode.
- `ide_closed` runs keep their worktree for 7 days and reappear for review on next launch.

**RunStep**: `{index, at, kind: model_turn | tool_call | approval | budget_warning, tool?, input_summary, result_summary, is_error, duration}`.

**ApprovalRequest**: `{kind: command | push | ado_write | destructive | out_of_project_read, detail (exact command or payload), requested_at, decision?: approved | denied, decided_at?}`.

---

## RunReview

| Field | Type | Notes |
|---|---|---|
| run_id | AiRun ref | |
| diff | list of FileDiff | Against the developer's current branch; FileDiff = {path, change: added/modified/deleted/renamed, hunks} |
| decisions | map hunk-id → accept/reject | Per file or per hunk (FR-009) |
| build_result, test_result | summary + link to tool window | From the last run step |
| conflicts | list of path | Developer edited overlapping lines during the run |
| outcome | enum `accepted` \| `partially_accepted` \| `rejected` \| `continued` | |

---

## PullRequest (cached read model)

| Field | Type | Notes |
|---|---|---|
| id | int | Unique per repository |
| repository | AdoRepoRef | |
| source_branch, target_branch | string | |
| title, description | string / Markdown | |
| is_draft | bool | |
| status | enum `active` \| `completed` \| `abandoned` | |
| created_by | identity | |
| reviewers | list of {identity, vote: -10/-5/0/5/10, is_required} | FR-024 vote values |
| threads | list of CommentThread | |
| work_items | list of WorkItem ref | FR-021 |
| merge_status | enum | conflicts, succeeded, … |
| policy_status | list of {name, status} | Build validation, required reviewers |
| last_seen_at | timestamp | Used for "new activity" notifications (FR-026) |

**Draft-before-submit rule**: AI-drafted title/description are stored locally as a
`PullRequestDraft {title, description, target, reviewers, is_draft, work_items}` and are only sent
after explicit confirmation (Story 3, scenario 2).

---

## CommentThread

| Field | Type | Notes |
|---|---|---|
| id | int | |
| file_path | string? | null = PR-level thread |
| line_range | {start, end}? | Right side (new) of the diff |
| status | enum `active` \| `fixed` \| `wontFix` \| `closed` \| `byDesign` \| `pending` | |
| comments | list of {id, author, text, published_at} | |

AI-drafted replies are local drafts until the developer posts them (Story 4/5 rules).

---

## PipelineRun (cached read model)

| Field | Type | Notes |
|---|---|---|
| id | int | Build id |
| definition | name + id | |
| source_branch / pr_id | string / int | Association (FR-025) |
| status, result | enum | inProgress / completed; succeeded / failed / canceled |
| failed_steps | list of {job, step, log_id, error_lines} | Error lines extracted from the timeline issues and log tail |
| url | string | Opens in browser |

---

## Relationships

```text
Project 1─* TaskSession 1─* AiRun 1─1 AiPlan
                        │          └─0..1 RunReview
                        ├─0..1 WorkItem (cached)
                        └─0..1 PullRequest 1─* CommentThread
                                          └─* PipelineRun
AzureDevOpsConnection 1─* (WorkItem, PullRequest, PipelineRun) caches
```
