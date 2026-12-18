#![allow(clippy::expect_used)]
//! Persisted window layout and open files (T027).

use std::fs;

use chimp_app::window_state::{DockLayout, Side, WindowState};

fn sample() -> WindowState {
    WindowState {
        docks: vec![
            DockLayout {
                side: Side::Left,
                open: true,
                size: 312.0,
            },
            DockLayout {
                side: Side::Bottom,
                open: false,
                size: 240.0,
            },
        ],
        open_files: vec!["src/Program.cs".into(), "README.md".into()],
        active_file: Some("README.md".into()),
    }
}

#[test]
fn round_trips_through_disk() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let path = tmp.path().join("windows").join("abc.json");
    sample().save(&path).expect("save");
    assert_eq!(WindowState::load(&path), Some(sample()));
    assert!(
        fs::read_dir(path.parent().expect("dir"))
            .expect("ls")
            .count()
            == 1,
        "no temp file left behind"
    );
}

#[test]
fn missing_or_corrupt_file_is_ignored() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let path = tmp.path().join("state.json");
    assert_eq!(WindowState::load(&path), None);
    fs::write(&path, "{ not json").expect("write");
    assert_eq!(WindowState::load(&path), None);
    fs::write(&path, r#"{"version": 99, "docks": [], "open_files": []}"#).expect("write");
    assert_eq!(
        WindowState::load(&path),
        None,
        "a newer format is not guessed at"
    );
}

#[test]
fn files_are_stored_relative_to_the_root_with_forward_slashes() {
    let root = std::path::Path::new(r"C:\Repos\App");
    assert_eq!(
        WindowState::relative(root, &root.join("src").join("Program.cs")),
        Some("src/Program.cs".into())
    );
    assert_eq!(
        WindowState::relative(root, std::path::Path::new(r"D:\other\x.cs")),
        None
    );
}

#[test]
fn restorable_files_skip_deleted_ones_and_keep_order() {
    let tmp = tempfile::tempdir().expect("tempdir");
    fs::create_dir_all(tmp.path().join("src")).expect("mkdir");
    fs::write(tmp.path().join("README.md"), "").expect("write");
    let files = sample().restorable_files(tmp.path());
    assert_eq!(files, vec![tmp.path().join("README.md")]);
}
