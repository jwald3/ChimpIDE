#![allow(clippy::expect_used)]
//! Project discovery (data-model.md `Project`).

use std::fs;
use std::path::Path;
use std::process::Command;

use chimp_core::config::{AiMode, CommandRule, Severity};
use chimp_core::project::{AdoProjectRef, Project, canonical_root};
use chimp_core::settings::AppDirs;

fn setup() -> (tempfile::TempDir, std::path::PathBuf, AppDirs) {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path().join("repo");
    fs::create_dir_all(&root).expect("mkdir");
    let dirs = AppDirs::from_roots(tmp.path().join("Roaming"), tmp.path().join("Local"));
    (tmp, root, dirs)
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    fs::write(path, text).expect("write");
}

fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args([
            "-c",
            "init.defaultBranch=main",
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
        ])
        .args(args)
        .current_dir(dir)
        .status()
        .expect("git");
    assert!(status.success(), "git {args:?}");
}

fn ado(org: &str, project: &str, repo: &str) -> AdoProjectRef {
    AdoProjectRef {
        organization: org.into(),
        project: project.into(),
        repository: repo.into(),
    }
}

#[test]
fn azure_repos_remote_urls() {
    let cases = [
        (
            "https://dev.azure.com/indium/Apps/_git/chimp",
            Some(ado("indium", "Apps", "chimp")),
        ),
        (
            "https://jw@dev.azure.com/indium/Apps/_git/chimp",
            Some(ado("indium", "Apps", "chimp")),
        ),
        (
            "https://dev.azure.com/indium/My%20Project/_git/My%20Repo/",
            Some(ado("indium", "My Project", "My Repo")),
        ),
        (
            "https://indium.visualstudio.com/Apps/_git/chimp",
            Some(ado("indium", "Apps", "chimp")),
        ),
        (
            "https://indium.visualstudio.com/DefaultCollection/Apps/_git/chimp",
            Some(ado("indium", "Apps", "chimp")),
        ),
        (
            "git@ssh.dev.azure.com:v3/indium/Apps/chimp",
            Some(ado("indium", "Apps", "chimp")),
        ),
        (
            "indium@vs-ssh.visualstudio.com:v3/indium/Apps/chimp",
            Some(ado("indium", "Apps", "chimp")),
        ),
        ("https://github.com/indium/chimp.git", None),
        ("https://dev.azure.com/indium/Apps", None),
        ("", None),
    ];
    for (url, want) in cases {
        assert_eq!(AdoProjectRef::from_remote_url(url), want, "{url}");
    }
}

#[test]
fn plain_folder() {
    let (_tmp, root, dirs) = setup();
    let p = Project::open(&root, &dirs).expect("open");
    assert!(!p.is_git_repo);
    assert_eq!(p.default_branch, None);
    assert_eq!(p.ado_link, None);
    assert_eq!(p.ai_instructions, None);
    assert_eq!(p.diagnostics, vec![]);
    assert_eq!(p.root_path, canonical_root(&root).expect("canon"));
    assert!(!p.root_path.to_string_lossy().starts_with(r"\\?\"));
}

#[test]
fn missing_root_is_an_error() {
    let (tmp, _root, dirs) = setup();
    assert!(Project::open(&tmp.path().join("nope"), &dirs).is_err());
}

#[test]
fn git_repo_with_azure_origin_and_default_branch() {
    let (_tmp, root, dirs) = setup();
    git(&root, &["init", "-q"]);
    git(
        &root,
        &[
            "remote",
            "add",
            "origin",
            "https://dev.azure.com/indium/Apps/_git/chimp",
        ],
    );
    git(
        &root,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/develop",
        ],
    );
    let p = Project::open(&root, &dirs).expect("open");
    assert!(p.is_git_repo);
    assert_eq!(p.default_branch.as_deref(), Some("develop"));
    assert_eq!(p.ado_link, Some(ado("indium", "Apps", "chimp")));
}

#[test]
fn worktree_resolves_common_git_dir() {
    let (tmp, root, dirs) = setup();
    git(&root, &["init", "-q"]);
    git(
        &root,
        &[
            "remote",
            "add",
            "origin",
            "git@ssh.dev.azure.com:v3/indium/Apps/chimp",
        ],
    );
    git(
        &root,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
        ],
    );
    git(&root, &["commit", "-q", "--allow-empty", "-m", "init"]);
    let wt = tmp.path().join("wt");
    git(
        &root,
        &[
            "worktree",
            "add",
            "-q",
            wt.to_str().expect("utf8"),
            "-b",
            "ai/run",
        ],
    );
    let p = Project::open(&wt, &dirs).expect("open");
    assert!(p.is_git_repo);
    assert_eq!(p.default_branch.as_deref(), Some("main"));
    assert_eq!(p.ado_link, Some(ado("indium", "Apps", "chimp")));
}

#[test]
fn config_ado_section_overrides_inferred_link() {
    let (_tmp, root, dirs) = setup();
    git(&root, &["init", "-q"]);
    git(
        &root,
        &["remote", "add", "origin", "https://github.com/x/y"],
    );
    write(
        &root.join(".chimpide/project.toml"),
        "schema = 1\n[azure_devops]\norganization = \"indium\"\nproject = \"Apps\"\nrepository = \"chimp\"\n",
    );
    let p = Project::open(&root, &dirs).expect("open");
    assert_eq!(p.ado_link, Some(ado("indium", "Apps", "chimp")));
}

#[test]
fn project_and_user_config_are_merged_and_diagnostics_kept() {
    let (_tmp, root, dirs) = setup();
    write(
        &root.join(".chimpide/project.toml"),
        "schema = 1\n[ai]\nmode = \"approve_commands\"\nbogus = 1\n",
    );
    let canon = canonical_root(&root).expect("canon");
    write(
        &dirs.project_override_file(&canon),
        "schema = 1\n[ai.budget]\nmax_steps = 7\n",
    );
    let p = Project::open(&root, &dirs).expect("open");
    assert_eq!(p.config.ai.mode, AiMode::ApproveCommands);
    assert_eq!(p.config.ai.budget.max_steps, 7);
    assert_eq!(p.diagnostics.len(), 1);
    assert_eq!(p.diagnostics[0].severity, Severity::Warning);
}

#[test]
fn ai_instructions_first_existing_file_wins() {
    let (_tmp, root, dirs) = setup();
    write(&root.join("AGENTS.md"), "agents");
    assert_eq!(
        Project::open(&root, &dirs)
            .expect("open")
            .ai_instructions
            .as_deref(),
        Some("agents")
    );
    write(&root.join("CLAUDE.md"), "claude");
    assert_eq!(
        Project::open(&root, &dirs)
            .expect("open")
            .ai_instructions
            .as_deref(),
        Some("claude")
    );
}

#[test]
fn allowed_commands_default_from_detected_stack() {
    let (_tmp, root, dirs) = setup();
    write(&root.join("App.slnx"), "");
    write(&root.join("web/package.json"), "{}");
    let p = Project::open(&root, &dirs).expect("open");
    let rules = p.allowed_commands();
    for (program, args) in [
        ("dotnet", "build"),
        ("dotnet", "test"),
        ("dotnet", "format"),
        ("npm", "test"),
    ] {
        assert!(
            rules.iter().any(|r| r.matches(program, &[args.to_owned()])),
            "{program} {args}"
        );
    }
    assert!(
        rules
            .iter()
            .any(|r| r.matches("npm", &["run".into(), "lint".into()]))
    );
}

#[test]
fn explicit_allowed_commands_replace_stack_defaults() {
    let (_tmp, root, dirs) = setup();
    write(&root.join("App.csproj"), "");
    write(
        &root.join(".chimpide/project.toml"),
        "schema = 1\n[[ai.allowed_commands]]\nprogram = \"make\"\n",
    );
    let p = Project::open(&root, &dirs).expect("open");
    assert_eq!(
        p.allowed_commands(),
        vec![CommandRule {
            program: "make".into(),
            args_prefix: vec![]
        }]
    );
}

#[test]
fn sibling_repos_lists_other_folders_in_parent() {
    let tmp = tempfile::tempdir().expect("tmp");
    let current = tmp.path().join("GarmentsMono");
    let ref_a = tmp.path().join("LabAnalysisMono");
    let ref_b = tmp.path().join("WFM-Mono");
    let non_repo = tmp.path().join("ScratchEmpty");
    fs::create_dir_all(&current).expect("mkdir");
    fs::create_dir_all(ref_a.join(".git")).expect("mkdir");
    write(&ref_b.join("CLAUDE.md"), "# WFM");
    fs::create_dir_all(&non_repo).expect("mkdir");
    fs::create_dir_all(tmp.path().join(".hidden/.git")).expect("mkdir");

    let siblings = chimp_core::project::sibling_repos(&current);
    let names: Vec<&str> = siblings.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, vec!["LabAnalysisMono", "WFM-Mono"]);
}

#[test]
fn detect_run_profiles_finds_paired_dotnet_api_and_web_ui() {
    let (_tmp, root, _dirs) = setup();
    write(&root.join("API/Garments.Api.csproj"), "<Project />");
    write(&root.join("Tests/Garments.Tests.csproj"), "<Project />");
    write(&root.join("UI/package.json"), r#"{"scripts":{"dev":"vite"}}"#);

    let profiles = chimp_core::project::detect_run_profiles(&root);
    assert_eq!(profiles.len(), 2);
    assert!(profiles.iter().any(|p| p.program == "dotnet" && p.cwd.as_deref() == Some("API")));
    assert!(profiles.iter().any(|p| p.program == "npm" && p.cwd.as_deref() == Some("UI")));
}

#[test]
fn project_toml_parses_profiles_and_quick_actions() {
    let (_tmp, root, dirs) = setup();
    write(
        &root.join(".chimpide/project.toml"),
        r#"
schema = 1
[build]
[[build.profiles]]
name = "API"
cwd = "src/Api"
program = "dotnet"
args = ["watch", "run"]

[[build.quick_actions]]
name = "Migrate Test DB"
env = "test"
cwd = "src/Api"
program = "dotnet"
args = ["ef", "database", "update"]
"#,
    );
    let p = Project::open(&root, &dirs).expect("open");
    assert_eq!(p.config.build.profiles.len(), 1);
    assert_eq!(p.config.build.profiles[0].name, "API");
    assert_eq!(p.config.build.profiles[0].args, vec!["watch", "run"]);
    assert_eq!(p.config.build.quick_actions.len(), 1);
    assert_eq!(p.config.build.quick_actions[0].name, "Migrate Test DB");
    assert_eq!(
        p.config.build.quick_actions[0].env,
        chimp_core::config::EnvKind::Test
    );
}

#[test]
fn detect_feedback_config_reads_commented_appsettings_and_toml_overrides() {
    let (_tmp, root, dirs) = setup();
    write(
        &root.join("mcp/src/SurveyMcp/appsettings.json"),
        r#"{
  "SurveyMcp": {
    "DefaultEnvironment": "dev",
    // comment line with https://ignored.example
    "Environments": {
      "dev": { "BaseUrl": "https://apis-dev.ica.com/SurveyIntelligence/" },
      "test": { "BaseUrl": "https://apis-test.ica.com/SurveyIntelligence/" },
      "prod": { "BaseUrl": "https://apis.ica.com/SurveyIntelligence/" }
    }
  }
}"#,
    );
    let p = Project::open(&root, &dirs).expect("open");
    assert_eq!(p.config.feedback.default_env, "dev");
    assert_eq!(p.config.feedback.endpoint, "api/feedback");
    assert_eq!(p.config.feedback.environments.len(), 3);
    assert_eq!(p.config.feedback.environments[0].name, "dev");
    assert_eq!(
        p.config.feedback.environments[0].base_url,
        "https://apis-dev.ica.com/SurveyIntelligence"
    );

    // Explicit `.chimpide/project.toml` `[feedback]` overrides auto-detection.
    write(
        &root.join(".chimpide/project.toml"),
        r#"
schema = 1
[feedback]
default_env = "local"
endpoint = "api/v2/feedback"
auth = "none"

[[feedback.environments]]
name = "local"
env = "local"
base_url = "http://localhost:5150"
"#,
    );
    let p2 = Project::open(&root, &dirs).expect("open2");
    assert_eq!(p2.config.feedback.default_env, "local");
    assert_eq!(p2.config.feedback.endpoint, "api/v2/feedback");
    assert_eq!(
        p2.config.feedback.auth,
        chimp_core::config::FeedbackAuth::None
    );
    assert_eq!(p2.config.feedback.environments.len(), 1);
}
