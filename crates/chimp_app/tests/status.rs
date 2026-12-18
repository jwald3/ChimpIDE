//! Status bar contents (T027) and the process memory probe it shows.

use chimp_app::memory::private_bytes;
use chimp_app::status::StatusInfo;

#[test]
fn memory_probe_reads_this_process_and_rejects_unknown_pids() {
    let own = private_bytes(std::process::id()).expect("own process");
    assert!(own > 0, "{own}");
    // PIDs are multiples of 4 on Windows; this one is never valid.
    assert_eq!(private_bytes(3), None);
}

#[test]
fn status_text_lists_what_is_known() {
    let mut s = StatusInfo {
        project: "Sample".into(),
        ..StatusInfo::default()
    };
    assert_eq!(s.text(), "Sample");
    s.default_branch = Some("main".into());
    s.memory_bytes = Some(58 * 1024 * 1024 + 300_000);
    assert_eq!(s.text(), "Sample  ·  default: main  ·  58 MB");
    s.problems = 1;
    assert_eq!(s.text(), "Sample  ·  default: main  ·  58 MB  ·  1 problem");
    s.problems = 3;
    s.language_servers = vec![
        ("C#".into(), Some(180 * 1024 * 1024)),
        ("TypeScript".into(), None),
    ];
    assert_eq!(
        s.text(),
        "Sample  ·  default: main  ·  58 MB  ·  C# 180 MB, TypeScript  ·  3 problems"
    );
}

#[test]
fn memory_changes_under_a_megabyte_do_not_count_as_changes() {
    let a = StatusInfo {
        memory_bytes: Some(58 * 1024 * 1024),
        ..StatusInfo::default()
    };
    let b = StatusInfo {
        memory_bytes: Some(58 * 1024 * 1024 + 500_000),
        ..a.clone()
    };
    let c = StatusInfo {
        memory_bytes: Some(60 * 1024 * 1024),
        ..a.clone()
    };
    assert_eq!(a.text(), b.text());
    assert_ne!(a.text(), c.text());
}
