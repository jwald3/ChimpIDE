#![allow(clippy::expect_used)]
//! Footprint budgets of research R2 (T017), measured on the release binary opening
//! fixtures/medium-repo. Ignored by default because it takes minutes and needs a release build:
//!
//! ```text
//! cargo build --release -p chimp_app
//! cargo test -p chimp_app --test footprint -- --ignored --nocapture
//! ```
//!
//! Budgets: idle private bytes ≤ 70 MB with no file open and ≤ 100 MB with a 10,000-line C# file
//! open; idle CPU ≤ 0.5% of all cores; one process (language servers, `git` and console hosts
//! excluded); window shown ≤ 1.2 s after launch (median of three launches).
//! `CHIMPIDE_EXE` picks another binary; `CHIMP_FOOTPRINT_IDLE_SECS` (default 30) and
//! `CHIMP_FOOTPRINT_SAMPLE_SECS` (default 60) shorten the waits for a quick local check.
//! Language servers are turned off (`CHIMPIDE_LANGUAGE_SERVERS=off`): they are budgeted
//! separately and would otherwise be downloaded into the test's empty profile mid-measurement.
//! The "ready to search ≤ 10 s" budget is added with Search Everywhere.
#![cfg(windows)]

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use chimp_app::memory::private_bytes;
use chimp_app::window_state::WindowState;
use chimp_core::project::canonical_root;
use chimp_core::settings::AppDirs;

const MB: u64 = 1024 * 1024;
const SHELL_BUDGET: u64 = 70 * MB;
const OPEN_FILE_BUDGET: u64 = 100 * MB;
const CPU_BUDGET_PERCENT: f64 = 0.5;
const COLD_START_BUDGET: Duration = Duration::from_millis(1200);
const WINDOW_TIMEOUT: Duration = Duration::from_secs(30);
/// Processes the IDE may start that are not counted against it.
const EXCLUDED: [&str; 7] = [
    "microsoft.codeanalysis.languageserver.exe",
    "dotnet.exe",
    "tsgo.exe",
    "node.exe",
    "git.exe",
    "conhost.exe",
    "chimp-lsp-stub.exe",
];

fn secs(var: &str, default: u64) -> Duration {
    Duration::from_secs(
        std::env::var(var)
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(default),
    )
}

fn exe() -> PathBuf {
    let exe = std::env::var_os("CHIMPIDE_EXE").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/release/chimpide.exe"),
        PathBuf::from,
    );
    assert!(
        exe.exists(),
        "{} not found: run `cargo build --release -p chimp_app` first",
        exe.display()
    );
    exe
}

fn fixture() -> PathBuf {
    canonical_root(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/medium-repo"))
        .expect("fixtures/medium-repo (generate it with fixtures/generate-medium-repo.ps1)")
}

/// A fresh profile (settings, window state, caches) so nothing from the developer's own IDE
/// use affects the numbers.
struct Profile {
    tmp: tempfile::TempDir,
}

impl Profile {
    fn new() -> Self {
        Self {
            tmp: tempfile::tempdir().expect("tempdir"),
        }
    }

    fn dirs(&self) -> AppDirs {
        AppDirs::from_roots(
            self.tmp.path().join("roaming"),
            self.tmp.path().join("local"),
        )
    }

    /// Restores `files` as open tabs on the next launch.
    fn open_files_on_start(&self, root: &Path, files: &[&str]) {
        let state = WindowState {
            docks: Vec::new(),
            open_files: files.iter().map(|f| (*f).to_owned()).collect(),
            active_file: files.last().map(|f| (*f).to_owned()),
        };
        state
            .save(&self.dirs().window_state_file(root))
            .expect("window state");
    }

    fn launch(&self, root: &Path) -> Ide {
        let started = Instant::now();
        let child = Command::new(exe())
            .arg(root)
            .env("APPDATA", self.tmp.path().join("roaming"))
            .env("LOCALAPPDATA", self.tmp.path().join("local"))
            .env("CHIMPIDE_LANGUAGE_SERVERS", "off")
            .spawn()
            .expect("launch");
        let pid = child.id();
        let mut ide = Ide {
            child,
            window_after: None,
        };
        while started.elapsed() < WINDOW_TIMEOUT {
            if win::has_visible_window(pid) {
                ide.window_after = Some(started.elapsed());
                break;
            }
            assert!(
                ide.child.try_wait().expect("wait").is_none(),
                "the IDE exited before showing a window"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            ide.window_after.is_some(),
            "no window within {WINDOW_TIMEOUT:?}"
        );
        ide
    }
}

struct Ide {
    child: Child,
    window_after: Option<Duration>,
}

impl Drop for Ide {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[derive(Debug)]
struct Measurement {
    private_bytes: u64,
    cpu_percent: f64,
    processes: Vec<String>,
}

fn measure(ide: &Ide) -> Measurement {
    let pid = ide.child.id();
    std::thread::sleep(secs("CHIMP_FOOTPRINT_IDLE_SECS", 30));
    let sample = secs("CHIMP_FOOTPRINT_SAMPLE_SECS", 60);
    let cpu_before = win::cpu_time(pid).expect("cpu time");
    let wall = Instant::now();
    std::thread::sleep(sample);
    let cpu = win::cpu_time(pid).expect("cpu time") - cpu_before;
    let cores = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
    #[allow(clippy::cast_precision_loss)]
    let cpu_percent = 100. * cpu.as_secs_f64() / (wall.elapsed().as_secs_f64() * cores as f64);
    Measurement {
        private_bytes: private_bytes(pid).expect("private bytes"),
        cpu_percent,
        processes: win::process_tree(pid)
            .into_iter()
            .filter(|name| !EXCLUDED.contains(&name.to_ascii_lowercase().as_str()))
            .collect(),
    }
}

fn check(label: &str, m: &Measurement, memory_budget: u64) -> Vec<String> {
    eprintln!(
        "{label}: {:.1} MB private, {:.2}% CPU, processes {:?}",
        m.private_bytes as f64 / MB as f64,
        m.cpu_percent,
        m.processes
    );
    let mut failures = Vec::new();
    if m.private_bytes > memory_budget {
        failures.push(format!(
            "{label}: {:.1} MB private > {} MB",
            m.private_bytes as f64 / MB as f64,
            memory_budget / MB
        ));
    }
    if m.cpu_percent > CPU_BUDGET_PERCENT {
        failures.push(format!(
            "{label}: {:.2}% idle CPU > {CPU_BUDGET_PERCENT}%",
            m.cpu_percent
        ));
    }
    if m.processes.len() != 1 {
        failures.push(format!("{label}: processes {:?}, expected 1", m.processes));
    }
    failures
}

#[test]
#[ignore = "minutes long; needs a release build (see the file header)"]
fn release_binary_meets_the_r2_budgets() {
    let root = fixture();
    let mut failures = Vec::new();

    // Cold start: median of three launches with an empty profile.
    let mut starts: Vec<Duration> = (0..3)
        .map(|_| {
            let profile = Profile::new();
            let ide = profile.launch(&root);
            ide.window_after.expect("window")
        })
        .collect();
    starts.sort();
    eprintln!("window shown after {starts:?}");
    if starts[1] > COLD_START_BUDGET {
        failures.push(format!(
            "cold start {:?} (median) > {COLD_START_BUDGET:?}",
            starts[1]
        ));
    }

    let shell = Profile::new();
    let ide = shell.launch(&root);
    failures.extend(check("idle shell", &measure(&ide), SHELL_BUDGET));
    drop(ide);

    let with_file = Profile::new();
    with_file.open_files_on_start(&root, &["src/Large/BigFile.cs"]);
    let ide = with_file.launch(&root);
    failures.extend(check(
        "10K-line file open",
        &measure(&ide),
        OPEN_FILE_BUDGET,
    ));
    drop(ide);

    assert!(
        failures.is_empty(),
        "R2 budgets missed:\n{}",
        failures.join("\n")
    );
}

/// Win32 queries the test needs.
#[allow(unsafe_code)]
mod win {
    use std::time::Duration;

    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HWND, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowThreadProcessId, IsWindowVisible,
    };

    struct Search {
        pid: u32,
        found: bool,
    }

    unsafe extern "system" fn visit(hwnd: HWND, data: isize) -> i32 {
        // SAFETY: `data` is the `&mut Search` passed to EnumWindows below, alive for the call.
        let search = unsafe { &mut *(data as *mut Search) };
        let mut owner = 0;
        // SAFETY: `hwnd` comes from EnumWindows; `owner` is a writable u32.
        unsafe { GetWindowThreadProcessId(hwnd, &raw mut owner) };
        // SAFETY: as above.
        if owner == search.pid && unsafe { IsWindowVisible(hwnd) } != 0 {
            search.found = true;
            return 0;
        }
        1
    }

    /// Whether process `pid` has a visible top-level window.
    pub fn has_visible_window(pid: u32) -> bool {
        let mut search = Search { pid, found: false };
        // SAFETY: `visit` only dereferences the pointer to `search`, which outlives the call.
        unsafe { EnumWindows(Some(visit), std::ptr::from_mut(&mut search) as isize) };
        search.found
    }

    fn ticks(t: FILETIME) -> u64 {
        (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime)
    }

    /// Kernel plus user CPU time used by `pid` so far.
    pub fn cpu_time(pid: u32) -> Option<Duration> {
        // SAFETY: no preconditions; a null handle is checked.
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle.is_null() {
            return None;
        }
        let zero = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
        // SAFETY: valid handle and four writable FILETIMEs; the handle is closed once.
        let ok = unsafe {
            let ok = GetProcessTimes(
                handle,
                &raw mut created,
                &raw mut exited,
                &raw mut kernel,
                &raw mut user,
            );
            CloseHandle(handle);
            ok
        };
        // FILETIME counts 100 ns intervals.
        (ok != 0).then(|| Duration::from_nanos((ticks(kernel) + ticks(user)) * 100))
    }

    /// Executable names of `pid` and every process descended from it.
    pub fn process_tree(pid: u32) -> Vec<String> {
        // SAFETY: no preconditions; an invalid handle is checked.
        let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if snapshot == INVALID_HANDLE_VALUE {
            return Vec::new();
        }
        let mut all = Vec::new();
        let mut entry = PROCESSENTRY32W {
            dwSize: u32::try_from(size_of::<PROCESSENTRY32W>()).unwrap_or(0),
            ..Default::default()
        };
        // SAFETY: valid snapshot handle and an entry with dwSize set; closed once after.
        unsafe {
            let mut more = Process32FirstW(snapshot, &raw mut entry) != 0;
            while more {
                let len = entry
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(entry.szExeFile.len());
                let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
                all.push((entry.th32ProcessID, entry.th32ParentProcessID, name));
                more = Process32NextW(snapshot, &raw mut entry) != 0;
            }
            CloseHandle(snapshot);
        }
        let mut tree = vec![pid];
        let mut i = 0;
        while i < tree.len() {
            let parent = tree[i];
            tree.extend(
                all.iter()
                    .filter(|(id, p, _)| *p == parent && *id != parent)
                    .map(|(id, _, _)| *id),
            );
            i += 1;
        }
        all.into_iter()
            .filter(|(id, _, _)| tree.contains(id))
            .map(|(_, _, name)| name)
            .collect()
    }
}
