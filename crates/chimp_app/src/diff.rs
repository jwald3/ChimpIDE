//! Diff model for the diff viewer (T032), on `similar`: unified hunks and side-by-side rows.
//! Line endings are normalized first, so a CRLF/LF difference alone is not a change.

use similar::{ChangeTag, DiffOp, TextDiff};

/// A line in a unified diff.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineKind {
    /// Unchanged context.
    Same,
    /// Only in the new text.
    Added,
    /// Only in the old text.
    Removed,
}

/// One line with its 1-based numbers on each side.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffLine {
    /// Kind.
    pub kind: LineKind,
    /// Line number in the old text.
    pub old: Option<u32>,
    /// Line number in the new text.
    pub new: Option<u32>,
    /// Text without the line ending.
    pub text: String,
}

/// A run of changes with context.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hunk {
    /// `@@ -a,b +c,d @@`.
    pub header: String,
    /// Lines.
    pub lines: Vec<DiffLine>,
}

/// A side-by-side row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowKind {
    /// Same on both sides.
    Same,
    /// Different text on each side.
    Changed,
    /// Only on the right.
    Added,
    /// Only on the left.
    Removed,
}

/// A side-by-side row: `(line number, text)` per side.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// Kind.
    pub kind: RowKind,
    /// Old side.
    pub left: Option<(u32, String)>,
    /// New side.
    pub right: Option<(u32, String)>,
}

fn normalize(text: &str) -> String {
    text.replace("\r\n", "\n")
}

fn lines(text: &str) -> Vec<&str> {
    text.lines().collect()
}

fn number(index: usize) -> u32 {
    u32::try_from(index + 1).unwrap_or(u32::MAX)
}

/// Unified diff hunks with `context` unchanged lines around each change.
#[must_use]
pub fn unified(old: &str, new: &str, context: usize) -> Vec<Hunk> {
    let (old, new) = (normalize(old), normalize(new));
    let diff = TextDiff::from_lines(&old, &new);
    let mut hunks = Vec::new();
    for group in diff.grouped_ops(context) {
        let mut lines = Vec::new();
        for op in &group {
            for change in diff.iter_changes(op) {
                lines.push(DiffLine {
                    kind: match change.tag() {
                        ChangeTag::Equal => LineKind::Same,
                        ChangeTag::Insert => LineKind::Added,
                        ChangeTag::Delete => LineKind::Removed,
                    },
                    old: change.old_index().map(number),
                    new: change.new_index().map(number),
                    text: change.value().trim_end_matches('\n').to_owned(),
                });
            }
        }
        let (Some(first), Some(last)) = (group.first(), group.last()) else {
            continue;
        };
        let old_start = first.old_range().start;
        let old_len = last.old_range().end - old_start;
        let new_start = first.new_range().start;
        let new_len = last.new_range().end - new_start;
        hunks.push(Hunk {
            header: format!(
                "@@ -{},{old_len} +{},{new_len} @@",
                old_start + 1,
                new_start + 1
            ),
            lines,
        });
    }
    hunks
}

/// `(added, removed)` line counts.
#[must_use]
pub fn stats(old: &str, new: &str) -> (usize, usize) {
    let (old, new) = (normalize(old), normalize(new));
    let diff = TextDiff::from_lines(&old, &new);
    diff.iter_all_changes()
        .fold((0, 0), |(a, r), c| match c.tag() {
            ChangeTag::Insert => (a + 1, r),
            ChangeTag::Delete => (a, r + 1),
            ChangeTag::Equal => (a, r),
        })
}

/// Whole-file side-by-side rows; replaced lines are paired up row by row.
#[must_use]
pub fn side_by_side(old: &str, new: &str) -> Vec<Row> {
    let (old, new) = (normalize(old), normalize(new));
    let (old_lines, new_lines) = (lines(&old), lines(&new));
    let diff = TextDiff::from_lines(&old, &new);
    let left = |i: usize| Some((number(i), old_lines[i].to_owned()));
    let right = |i: usize| Some((number(i), new_lines[i].to_owned()));
    let mut rows = Vec::new();
    for op in diff.ops() {
        match *op {
            DiffOp::Equal {
                old_index,
                new_index,
                len,
            } => rows.extend((0..len).map(|k| Row {
                kind: RowKind::Same,
                left: left(old_index + k),
                right: right(new_index + k),
            })),
            DiffOp::Delete {
                old_index, old_len, ..
            } => rows.extend((0..old_len).map(|k| Row {
                kind: RowKind::Removed,
                left: left(old_index + k),
                right: None,
            })),
            DiffOp::Insert {
                new_index, new_len, ..
            } => rows.extend((0..new_len).map(|k| Row {
                kind: RowKind::Added,
                left: None,
                right: right(new_index + k),
            })),
            DiffOp::Replace {
                old_index,
                old_len,
                new_index,
                new_len,
            } => rows.extend((0..old_len.max(new_len)).map(|k| {
                let (l, r) = (k < old_len, k < new_len);
                Row {
                    kind: match (l, r) {
                        (true, true) => RowKind::Changed,
                        (true, false) => RowKind::Removed,
                        _ => RowKind::Added,
                    },
                    left: l.then(|| left(old_index + k)).flatten(),
                    right: r.then(|| right(new_index + k)).flatten(),
                }
            })),
        }
    }
    rows
}
