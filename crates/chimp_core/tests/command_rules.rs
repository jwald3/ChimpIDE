//! Command matching and P6/P7 classification (contracts/agent-tools.md).

use chimp_core::commands::{CommandRule, is_destructive, is_shell_interpreter, normalize_program};

fn args(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| (*s).to_owned()).collect()
}

#[test]
fn program_normalization() {
    assert_eq!(
        normalize_program(r"C:\Program Files\dotnet\DOTNET.EXE"),
        "dotnet"
    );
    assert_eq!(normalize_program("/usr/bin/git"), "git");
    assert_eq!(normalize_program("npm"), "npm");
}

#[test]
fn rule_matches_program_and_prefix() {
    let rule = CommandRule {
        program: "dotnet".into(),
        args_prefix: args(&["test"]),
    };
    assert!(rule.matches("dotnet.exe", &args(&["test", "--no-build"])));
    assert!(rule.matches("DotNet", &args(&["test"])));
    assert!(!rule.matches("dotnet", &args(&["build"])));
    assert!(!rule.matches("dotnet", &[]));
    assert!(!rule.matches("npm", &args(&["test"])));
}

#[test]
fn shells_never_match_a_rule() {
    let rule = CommandRule {
        program: "pwsh".into(),
        args_prefix: vec![],
    };
    assert!(!rule.matches("pwsh", &args(&["-c", "dotnet test"])));
    for shell in ["cmd", "cmd.exe", "powershell", "pwsh", "bash", "sh"] {
        assert!(is_shell_interpreter(shell), "{shell}");
    }
    assert!(!is_shell_interpreter("dotnet"));
}

#[test]
fn destructive_patterns() {
    let yes: &[(&str, &[&str])] = &[
        ("git", &["push", "origin", "main"]),
        ("git", &["reset", "--hard", "HEAD~1"]),
        ("git", &["clean", "-fdx"]),
        ("git", &["branch", "-D", "old"]),
        ("git", &["branch", "--delete", "--force", "old"]),
        ("git", &["checkout", "--", "."]),
        ("rm", &["-rf", "dir"]),
        ("rm", &["-R", "dir"]),
        ("del", &["/s", "x"]),
        ("Remove-Item", &["x", "-Recurse"]),
        ("rmdir", &["/s", "x"]),
        ("format", &["c:"]),
    ];
    for (p, a) in yes {
        assert!(is_destructive(p, &args(a)), "{p} {a:?}");
    }
    let no: &[(&str, &[&str])] = &[
        ("git", &["status"]),
        ("git", &["reset", "--soft", "HEAD~1"]),
        ("git", &["branch", "-d", "merged"]),
        ("git", &["checkout", "main"]),
        ("rm", &["file.txt"]),
        ("dotnet", &["test"]),
    ];
    for (p, a) in no {
        assert!(!is_destructive(p, &args(a)), "{p} {a:?}");
    }
}
