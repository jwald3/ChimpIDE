//! Project discovery (data-model.md `Project`): root, Git metadata, Azure Repos link, config,
//! AI instructions and detected stack. Reads files only; never spawns Git.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::commands::CommandRule;
use crate::config::{
    self, Diagnostic, EnvKind, FeedbackAuth, FeedbackConfig, FeedbackEnvironment, ProjectConfig,
    RunProfile,
};
use crate::session::ReferenceRepo;
use crate::settings::AppDirs;

/// Azure DevOps organization + project + repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdoProjectRef {
    /// Organization, e.g. `contoso` for `https://dev.azure.com/contoso`.
    pub organization: String,
    /// Project name (decoded).
    pub project: String,
    /// Repository name (decoded).
    pub repository: String,
}

impl AdoProjectRef {
    /// Parses an Azure Repos clone URL (HTTPS `dev.azure.com` / `*.visualstudio.com`, or SSH
    /// `v3/` form). Returns `None` for any other remote.
    #[must_use]
    pub fn from_remote_url(url: &str) -> Option<Self> {
        let url = url.trim().trim_end_matches('/');
        if let Some(i) = url.find("v3/").filter(|_| url.contains("ssh.")) {
            let host = &url[..i];
            if !(host.contains("ssh.dev.azure.com") || host.contains("vs-ssh.visualstudio.com")) {
                return None;
            }
            let segs: Vec<_> = url[i + 3..].split('/').collect();
            return match segs.as_slice() {
                [org, project, repo] => Some(Self::decoded(org, project, repo)),
                _ => None,
            };
        }
        let rest = url
            .strip_prefix("https://")
            .or_else(|| url.strip_prefix("http://"))?;
        let (authority, path) = rest.split_once('/')?;
        let host = authority
            .rsplit('@')
            .next()
            .unwrap_or(authority)
            .to_ascii_lowercase();
        let segs: Vec<_> = path.split('/').filter(|s| !s.is_empty()).collect();
        let git = segs.iter().position(|s| *s == "_git")?;
        let repo = segs.get(git + 1)?.trim_end_matches(".git");
        if host == "dev.azure.com" {
            let org = segs.first().filter(|_| git >= 1)?;
            let project = if git >= 2 { segs[git - 1] } else { repo };
            Some(Self::decoded(org, project, repo))
        } else if let Some(org) = host.strip_suffix(".visualstudio.com") {
            let project = if git >= 1 { segs[git - 1] } else { repo };
            Some(Self::decoded(org, project, repo))
        } else {
            None
        }
    }

    fn decoded(org: &str, project: &str, repo: &str) -> Self {
        Self {
            organization: percent_decode(org),
            project: percent_decode(project),
            repository: percent_decode(repo),
        }
    }
}

/// Build ecosystems found in the project (drives default allowed commands).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Stack {
    /// `.sln`, `.slnx` or `.csproj` present.
    pub dotnet: bool,
    /// `package.json` present.
    pub node: bool,
}

/// An opened project.
#[derive(Debug, Clone)]
pub struct Project {
    /// Canonical root (no `\\?\` prefix).
    pub root_path: PathBuf,
    /// Inside a Git working tree (the root or any ancestor has `.git`).
    pub is_git_repo: bool,
    /// From `origin/HEAD`; required for "Start work".
    pub default_branch: Option<String>,
    /// Azure Repos link from config, else inferred from `origin`.
    pub ado_link: Option<AdoProjectRef>,
    /// Effective configuration.
    pub config: ProjectConfig,
    /// Config problems to show (banner for errors, problems list for warnings).
    pub diagnostics: Vec<Diagnostic>,
    /// Contents of the first existing instructions file (FR-015).
    pub ai_instructions: Option<String>,
    /// Detected ecosystems.
    pub stack: Stack,
}

/// Discovers sibling repositories next to `project_root` (e.g. under `source/repos`) that can be
/// attached as read-only reference repos for cross-repo styling/pattern lookup.
#[must_use]
pub fn sibling_repos(project_root: &Path) -> Vec<ReferenceRepo> {
    let Some(parent) = project_root.parent() else {
        return Vec::new();
    };
    let Ok(entries) = fs::read_dir(parent) else {
        return Vec::new();
    };
    let mut repos = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let canon = canonical_root(&path).unwrap_or(path);
        if canon == project_root {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let looks_like_repo = canon.join(".git").exists()
            || canon.join("CLAUDE.md").exists()
            || canon.join("AGENTS.md").exists()
            || canon.join("README.md").exists()
            || canon.join("package.json").exists();
        if looks_like_repo {
            repos.push(ReferenceRepo {
                name,
                root_path: canon,
            });
        }
    }
    repos.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    repos
}

/// Auto-detects paired backend (.NET API) + frontend (Node/Vite/SolidJS) run profiles in `root`
/// when none are explicitly configured in `.chimpide/project.toml`.
#[must_use]
pub fn detect_run_profiles(root: &Path) -> Vec<RunProfile> {
    let mut profiles = Vec::new();
    let mut found_api = false;
    let mut found_web = false;

    let check_dir = |dir: &Path, rel: Option<String>, profiles: &mut Vec<RunProfile>, found_api: &mut bool, found_web: &mut bool| {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        let mut has_csproj = false;
        let mut has_pkg_json = false;
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_lowercase();
            if name.ends_with(".csproj") && !name.contains("test") && !name.contains("mcp") {
                has_csproj = true;
            } else if name == "package.json" {
                has_pkg_json = true;
            }
        }
        if has_csproj && !*found_api {
            *found_api = true;
            let label = rel
                .as_deref()
                .map_or_else(|| "API".into(), |r| format!("API ({r})"));
            profiles.push(RunProfile {
                name: label,
                cwd: rel.clone(),
                program: "dotnet".into(),
                args: vec!["run".into()],
            });
        }
        if has_pkg_json && !*found_web {
            *found_web = true;
            let label = rel
                .as_deref()
                .map_or_else(|| "Web UI".into(), |r| format!("Web UI ({r})"));
            profiles.push(RunProfile {
                name: label,
                cwd: rel,
                program: "npm".into(),
                args: vec!["run".into(), "dev".into()],
            });
        }
    };

    check_dir(root, None, &mut profiles, &mut found_api, &mut found_web);
    for entry in fs::read_dir(root).into_iter().flatten().flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let lower = name.to_lowercase();
        if lower.starts_with('.')
            || matches!(
                lower.as_str(),
                "node_modules" | "bin" | "obj" | "target" | "tests" | "mcp" | "docs" | "artifacts"
            )
            || lower.starts_with("wt-")
        {
            continue;
        }
        check_dir(
            &path,
            Some(name.clone()),
            &mut profiles,
            &mut found_api,
            &mut found_web,
        );
        // Also scan 1 level deeper (e.g. `src/MyApi` or `API/GarmentsAPI`)
        for sub in fs::read_dir(&path).into_iter().flatten().flatten() {
            let sub_path = sub.path();
            if !sub_path.is_dir() {
                continue;
            }
            let sub_name = sub.file_name().to_string_lossy().into_owned();
            let sub_lower = sub_name.to_lowercase();
            if sub_lower.starts_with('.') || sub_lower.contains("test") || sub_lower == "node_modules" {
                continue;
            }
            check_dir(
                &sub_path,
                Some(format!("{name}/{sub_name}")),
                &mut profiles,
                &mut found_api,
                &mut found_web,
            );
        }
    }
    profiles
}

/// Auto-detects an app's feedback API environments from repo `appsettings.json` files (such as
/// `mcp/src/*/appsettings.json` containing `Environments: { dev/test/prod: { BaseUrl } }`).
#[must_use]
pub fn detect_feedback_config(root: &Path) -> Option<FeedbackConfig> {
    let mut candidates = Vec::new();
    for base in [root.join("mcp").join("src"), root.join("src")] {
        if let Ok(entries) = fs::read_dir(&base) {
            for entry in entries.flatten() {
                let cfg = entry.path().join("appsettings.json");
                if cfg.is_file() {
                    candidates.push(cfg);
                }
            }
        }
    }

    for path in candidates {
        let Ok(raw) = fs::read_to_string(&path) else {
            continue;
        };
        let cleaned = strip_json_line_comments(&raw);
        let Ok(val) = serde_json::from_str::<serde_json::Value>(&cleaned) else {
            continue;
        };
        let Some(obj) = val.as_object() else {
            continue;
        };
        for section in obj.values() {
            let Some(envs_obj) = section.get("Environments").and_then(|v| v.as_object()) else {
                continue;
            };
            let mut environments = Vec::new();
            for (name, env_val) in envs_obj {
                let Some(url) = env_val
                    .get("BaseUrl")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                else {
                    continue;
                };
                let env_kind = match name.to_lowercase().as_str() {
                    "dev" | "development" => EnvKind::Dev,
                    "test" | "qa" => EnvKind::Test,
                    "staging" | "stage" | "uat" => EnvKind::Staging,
                    "prod" | "production" => EnvKind::Prod,
                    _ => EnvKind::Local,
                };
                environments.push(FeedbackEnvironment {
                    name: name.clone(),
                    env: env_kind,
                    base_url: url.trim_end_matches('/').to_owned(),
                });
            }
            if !environments.is_empty() {
                environments.sort_by_key(|e| match e.env {
                    EnvKind::Dev => 0,
                    EnvKind::Test => 1,
                    EnvKind::Staging => 2,
                    EnvKind::Prod => 3,
                    EnvKind::Local => 4,
                });
                let default_env = section
                    .get("DefaultEnvironment")
                    .and_then(|v| v.as_str())
                    .map_or_else(|| environments[0].name.clone(), str::to_owned);
                return Some(FeedbackConfig {
                    default_env,
                    endpoint: "api/feedback".into(),
                    auth: FeedbackAuth::Negotiate,
                    environments,
                });
            }
        }
    }
    None
}

fn strip_json_line_comments(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for line in input.lines() {
        let mut in_str = false;
        let mut escaped = false;
        let bytes = line.as_bytes();
        let mut cut = line.len();
        let mut i = 0;
        while i < bytes.len() {
            let b = bytes[i];
            if in_str {
                if escaped {
                    escaped = false;
                } else if b == b'\\' {
                    escaped = true;
                } else if b == b'"' {
                    in_str = false;
                }
            } else if b == b'"' {
                in_str = true;
            } else if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
                cut = i;
                break;
            }
            i += 1;
        }
        out.push_str(&line[..cut]);
        out.push('\n');
    }
    out
}

impl Project {
    /// Opens the folder at `root`.
    ///
    /// # Errors
    /// The folder does not exist or cannot be read.
    pub fn open(root: &Path, dirs: &AppDirs) -> crate::Result<Self> {
        let root_path = canonical_root(root)?;
        let project_toml = read_optional(&root_path.join(".chimpide").join("project.toml"))?;
        let user_toml = read_optional(&dirs.project_override_file(&root_path))?;
        let mut loaded = config::load(project_toml.as_deref(), user_toml.as_deref());
        if loaded.config.feedback.environments.is_empty()
            && let Some(detected) = detect_feedback_config(&root_path)
        {
            loaded.config.feedback = detected;
        }

        let git = GitDirs::find(&root_path);
        let default_branch = git.as_ref().and_then(GitDirs::default_branch);
        let inferred = git
            .as_ref()
            .and_then(GitDirs::origin_url)
            .and_then(|u| AdoProjectRef::from_remote_url(&u));
        let ado_link = merge_ado(inferred.as_ref(), &loaded.config.azure_devops);

        let ai_instructions = loaded
            .config
            .ai
            .instructions_files
            .iter()
            .find_map(|name| fs::read_to_string(root_path.join(name)).ok());

        Ok(Self {
            stack: detect_stack(&root_path),
            is_git_repo: git.is_some(),
            default_branch,
            ado_link,
            config: loaded.config,
            diagnostics: loaded.diagnostics,
            ai_instructions,
            root_path,
        })
    }

    /// Commands the agent may run without asking: the config's list when given, otherwise
    /// build/test/lint/format for the detected stack (data-model.md `ProjectConfig.allowed_commands`).
    #[must_use]
    pub fn allowed_commands(&self) -> Vec<CommandRule> {
        if let Some(rules) = &self.config.ai.allowed_commands {
            return rules.clone();
        }
        let mut rules = Vec::new();
        if self.stack.dotnet {
            for verb in ["build", "test", "format"] {
                rules.push(rule("dotnet", &[verb]));
            }
        }
        if self.stack.node {
            rules.push(rule("npm", &["test"]));
            for script in ["build", "test", "lint", "format"] {
                rules.push(rule("npm", &["run", script]));
            }
        }
        rules
    }
}

/// Canonicalizes `path` without the Windows `\\?\` prefix (which Git and other tools reject).
///
/// # Errors
/// The path does not exist or cannot be read.
pub fn canonical_root(path: &Path) -> io::Result<PathBuf> {
    let canonical = fs::canonicalize(path)?;
    let text = canonical.to_string_lossy();
    Ok(match text.strip_prefix(r"\\?\") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => PathBuf::from(rest),
        _ => canonical,
    })
}

fn rule(program: &str, args: &[&str]) -> CommandRule {
    CommandRule {
        program: program.into(),
        args_prefix: args.iter().map(|a| (*a).to_owned()).collect(),
    }
}

fn read_optional(path: &Path) -> crate::Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

fn merge_ado(
    inferred: Option<&AdoProjectRef>,
    cfg: &config::AzureDevOpsConfig,
) -> Option<AdoProjectRef> {
    let pick = |configured: &str, fallback: Option<&String>| {
        if configured.is_empty() {
            fallback.cloned()
        } else {
            Some(configured.to_owned())
        }
    };
    Some(AdoProjectRef {
        organization: pick(&cfg.organization, inferred.map(|r| &r.organization))?,
        project: pick(&cfg.project, inferred.map(|r| &r.project))?,
        repository: pick(&cfg.repository, inferred.map(|r| &r.repository))?,
    })
}

/// The worktree's git dir and the repository's common dir (they differ for linked worktrees).
struct GitDirs {
    common: PathBuf,
}

impl GitDirs {
    fn find(root: &Path) -> Option<Self> {
        let dot_git = root
            .ancestors()
            .map(|dir| dir.join(".git"))
            .find(|p| p.exists())?;
        let git_dir = if dot_git.is_dir() {
            dot_git
        } else {
            let text = fs::read_to_string(&dot_git).ok()?;
            let target = text.trim().strip_prefix("gitdir:")?.trim();
            dot_git.parent()?.join(target)
        };
        let common = match fs::read_to_string(git_dir.join("commondir")) {
            Ok(rel) => git_dir.join(rel.trim()),
            Err(_) => git_dir,
        };
        Some(Self { common })
    }

    fn default_branch(&self) -> Option<String> {
        let text = fs::read_to_string(self.common.join("refs/remotes/origin/HEAD")).ok()?;
        let target = text.trim().strip_prefix("ref:")?.trim();
        target
            .strip_prefix("refs/remotes/origin/")
            .map(str::to_owned)
    }

    fn origin_url(&self) -> Option<String> {
        let text = fs::read_to_string(self.common.join("config")).ok()?;
        let mut in_origin = false;
        for line in text.lines().map(str::trim) {
            if line.starts_with('[') {
                in_origin = line.replace(' ', "") == r#"[remote"origin"]"#;
            } else if in_origin
                && let Some((key, value)) = line.split_once('=')
                && key.trim() == "url"
            {
                return Some(value.trim().to_owned());
            }
        }
        None
    }
}

/// Looks at the root and its immediate subfolders (skipping hidden and build folders).
fn detect_stack(root: &Path) -> Stack {
    let mut stack = Stack::default();
    let mut visit = |dir: &Path, descend: bool| -> Vec<PathBuf> {
        let mut subdirs = Vec::new();
        for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_lowercase();
            if path.is_dir() {
                let skip = name.starts_with('.')
                    || matches!(name.as_str(), "node_modules" | "bin" | "obj");
                if descend && !skip {
                    subdirs.push(path);
                }
            } else if name == "package.json" {
                stack.node = true;
            } else if [".sln", ".slnx", ".csproj"]
                .iter()
                .any(|ext| name.ends_with(ext))
            {
                stack.dotnet = true;
            }
        }
        subdirs
    };
    for sub in visit(root, true) {
        visit(&sub, false);
    }
    stack
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = bytes
            .get(i + 1..i + 3)
            .and_then(|h| std::str::from_utf8(h).ok());
        match (bytes[i], hex.and_then(|h| u8::from_str_radix(h, 16).ok())) {
            (b'%', Some(byte)) => {
                out.push(byte);
                i += 3;
            }
            (byte, _) => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}
