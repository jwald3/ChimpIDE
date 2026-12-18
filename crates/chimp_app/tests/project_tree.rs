#![allow(clippy::expect_used)]
//! Project tree model (T028): lazy, gitignore-aware, folders first.

use std::fs;
use std::path::Path;

use chimp_app::project_tree::{Node, TreeModel};

fn touch(root: &Path, rel: &str) {
    let p = root.join(rel);
    fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    fs::write(p, "").expect("write");
}

fn names(nodes: &[Node]) -> Vec<&str> {
    nodes.iter().map(|n| n.name.as_str()).collect()
}

fn repo() -> tempfile::TempDir {
    let tmp = tempfile::tempdir().expect("tempdir");
    let r = tmp.path();
    fs::create_dir_all(r.join(".git")).expect("git dir");
    touch(r, ".gitignore");
    fs::write(r.join(".gitignore"), "bin/\n*.log\n").expect("gitignore");
    touch(r, "b.cs");
    touch(r, "A.cs");
    touch(r, "debug.log");
    touch(r, "src/Zeta.cs");
    touch(r, "src/alpha/Deep.cs");
    touch(r, "bin/Debug/app.dll");
    touch(r, "docs/readme.md");
    tmp
}

#[test]
fn root_lists_folders_first_case_insensitive_and_respects_gitignore() {
    let tmp = repo();
    let model = TreeModel::open(tmp.path()).expect("open");
    let roots = model.nodes();
    assert_eq!(
        names(&roots),
        vec!["docs", "src", ".gitignore", "A.cs", "b.cs"]
    );
    assert!(roots[0].is_dir && roots[1].is_dir && !roots[2].is_dir);
    assert_eq!(roots[1].rel_path, "src");
}

#[test]
fn folders_load_only_when_expanded() {
    let tmp = repo();
    let mut model = TreeModel::open(tmp.path()).expect("open");
    let src = &model.nodes()[1];
    assert!(!src.expanded);
    assert_eq!(src.children, None, "not loaded yet");
    assert_eq!(model.loaded_dirs(), 1, "only the root was read");

    model.expand("src").expect("expand");
    let src = &model.nodes()[1];
    assert!(src.expanded);
    let children = src.children.as_ref().expect("loaded");
    assert_eq!(names(children), vec!["alpha", "Zeta.cs"]);
    assert_eq!(children[0].rel_path, "src/alpha");
    assert_eq!(children[1].rel_path, "src/Zeta.cs");
    assert_eq!(children[0].children, None, "grandchildren still lazy");

    model.collapse("src");
    assert!(!model.nodes()[1].expanded);
    assert!(
        model.nodes()[1].children.is_some(),
        "collapsing keeps what was loaded"
    );
}

#[test]
fn refresh_picks_up_changes_in_loaded_folders() {
    let tmp = repo();
    let mut model = TreeModel::open(tmp.path()).expect("open");
    model.expand("src").expect("expand");
    touch(tmp.path(), "src/New.cs");
    fs::remove_file(tmp.path().join("src/Zeta.cs")).expect("rm");
    touch(tmp.path(), "C.cs");

    // A watcher reports changed paths; the model reloads the folders that contain them.
    model.refresh_paths(&[tmp.path().join("src/New.cs"), tmp.path().join("C.cs")]);
    let roots = model.nodes();
    assert!(names(&roots).contains(&"C.cs"));
    assert_eq!(
        names(roots[1].children.as_ref().expect("src")),
        vec!["alpha", "New.cs"]
    );
}

#[test]
fn refresh_ignores_unloaded_folders_and_outside_paths() {
    let tmp = repo();
    let mut model = TreeModel::open(tmp.path()).expect("open");
    touch(tmp.path(), "docs/other.md");
    model.refresh_paths(&[
        tmp.path().join("docs/other.md"),
        Path::new(r"C:\elsewhere\x").to_path_buf(),
    ]);
    assert_eq!(model.loaded_dirs(), 1);
    assert_eq!(model.nodes()[0].children, None);
}

#[test]
fn reveal_expands_ancestors() {
    let tmp = repo();
    let mut model = TreeModel::open(tmp.path()).expect("open");
    model.reveal("src/alpha/Deep.cs").expect("reveal");
    let src = &model.nodes()[1];
    assert!(src.expanded);
    let alpha = &src.children.as_ref().expect("src")[0];
    assert!(alpha.expanded);
    assert_eq!(
        names(alpha.children.as_ref().expect("alpha")),
        vec!["Deep.cs"]
    );
}

#[test]
fn medium_repo_root_opens_without_walking_everything() {
    let tmp = tempfile::tempdir().expect("tempdir");
    for m in 0..50 {
        for f in 0..20 {
            touch(tmp.path(), &format!("src/Module{m:02}/File{f:03}.cs"));
        }
    }
    let started = std::time::Instant::now();
    let model = TreeModel::open(tmp.path()).expect("open");
    assert_eq!(model.loaded_dirs(), 1);
    assert_eq!(names(&model.nodes()), vec!["src"]);
    assert!(
        started.elapsed() < std::time::Duration::from_millis(500),
        "{:?}",
        started.elapsed()
    );
}

#[test]
fn watcher_reports_created_files() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let (_watcher, rx) = chimp_app::windows::project::watch_dir(tmp.path()).expect("watch");
    touch(tmp.path(), "sub/new.cs");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let mut seen = Vec::new();
    while std::time::Instant::now() < deadline
        && !seen
            .iter()
            .any(|p: &std::path::PathBuf| p.ends_with("new.cs"))
    {
        match rx.try_recv() {
            Ok(p) => seen.push(p),
            Err(_) => std::thread::sleep(std::time::Duration::from_millis(20)),
        }
    }
    assert!(seen.iter().any(|p| p.ends_with("sub/new.cs")), "{seen:?}");
}
