# Contract: Azure DevOps REST Usage

**Owner crate**: `chimp_ado` | **Requirements**: FR-016 – FR-026 | **Research**: R4, R7

Only the endpoints below are used. All calls target `https://dev.azure.com/{organization}` with
`api-version=7.1` (or the `-preview` variant where noted), authenticate as the signed-in developer,
and are contract-tested against recorded fixtures. Writes are only made from explicit developer
actions in the UI, never by the AI agent (see [agent-tools.md](./agent-tools.md) §2).

## Authentication

| Mode | Mechanism |
|---|---|
| Entra ID (default) | Authorization code + PKCE in system browser, loopback redirect; access token for the Azure DevOps resource; refresh token in Windows Credential Manager |
| PAT (fallback) | Basic auth with empty user and the PAT; scopes needed: Work Items (Read & Write), Code (Read & Write), Build (Read) |

`401` → connection status `expired`, banner "Sign in again"; no request is retried with other
credentials. `403` → action fails with Azure DevOps's message (edge case: insufficient permission).

## Endpoints

| Purpose (FR) | Method & path | Notes |
|---|---|---|
| Profile / identity (FR-016) | `GET https://app.vssps.visualstudio.com/_apis/profile/profiles/me` | Display name + id |
| List projects (FR-017) | `GET /_apis/projects` | |
| Query my work items (FR-017) | `POST /{project}/_apis/wit/wiql` | WIQL: `[System.AssignedTo] = @Me AND [System.State] NOT IN (closed-category states)` plus filters |
| Get work items (FR-017, FR-019) | `GET /_apis/wit/workitems?ids=…&$expand=relations` | Batch ≤ 200 ids |
| Work item type states (FR-018) | `GET /{project}/_apis/wit/workitemtypes/{type}/states` | Maps states to categories |
| Update work item state (FR-018, FR-019) | `PATCH /_apis/wit/workitems/{id}` | JSON Patch with `test /rev` for concurrency |
| Comments (FR-019) | `GET`/`POST /{project}/_apis/wit/workItems/{id}/comments` (`7.1-preview.4`) | |
| Link branch to work item (FR-018) | `PATCH /_apis/wit/workitems/{id}` | `ArtifactLink` relation `vstfs:///Git/Ref/...` |
| Repositories (Project.ado_link) | `GET /{project}/_apis/git/repositories` | Match by remote URL |
| Create PR (FR-021) | `POST /{project}/_apis/git/repositories/{repo}/pullrequests` | `workItemRefs`, `reviewers`, `isDraft` |
| List PRs (FR-022) | `GET /{project}/_apis/git/repositories/{repo}/pullrequests?searchCriteria.creatorId=me` and `searchCriteria.reviewerId=me`, `status=active` | |
| PR threads (FR-023) | `GET`/`POST /{project}/_apis/git/repositories/{repo}/pullRequests/{id}/threads`; `POST …/threads/{threadId}/comments`; `PATCH …/threads/{threadId}` (status) | |
| Vote (FR-024) | `PUT …/pullRequests/{id}/reviewers/{reviewerId}` | `{vote: 10 \| 5 \| 0 \| -5 \| -10}` |
| PR iterations/changes (Story 5 diff) | `GET …/pullRequests/{id}/iterations`, `…/iterations/{n}/changes` | File list; content via local Git fetch of the source ref |
| PR policy status (FR-022) | `GET /{project}/_apis/policy/evaluations?artifactId=…` (`7.1-preview.1`) | |
| Builds for branch/PR (FR-025) | `GET /{project}/_apis/build/builds?branchName=refs/pull/{id}/merge` or `refs/heads/{branch}` | |
| Build timeline (FR-025) | `GET /{project}/_apis/build/builds/{id}/timeline` | Failed records + issues |
| Build log (FR-025) | `GET /{project}/_apis/build/builds/{id}/logs/{logId}?startLine=…` | Tail only (last 400 lines) |

## Polling (FR-026)

- Every 60 s while the IDE window is open: active PRs created by or awaiting the developer
  (one list call each) plus threads/builds only for PRs whose `lastMergeSourceCommit` or
  thread count changed.
- Back off to 5 min when the window has been unfocused for 15 min; immediate refresh on focus.
- Changes since `last_seen_at` raise a notification.

## Error contract

| Response | Behavior |
|---|---|
| Network failure / 5xx | Retry up to 2 times with backoff; then "offline" state, local features unaffected (FR-027) |
| 401 | `expired` status, sign-in banner |
| 403 / 400 | Show Azure DevOps message; no partial local state (e.g., branch not created if work item update failed — the order is: update work item → create branch; on branch failure the state change is reverted) |
| 409 / `test /rev` failure | Re-fetch the work item and ask the developer to retry |
