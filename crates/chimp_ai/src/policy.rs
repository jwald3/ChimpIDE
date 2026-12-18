//! Agent permission policy P1–P8 (contracts/agent-tools.md §3, FR-010, FR-010c, FR-013).

use std::path::{Component, Path, PathBuf};

use chimp_core::commands::{CommandRule, is_destructive, is_shell_interpreter, normalize_program};
use chimp_core::config::{AiConfig, AiMode};
use chimp_core::run::{ApprovalKind, ApprovalRequest, now_ms};
use ulid::Ulid;

/// Decision produced by [`PolicyEngine`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PolicyDecision {
    /// Execute immediately.
    Allow,
    /// Pause run and prompt the developer for explicit approval.
    Ask(ApprovalRequest),
    /// Reject outright and return an error to the model.
    Block(String),
}

/// Evaluates P1–P8 for file tools and `run_command`, tracking per-run approval grants.
#[derive(Debug, Clone)]
pub struct PolicyEngine {
    mode: AiMode,
    worktree_root: PathBuf,
    allowed_commands: Vec<CommandRule>,
    run_grants: Vec<CommandRule>,
    ai_config: AiConfig,
}

impl PolicyEngine {
    /// Creates a policy engine for one run.
    #[must_use]
    pub fn new(
        mode: AiMode,
        worktree_root: PathBuf,
        allowed_commands: Vec<CommandRule>,
        ai_config: AiConfig,
    ) -> Self {
        Self {
            mode,
            worktree_root,
            allowed_commands,
            run_grants: Vec::new(),
            ai_config,
        }
    }

    /// Grants a program + args prefix for the remainder of this run ("Approve for this run").
    /// Destructive commands and shell interpreters are never added.
    pub fn grant_for_run(&mut self, rule: CommandRule) {
        if is_shell_interpreter(&rule.program) || is_destructive(&rule.program, &rule.args_prefix) {
            return;
        }
        if !self.run_grants.contains(&rule) {
            self.run_grants.push(rule);
        }
    }

    /// Resolves and checks a relative path for a read/list/search tool (P1, P2, P3).
    #[must_use]
    pub fn check_file_read(&self, raw_path: &str) -> PolicyDecision {
        if escapes_root(&self.worktree_root, raw_path) {
            return PolicyDecision::Ask(make_request(
                ApprovalKind::OutOfProjectRead,
                format!("Read outside project worktree: {raw_path}"),
                None,
                Vec::new(),
                None,
                false,
            ));
        }
        let normalized = normalize_rel(raw_path);
        if self.ai_config.is_excluded(&normalized) {
            return PolicyDecision::Block(format!(
                "path `{normalized}` is excluded by secrets/exclusion rules"
            ));
        }
        PolicyDecision::Allow
    }

    /// Resolves and checks a relative path for a write/edit/delete tool (P2, P3, P4).
    #[must_use]
    pub fn check_file_write(&self, raw_path: &str) -> PolicyDecision {
        if escapes_root(&self.worktree_root, raw_path) {
            return PolicyDecision::Block(format!(
                "write outside worktree root is not allowed: `{raw_path}`"
            ));
        }
        let normalized = normalize_rel(raw_path);
        if self.ai_config.is_excluded(&normalized) {
            return PolicyDecision::Block(format!(
                "path `{normalized}` is excluded by secrets/exclusion rules"
            ));
        }
        match self.mode {
            AiMode::Autonomous | AiMode::ApproveCommands => PolicyDecision::Allow,
            AiMode::ApproveEverything => PolicyDecision::Ask(make_request(
                ApprovalKind::FileEdit,
                format!("Modify file `{normalized}`"),
                None,
                Vec::new(),
                Some(self.worktree_root.display().to_string()),
                false,
            )),
        }
    }

    /// Checks a `run_command` invocation against P5, P6, P7, P8.
    #[must_use]
    pub fn check_command(&self, program: &str, args: &[String], cwd: &Path) -> PolicyDecision {
        let cwd_outside = !is_within(&self.worktree_root, cwd);
        let detail = format_command(program, args, cwd);

        // P7: Destructive patterns (never overridable, red warning).
        if cwd_outside || is_destructive(program, args) {
            return PolicyDecision::Ask(make_request(
                ApprovalKind::Destructive,
                detail,
                Some(program.to_owned()),
                args.iter().take(2).cloned().collect(),
                Some(cwd.display().to_string()),
                false,
            ));
        }

        // P8: Network tools (always ask).
        if is_network_command(program, args) {
            let kind = if is_git_push(program, args) {
                ApprovalKind::Push
            } else {
                ApprovalKind::NetworkCommand
            };
            return PolicyDecision::Ask(make_request(
                kind,
                detail,
                Some(program.to_owned()),
                args.iter().take(2).cloned().collect(),
                Some(cwd.display().to_string()),
                false,
            ));
        }

        // P5 vs P6: Allow-list / per-run grants (shell interpreters never match).
        let matches_allow = !is_shell_interpreter(program)
            && (self
                .allowed_commands
                .iter()
                .any(|r| r.matches(program, args))
                || self.run_grants.iter().any(|r| r.matches(program, args)));

        if matches_allow && self.mode == AiMode::Autonomous {
            return PolicyDecision::Allow;
        }

        let can_approve_for_run = !is_shell_interpreter(program);
        let prefix = args.iter().take(1).cloned().collect();
        PolicyDecision::Ask(make_request(
            ApprovalKind::Command,
            detail,
            Some(program.to_owned()),
            prefix,
            Some(cwd.display().to_string()),
            can_approve_for_run,
        ))
    }
}

/// Network tools under P8 (`curl`, `wget`, `Invoke-WebRequest`, `iwr`, `git push`, `git remote`).
#[must_use]
pub fn is_network_command(program: &str, args: &[String]) -> bool {
    match normalize_program(program).as_str() {
        "curl" | "wget" | "invoke-webrequest" | "invoke-restmethod" | "iwr" | "irm" | "ssh"
        | "scp" | "ftp" => true,
        "git" => matches!(
            args.first().map(String::as_str),
            Some("push" | "remote" | "fetch" | "pull" | "clone")
        ),
        _ => false,
    }
}

fn is_git_push(program: &str, args: &[String]) -> bool {
    normalize_program(program) == "git" && args.first().map(String::as_str) == Some("push")
}

/// True if `raw_path` is absolute, contains `..` escaping root, or resolves via symlink outside root.
#[must_use]
pub fn escapes_root(root: &Path, raw_path: &str) -> bool {
    let p = Path::new(raw_path);
    if p.is_absolute() {
        return true;
    }
    let mut depth: i32 = 0;
    for comp in p.components() {
        match comp {
            Component::Prefix(_) | Component::RootDir => return true,
            Component::ParentDir => {
                depth -= 1;
                if depth < 0 {
                    return true;
                }
            }
            Component::Normal(_) => depth += 1,
            Component::CurDir => {}
        }
    }
    let joined = root.join(p);
    if joined.exists()
        && let (Ok(canon_root), Ok(canon_target)) = (
            chimp_core::project::canonical_root(root),
            chimp_core::project::canonical_root(&joined),
        )
    {
        return !canon_target.starts_with(&canon_root);
    }
    false
}

fn is_within(root: &Path, candidate: &Path) -> bool {
    match (
        chimp_core::project::canonical_root(root),
        chimp_core::project::canonical_root(candidate),
    ) {
        (Ok(r), Ok(c)) => c.starts_with(&r),
        _ => candidate.starts_with(root),
    }
}

fn normalize_rel(raw: &str) -> String {
    raw.replace('\\', "/").trim_start_matches("./").to_owned()
}

fn format_command(program: &str, args: &[String], cwd: &Path) -> String {
    if args.is_empty() {
        format!("{program} (cwd: {})", cwd.display())
    } else {
        format!("{program} {} (cwd: {})", args.join(" "), cwd.display())
    }
}

fn make_request(
    kind: ApprovalKind,
    detail: String,
    program: Option<String>,
    args_prefix: Vec<String>,
    cwd: Option<String>,
    can_approve_for_run: bool,
) -> ApprovalRequest {
    ApprovalRequest {
        id: Ulid::new().to_string(),
        kind,
        detail,
        program,
        args_prefix,
        cwd,
        can_approve_for_run,
        requested_at_ms: now_ms(),
        decision: None,
        decided_at_ms: None,
    }
}
