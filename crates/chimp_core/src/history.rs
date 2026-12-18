//! Append-only JSONL history for sessions and AI runs.
//!
//! One JSON record per line, redacted before it is written. A line torn by a crash is skipped on
//! read, and the next append starts on a fresh line, so one bad write never loses later records.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::redact::Redactor;

/// Records read back from a history file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadResult<T> {
    /// Records in the order they were appended.
    pub records: Vec<T>,
    /// Lines that could not be parsed (torn or corrupt) and were skipped.
    pub skipped: usize,
}

/// One JSONL file.
#[derive(Debug, Clone)]
pub struct HistoryStore {
    path: PathBuf,
    redactor: Arc<Redactor>,
}

impl HistoryStore {
    /// A store at `path` using the default (pattern-only) redactor.
    #[must_use]
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self::with_redactor(path, Arc::new(Redactor::default()))
    }

    /// A store at `path` using `redactor` (e.g. one that knows the user's registered secrets).
    #[must_use]
    pub fn with_redactor(path: impl Into<PathBuf>, redactor: Arc<Redactor>) -> Self {
        Self {
            path: path.into(),
            redactor,
        }
    }

    /// File location.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Appends one record as a single redacted line, creating the file and folders if needed.
    ///
    /// # Errors
    /// I/O failures and records that cannot be serialized.
    pub fn append<T: Serialize>(&self, record: &T) -> crate::Result<()> {
        let json = serde_json::to_string(record)?;
        let mut line = self.redactor.redact(&json).into_owned();
        line.push('\n');

        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut file = OpenOptions::new()
            .read(true)
            .append(true)
            .create(true)
            .open(&self.path)?;
        if !ends_with_newline_or_empty(&mut file)? {
            line.insert(0, '\n');
        }
        file.write_all(line.as_bytes())?;
        Ok(())
    }

    /// Reads every parseable record; a missing file reads as empty.
    ///
    /// # Errors
    /// I/O failures other than "not found".
    pub fn read_all<T: DeserializeOwned>(&self) -> crate::Result<ReadResult<T>> {
        let file = match File::open(&self.path) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Ok(ReadResult {
                    records: Vec::new(),
                    skipped: 0,
                });
            }
            Err(e) => return Err(e.into()),
        };
        let mut records = Vec::new();
        let mut skipped = 0;
        for line in BufReader::new(file).lines() {
            let line = line?;
            if line.trim().is_empty() {
                continue;
            }
            match serde_json::from_str(&line) {
                Ok(record) => records.push(record),
                Err(_) => skipped += 1,
            }
        }
        Ok(ReadResult { records, skipped })
    }

    /// Deletes the history file; clearing a missing file succeeds.
    ///
    /// # Errors
    /// I/O failures other than "not found".
    pub fn clear(&self) -> crate::Result<()> {
        match fs::remove_file(&self.path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }
}

fn ends_with_newline_or_empty(file: &mut File) -> io::Result<bool> {
    if file.metadata()?.len() == 0 {
        return Ok(true);
    }
    file.seek(SeekFrom::End(-1))?;
    let mut last = [0u8; 1];
    file.read_exact(&mut last)?;
    Ok(last[0] == b'\n')
}
