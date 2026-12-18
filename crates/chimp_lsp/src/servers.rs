//! Language-server acquisition (research R5).
//!
//! Servers are pinned to exact versions and installed on first use into
//! `%LOCALAPPDATA%\ChimpIDE\cache\lsp\<short name>\<version>` by the package manager the stack
//! already requires (`dotnet` for C#, `npm` for TypeScript). Both verify package integrity
//! (`NuGet` signatures, npm `integrity` hashes), so no separate checksum code or archive handling
//! is shipped. TypeScript prefers the native `tsgo` server and falls back to
//! `typescript-language-server` (run with `node`) if `tsgo` cannot be installed.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::{Error, Language, Result, ServerSpec};

/// How a pinned server is installed and started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServerPin {
    /// Package id (`NuGet` or npm).
    pub package: &'static str,
    /// Short install folder name. Kept short because the dotnet tool store nests ~150
    /// characters below it and Windows limits program paths to 260.
    pub dir: &'static str,
    /// Exact version.
    pub version: &'static str,
    /// Extra npm packages installed alongside (`name@version`).
    pub companions: &'static [&'static str],
    /// `true` = `dotnet tool install`, `false` = `npm install`.
    pub dotnet_tool: bool,
    /// File name searched for under the install folder.
    pub entry_file: &'static str,
    /// Interpreter for script entry points (`node`), or `None` for executables.
    pub launcher: Option<&'static str>,
    /// Arguments after the entry point.
    pub args: &'static [&'static str],
}

const ROSLYN: ServerPin = ServerPin {
    package: "roslyn-language-server",
    dir: "cs",
    version: "5.13.0-1.26514.10",
    companions: &[],
    dotnet_tool: true,
    entry_file: "Microsoft.CodeAnalysis.LanguageServer.exe",
    launcher: None,
    args: &["--stdio", "--autoLoadProjects"],
};

const TSGO: ServerPin = ServerPin {
    package: "@typescript/native-preview",
    dir: "tsgo",
    version: "7.0.0-dev.20260707.2",
    companions: &[],
    dotnet_tool: false,
    entry_file: "tsgo.exe",
    launcher: None,
    args: &["--lsp", "--stdio"],
};

const TS_LANGUAGE_SERVER: ServerPin = ServerPin {
    package: "typescript-language-server",
    dir: "tsls",
    version: "6.1.0",
    // typescript-language-server drives tsserver, which TypeScript 7 no longer ships.
    companions: &["typescript@5.9.3"],
    dotnet_tool: false,
    entry_file: "cli.mjs",
    launcher: Some("node"),
    args: &["--stdio"],
};

/// Candidate servers for a language, most preferred first.
#[must_use]
pub fn pins(language: Language) -> &'static [ServerPin] {
    match language {
        Language::CSharp => &[ROSLYN],
        Language::TypeScript => &[TSGO, TS_LANGUAGE_SERVER],
    }
}

/// Runs a package-manager command; `Ok(false)` when it exits unsuccessfully.
pub trait Installer {
    /// Runs `program args...` to completion.
    ///
    /// # Errors
    /// The program could not be started.
    fn run(&self, program: &str, args: &[String]) -> io::Result<bool>;
}

/// Runs the real `dotnet` / `npm` (npm through `cmd /c`, since it is a `.cmd` shim on Windows).
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemInstaller;

impl Installer for SystemInstaller {
    fn run(&self, program: &str, args: &[String]) -> io::Result<bool> {
        let mut cmd = if cfg!(windows) && program == "npm" {
            let mut c = Command::new("cmd");
            c.arg("/c").arg("npm");
            c
        } else {
            Command::new(program)
        };
        let status = cmd
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()?;
        Ok(status.success())
    }
}

/// Returns a startable server for `language`, installing the first pin that works if none is
/// cached yet.
///
/// # Errors
/// Every candidate failed to install (the message lists what was tried).
pub fn ensure(
    cache_dir: &Path,
    language: Language,
    installer: &dyn Installer,
) -> Result<ServerSpec> {
    let candidates = pins(language);
    if let Some(spec) = candidates.iter().find_map(|pin| installed(cache_dir, pin)) {
        return Ok(spec);
    }
    let mut tried = Vec::new();
    for pin in candidates {
        let dir = install_dir(cache_dir, pin);
        let (program, args) = install_command(pin, &dir);
        match installer.run(program, &args) {
            Ok(true) => {
                if let Some(spec) = installed(cache_dir, pin) {
                    return Ok(spec);
                }
                tried.push(format!(
                    "{}@{}: installed but {} not found",
                    pin.package, pin.version, pin.entry_file
                ));
            }
            Ok(false) => tried.push(format!("{}@{}: {program} failed", pin.package, pin.version)),
            Err(e) => tried.push(format!(
                "{}@{}: could not run {program}: {e}",
                pin.package, pin.version
            )),
        }
    }
    Err(Error::Protocol(format!(
        "no {language:?} language server available ({})",
        tried.join("; ")
    )))
}

/// `<cache>\lsp\<short name>\<version>`.
#[must_use]
pub fn install_dir(cache_dir: &Path, pin: &ServerPin) -> PathBuf {
    cache_dir.join("lsp").join(pin.dir).join(pin.version)
}

fn install_command(pin: &ServerPin, dir: &Path) -> (&'static str, Vec<String>) {
    let dir = dir.display().to_string();
    if pin.dotnet_tool {
        let args = [
            "tool",
            "install",
            pin.package,
            "--version",
            pin.version,
            "--tool-path",
            &dir,
        ];
        ("dotnet", args.iter().map(|s| (*s).to_owned()).collect())
    } else {
        let mut args: Vec<String> = [
            "install",
            "--no-save",
            "--no-audit",
            "--no-fund",
            "--prefix",
            &dir,
        ]
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
        args.push(format!("{}@{}", pin.package, pin.version));
        args.extend(pin.companions.iter().map(|c| (*c).to_owned()));
        ("npm", args)
    }
}

fn installed(cache_dir: &Path, pin: &ServerPin) -> Option<ServerSpec> {
    let entry = find_file(&install_dir(cache_dir, pin), pin.entry_file, 12)?;
    let args = pin.args.iter().map(|a| (*a).to_owned());
    Some(match pin.launcher {
        None => ServerSpec {
            program: entry,
            args: args.collect(),
            env: Vec::new(),
        },
        Some(launcher) => ServerSpec {
            program: launcher.into(),
            args: std::iter::once(entry.display().to_string())
                .chain(args)
                .collect(),
            env: Vec::new(),
        },
    })
}

fn find_file(dir: &Path, name: &str, depth: usize) -> Option<PathBuf> {
    let entries: Vec<_> = fs::read_dir(dir).ok()?.flatten().collect();
    if let Some(hit) = entries
        .iter()
        .find(|e| e.file_name().eq_ignore_ascii_case(name) && e.path().is_file())
    {
        return Some(hit.path());
    }
    if depth == 0 {
        return None;
    }
    entries
        .iter()
        .filter(|e| e.path().is_dir())
        .find_map(|e| find_file(&e.path(), name, depth - 1))
}
