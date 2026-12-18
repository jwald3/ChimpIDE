//! Diff computation and per-hunk application from an AI run worktree into the developer's
//! working tree (FR-009, data-model.md `RunReview`).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use chimp_core::review::{ChangeKind, DiffHunk, DiffLine, FileDiff, HunkDecision, RunReview};
use similar::{ChangeTag, TextDiff};

use crate::{Git, Result};

const CONTEXT_LINES: usize = 3;

/// Computes structured [`FileDiff`]s between the developer's working tree and the AI worktree,
/// along with paths where the developer also changed the file since `base_commit`.
///
/// # Errors
/// Git status or file read failures.
pub fn compute_run_diff(
    dev_git: &Git,
    worktree_git: &Git,
    base_commit: &str,
) -> Result<(Vec<FileDiff>, Vec<String>)> {
    let wt_status = worktree_git.status()?;
    let wt_committed = worktree_git
        .run(&["diff", "--name-only", base_commit, "HEAD"])
        .unwrap_or_default();

    let mut changed_paths = BTreeSet::new();
    for entry in &wt_status.entries {
        changed_paths.insert(entry.path.clone());
    }
    for line in wt_committed.lines() {
        let trimmed = line.trim();
        if !trimmed.is_empty() {
            changed_paths.insert(trimmed.to_owned());
        }
    }

    let dev_status = dev_git.status()?;
    let dev_dirty: BTreeSet<String> = dev_status.entries.iter().map(|e| e.path.clone()).collect();
    let dev_head = dev_git.head_sha().unwrap_or_default();
    let dev_committed: BTreeSet<String> = if dev_head != base_commit && !dev_head.is_empty() {
        dev_git
            .run(&["diff", "--name-only", base_commit, &dev_head])
            .unwrap_or_default()
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect()
    } else {
        BTreeSet::new()
    };

    let mut diffs = Vec::new();
    let mut conflicts = Vec::new();

    for rel in changed_paths {
        let dev_path = dev_git.dir().join(&rel);
        let wt_path = worktree_git.dir().join(&rel);

        let old_content = fs::read_to_string(&dev_path).ok();
        let new_content = fs::read_to_string(&wt_path).ok();

        if old_content == new_content {
            continue;
        }

        if dev_dirty.contains(&rel) || dev_committed.contains(&rel) {
            conflicts.push(rel.clone());
        }

        let change = match (&old_content, &new_content) {
            (None, Some(_)) => ChangeKind::Added,
            (Some(_), None) => ChangeKind::Deleted,
            _ => ChangeKind::Modified,
        };

        let hunks = build_hunks(
            &rel,
            old_content.as_deref().unwrap_or(""),
            new_content.as_deref().unwrap_or(""),
        );

        diffs.push(FileDiff {
            path: rel,
            change,
            old_content,
            new_content,
            hunks,
        });
    }

    Ok((diffs, conflicts))
}

/// Applies accepted hunks from `review` into `dev_root`. Returns the list of modified paths.
///
/// # Errors
/// File system write/delete errors.
pub fn apply_review(dev_root: &Path, review: &RunReview) -> Result<Vec<String>> {
    let mut applied = Vec::new();

    for file in &review.diff {
        let target = dev_root.join(&file.path);
        match file.change {
            ChangeKind::Added => {
                let any_accepted = if file.hunks.is_empty() {
                    review.decision_for(&format!("{}#0", file.path)) == HunkDecision::Accept
                } else {
                    file.hunks
                        .iter()
                        .any(|h| review.decision_for(&h.id) == HunkDecision::Accept)
                };
                if any_accepted && let Some(content) = &file.new_content {
                    if let Some(parent) = target.parent() {
                        fs::create_dir_all(parent)?;
                    }
                    fs::write(&target, content)?;
                    applied.push(file.path.clone());
                }
            }
            ChangeKind::Deleted => {
                let any_accepted = if file.hunks.is_empty() {
                    review.decision_for(&format!("{}#0", file.path)) == HunkDecision::Accept
                } else {
                    file.hunks
                        .iter()
                        .any(|h| review.decision_for(&h.id) == HunkDecision::Accept)
                };
                if any_accepted && target.exists() {
                    fs::remove_file(&target)?;
                    applied.push(file.path.clone());
                }
            }
            ChangeKind::Modified | ChangeKind::Renamed => {
                let old = file.old_content.as_deref().unwrap_or("");
                let new = file.new_content.as_deref().unwrap_or("");
                let decisions: BTreeMap<usize, HunkDecision> = file
                    .hunks
                    .iter()
                    .enumerate()
                    .map(|(idx, h)| (idx, review.decision_for(&h.id)))
                    .collect();
                if decisions.values().all(|&d| d == HunkDecision::Reject) {
                    continue;
                }
                let result = if decisions.values().all(|&d| d == HunkDecision::Accept) {
                    new.to_owned()
                } else {
                    apply_selected_hunks(old, new, &decisions)
                };
                if let Some(parent) = target.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::write(&target, result)?;
                applied.push(file.path.clone());
            }
        }
    }

    Ok(applied)
}

/// Builds structured diff hunks using `similar`.
#[must_use]
pub fn build_hunks(path: &str, old: &str, new: &str) -> Vec<DiffHunk> {
    let diff = TextDiff::from_lines(old, new);
    let mut hunks = Vec::new();
    for (idx, group) in diff.grouped_ops(CONTEXT_LINES).into_iter().enumerate() {
        let mut old_start = usize::MAX;
        let mut old_end = 0usize;
        let mut new_start = usize::MAX;
        let mut new_end = 0usize;
        let mut lines = Vec::new();

        for op in &group {
            old_start = old_start.min(op.old_range().start);
            old_end = old_end.max(op.old_range().end);
            new_start = new_start.min(op.new_range().start);
            new_end = new_end.max(op.new_range().end);

            for change in diff.iter_changes(op) {
                let tag = match change.tag() {
                    ChangeTag::Equal => ' ',
                    ChangeTag::Insert => '+',
                    ChangeTag::Delete => '-',
                };
                let content = change
                    .value()
                    .trim_end_matches(['\r', '\n'])
                    .to_owned();
                lines.push(DiffLine { tag, content });
            }
        }

        hunks.push(DiffHunk {
            id: format!("{path}#{idx}"),
            old_start: old_start.saturating_add(1),
            old_count: old_end.saturating_sub(old_start),
            new_start: new_start.saturating_add(1),
            new_count: new_end.saturating_sub(new_start),
            lines,
        });
    }
    hunks
}

/// Reconstructs file text applying only hunks whose decision is [`HunkDecision::Accept`].
fn apply_selected_hunks(
    old: &str,
    new: &str,
    decisions: &BTreeMap<usize, HunkDecision>,
) -> String {
    let diff = TextDiff::from_lines(old, new);
    let groups = diff.grouped_ops(CONTEXT_LINES);
    let old_lines: Vec<&str> = old.split_inclusive('\n').collect();
    let new_lines: Vec<&str> = new.split_inclusive('\n').collect();

    let mut out = String::new();
    let mut old_cursor = 0usize;

    for (idx, group) in groups.into_iter().enumerate() {
        let Some(first) = group.first() else {
            continue;
        };
        let Some(last) = group.last() else {
            continue;
        };
        let group_old_start = first.old_range().start;
        let group_old_end = last.old_range().end;
        let group_new_start = first.new_range().start;
        let group_new_end = last.new_range().end;

        for line in &old_lines[old_cursor..group_old_start.min(old_lines.len())] {
            out.push_str(line);
        }

        let accept = decisions
            .get(&idx)
            .copied()
            .unwrap_or(HunkDecision::Accept)
            == HunkDecision::Accept;
        if accept {
            for line in &new_lines[group_new_start..group_new_end.min(new_lines.len())] {
                out.push_str(line);
            }
        } else {
            for line in &old_lines[group_old_start..group_old_end.min(old_lines.len())] {
                out.push_str(line);
            }
        }
        old_cursor = group_old_end;
    }

    for line in &old_lines[old_cursor.min(old_lines.len())..] {
        out.push_str(line);
    }
    out
}
