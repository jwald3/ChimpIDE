# Feature Specification: AI-First IDE with Azure DevOps Workflow

**Feature Branch**: `001-ai-first-ide`

**Created**: 2026-12-16

**Status**: Draft

**Input**: User description: "build an AI-first IDE modeled after JetBrains IDEs that will make it
incredibly easy to develop app features. I want it to be modeled after how I typically work, such
as connecting to Azure work items and PRs."

## Overview

ChimpIDE is a desktop development environment in which an AI assistant is the primary way work
gets done, wrapped in the familiar ergonomics of JetBrains IDEs (project tool window, "search
everywhere", keyboard-first navigation, inline diffs, run/test tool windows). It is shaped around
a work-item-driven loop on Azure DevOps:

> pick an assigned work item → start a branch → let the AI plan and implement autonomously on an
> isolated branch → review the result once → open a pull request linked to the work item →
> respond to review comments and pipeline failures → complete the work item.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - Implement a change with the AI agent inside a project (Priority: P1)

A developer opens a local repository. The IDE shows the project tree, editor tabs, and an AI
panel. The developer describes a change in plain language ("add a retry to the sample loader and
a test for it"). The AI reads the relevant code, shows a short plan, and then works autonomously
on its own isolated branch and working copy: it edits files, runs the build and tests, and fixes
failures until the plan is complete or it gets stuck. The developer can watch progress live and
stop it at any time. When the run finishes, the developer gets a single review: the full diff
against their branch, a summary of what was done, and build/test results. They accept it (merging
the changes into their branch), reject it, or send follow-up instructions for another run.

**Why this priority**: This is the "AI-first" core. Without it nothing else in the product has
value; with only this story the product is already a usable AI-assisted editor.

**Independent Test**: Open any existing repository, ask for a small, well-defined change, let the
AI run to completion, review and accept the result, and confirm the change builds and its tests
pass on the developer's branch, without leaving the IDE.

**Acceptance Scenarios**:

1. **Given** an open project, **When** the developer asks the AI for a change, **Then** the AI
   shows a plan listing the steps and files it intends to touch before it starts.
2. **Given** an autonomous run is in progress, **When** the developer looks at the AI panel,
   **Then** they see each step, file edit, and command as it happens, and a "Stop" control that
   halts the run immediately while keeping the work done so far for review.
3. **Given** an autonomous run, **When** the AI edits files or runs commands, **Then** this
   happens only in the run's isolated branch/working copy, and the developer's own branch and
   uncommitted work are untouched until the developer accepts the result.
4. **Given** a completed run, **When** the developer opens the review, **Then** they see the full
   diff (with per-file and per-hunk accept/reject), a summary of the steps taken, and the final
   build and test results, with failures linked to source locations.
5. **Given** a completed run, **When** the developer sends follow-up instructions instead of
   accepting, **Then** the AI continues on the same isolated branch and produces a new review.
6. **Given** an autonomous run, **When** the AI wants to push, write to Azure DevOps, or run a
   command outside the project's allowed command list, **Then** the run pauses and asks the
   developer for approval.

---

### User Story 2 - Start work from an Azure DevOps work item (Priority: P1)

The developer connects the IDE to their Azure DevOps organization. A "My Work" tool window lists
work items assigned to them (filterable by project, iteration, state, and type). Choosing
"Start work" on an item creates a correctly named branch from the default branch, sets the work
item to the active state, and loads the item's title, description, acceptance criteria,
attachments' names, comments, and linked items into the AI's context. The AI then proposes an
implementation plan derived from the acceptance criteria.

**Why this priority**: This is how the user actually begins every feature; it removes the manual
copy-paste of requirements into the assistant and the manual branch/state bookkeeping.

**Independent Test**: With a connected organization and one assigned work item, click "Start
work" and verify the branch exists, the item's state changed, and the AI's first plan references
the item's acceptance criteria.

**Acceptance Scenarios**:

1. **Given** a connected account, **When** the developer opens "My Work", **Then** their assigned
   open work items appear within 5 seconds, grouped by state.
2. **Given** a selected work item, **When** the developer chooses "Start work", **Then** a branch
   named using the project's naming convention (default `feature/<id>-<short-title>`) is created
   and checked out, and the work item is moved to the active state.
3. **Given** work has started, **When** the developer opens the AI panel, **Then** the work item is
   pinned as context and visible to the developer, and they can remove or add context items.
4. **Given** the developer is mid-task, **When** they post a progress note from the IDE, **Then**
   the note appears as a comment on the work item.
5. **Given** the work item has acceptance criteria, **When** the AI proposes a plan, **Then** each
   criterion is mapped to at least one planned change or test, and unmapped criteria are flagged.

---

### User Story 3 - Open a pull request linked to the work item (Priority: P2)

When the developer is ready, they choose "Create pull request". The IDE shows the commits and
diff against the target branch, an AI-drafted title and description (summary, what changed, how
it was tested, linked work item), and suggested reviewers. The developer edits as needed and
submits. The PR is created in Azure DevOps and linked to the work item.

**Why this priority**: Completes the delivery loop; high value but depends on P1 stories.

**Independent Test**: On a branch with committed changes linked to a work item, create a PR from
the IDE and verify in Azure DevOps that it exists, targets the right branch, and is linked.

**Acceptance Scenarios**:

1. **Given** uncommitted changes, **When** the developer chooses "Commit", **Then** the AI drafts a
   commit message from the diff and work item, which the developer can edit before committing.
2. **Given** a branch with commits, **When** the developer chooses "Create pull request", **Then** a
   draft title and description are produced and nothing is submitted until the developer confirms.
3. **Given** a submitted PR, **When** creation succeeds, **Then** the IDE shows the PR link and the
   PR is linked to the originating work item.
4. **Given** the branch has not been pushed, **When** the developer creates a PR, **Then** the IDE
   pushes the branch first, after showing what will be pushed.

---

### User Story 4 - Respond to PR feedback and pipeline results (Priority: P2)

A "Pull Requests" tool window lists the developer's open PRs with review status, unresolved
comment count, and build/pipeline status. Reviewer comments appear inline in the editor at the
lines they refer to. The developer can reply, resolve, or ask the AI to address a comment, which
produces a diff for review. When a pipeline run fails, the IDE shows the failing step and log
excerpt and the AI proposes a likely cause and fix.

**Why this priority**: Most time after the first PR is spent iterating on feedback; bringing it
into the editor shortens that loop.

**Independent Test**: On a PR with at least one reviewer comment and one failed pipeline run,
address the comment via the AI and view the failure explanation, all from inside the IDE.

**Acceptance Scenarios**:

1. **Given** an open PR with comment threads, **When** the developer opens a commented file,
   **Then** each thread is shown at its line with author, text, and status.
2. **Given** a comment thread, **When** the developer asks the AI to address it, **Then** the AI
   produces a diff and a draft reply; neither is applied or posted without confirmation.
3. **Given** a failed pipeline run on the PR, **When** the developer opens it, **Then** the failing
   job/step and the relevant log lines are shown along with an AI-proposed explanation.
4. **Given** new comments or status changes, **When** they occur, **Then** the IDE shows a
   notification within 2 minutes.

---

### User Story 5 - Review a teammate's pull request with AI assistance (Priority: P3)

The developer sees PRs where they are a requested reviewer. Opening one shows the diff in the
IDE's diff viewer, an AI summary of the change and its risks, and the linked work item. The
developer leaves inline comments (optionally AI-drafted) and votes (approve, approve with
suggestions, wait for author, reject).

**Why this priority**: Valuable and frequent, but the developer can still do reviews in the
browser; it does not block delivering their own features.

**Independent Test**: Open a PR where the developer is a reviewer, post one inline comment and a
vote from the IDE, and verify both appear in Azure DevOps.

**Acceptance Scenarios**:

1. **Given** a PR awaiting the developer's review, **When** they open it, **Then** an AI summary
   lists the purpose, the main changes by file, and potential risks.
2. **Given** an AI-drafted review comment, **When** the developer has not edited or approved it,
   **Then** it is never posted.

---

### User Story 6 - JetBrains-style navigation and editing ergonomics (Priority: P3)

The developer works with familiar JetBrains conventions: a single "search everywhere" entry point
(files, symbols, actions, work items, PRs), go-to-definition and find-usages, recent files,
tool windows docked around the editor, and a JetBrains-compatible default keymap. The AI is
reachable from any of these (e.g., "ask AI about this selection", "explain this error").

**Why this priority**: Familiarity makes the IDE comfortable for daily use; basic editing exists
from Story 1, so richer ergonomics can follow.

**Independent Test**: Using only the keyboard and the default keymap, find a symbol, jump to its
definition, list its usages, and ask the AI about the selected code.

**Acceptance Scenarios**:

1. **Given** an open project, **When** the developer presses the "search everywhere" shortcut and
   types part of a name, **Then** matching files, symbols, actions, and work items are shown.
2. **Given** a symbol under the cursor, **When** the developer invokes go-to-definition or
   find-usages, **Then** the IDE navigates or lists results for supported languages.

---

### Edge Cases

- Azure DevOps is unreachable or the sign-in has expired: local editing and AI work continue;
  integration features show a clear "disconnected / sign in again" state and queue nothing
  silently.
- The AI service is unavailable or rate-limited: the editor remains fully usable; the AI panel
  states the problem and offers retry.
- The developer keeps editing their branch while an autonomous run is in progress: on accept, the
  IDE detects overlapping changes and offers a merge view or asks the AI to rebase its work.
- An autonomous run makes no progress (repeats the same failing step, or exceeds its step/time
  budget): the run stops on its own, reports where it got stuck, and offers the partial work for
  review.
- The AI tries a destructive command (e.g., deleting files outside its working copy, force-push,
  resetting history): blocked and surfaced for approval regardless of the allowed command list.
- The developer closes the IDE during a run: the run is stopped safely and its working copy is
  kept for review on next launch.
- The AI proposes changes outside the opened project folder or to secrets/credential files:
  blocked by default and flagged to the developer.
- "Start work" when the working tree has uncommitted changes: the developer is offered stash,
  commit, or cancel; nothing is discarded.
- A branch with the generated name already exists: the developer can check it out or choose a
  new name.
- A work item has no description or acceptance criteria: the AI asks clarifying questions before
  planning instead of guessing.
- Very large repositories or files: the AI's context selection must stay within limits and tell
  the developer what it did not read.
- A PR's target branch has moved and the PR has conflicts: the IDE reports the conflict and offers
  to rebase/merge locally with AI assistance.
- The developer lacks permission to change a work item state or create a PR: the action fails with
  the reason from Azure DevOps and no partial state is left behind.

## Requirements *(mandatory)*

### Functional Requirements

**Workspace and editor**

- **FR-001**: The IDE MUST open a local folder or Git repository as a project and display a
  project tree, tabbed editors with syntax highlighting, and docked tool windows.
- **FR-002**: The IDE MUST provide a single "search everywhere" entry point covering files,
  symbols, IDE actions, work items, and pull requests.
- **FR-003**: The IDE MUST provide go-to-definition, find-usages, and rename-symbol for the
  supported languages (see FR-030).
- **FR-004**: The IDE MUST ship with a JetBrains-compatible default keymap and allow rebinding.
- **FR-005**: The IDE MUST run the project's build and test commands and show results in
  dedicated tool windows with failures linked to source locations.
- **FR-006**: The IDE MUST provide Git operations used in the core loop: status, diff, stage,
  commit, branch create/checkout, pull, push, stash, rebase/merge with conflict resolution view.

**AI assistant**

- **FR-007**: The IDE MUST provide an AI panel where the developer converses with an agent that
  can read project files, search the codebase, propose edits, and run commands.
- **FR-008**: The AI MUST show a plan (intended steps and files) before starting a run. The
  developer MAY edit or reject the plan; if they do nothing, the run starts.
- **FR-009**: AI file changes MUST be made only in an isolated branch and working copy created for
  that run. The developer's branch and uncommitted work MUST NOT change until the developer
  accepts the run's result, per file or per hunk, in a single review.
- **FR-010**: Within its isolated working copy, the AI MAY edit files and run commands on the
  project's allowed command list (by default: build, test, lint, format) without per-step
  approval. Commands not on the list, destructive commands, Git pushes, and writes to Azure DevOps
  MUST pause the run for explicit approval. Pushes and Azure DevOps writes MUST NOT be
  pre-approvable.
- **FR-010a**: Every run MUST have a step and time budget (configurable per project) and MUST stop
  by itself when it exceeds the budget or repeats the same failing step, keeping its work for
  review.
- **FR-010b**: The developer MUST be able to watch a run live, stop it at any time, and send
  follow-up instructions that continue the run on the same isolated branch.
- **FR-010c**: The developer MUST be able to switch a project to a stricter mode in which every
  edit, or every command, needs individual approval.
- **FR-011**: The AI's current context (files, work item, PR, selections, errors) MUST be visible
  to the developer, who can add or remove items.
- **FR-012**: The developer MUST be able to invoke the AI from the editor on a selection, an
  error, a failing test, a diff, a PR comment, or a pipeline failure.
- **FR-013**: The AI MUST NOT read or modify files outside the project folder, or files matching
  a configurable secrets pattern, without explicit per-request permission.
- **FR-014**: Each AI session MUST keep a reviewable history of prompts, plans, diffs, commands run,
  and outcomes for that project, which the developer can clear.
- **FR-015**: Project-level AI instructions (conventions, architecture notes) stored in the
  repository MUST be loaded automatically into the AI's context.

**Azure DevOps work items**

- **FR-016**: The developer MUST be able to connect one or more Azure DevOps organizations using
  their own identity; the IDE acts only with that identity's permissions.
- **FR-017**: The IDE MUST list work items assigned to the developer, filterable by project, team,
  iteration, state, and type, and support opening any work item by ID.
- **FR-018**: "Start work" MUST create and check out a branch using a configurable naming
  convention, move the work item to its active state, and load the work item into AI context.
- **FR-019**: The developer MUST be able to view a work item's fields, description, acceptance
  criteria, comments, and links, and post comments and change state from the IDE.
- **FR-020**: Commits made on a work item branch MUST be linkable to the work item (by default
  via the work item ID in the commit message).

**Azure DevOps pull requests and pipelines**

- **FR-021**: The IDE MUST create pull requests with an AI-drafted, developer-editable title and
  description, target branch selection, reviewers, draft/published state, and work item links.
- **FR-022**: The IDE MUST list the developer's PRs and PRs awaiting their review, with review
  votes, unresolved thread count, and pipeline/policy status.
- **FR-023**: PR comment threads MUST be displayed inline in the editor and diff viewer; the
  developer MUST be able to reply, resolve, and create new threads.
- **FR-024**: The developer MUST be able to cast a review vote from the IDE.
- **FR-025**: The IDE MUST show pipeline runs associated with a branch or PR, the failing
  job/step, and relevant log excerpts, and offer AI analysis of failures.
- **FR-026**: The IDE MUST notify the developer of new PR comments, votes, and pipeline result
  changes on their PRs within 2 minutes.

**Reliability, privacy, and settings**

- **FR-027**: Local editing, navigation, Git, build, and test MUST keep working when Azure DevOps
  or the AI service is unavailable.
- **FR-028**: Credentials MUST be stored only in the operating system's secure credential store and
  never written to project files, logs, or AI context.
- **FR-029**: The IDE MUST let the developer see and control what project content is sent to the
  AI service, including an exclusion list per project.
- **FR-030**: The first release MUST fully support (navigation, find-usages, rename, build, test
  discovery and results) C#/.NET and TypeScript/JavaScript projects. Other languages MUST be
  editable with syntax highlighting, and the AI and Azure DevOps features MUST work in any
  repository regardless of language.
- **FR-031**: The first release MUST be a standalone desktop application with its own window,
  tool windows, and settings, built on an existing open-source code-editor core rather than a
  new editor written from scratch. It MUST NOT require any JetBrains product to be installed.
- **FR-032**: The default AI operating mode MUST be autonomous: after showing its plan, the AI runs
  to completion on an isolated branch and the developer reviews the result once (see
  FR-008 – FR-010c), subject to the approval exceptions in FR-010.

### Key Entities

- **Project**: A local folder/repository opened in the IDE; has settings, AI instructions,
  exclusion list, build/test commands, branch naming convention, and linked Azure DevOps project.
- **Azure DevOps Connection**: An organization the developer has signed in to; holds the identity
  used and the projects available.
- **Work Item**: An Azure DevOps item (e.g., user story, bug, task) with ID, type, title, state,
  assignee, description, acceptance criteria, comments, and links to branches, commits, and PRs.
- **Task Session**: The developer's active unit of work: one work item, its branch, the AI
  conversation, plans, diffs, commands run, and resulting commits/PR.
- **AI Plan**: An ordered list of intended changes and tests, each traceable to acceptance criteria.
- **AI Run**: One autonomous execution of a plan: its isolated branch and working copy, step log
  (edits, commands, results), budget, status (running, paused for approval, stopped, completed),
  and final summary.
- **Run Review**: The single review of a completed or stopped run: full diff against the
  developer's branch with per-file/per-hunk decisions, build/test results, and the outcome
  (accepted, partly accepted, rejected, continued with follow-up).
- **Pull Request**: An Azure DevOps PR with source/target branches, title, description, reviewers,
  votes, comment threads, policy and pipeline status, and linked work items.
- **Comment Thread**: A PR discussion anchored to a file and line range, with status and replies.
- **Pipeline Run**: A build/validation run tied to a branch or PR, with status, jobs, steps, and logs.

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: From choosing an assigned work item to having a branch checked out and an AI plan
  displayed takes under 60 seconds and no manual copy-paste of requirements.
- **SC-002**: A developer can go from work item to a created, linked pull request without leaving
  the IDE for 90% of typical feature tasks (measured over the first 20 real work items).
- **SC-003**: Elapsed time from starting a typical small feature (one work item, under ~300 changed
  lines) to opening its PR is reduced by at least 40% compared to the developer's current workflow
  baseline.
- **SC-004**: 100% of AI changes reach the developer's branch only through an accepted run review,
  and 100% of pushes and Azure DevOps writes are preceded by explicit approval (verified by
  session history audit).
- **SC-005**: At least 70% of autonomous runs for work-item tasks end in an accepted review with no
  or minor manual edits, and at least 80% finish with the build and tests passing.
- **SC-010**: A typical small feature run (one work item, under ~300 changed lines) completes and is
  ready for review without the developer intervening in at least 60% of cases.
- **SC-006**: Reviewer comments and pipeline status changes appear in the IDE within 2 minutes of
  occurring in Azure DevOps.
- **SC-007**: The IDE opens a medium-sized repository (~5,000 files) and is ready to edit and
  search in under 10 seconds.
- **SC-008**: A developer familiar with JetBrains IDEs can complete the core navigation tasks of
  Story 6 using default shortcuts on the first attempt without documentation.
- **SC-009**: Zero credentials or excluded files appear in AI requests or logs during security
  testing.

## Assumptions

- The primary user is an individual developer (initially the requester) working in Azure DevOps
  Services with Git repositories; multi-user team administration is out of scope for v1.
- The IDE is a desktop application for Windows first; macOS/Linux are out of scope for v1.
- Building on an open-source editor core means the basic editing experience (text editing,
  highlighting, multi-cursor, find/replace) comes from that core; v1 effort goes into the
  JetBrains-style shell, the AI agent, and the Azure DevOps workflow.
- Full C#/.NET and TypeScript/JavaScript support is provided through existing language tooling
  for those languages rather than new language analysis written for this product.
- Autonomous runs operate on an isolated copy of the repository on the developer's machine; the
  allowed command list defaults to the project's build, test, lint, and format commands.
- Work items, PRs, and pipelines come from Azure DevOps only; GitHub, Jira, and other trackers are
  out of scope for v1 but the design should not prevent adding them.
- The AI service is a hosted large-language-model service the developer's organization already
  has access to; the developer is responsible for model choice in settings.
- Sign-in to Azure DevOps uses the developer's organizational identity (single sign-on), with
  personal access tokens as a fallback.
- Default branch naming is `feature/<work-item-id>-<short-title>` (bugs: `bugfix/...`),
  configurable per project.
- Commit messages link to work items by including the work item ID by default.
- Debugging, profiling, database tooling, and a plugin marketplace are out of scope for v1.
- Integrations the requester uses alongside Azure DevOps (e.g., central application logs for
  diagnosing failures) are candidates for later releases, not v1.
- The Spec Kit flow (specify → plan → tasks → implement) is a candidate built-in workflow for
  larger features in a later release.
