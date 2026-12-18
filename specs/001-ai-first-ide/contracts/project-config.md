# Contract: Project Configuration File

**File**: `.chimpide/project.toml` at the repository root (optional; committed so the team
shares it) | **Owner crate**: `chimp_core` | **Requirements**: FR-010, FR-010a, FR-010c, FR-013,
FR-015, FR-018, FR-020, FR-029, FR-032 | **Data model**: [ProjectConfig](../data-model.md#project)

Unknown keys produce a warning (not an error) so newer files still open in older versions.
Invalid values produce an error banner and the default for that key is used. A per-user override
file with the same schema may exist at `%APPDATA%\ChimpIDE\projects\<hash-of-root>.toml`; user
values override project values except `ai.exclusions`, which are merged (union).

## Schema with defaults

```toml
schema = 1                      # required; integer

[git]
branch_naming = "feature/{id}-{slug}"     # must contain {id}; {slug} = lowercase title, max 40 chars
bug_branch_naming = "bugfix/{id}-{slug}"
commit_link_style = "hash_id"             # "hash_id" | "none"

[azure_devops]
organization = ""               # optional; inferred from origin remote if empty
project = ""
repository = ""

[ai]
model = "claude-opus-5-5"
mode = "autonomous"             # "autonomous" | "approve_commands" | "approve_everything"
instructions_files = ["CLAUDE.md", "AGENTS.md", ".chimpide/instructions.md"]
exclusions = []                 # globs; always merged with the built-in secrets set

[ai.budget]
max_steps = 200                 # > 0
max_minutes = 45                # > 0
max_tokens = 2_000_000          # >= 20_000

[[ai.allowed_commands]]         # defaults are generated per detected stack if none are listed
program = "dotnet"
args_prefix = ["build"]

[[ai.allowed_commands]]
program = "dotnet"
args_prefix = ["test"]

[[ai.allowed_commands]]
program = "npm"
args_prefix = ["run", "test"]

[build]
build_command = ["dotnet", "build"]     # used by the Build action and by FR-005
test_command = ["dotnet", "test", "--logger", "trx"]
test_results_glob = "**/TestResults/*.trx"
```

## Validation rules

| Key | Rule | On violation |
|---|---|---|
| `schema` | must be `1` | file ignored, error banner |
| `git.branch_naming` | contains `{id}`; rendered result passes `git check-ref-format` | default used |
| `ai.mode` | one of the three values | default used |
| `ai.budget.*` | positive integers; `max_tokens ≥ 20000` (API minimum for task budgets) | default used |
| `ai.allowed_commands[].program` | not a shell interpreter; not matching a destructive pattern | entry dropped with warning |
| `ai.exclusions` | valid globs | entry dropped with warning |
