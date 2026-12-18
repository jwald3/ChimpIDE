//! Contract tests for `.chimpide/project.toml` (specs/001-ai-first-ide/contracts/project-config.md).

use chimp_core::config::{
    AiMode, CommandRule, CommitLinkStyle, ConfigSource, ProjectConfig, Severity, load,
};

fn rule(program: &str, args: &[&str]) -> CommandRule {
    CommandRule {
        program: program.to_owned(),
        args_prefix: args.iter().map(|a| (*a).to_owned()).collect(),
    }
}

#[test]
fn no_files_gives_contract_defaults() {
    let loaded = load(None, None);
    let c = &loaded.config;

    assert_eq!(loaded.diagnostics, vec![]);
    assert_eq!(c.git.branch_naming, "feature/{id}-{slug}");
    assert_eq!(c.git.bug_branch_naming, "bugfix/{id}-{slug}");
    assert_eq!(c.git.commit_link_style, CommitLinkStyle::HashId);
    assert_eq!(c.azure_devops.organization, "");
    assert_eq!(c.ai.model, "claude-opus-5-5");
    assert_eq!(c.ai.mode, AiMode::Autonomous);
    assert_eq!(
        c.ai.instructions_files,
        vec!["CLAUDE.md", "AGENTS.md", ".chimpide/instructions.md"]
    );
    assert_eq!(c.ai.budget.max_steps, 200);
    assert_eq!(c.ai.budget.max_minutes, 45);
    assert_eq!(c.ai.budget.max_tokens, 2_000_000);
    assert_eq!(
        c.ai.allowed_commands, None,
        "None means: use the detected stack's defaults"
    );
    assert_eq!(c.build.build_command, vec!["dotnet", "build"]);
    assert_eq!(
        c.build.test_command,
        vec!["dotnet", "test", "--logger", "trx"]
    );
    assert_eq!(c.build.test_results_glob, "**/TestResults/*.trx");
}

#[test]
fn builtin_secret_globs_are_always_excluded() {
    let c = ProjectConfig::default();
    for path in [
        ".env",
        ".env.local",
        "certs/dev.pfx",
        "a/b/c.key",
        "config/secrets.prod.json",
    ] {
        assert!(c.ai.is_excluded(path), "{path} must be excluded");
    }
    assert!(c.ai.is_excluded("src/Api/appsettings.Development.json"));
    assert!(!c.ai.is_excluded("src/Program.cs"));
    assert!(!c.ai.is_excluded("appsettings.json"));
}

#[test]
fn full_file_is_parsed() {
    let toml = r#"
schema = 1

[git]
branch_naming = "users/jw/{id}-{slug}"
bug_branch_naming = "fix/{id}"
commit_link_style = "none"

[azure_devops]
organization = "indium"
project = "Apps"
repository = "chimp"

[ai]
model = "claude-sonnet-5-5"
mode = "approve_commands"
instructions_files = ["AGENTS.md"]
exclusions = ["**/*.sqlite"]

[ai.budget]
max_steps = 50
max_minutes = 10
max_tokens = 100_000

[[ai.allowed_commands]]
program = "npm"
args_prefix = ["test"]

[build]
build_command = ["npm", "run", "build"]
test_command = ["npm", "test"]
test_results_glob = "test-results.xml"
"#;
    let loaded = load(Some(toml), None);
    assert!(loaded.diagnostics.is_empty(), "{:?}", loaded.diagnostics);
    let c = loaded.config;
    assert_eq!(c.git.branch_naming, "users/jw/{id}-{slug}");
    assert_eq!(c.git.bug_branch_naming, "fix/{id}");
    assert_eq!(c.git.commit_link_style, CommitLinkStyle::None);
    assert_eq!(c.azure_devops.organization, "indium");
    assert_eq!(c.azure_devops.project, "Apps");
    assert_eq!(c.azure_devops.repository, "chimp");
    assert_eq!(c.ai.model, "claude-sonnet-5-5");
    assert_eq!(c.ai.mode, AiMode::ApproveCommands);
    assert_eq!(c.ai.instructions_files, vec!["AGENTS.md"]);
    assert_eq!(c.ai.budget.max_steps, 50);
    assert_eq!(c.ai.budget.max_minutes, 10);
    assert_eq!(c.ai.budget.max_tokens, 100_000);
    assert_eq!(c.ai.allowed_commands, Some(vec![rule("npm", &["test"])]));
    assert_eq!(c.build.build_command, vec!["npm", "run", "build"]);
    assert!(c.ai.is_excluded("data/app.sqlite"));
    assert!(c.ai.is_excluded(".env"), "built-in set still applies");
}

#[test]
fn missing_schema_ignores_file_with_error() {
    let loaded = load(Some("[ai]\nmode = \"approve_everything\"\n"), None);
    assert_eq!(loaded.config.ai.mode, AiMode::Autonomous);
    assert_eq!(loaded.diagnostics.len(), 1);
    let d = &loaded.diagnostics[0];
    assert_eq!(d.severity, Severity::Error);
    assert_eq!(d.source, ConfigSource::Project);
    assert_eq!(d.key, "schema");
}

#[test]
fn unsupported_schema_ignores_file_with_error() {
    let loaded = load(
        Some("schema = 2\n[ai]\nmode = \"approve_everything\"\n"),
        None,
    );
    assert_eq!(loaded.config.ai.mode, AiMode::Autonomous);
    assert!(
        loaded
            .diagnostics
            .iter()
            .any(|d| d.severity == Severity::Error && d.key == "schema")
    );
}

#[test]
fn syntax_error_ignores_file_with_error() {
    let loaded = load(Some("schema = 1\n[ai\n"), None);
    assert_eq!(loaded.config, ProjectConfig::default());
    assert_eq!(loaded.diagnostics.len(), 1);
    assert_eq!(loaded.diagnostics[0].severity, Severity::Error);
}

#[test]
fn unknown_keys_warn_but_load() {
    let toml = "schema = 1\nfuture = true\n[ai]\nmode = \"approve_commands\"\nshiny = 1\n\
                [[ai.allowed_commands]]\nprogram = \"npm\"\nextra = 1\n";
    let loaded = load(Some(toml), None);
    assert_eq!(loaded.config.ai.mode, AiMode::ApproveCommands);
    let keys: Vec<_> = loaded
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Warning)
        .map(|d| d.key.as_str())
        .collect();
    assert_eq!(
        keys,
        vec!["future", "ai.shiny", "ai.allowed_commands[0].extra"]
    );
}

#[test]
fn invalid_values_fall_back_to_key_default_with_error() {
    let toml = r#"
schema = 1
[git]
branch_naming = "feature/{slug}"
commit_link_style = "url"
[ai]
mode = "yolo"
model = ""
[ai.budget]
max_steps = 0
max_minutes = -5
max_tokens = 19_999
"#;
    let loaded = load(Some(toml), None);
    let c = &loaded.config;
    assert_eq!(c.git.branch_naming, "feature/{id}-{slug}");
    assert_eq!(c.git.commit_link_style, CommitLinkStyle::HashId);
    assert_eq!(c.ai.mode, AiMode::Autonomous);
    assert_eq!(c.ai.model, "claude-opus-5-5");
    assert_eq!(c.ai.budget.max_steps, 200);
    assert_eq!(c.ai.budget.max_minutes, 45);
    assert_eq!(c.ai.budget.max_tokens, 2_000_000);

    let mut errors: Vec<_> = loaded
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .map(|d| d.key.as_str())
        .collect();
    errors.sort_unstable();
    assert_eq!(
        errors,
        vec![
            "ai.budget.max_minutes",
            "ai.budget.max_steps",
            "ai.budget.max_tokens",
            "ai.mode",
            "ai.model",
            "git.branch_naming",
            "git.commit_link_style",
        ]
    );
}

#[test]
fn wrong_type_is_an_invalid_value() {
    let loaded = load(Some("schema = 1\n[ai]\nmode = 3\n"), None);
    assert_eq!(loaded.config.ai.mode, AiMode::Autonomous);
    assert_eq!(loaded.diagnostics.len(), 1);
    assert_eq!(loaded.diagnostics[0].key, "ai.mode");
    assert_eq!(loaded.diagnostics[0].severity, Severity::Error);
}

#[test]
fn branch_template_must_render_to_valid_ref() {
    for bad in [
        "feature/{id}..{slug}",
        "feature/{id} {slug}",
        "feature/{id}.lock",
        "/{id}",
    ] {
        let toml = format!("schema = 1\n[git]\nbranch_naming = \"{bad}\"\n");
        let loaded = load(Some(&toml), None);
        assert_eq!(
            loaded.config.git.branch_naming, "feature/{id}-{slug}",
            "{bad}"
        );
        assert!(
            loaded
                .diagnostics
                .iter()
                .any(|d| d.key == "git.branch_naming"),
            "{bad}"
        );
    }
}

#[test]
fn shell_and_destructive_allow_rules_are_dropped_with_warning() {
    let toml = r#"
schema = 1
[[ai.allowed_commands]]
program = "powershell.exe"
[[ai.allowed_commands]]
program = "git"
args_prefix = ["push"]
[[ai.allowed_commands]]
program = "Git.exe"
args_prefix = ["reset", "--hard"]
[[ai.allowed_commands]]
program = "dotnet"
args_prefix = ["test"]
"#;
    let loaded = load(Some(toml), None);
    assert_eq!(
        loaded.config.ai.allowed_commands,
        Some(vec![rule("dotnet", &["test"])])
    );
    let warnings = loaded
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Warning)
        .count();
    assert_eq!(warnings, 3);
}

#[test]
fn invalid_exclusion_glob_is_dropped_with_warning() {
    let loaded = load(
        Some("schema = 1\n[ai]\nexclusions = [\"a/[b\", \"**/*.db\"]\n"),
        None,
    );
    assert!(loaded.config.ai.is_excluded("x/y.db"));
    assert_eq!(loaded.config.ai.exclusions(), vec!["**/*.db"]);
    assert_eq!(loaded.diagnostics.len(), 1);
    assert_eq!(loaded.diagnostics[0].severity, Severity::Warning);
    assert_eq!(loaded.diagnostics[0].key, "ai.exclusions[0]");
}

#[test]
fn user_override_wins_except_exclusions_which_union() {
    let project = r#"
schema = 1
[ai]
mode = "autonomous"
model = "claude-opus-5-5"
exclusions = ["**/*.db"]
[ai.budget]
max_steps = 100
max_minutes = 30
"#;
    let user = r#"
schema = 1
[ai]
mode = "approve_everything"
exclusions = ["**/*.bak", "**/*.db"]
[ai.budget]
max_steps = 10
"#;
    let loaded = load(Some(project), Some(user));
    assert!(loaded.diagnostics.is_empty(), "{:?}", loaded.diagnostics);
    let c = loaded.config;
    assert_eq!(c.ai.mode, AiMode::ApproveEverything);
    assert_eq!(c.ai.budget.max_steps, 10, "user value wins");
    assert_eq!(
        c.ai.budget.max_minutes, 30,
        "project value kept where user is silent"
    );
    assert_eq!(
        c.ai.exclusions(),
        vec!["**/*.db", "**/*.bak"],
        "union, no duplicates"
    );
    assert!(c.ai.is_excluded("old.bak") && c.ai.is_excluded("x.db"));
}

#[test]
fn invalid_user_file_is_ignored_and_reported_as_user() {
    let project = "schema = 1\n[ai]\nmode = \"approve_commands\"\n";
    let loaded = load(Some(project), Some("not toml ["));
    assert_eq!(loaded.config.ai.mode, AiMode::ApproveCommands);
    assert_eq!(loaded.diagnostics.len(), 1);
    assert_eq!(loaded.diagnostics[0].source, ConfigSource::User);
}

#[test]
fn branch_name_rendering() {
    let c = ProjectConfig::default();
    assert_eq!(
        c.git
            .render_branch(false, 1234, "Fix: Login fails on   Safari!"),
        "feature/1234-fix-login-fails-on-safari"
    );
    assert_eq!(c.git.render_branch(true, 7, "Crash"), "bugfix/7-crash");
    let long = "a very long title that keeps going well past the forty character slug limit";
    let rendered = c.git.render_branch(false, 1, long);
    let slug = rendered.trim_start_matches("feature/1-");
    assert!(slug.len() <= 40, "{slug}");
    assert!(!slug.ends_with('-'));
}
