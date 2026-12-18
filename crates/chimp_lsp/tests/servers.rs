#![allow(clippy::expect_used)]
//! Language-server acquisition (research R5): pinned versions, installed into the cache on first
//! use by the package manager the stack already needs, with tsgo → typescript-language-server
//! fallback. The installer is injected so these tests never touch the network.

use std::cell::RefCell;
use std::fs;
use std::path::Path;

use chimp_lsp::Language;
use chimp_lsp::servers::{self, Installer, pins};

/// A fake installer that records commands and lays out files like the real package managers.
struct Fake {
    calls: RefCell<Vec<String>>,
    fail_packages: Vec<&'static str>,
}

impl Fake {
    fn new(fail_packages: Vec<&'static str>) -> Self {
        Self {
            calls: RefCell::new(Vec::new()),
            fail_packages,
        }
    }
}

impl Installer for Fake {
    fn run(&self, program: &str, args: &[String]) -> std::io::Result<bool> {
        let line = format!("{program} {}", args.join(" "));
        self.calls.borrow_mut().push(line.clone());
        if self.fail_packages.iter().any(|p| line.contains(p)) {
            return Ok(false);
        }
        let dir_flag = if program == "dotnet" {
            "--tool-path"
        } else {
            "--prefix"
        };
        let i = args.iter().position(|a| a == dir_flag).expect("dir flag");
        let dir = Path::new(&args[i + 1]);
        let exe = if line.contains("roslyn-language-server") {
            dir.join(".store/roslyn-language-server/x/tools/net10.0/win-x64/Microsoft.CodeAnalysis.LanguageServer.exe")
        } else if line.contains("native-preview") {
            dir.join("node_modules/@typescript/native-preview-win32-x64/lib/tsgo.exe")
        } else {
            dir.join("node_modules/typescript-language-server/lib/cli.mjs")
        };
        fs::create_dir_all(exe.parent().expect("parent"))?;
        fs::write(exe, "")?;
        Ok(true)
    }
}

#[test]
fn pins_are_exact_versions() {
    for language in [Language::CSharp, Language::TypeScript] {
        for pin in pins(language) {
            assert!(
                !pin.version.is_empty() && !pin.version.contains(['^', '~', '*']),
                "{pin:?}"
            );
        }
    }
    assert_eq!(pins(Language::CSharp)[0].package, "roslyn-language-server");
    assert_eq!(
        pins(Language::TypeScript)[0].package,
        "@typescript/native-preview"
    );
    assert_eq!(
        pins(Language::TypeScript)[1].package,
        "typescript-language-server"
    );
}

#[test]
fn install_folders_are_short() {
    // The dotnet tool store adds ~150 characters below the install folder; Windows cannot start
    // a program whose path exceeds 260, so the part ChimpIDE controls is kept short.
    let cache = Path::new(r"C:\cache");
    let dirs: Vec<_> = [pins(Language::CSharp), pins(Language::TypeScript)]
        .concat()
        .iter()
        .map(|pin| servers::install_dir(cache, pin))
        .collect();
    let roslyn = pins(Language::CSharp)[0].version;
    assert_eq!(dirs[0], cache.join("lsp").join("cs").join(roslyn));
    let names: Vec<_> = dirs
        .iter()
        .map(|d| d.parent().and_then(Path::file_name).expect("name"))
        .collect();
    assert_eq!(names, ["cs", "tsgo", "tsls"]);
}

#[test]
fn roslyn_installs_once_with_dotnet_tool_and_runs_over_stdio() {
    let cache = tempfile::tempdir().expect("tempdir");
    let fake = Fake::new(vec![]);
    let spec = servers::ensure(cache.path(), Language::CSharp, &fake).expect("ensure");
    assert!(
        spec.program
            .ends_with("Microsoft.CodeAnalysis.LanguageServer.exe")
    );
    assert!(spec.program.starts_with(cache.path()));
    assert!(spec.args.contains(&"--stdio".to_owned()));

    let calls = fake.calls.borrow().clone();
    assert_eq!(calls.len(), 1);
    assert!(
        calls[0].starts_with("dotnet tool install roslyn-language-server --version "),
        "{}",
        calls[0]
    );

    let again = servers::ensure(cache.path(), Language::CSharp, &fake).expect("cached");
    assert_eq!(again, spec);
    assert_eq!(fake.calls.borrow().len(), 1, "second ensure uses the cache");
}

#[test]
fn tsgo_is_preferred() {
    let cache = tempfile::tempdir().expect("tempdir");
    let fake = Fake::new(vec![]);
    let spec = servers::ensure(cache.path(), Language::TypeScript, &fake).expect("ensure");
    assert!(spec.program.ends_with("tsgo.exe"), "{spec:?}");
    assert_eq!(spec.args, vec!["--lsp", "--stdio"]);
    assert!(fake.calls.borrow()[0].starts_with("npm install --no-save --no-audit --no-fund"));
}

#[test]
fn falls_back_to_typescript_language_server_via_node() {
    let cache = tempfile::tempdir().expect("tempdir");
    let fake = Fake::new(vec!["native-preview"]);
    let spec = servers::ensure(cache.path(), Language::TypeScript, &fake).expect("fallback");
    assert_eq!(spec.program, Path::new("node"));
    assert!(spec.args[0].ends_with("cli.mjs"), "{spec:?}");
    assert_eq!(spec.args[1], "--stdio");
    let calls = fake.calls.borrow();
    assert_eq!(calls.len(), 2);
    assert!(calls[1].contains("typescript-language-server@") && calls[1].contains("typescript@5."));
}

#[test]
fn every_install_failing_is_an_error() {
    let cache = tempfile::tempdir().expect("tempdir");
    let fake = Fake::new(vec!["native-preview", "typescript-language-server"]);
    assert!(servers::ensure(cache.path(), Language::TypeScript, &fake).is_err());
}

#[test]
fn install_that_reports_success_but_leaves_no_executable_is_an_error() {
    struct Liar;
    impl Installer for Liar {
        fn run(&self, _: &str, _: &[String]) -> std::io::Result<bool> {
            Ok(true)
        }
    }
    let cache = tempfile::tempdir().expect("tempdir");
    assert!(servers::ensure(cache.path(), Language::CSharp, &Liar).is_err());
}
