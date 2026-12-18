#![allow(clippy::expect_used)]
//! Diff model behind the diff viewer (T032): unified hunks and side-by-side rows.

use chimp_app::diff::{LineKind, RowKind, side_by_side, stats, unified};

const OLD: &str = "a\nb\nc\nd\ne\nf\ng\nh\ni\nj\n";
const NEW: &str = "a\nb\nC\nd\ne\nf\ng\nh\ni\nj\nk\n";

#[test]
fn unified_hunks_with_context() {
    let hunks = unified(OLD, NEW, 2);
    assert_eq!(
        hunks.len(),
        2,
        "changes 8 lines apart stay separate with 2 lines of context"
    );
    assert_eq!(hunks[0].header, "@@ -1,5 +1,5 @@");
    let first: Vec<_> = hunks[0]
        .lines
        .iter()
        .map(|l| (l.kind, l.old, l.new, l.text.as_str()))
        .collect();
    assert_eq!(
        first,
        [
            (LineKind::Same, Some(1), Some(1), "a"),
            (LineKind::Same, Some(2), Some(2), "b"),
            (LineKind::Removed, Some(3), None, "c"),
            (LineKind::Added, None, Some(3), "C"),
            (LineKind::Same, Some(4), Some(4), "d"),
            (LineKind::Same, Some(5), Some(5), "e"),
        ]
    );
    assert_eq!(hunks[1].header, "@@ -9,2 +9,3 @@");
    assert_eq!(hunks[1].lines.last().map(|l| l.text.as_str()), Some("k"));
    assert_eq!(stats(OLD, NEW), (2, 1));
    assert!(unified(OLD, OLD, 3).is_empty());
}

#[test]
fn side_by_side_pairs_changed_lines() {
    let rows = side_by_side("x\nold1\nold2\ny\n", "x\nnew1\ny\nz\n");
    let shape: Vec<_> = rows
        .iter()
        .map(|r| {
            (
                r.kind,
                r.left.as_ref().map(|(n, t)| (*n, t.as_str())),
                r.right.as_ref().map(|(n, t)| (*n, t.as_str())),
            )
        })
        .collect();
    assert_eq!(
        shape,
        [
            (RowKind::Same, Some((1, "x")), Some((1, "x"))),
            (RowKind::Changed, Some((2, "old1")), Some((2, "new1"))),
            (RowKind::Removed, Some((3, "old2")), None),
            (RowKind::Same, Some((4, "y")), Some((3, "y"))),
            (RowKind::Added, None, Some((4, "z"))),
        ]
    );
}

#[test]
fn new_and_deleted_files_and_crlf() {
    let added = side_by_side("", "one\ntwo");
    assert!(
        added
            .iter()
            .all(|r| r.kind == RowKind::Added && r.left.is_none())
    );
    assert_eq!(added.len(), 2, "a last line without newline still counts");
    assert_eq!(
        stats("one\r\ntwo\r\n", "one\ntwo\n"),
        (0, 0),
        "line endings are not changes"
    );
}
