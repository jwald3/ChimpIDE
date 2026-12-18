#![allow(clippy::expect_used)]
//! Append-only JSONL history (sessions, runs).

use std::fs;
use std::io::Write;

use chimp_core::history::HistoryStore;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Step {
    n: u32,
    text: String,
}

fn step(n: u32, text: &str) -> Step {
    Step {
        n,
        text: text.into(),
    }
}

fn store() -> (tempfile::TempDir, HistoryStore) {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("runs").join("r1.jsonl");
    (dir, HistoryStore::new(path))
}

#[test]
fn missing_file_reads_empty() {
    let (_dir, h) = store();
    let read = h.read_all::<Step>().expect("read");
    assert_eq!(read.records, vec![]);
    assert_eq!(read.skipped, 0);
}

#[test]
fn appends_in_order_one_line_each() {
    let (_dir, h) = store();
    for i in 0..5 {
        h.append(&step(i, &format!("step {i}\nwith newline")))
            .expect("append");
    }
    let read = h.read_all::<Step>().expect("read");
    assert_eq!(
        read.records.iter().map(|s| s.n).collect::<Vec<_>>(),
        vec![0, 1, 2, 3, 4]
    );
    assert_eq!(read.records[2].text, "step 2\nwith newline");
    let raw = fs::read_to_string(h.path()).expect("raw");
    assert_eq!(raw.lines().count(), 5);
    assert!(raw.ends_with('\n'));
}

#[test]
fn torn_last_line_is_skipped_and_next_append_starts_fresh() {
    let (_dir, h) = store();
    h.append(&step(1, "ok")).expect("append");
    // Simulate a crash mid-write.
    let mut f = fs::OpenOptions::new()
        .append(true)
        .open(h.path())
        .expect("open");
    f.write_all(br#"{"n":2,"te"#).expect("torn write");
    drop(f);

    let read = h.read_all::<Step>().expect("read");
    assert_eq!(read.records, vec![step(1, "ok")]);
    assert_eq!(read.skipped, 1);

    h.append(&step(3, "after")).expect("append");
    let read = h.read_all::<Step>().expect("read");
    assert_eq!(read.records, vec![step(1, "ok"), step(3, "after")]);
}

#[test]
fn corrupt_middle_line_is_skipped_not_fatal() {
    let (_dir, h) = store();
    h.append(&step(1, "a")).expect("append");
    let mut f = fs::OpenOptions::new()
        .append(true)
        .open(h.path())
        .expect("open");
    f.write_all(b"garbage\n").expect("write");
    drop(f);
    h.append(&step(2, "b")).expect("append");
    let read = h.read_all::<Step>().expect("read");
    assert_eq!(read.records, vec![step(1, "a"), step(2, "b")]);
    assert_eq!(read.skipped, 1);
}

#[test]
fn clear_removes_everything() {
    let (_dir, h) = store();
    h.append(&step(1, "a")).expect("append");
    h.clear().expect("clear");
    assert_eq!(h.read_all::<Step>().expect("read").records, vec![]);
    h.clear().expect("clearing twice is fine");
}

#[test]
fn secrets_are_redacted_before_writing() {
    let (_dir, h) = store();
    h.append(&step(1, "Authorization: Bearer supersecrettoken"))
        .expect("append");
    let raw = fs::read_to_string(h.path()).expect("raw");
    assert!(!raw.contains("supersecrettoken"), "{raw}");
}
