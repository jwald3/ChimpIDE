//! Command classification shared by config validation and the agent permission policy
//! (specs/001-ai-first-ide/contracts/agent-tools.md, "Command matching" and P6/P7).

use serde::{Deserialize, Serialize};

/// An allow rule: a program plus an optional argument prefix.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandRule {
    /// Program name, matched case-insensitively with `.exe` optional.
    pub program: String,
    /// Arguments the command must start with; empty matches any arguments.
    pub args_prefix: Vec<String>,
}

impl CommandRule {
    /// Whether `program args...` is covered by this rule. Shell interpreters never match.
    #[must_use]
    pub fn matches(&self, program: &str, args: &[String]) -> bool {
        if is_shell_interpreter(program) {
            return false;
        }
        normalize_program(&self.program) == normalize_program(program)
            && args.len() >= self.args_prefix.len()
            && self
                .args_prefix
                .iter()
                .zip(args)
                .all(|(want, got)| want == got)
    }
}

/// Lower-cased file name without directory or `.exe` suffix.
#[must_use]
pub fn normalize_program(program: &str) -> String {
    let name = program
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(program)
        .to_ascii_lowercase();
    name.strip_suffix(".exe")
        .map_or(name.clone(), str::to_owned)
}

/// `cmd`, `powershell`, `pwsh`, `bash`, `sh`: never allowed by a rule (policy P6).
#[must_use]
pub fn is_shell_interpreter(program: &str) -> bool {
    matches!(
        normalize_program(program).as_str(),
        "cmd" | "powershell" | "pwsh" | "bash" | "sh"
    )
}

/// Destructive patterns from policy P7 that can be decided from the command line alone.
/// (The "working directory outside the worktree" pattern is checked by the caller.)
#[must_use]
pub fn is_destructive(program: &str, args: &[String]) -> bool {
    let has = |flag: &str| args.iter().any(|a| a.eq_ignore_ascii_case(flag));
    match normalize_program(program).as_str() {
        "git" => match args.first().map(String::as_str) {
            Some("push" | "clean") => true,
            Some("reset") => has("--hard"),
            Some("branch") => args.iter().any(|a| a == "-D") || (has("--delete") && has("--force")),
            Some("checkout") => args.iter().skip(1).any(|a| a == "--"),
            _ => false,
        },
        "rm" | "del" | "erase" | "remove-item" | "rd" | "rmdir" | "ri" => args.iter().any(|a| {
            let lower = a.to_ascii_lowercase();
            matches!(
                lower.as_str(),
                "-r" | "-rf" | "-fr" | "--recursive" | "/s" | "-recurse"
            )
        }),
        "format" => true,
        _ => false,
    }
}
