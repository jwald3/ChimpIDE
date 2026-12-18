#![allow(clippy::expect_used)]
//! User settings and app directories (research R8).

use std::fs;

use chimp_core::settings::{AppDirs, UserSettings};

fn dirs() -> (tempfile::TempDir, AppDirs) {
    let tmp = tempfile::tempdir().expect("tempdir");
    let dirs = AppDirs::from_roots(tmp.path().join("Roaming"), tmp.path().join("Local"));
    (tmp, dirs)
}

#[test]
fn layout_follows_research_r8() {
    let (tmp, d) = dirs();
    let roaming = tmp.path().join("Roaming").join("ChimpIDE");
    let local = tmp.path().join("Local").join("ChimpIDE");
    assert_eq!(d.settings_file(), roaming.join("settings.toml"));
    assert_eq!(d.keymap_file(), roaming.join("keymap.toml"));
    assert_eq!(d.sessions_dir(), local.join("sessions"));
    assert_eq!(d.runs_dir(), local.join("runs"));
    assert_eq!(d.cache_dir(), local.join("cache"));
    assert!(
        d.project_override_file(tmp.path())
            .starts_with(roaming.join("projects"))
    );
}

#[test]
fn ensure_creates_directories() {
    let (_tmp, d) = dirs();
    d.ensure().expect("ensure");
    for dir in [d.sessions_dir(), d.runs_dir(), d.cache_dir()] {
        assert!(dir.is_dir(), "{}", dir.display());
    }
    assert!(
        d.settings_file()
            .parent()
            .is_some_and(std::path::Path::is_dir)
    );
}

#[test]
fn project_override_file_is_stable_and_case_insensitive() {
    let (_tmp, d) = dirs();
    let a = d.project_override_file(r"C:\Repos\App".as_ref());
    let b = d.project_override_file(r"c:\repos\app\".as_ref());
    let c = d.project_override_file(r"C:\Repos\Other".as_ref());
    assert_eq!(a, b);
    assert_ne!(a, c);
    assert_eq!(a.extension().and_then(|e| e.to_str()), Some("toml"));
}

#[test]
fn missing_settings_file_gives_defaults() {
    let (_tmp, d) = dirs();
    let (s, problem) = UserSettings::load(&d.settings_file());
    assert_eq!(s, UserSettings::default());
    assert_eq!(problem, None);
    assert_eq!(s.theme, "dark");
    assert_eq!(s.editor_font_size, 14);
    assert_eq!(s.language_server_idle_minutes, 10);
    assert_eq!(s.recent_projects, Vec::<std::path::PathBuf>::new());
}

#[test]
fn save_and_load_round_trip() {
    let (tmp, d) = dirs();
    let mut s = UserSettings {
        theme: "light".into(),
        editor_font_size: 16,
        ..UserSettings::default()
    };
    s.add_recent_project(tmp.path().join("a"));
    s.save(&d.settings_file()).expect("save");
    let (loaded, problem) = UserSettings::load(&d.settings_file());
    assert_eq!(problem, None);
    assert_eq!(loaded, s);
}

#[test]
fn partial_file_fills_defaults() {
    let (_tmp, d) = dirs();
    fs::create_dir_all(d.settings_file().parent().expect("parent")).expect("mkdir");
    fs::write(d.settings_file(), "editor_font_size = 12\n").expect("write");
    let (s, problem) = UserSettings::load(&d.settings_file());
    assert_eq!(problem, None);
    assert_eq!(s.editor_font_size, 12);
    assert_eq!(s.theme, "dark");
}

#[test]
fn invalid_file_gives_defaults_and_a_problem() {
    let (_tmp, d) = dirs();
    fs::create_dir_all(d.settings_file().parent().expect("parent")).expect("mkdir");
    fs::write(d.settings_file(), "editor_font_size = \"big\"\n").expect("write");
    let (s, problem) = UserSettings::load(&d.settings_file());
    assert_eq!(s, UserSettings::default());
    assert!(problem.is_some());
}

#[test]
fn recent_projects_dedupe_newest_first_capped() {
    let mut s = UserSettings::default();
    for i in 0..12 {
        s.add_recent_project(format!(r"C:\r\{i}").into());
    }
    s.add_recent_project(r"C:\r\5".into());
    assert_eq!(s.recent_projects.len(), 10);
    assert_eq!(s.recent_projects[0], std::path::PathBuf::from(r"C:\r\5"));
    assert_eq!(s.recent_projects[1], std::path::PathBuf::from(r"C:\r\11"));
    assert_eq!(
        s.recent_projects
            .iter()
            .filter(|p| p.ends_with("5"))
            .count(),
        1
    );
}

#[test]
fn window_state_file_is_local_and_per_project() {
    let (tmp, d) = dirs();
    let local = tmp.path().join("Local").join("ChimpIDE");
    let a = d.window_state_file(r"C:\Repos\App".as_ref());
    assert!(a.starts_with(local.join("windows")), "{a:?}");
    assert_eq!(a, d.window_state_file(r"c:\repos\app".as_ref()));
    assert_ne!(a, d.window_state_file(r"C:\Repos\Other".as_ref()));
    assert_eq!(a.extension().and_then(|e| e.to_str()), Some("json"));
}
