//! `git status --porcelain=v2 -z --branch` parsing.

use crate::{Error, Result};

/// How a path differs in the index or the working tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// No change.
    Unmodified,
    /// Content changed.
    Modified,
    /// File type changed (e.g. file to symlink).
    TypeChanged,
    /// New file.
    Added,
    /// Removed.
    Deleted,
    /// Renamed (see `orig_path`).
    Renamed,
    /// Copied (see `orig_path`).
    Copied,
    /// Merge conflict.
    Unmerged,
    /// Not tracked.
    Untracked,
}

impl Change {
    fn from_code(code: char) -> Result<Self> {
        Ok(match code {
            '.' => Self::Unmodified,
            'M' => Self::Modified,
            'T' => Self::TypeChanged,
            'A' => Self::Added,
            'D' => Self::Deleted,
            'R' => Self::Renamed,
            'C' => Self::Copied,
            'U' => Self::Unmerged,
            other => return Err(Error::Parse(format!("status code {other:?}"))),
        })
    }
}

/// One changed path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusEntry {
    /// Repository-relative path with `/` separators.
    pub path: String,
    /// Source path of a rename or copy.
    pub orig_path: Option<String>,
    /// Staged change.
    pub index: Change,
    /// Unstaged change.
    pub worktree: Change,
    /// The path has a merge conflict.
    pub conflicted: bool,
}

/// Branch and file status.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Status {
    /// Current branch; `None` when detached.
    pub branch: Option<String>,
    /// Upstream, e.g. `origin/main`.
    pub upstream: Option<String>,
    /// Commits ahead of upstream.
    pub ahead: u32,
    /// Commits behind upstream.
    pub behind: u32,
    /// Changed paths (ignored files are not listed).
    pub entries: Vec<StatusEntry>,
}

pub(crate) fn parse(raw: &str) -> Result<Status> {
    let mut status = Status::default();
    let mut records = raw.split('\0').filter(|r| !r.is_empty());
    while let Some(record) = records.next() {
        let bad = || Error::Parse(format!("status record {record:?}"));
        match record.as_bytes().first() {
            Some(b'#') => parse_header(record, &mut status),
            Some(b'1') => {
                let f: Vec<_> = record.splitn(9, ' ').collect();
                let (xy, path) = (f.get(1).ok_or_else(bad)?, f.get(8).ok_or_else(bad)?);
                status.entries.push(entry(xy, path, None)?);
            }
            Some(b'2') => {
                let f: Vec<_> = record.splitn(10, ' ').collect();
                let (xy, path) = (f.get(1).ok_or_else(bad)?, f.get(9).ok_or_else(bad)?);
                let orig = records.next().ok_or_else(bad)?;
                status.entries.push(entry(xy, path, Some(orig))?);
            }
            Some(b'u') => {
                let f: Vec<_> = record.splitn(11, ' ').collect();
                let (xy, path) = (f.get(1).ok_or_else(bad)?, f.get(10).ok_or_else(bad)?);
                let mut e = entry(xy, path, None)?;
                e.conflicted = true;
                status.entries.push(e);
            }
            Some(b'?') => status.entries.push(StatusEntry {
                path: record.get(2..).ok_or_else(bad)?.to_owned(),
                orig_path: None,
                index: Change::Unmodified,
                worktree: Change::Untracked,
                conflicted: false,
            }),
            Some(b'!') => {}
            _ => return Err(bad()),
        }
    }
    Ok(status)
}

fn parse_header(record: &str, status: &mut Status) {
    if let Some(head) = record.strip_prefix("# branch.head ") {
        status.branch = (head != "(detached)").then(|| head.to_owned());
    } else if let Some(upstream) = record.strip_prefix("# branch.upstream ") {
        status.upstream = Some(upstream.to_owned());
    } else if let Some(ab) = record.strip_prefix("# branch.ab ") {
        for part in ab.split(' ') {
            if let Some(n) = part.strip_prefix('+') {
                status.ahead = n.parse().unwrap_or(0);
            } else if let Some(n) = part.strip_prefix('-') {
                status.behind = n.parse().unwrap_or(0);
            }
        }
    }
}

fn entry(xy: &str, path: &str, orig: Option<&str>) -> Result<StatusEntry> {
    let mut codes = xy.chars();
    let (Some(x), Some(y)) = (codes.next(), codes.next()) else {
        return Err(Error::Parse(format!("status XY {xy:?}")));
    };
    Ok(StatusEntry {
        path: path.to_owned(),
        orig_path: orig.map(str::to_owned),
        index: Change::from_code(x)?,
        worktree: Change::from_code(y)?,
        conflicted: false,
    })
}
