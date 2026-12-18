//! `.chimpide/project.toml` loading and validation
//! (specs/001-ai-first-ide/contracts/project-config.md, data-model.md `ProjectConfig`).
//!
//! Loading never fails: an unreadable or unsupported file is ignored with an error diagnostic, an
//! invalid value falls back to that key's default with an error diagnostic, and unknown keys or
//! dropped list entries produce warnings.

use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use serde::{Deserialize, Serialize};
use toml::{Table, Value};

pub use crate::commands::CommandRule;
use crate::commands::{is_destructive, is_shell_interpreter};
use crate::refname::is_valid_branch_name;

const SCHEMA_VERSION: i64 = 1;
const MIN_TASK_BUDGET_TOKENS: u64 = 20_000;
const SLUG_MAX: usize = 40;

/// Secrets globs that are always excluded from AI context (FR-013, FR-029).
pub const BUILTIN_EXCLUSIONS: &[&str] = &[
    ".env*",
    "**/.env*",
    "**/*.pfx",
    "**/*.key",
    "**/secrets*.json",
    "**/appsettings.*.json",
];

/// Which file a diagnostic came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigSource {
    /// `.chimpide/project.toml` in the repository.
    Project,
    /// The per-user override file.
    User,
}

/// Warning: the file still loaded as written. Error: something was ignored or defaulted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    /// Shown in the problems list; nothing the user wrote was lost except the named entry.
    Warning,
    /// Shown as an error banner; a default replaced what the user wrote.
    Error,
}

/// A problem found while loading a config file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    /// File the problem is in.
    pub source: ConfigSource,
    /// Warning or error.
    pub severity: Severity,
    /// Dotted key path, e.g. `ai.budget.max_steps` or `ai.exclusions[0]`.
    pub key: String,
    /// Human-readable explanation.
    pub message: String,
}

/// The effective configuration plus everything that went wrong producing it.
#[derive(Debug, Clone, PartialEq)]
pub struct LoadedConfig {
    /// Effective configuration (defaults, then project file, then user file).
    pub config: ProjectConfig,
    /// Problems in the order they were found.
    pub diagnostics: Vec<Diagnostic>,
}

/// `[git]` section.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GitConfig {
    /// Template for story/task branches; contains `{id}` and optionally `{slug}`.
    pub branch_naming: String,
    /// Template for bug branches.
    pub bug_branch_naming: String,
    /// How commits reference the work item (FR-020).
    pub commit_link_style: CommitLinkStyle,
}

impl GitConfig {
    /// Renders the branch name for a work item (`{slug}` = lowercase title, max 40 chars).
    #[must_use]
    pub fn render_branch(&self, is_bug: bool, id: u64, title: &str) -> String {
        let template = if is_bug {
            &self.bug_branch_naming
        } else {
            &self.branch_naming
        };
        render_template(template, id, &slugify(title))
    }
}

/// `git.commit_link_style`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommitLinkStyle {
    /// `#1234` in the message, which Azure Repos links to the work item.
    HashId,
    /// No reference added.
    None,
}

/// `[azure_devops]` section; empty strings mean "infer from the origin remote".
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
pub struct AzureDevOpsConfig {
    /// Organization name.
    pub organization: String,
    /// Project name.
    pub project: String,
    /// Repository name.
    pub repository: String,
}

/// `ai.mode` (FR-032, FR-010c).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiMode {
    /// Runs without prompts except for policy "ask" actions.
    Autonomous,
    /// Every command needs approval.
    ApproveCommands,
    /// Every edit and command needs approval.
    ApproveEverything,
}

/// `[ai.budget]` (FR-010a).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunBudget {
    /// Maximum agent steps per run.
    pub max_steps: u64,
    /// Maximum wall-clock minutes per run.
    pub max_minutes: u64,
    /// Maximum tokens per run (task budget; at least 20,000).
    pub max_tokens: u64,
}

/// AI backend provider (`claude_code` uses local Claude Code CLI & subscription; `anthropic_api`
/// calls the Anthropic Messages HTTP API directly with an API key).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiProvider {
    /// Local `claude` (Claude Code CLI) — inherits subscription login, MCP servers, skills, CLAUDE.md.
    #[default]
    ClaudeCode,
    /// Direct Anthropic Messages API (requires `ANTHROPIC_API_KEY` or Credential Manager key).
    AnthropicApi,
}

/// `[ai]` section.
#[derive(Debug, Clone, Serialize)]
pub struct AiConfig {
    /// Which AI backend runs prompts (`claude_code` or `anthropic_api`).
    pub provider: AiProvider,
    /// Claude model id.
    pub model: String,
    /// Approval mode.
    pub mode: AiMode,
    /// Instruction files, first existing one wins (FR-015).
    pub instructions_files: Vec<String>,
    /// Run limits.
    pub budget: RunBudget,
    /// Explicit allow rules; `None` means "use the detected stack's defaults".
    pub allowed_commands: Option<Vec<CommandRule>>,
    exclusions: Vec<String>,
    #[serde(skip)]
    matcher: GlobSet,
}

impl PartialEq for AiConfig {
    fn eq(&self, other: &Self) -> bool {
        // `matcher` is derived from `exclusions`, so it is not compared.
        self.provider == other.provider
            && self.model == other.model
            && self.mode == other.mode
            && self.instructions_files == other.instructions_files
            && self.budget == other.budget
            && self.allowed_commands == other.allowed_commands
            && self.exclusions == other.exclusions
    }
}

impl AiConfig {
    /// User-configured exclusion globs (the built-in secrets set is applied in addition).
    #[must_use]
    pub fn exclusions(&self) -> &[String] {
        &self.exclusions
    }

    /// Whether a project-relative path is excluded from AI context.
    #[must_use]
    pub fn is_excluded(&self, relative_path: &str) -> bool {
        self.matcher.is_match(relative_path.replace('\\', "/"))
    }

    fn set_exclusions(&mut self, exclusions: Vec<String>) {
        self.matcher = build_matcher(&exclusions);
        self.exclusions = exclusions;
    }
}

/// Environment badge color for quick actions (`dev`, `test`, `staging`, `prod`, `local`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EnvKind {
    /// Local developer machine.
    #[default]
    Local,
    /// Development environment.
    Dev,
    /// Test / QA environment.
    Test,
    /// Staging / Pre-deployment environment.
    Staging,
    /// Production environment.
    Prod,
}

/// One runnable service inside a compound run profile (e.g. .NET API or Vite frontend).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunProfile {
    /// Tab / service display name (e.g. `"API"`, `"Web UI"`).
    pub name: String,
    /// Optional project-relative working directory.
    #[serde(default)]
    pub cwd: Option<String>,
    /// Executable program (no shell).
    pub program: String,
    /// Argument list.
    #[serde(default)]
    pub args: Vec<String>,
}

/// One quick-action command button (e.g. `Migrate Dev`, `Migrate Test`) with subtle env stripe.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuickAction {
    /// Button label.
    pub name: String,
    /// Environment stripe color.
    #[serde(default)]
    pub env: EnvKind,
    /// Optional project-relative working directory.
    #[serde(default)]
    pub cwd: Option<String>,
    /// Executable program.
    pub program: String,
    /// Argument list.
    #[serde(default)]
    pub args: Vec<String>,
}

/// `[build]` section (FR-005).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BuildConfig {
    /// Program and arguments for the Build action.
    pub build_command: Vec<String>,
    /// Program and arguments for the Test action.
    pub test_command: Vec<String>,
    /// Where test result files (TRX or `JUnit` XML) appear.
    pub test_results_glob: String,
    /// Compound run profiles (API + Frontend services started together).
    #[serde(default)]
    pub profiles: Vec<RunProfile>,
    /// Configurable quick-action buttons with environment stripes.
    #[serde(default)]
    pub quick_actions: Vec<QuickAction>,
}

/// Authentication mode for an application's feedback API.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FeedbackAuth {
    /// Windows Integrated Authentication (Kerberos/NTLM via Negotiate).
    #[default]
    Negotiate,
    /// No authentication header (e.g. local dev server).
    None,
}

/// One environment target for an application's feedback API (e.g. dev / test / prod).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeedbackEnvironment {
    /// Display & lookup name (e.g. `"dev"`, `"test"`, `"prod"`, `"local"`).
    pub name: String,
    /// Visual environment stripe category.
    #[serde(default)]
    pub env: EnvKind,
    /// Application root URL (e.g. `"https://apis-dev.ica.com/SurveyIntelligence"`).
    pub base_url: String,
}

/// `[feedback]` section — connects ChimpIDE's Feedback Inbox to an app's feedback API/database.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeedbackConfig {
    /// Default environment name (e.g. `"dev"`).
    pub default_env: String,
    /// Relative API path for feedback items (default `"api/feedback"`).
    pub endpoint: String,
    /// Authentication mode (`negotiate` or `none`).
    pub auth: FeedbackAuth,
    /// Configured environments (auto-detected from repo `appsettings.json` when empty).
    #[serde(default)]
    pub environments: Vec<FeedbackEnvironment>,
}

impl Default for FeedbackConfig {
    fn default() -> Self {
        Self {
            default_env: "dev".into(),
            endpoint: "api/feedback".into(),
            auth: FeedbackAuth::Negotiate,
            environments: Vec::new(),
        }
    }
}

/// Effective project configuration.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ProjectConfig {
    /// `[git]`
    pub git: GitConfig,
    /// `[azure_devops]`
    pub azure_devops: AzureDevOpsConfig,
    /// `[ai]`
    pub ai: AiConfig,
    /// `[build]`
    pub build: BuildConfig,
    /// `[feedback]`
    pub feedback: FeedbackConfig,
}

impl Default for ProjectConfig {
    fn default() -> Self {
        Self {
            git: GitConfig {
                branch_naming: "feature/{id}-{slug}".into(),
                bug_branch_naming: "bugfix/{id}-{slug}".into(),
                commit_link_style: CommitLinkStyle::HashId,
            },
            azure_devops: AzureDevOpsConfig::default(),
            ai: AiConfig {
                provider: AiProvider::ClaudeCode,
                model: "claude-opus-5-5".into(),
                mode: AiMode::Autonomous,
                instructions_files: strings(&[
                    "CLAUDE.md",
                    "AGENTS.md",
                    ".chimpide/instructions.md",
                ]),
                budget: RunBudget {
                    max_steps: 200,
                    max_minutes: 45,
                    max_tokens: 2_000_000,
                },
                allowed_commands: None,
                exclusions: Vec::new(),
                matcher: build_matcher(&[]),
            },
            build: BuildConfig {
                build_command: strings(&["dotnet", "build"]),
                test_command: strings(&["dotnet", "test", "--logger", "trx"]),
                test_results_glob: "**/TestResults/*.trx".into(),
                profiles: Vec::new(),
                quick_actions: Vec::new(),
            },
            feedback: FeedbackConfig::default(),
        }
    }
}

/// Loads the effective configuration from the project file and the per-user override file
/// (either may be absent). User values win, except `ai.exclusions`, which are merged.
#[must_use]
pub fn load(project_toml: Option<&str>, user_toml: Option<&str>) -> LoadedConfig {
    let mut diagnostics = Vec::new();
    let project = project_toml.map_or_else(Partial::default, |text| {
        parse_file(text, ConfigSource::Project, &mut diagnostics)
    });
    let user = user_toml.map_or_else(Partial::default, |text| {
        parse_file(text, ConfigSource::User, &mut diagnostics)
    });
    LoadedConfig {
        config: user.over(project).finish(),
        diagnostics,
    }
}

/// Values found in one file; `None` = not set (or invalid, already reported).
#[derive(Default)]
struct Partial {
    branch_naming: Option<String>,
    bug_branch_naming: Option<String>,
    commit_link_style: Option<CommitLinkStyle>,
    organization: Option<String>,
    project: Option<String>,
    repository: Option<String>,
    provider: Option<AiProvider>,
    model: Option<String>,
    mode: Option<AiMode>,
    instructions_files: Option<Vec<String>>,
    exclusions: Option<Vec<String>>,
    max_steps: Option<u64>,
    max_minutes: Option<u64>,
    max_tokens: Option<u64>,
    allowed_commands: Option<Vec<CommandRule>>,
    build_command: Option<Vec<String>>,
    test_command: Option<Vec<String>>,
    test_results_glob: Option<String>,
    profiles: Option<Vec<RunProfile>>,
    quick_actions: Option<Vec<QuickAction>>,
    feedback_default_env: Option<String>,
    feedback_endpoint: Option<String>,
    feedback_auth: Option<FeedbackAuth>,
    feedback_environments: Option<Vec<FeedbackEnvironment>>,
}

impl Partial {
    /// `self` (higher priority) over `lower`.
    fn over(self, lower: Self) -> Self {
        let exclusions = match (lower.exclusions, self.exclusions) {
            (Some(mut base), Some(extra)) => {
                for glob in extra {
                    if !base.contains(&glob) {
                        base.push(glob);
                    }
                }
                Some(base)
            }
            (base, extra) => extra.or(base),
        };
        Self {
            branch_naming: self.branch_naming.or(lower.branch_naming),
            bug_branch_naming: self.bug_branch_naming.or(lower.bug_branch_naming),
            commit_link_style: self.commit_link_style.or(lower.commit_link_style),
            organization: self.organization.or(lower.organization),
            project: self.project.or(lower.project),
            repository: self.repository.or(lower.repository),
            provider: self.provider.or(lower.provider),
            model: self.model.or(lower.model),
            mode: self.mode.or(lower.mode),
            instructions_files: self.instructions_files.or(lower.instructions_files),
            exclusions,
            max_steps: self.max_steps.or(lower.max_steps),
            max_minutes: self.max_minutes.or(lower.max_minutes),
            max_tokens: self.max_tokens.or(lower.max_tokens),
            allowed_commands: self.allowed_commands.or(lower.allowed_commands),
            build_command: self.build_command.or(lower.build_command),
            test_command: self.test_command.or(lower.test_command),
            test_results_glob: self.test_results_glob.or(lower.test_results_glob),
            profiles: self.profiles.or(lower.profiles),
            quick_actions: self.quick_actions.or(lower.quick_actions),
            feedback_default_env: self.feedback_default_env.or(lower.feedback_default_env),
            feedback_endpoint: self.feedback_endpoint.or(lower.feedback_endpoint),
            feedback_auth: self.feedback_auth.or(lower.feedback_auth),
            feedback_environments: self.feedback_environments.or(lower.feedback_environments),
        }
    }

    fn finish(self) -> ProjectConfig {
        let mut c = ProjectConfig::default();
        set(&mut c.git.branch_naming, self.branch_naming);
        set(&mut c.git.bug_branch_naming, self.bug_branch_naming);
        set(&mut c.git.commit_link_style, self.commit_link_style);
        set(&mut c.azure_devops.organization, self.organization);
        set(&mut c.azure_devops.project, self.project);
        set(&mut c.azure_devops.repository, self.repository);
        set(&mut c.ai.provider, self.provider);
        set(&mut c.ai.model, self.model);
        set(&mut c.ai.mode, self.mode);
        set(&mut c.ai.instructions_files, self.instructions_files);
        set(&mut c.ai.budget.max_steps, self.max_steps);
        set(&mut c.ai.budget.max_minutes, self.max_minutes);
        set(&mut c.ai.budget.max_tokens, self.max_tokens);
        c.ai.allowed_commands = self.allowed_commands;
        if let Some(exclusions) = self.exclusions {
            c.ai.set_exclusions(exclusions);
        }
        set(&mut c.build.build_command, self.build_command);
        set(&mut c.build.test_command, self.test_command);
        set(&mut c.build.test_results_glob, self.test_results_glob);
        set(&mut c.build.profiles, self.profiles);
        set(&mut c.build.quick_actions, self.quick_actions);
        set(&mut c.feedback.default_env, self.feedback_default_env);
        set(&mut c.feedback.endpoint, self.feedback_endpoint);
        set(&mut c.feedback.auth, self.feedback_auth);
        set(&mut c.feedback.environments, self.feedback_environments);
        c
    }
}

fn set<T>(slot: &mut T, value: Option<T>) {
    if let Some(v) = value {
        *slot = v;
    }
}

fn parse_file(text: &str, source: ConfigSource, diagnostics: &mut Vec<Diagnostic>) -> Partial {
    let mut r = Reader {
        source,
        diagnostics,
    };
    let table: Table = match text.parse() {
        Ok(t) => t,
        Err(e) => {
            r.error("", format!("file ignored: not valid TOML: {}", e.message()));
            return Partial::default();
        }
    };
    match table.get("schema") {
        Some(Value::Integer(SCHEMA_VERSION)) => {}
        Some(other) => {
            r.error(
                "schema",
                format!("file ignored: unsupported schema {other}; expected 1"),
            );
            return Partial::default();
        }
        None => {
            r.error("schema", "file ignored: `schema = 1` is required".into());
            return Partial::default();
        }
    }
    r.unknown_keys(
        &table,
        "",
        &["schema", "git", "azure_devops", "ai", "build", "feedback"],
    );

    let mut p = Partial::default();
    if let Some(git) = r.section(&table, "", "git") {
        r.unknown_keys(
            git,
            "git.",
            &["branch_naming", "bug_branch_naming", "commit_link_style"],
        );
        p.branch_naming = r.value(git, "git.", "branch_naming", parse_branch_template);
        p.bug_branch_naming = r.value(git, "git.", "bug_branch_naming", parse_branch_template);
        p.commit_link_style = r.value(git, "git.", "commit_link_style", parse_enum);
    }
    if let Some(ado) = r.section(&table, "", "azure_devops") {
        r.unknown_keys(
            ado,
            "azure_devops.",
            &["organization", "project", "repository"],
        );
        p.organization = r.value(ado, "azure_devops.", "organization", parse_string);
        p.project = r.value(ado, "azure_devops.", "project", parse_string);
        p.repository = r.value(ado, "azure_devops.", "repository", parse_string);
    }
    if let Some(ai) = r.section(&table, "", "ai") {
        r.read_ai(ai, &mut p);
    }
    if let Some(build) = r.section(&table, "", "build") {
        r.unknown_keys(
            build,
            "build.",
            &[
                "build_command",
                "test_command",
                "test_results_glob",
                "profiles",
                "quick_actions",
            ],
        );
        p.build_command = r.value(build, "build.", "build_command", parse_command_line);
        p.test_command = r.value(build, "build.", "test_command", parse_command_line);
        p.test_results_glob = r.value(build, "build.", "test_results_glob", parse_nonempty);
        if let Some(val) = build.get("profiles") {
            if let Ok(parsed) = val.clone().try_into::<Vec<RunProfile>>() {
                p.profiles = Some(parsed);
            } else {
                r.warn("build.profiles", "invalid run profiles ignored".into());
            }
        }
        if let Some(val) = build.get("quick_actions") {
            if let Ok(parsed) = val.clone().try_into::<Vec<QuickAction>>() {
                p.quick_actions = Some(parsed);
            } else {
                r.warn("build.quick_actions", "invalid quick actions ignored".into());
            }
        }
    }
    if let Some(fb) = r.section(&table, "", "feedback") {
        r.unknown_keys(
            fb,
            "feedback.",
            &["default_env", "endpoint", "auth", "environments"],
        );
        p.feedback_default_env = r.value(fb, "feedback.", "default_env", parse_nonempty);
        p.feedback_endpoint = r.value(fb, "feedback.", "endpoint", parse_nonempty);
        p.feedback_auth = r.value(fb, "feedback.", "auth", parse_enum);
        if let Some(val) = fb.get("environments") {
            if let Ok(parsed) = val.clone().try_into::<Vec<FeedbackEnvironment>>() {
                p.feedback_environments = Some(parsed);
            } else {
                r.warn(
                    "feedback.environments",
                    "invalid feedback environments ignored".into(),
                );
            }
        }
    }
    p
}

struct Reader<'a> {
    source: ConfigSource,
    diagnostics: &'a mut Vec<Diagnostic>,
}

impl Reader<'_> {
    fn push(&mut self, severity: Severity, key: &str, message: String) {
        self.diagnostics.push(Diagnostic {
            source: self.source,
            severity,
            key: key.into(),
            message,
        });
    }

    fn error(&mut self, key: &str, message: String) {
        self.push(Severity::Error, key, message);
    }

    fn warn(&mut self, key: &str, message: String) {
        self.push(Severity::Warning, key, message);
    }

    fn unknown_keys(&mut self, table: &Table, prefix: &str, known: &[&str]) {
        for key in table.keys().filter(|k| !known.contains(&k.as_str())) {
            self.warn(&format!("{prefix}{key}"), "unknown key ignored".into());
        }
    }

    fn section<'t>(&mut self, table: &'t Table, prefix: &str, key: &str) -> Option<&'t Table> {
        if let Value::Table(t) = table.get(key)? {
            Some(t)
        } else {
            self.error(
                &format!("{prefix}{key}"),
                "expected a table; defaults used".into(),
            );
            None
        }
    }

    fn value<T>(
        &mut self,
        table: &Table,
        prefix: &str,
        key: &str,
        parse: impl Fn(&Value) -> Result<T, String>,
    ) -> Option<T> {
        match parse(table.get(key)?) {
            Ok(v) => Some(v),
            Err(why) => {
                self.error(&format!("{prefix}{key}"), format!("{why}; default used"));
                None
            }
        }
    }

    fn read_ai(&mut self, ai: &Table, p: &mut Partial) {
        let known = [
            "provider",
            "model",
            "mode",
            "instructions_files",
            "exclusions",
            "budget",
            "allowed_commands",
        ];
        self.unknown_keys(ai, "ai.", &known);
        p.provider = self.value(ai, "ai.", "provider", parse_enum);
        p.model = self.value(ai, "ai.", "model", parse_nonempty);
        p.mode = self.value(ai, "ai.", "mode", parse_enum);
        p.instructions_files = self.value(ai, "ai.", "instructions_files", parse_string_list);
        p.exclusions = self.read_exclusions(ai);
        if let Some(budget) = self.section(ai, "ai.", "budget") {
            self.unknown_keys(
                budget,
                "ai.budget.",
                &["max_steps", "max_minutes", "max_tokens"],
            );
            p.max_steps = self.value(budget, "ai.budget.", "max_steps", |v| parse_min(v, 1));
            p.max_minutes = self.value(budget, "ai.budget.", "max_minutes", |v| parse_min(v, 1));
            p.max_tokens = self.value(budget, "ai.budget.", "max_tokens", |v| {
                parse_min(v, MIN_TASK_BUDGET_TOKENS)
            });
        }
        p.allowed_commands = self.read_allowed_commands(ai);
    }

    fn read_exclusions(&mut self, ai: &Table) -> Option<Vec<String>> {
        let Value::Array(items) = ai.get("exclusions")? else {
            self.error(
                "ai.exclusions",
                "expected a list of globs; default used".into(),
            );
            return None;
        };
        let mut out = Vec::new();
        for (i, item) in items.iter().enumerate() {
            let key = format!("ai.exclusions[{i}]");
            match item.as_str().map(|s| (s, glob(s))) {
                Some((s, Ok(_))) => out.push(s.to_owned()),
                Some((_, Err(e))) => self.warn(&key, format!("entry dropped: invalid glob: {e}")),
                None => self.warn(&key, "entry dropped: expected a string".into()),
            }
        }
        Some(out)
    }

    fn read_allowed_commands(&mut self, ai: &Table) -> Option<Vec<CommandRule>> {
        let Value::Array(items) = ai.get("allowed_commands")? else {
            self.error(
                "ai.allowed_commands",
                "expected a list of tables; default used".into(),
            );
            return None;
        };
        let mut out = Vec::new();
        for (i, item) in items.iter().enumerate() {
            let prefix = format!("ai.allowed_commands[{i}]");
            let Value::Table(entry) = item else {
                self.warn(&prefix, "entry dropped: expected a table".into());
                continue;
            };
            self.unknown_keys(entry, &format!("{prefix}."), &["program", "args_prefix"]);
            match parse_rule(entry) {
                Ok(rule) => out.push(rule),
                Err(why) => self.warn(&prefix, format!("entry dropped: {why}")),
            }
        }
        Some(out)
    }
}

fn parse_rule(entry: &Table) -> Result<CommandRule, String> {
    let program = entry.get("program").ok_or("missing `program`")?;
    let program = parse_nonempty(program)?;
    let args_prefix = entry
        .get("args_prefix")
        .map_or(Ok(Vec::new()), parse_string_list)?;
    if is_shell_interpreter(&program) {
        return Err(format!(
            "`{program}` is a shell interpreter and can never be allowed"
        ));
    }
    if is_destructive(&program, &args_prefix) {
        return Err(format!(
            "`{program} {}` is destructive",
            args_prefix.join(" ")
        ));
    }
    Ok(CommandRule {
        program,
        args_prefix,
    })
}

fn parse_string(v: &Value) -> Result<String, String> {
    v.as_str()
        .map(str::to_owned)
        .ok_or_else(|| "expected a string".into())
}

fn parse_nonempty(v: &Value) -> Result<String, String> {
    let s = parse_string(v)?;
    if s.trim().is_empty() {
        Err("must not be empty".into())
    } else {
        Ok(s)
    }
}

fn parse_string_list(v: &Value) -> Result<Vec<String>, String> {
    v.as_array()
        .ok_or("expected a list of strings")?
        .iter()
        .map(|item| {
            item.as_str()
                .map(str::to_owned)
                .ok_or("expected a list of strings".into())
        })
        .collect()
}

fn parse_command_line(v: &Value) -> Result<Vec<String>, String> {
    let list = parse_string_list(v)?;
    if list.is_empty() {
        Err("must name a program".into())
    } else {
        Ok(list)
    }
}

fn parse_min(v: &Value, min: u64) -> Result<u64, String> {
    let n = v.as_integer().ok_or("expected an integer")?;
    u64::try_from(n)
        .ok()
        .filter(|n| *n >= min)
        .ok_or_else(|| format!("must be at least {min}"))
}

fn parse_enum<T: serde::de::DeserializeOwned>(v: &Value) -> Result<T, String> {
    use serde::de::IntoDeserializer;
    let s = v.as_str().ok_or("expected a string")?;
    let de: serde::de::value::StrDeserializer<'_, serde::de::value::Error> = s.into_deserializer();
    T::deserialize(de).map_err(|_| format!("`{s}` is not an allowed value"))
}

fn parse_branch_template(v: &Value) -> Result<String, String> {
    let template = parse_nonempty(v)?;
    if !template.contains("{id}") {
        return Err("must contain `{id}`".into());
    }
    let sample = render_template(&template, 1234, "sample-title");
    if !is_valid_branch_name(&sample) {
        return Err(format!(
            "renders to `{sample}`, which is not a valid Git branch name"
        ));
    }
    Ok(template)
}

fn render_template(template: &str, id: u64, slug: &str) -> String {
    template
        .replace("{id}", &id.to_string())
        .replace("{slug}", slug)
}

fn slugify(title: &str) -> String {
    let mut slug = String::with_capacity(title.len());
    for c in title.chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c.to_ascii_lowercase());
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    slug.truncate(SLUG_MAX);
    let slug = slug.trim_end_matches('-');
    if slug.is_empty() {
        "item".into()
    } else {
        slug.into()
    }
}

fn glob(pattern: &str) -> Result<globset::Glob, globset::Error> {
    GlobBuilder::new(pattern)
        .case_insensitive(true)
        .literal_separator(true)
        .build()
}

fn build_matcher(user: &[String]) -> GlobSet {
    let mut builder = GlobSetBuilder::new();
    for pattern in BUILTIN_EXCLUSIONS
        .iter()
        .copied()
        .chain(user.iter().map(String::as_str))
    {
        // User globs were validated on load; built-ins are constants covered by tests.
        if let Ok(g) = glob(pattern) {
            builder.add(g);
        }
    }
    builder.build().unwrap_or_else(|_| GlobSet::empty())
}

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}
