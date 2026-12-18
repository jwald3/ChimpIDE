# ChimpIDE

An AI-first native desktop IDE for Windows (built in Rust on GPUI + `gpui-kit`) with JetBrains-style ergonomics and an end-to-end Azure DevOps workflow.

## Core Workflow

1. **My Work (`Alt+M`)**: View assigned Azure DevOps work items grouped by state, filter or open by ID, view acceptance criteria, and click **Start Work** to move the item to active, create/checkout a branch (`feature/<id>-<slug>`), link the branch artifact, and pin the item into AI context.
2. **AI Assistant (`Alt+A`)**: Autonomous Claude agent running in an isolated Git worktree (`ai/<session>/<n>`) so your branch and uncommitted work stay untouched. Proposes a plan mapped to acceptance criteria, streams live tool calls and text, enforces command allow-lists / destructive & network approvals (P1–P8) and step/time/token budgets, supports instant **Stop** (`Ctrl+Shift+C`), and ends in a single **Run Review** tab with per-file and per-hunk Accept/Reject or follow-up continuation.
3. **Commit (`Ctrl+K`) & Git (`Alt+9`)**: Stage/unstage, side-by-side/unified diffs, AI-drafted commit messages with `#<id>` work item linking, branch switch/merge/rebase, stash, and push confirmation.
4. **Pull Requests (`Alt+P`) & Create PR (`Ctrl+Alt+P`)**: AI-drafted PR title & description, push preview before submit, work item link, My PRs + Awaiting My Review lists, inline comment threads (Reply, Resolve, AI Draft Reply, Fix with AI), Reviewer Votes, AI PR Summary & Risk Analysis, and Azure Pipelines failure analysis with AI root-cause explanation.
5. **JetBrains Navigation**: Search Everywhere (`Shift+Shift`), Search Files (`Ctrl+Shift+N`), Symbols (`Ctrl+Alt+Shift+N`), Actions (`Ctrl+Shift+A`), Search in Files (`Ctrl+Shift+F`), Recent Files (`Ctrl+E`), Go to Definition (`Ctrl+B`), Find Usages (`Alt+F7`), Rename (`Shift+F6`), Build (`Ctrl+F9`), Run Tests (`Ctrl+Shift+F10`), Settings (`Ctrl+Alt+S`).

## Quick Start

```powershell
# Run on the current directory (or pass any repository path)
cargo run --release --bin chimpide -- C:\path\to\your\repo
```

Open **Settings** (`Ctrl+Alt+S` or the top toolbar **Settings** button) to:
- Save your Claude API key into Windows Credential Manager (or set `ANTHROPIC_API_KEY` / sign in via `ant auth`).
- Connect to Azure DevOps via **Sign in with Entra ID (Browser)** or a **Personal Access Token** (stored only in Windows Credential Manager).
- Configure AI model, operating mode (`Autonomous`, `Approve Commands`, `Approve Everything`), and run budgets.

## Testing

```powershell
cargo test --workspace
```
