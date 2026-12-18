//! Startup recovery for interrupted runs (`ide_closed`) and 7-day expired worktree cleanup.

use std::fs;
use std::path::Path;
use std::time::Duration;

use chimp_core::run::AiRun;
use chimp_git::{EXPIRED_WORKTREE_DAYS, Git};

const METADATA_FILE: &str = ".chimpide-run.json";

/// Saves a run metadata snapshot inside `runs_dir/<run_id>.json` so interrupted runs can be
/// recovered on next launch.
pub fn save_run_snapshot(runs_dir: &Path, run: &AiRun) {
    let _ = fs::create_dir_all(runs_dir);
    let file = runs_dir.join(format!("{}-{METADATA_FILE}", run.id));
    if let Ok(json) = serde_json::to_string_pretty(run) {
        let _ = fs::write(file, json);
    }
}

/// Removes the persisted run snapshot once the run is closed.
pub fn remove_run_snapshot(runs_dir: &Path, run_id: &str) {
    let file = runs_dir.join(format!("{run_id}-{METADATA_FILE}"));
    let _ = fs::remove_file(file);
}

/// Cleans expired worktrees (> 7 days) and returns any recoverable `ide_closed` runs whose
/// worktree still exists on disk.
#[must_use]
pub fn recover_on_startup(project_root: &Path, runs_dir: &Path) -> Vec<AiRun> {
    let git = Git::new(project_root);
    let max_age = Duration::from_secs(EXPIRED_WORKTREE_DAYS * 24 * 60 * 60);
    let _ = git.cleanup_expired_worktrees(runs_dir, max_age);

    let Ok(entries) = fs::read_dir(runs_dir) else {
        return Vec::new();
    };
    let mut recoverable = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.ends_with(METADATA_FILE))
        {
            continue;
        }
        if let Ok(text) = fs::read_to_string(&path)
            && let Ok(run) = serde_json::from_str::<AiRun>(&text)
        {
            if run.worktree_path.exists() {
                recoverable.push(run);
            } else {
                let _ = fs::remove_file(&path);
            }
        }
    }
    recoverable
}
