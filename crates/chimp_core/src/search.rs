//! Fast file index, fuzzy matching (`nucleo`), and full-text search (`grep-searcher`)
//! for Search Everywhere and Search in Files (FR-002, Story 6).

use std::path::{Path, PathBuf};

use globset::{Glob, GlobSetBuilder};
use grep_regex::RegexMatcherBuilder;
use grep_searcher::sinks::UTF8;
use grep_searcher::{BinaryDetection, SearcherBuilder};
use ignore::WalkBuilder;
use nucleo::pattern::{CaseMatching, Normalization, Pattern};
use nucleo::{Config, Matcher, Utf32Str};

/// One ranked match from fuzzy search.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FuzzyMatch<T> {
    /// Matched item.
    pub item: T,
    /// Nucleo match score (higher is better).
    pub score: u32,
}

/// One line match from full-text search.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextMatch {
    /// Repository-relative path (forward slashes).
    pub path: String,
    /// 1-based line number.
    pub line: u32,
    /// Matched line content (trimmed of trailing line ending).
    pub text: String,
}

/// Gitignore-aware file list over a project root.
#[derive(Debug, Clone)]
pub struct FileIndex {
    root: PathBuf,
    files: Vec<String>,
}

impl FileIndex {
    /// Builds an index of all non-ignored files under `root`.
    #[must_use]
    pub fn build(root: &Path) -> Self {
        let mut files = Vec::new();
        let walker = WalkBuilder::new(root)
            .hidden(false)
            .filter_entry(|entry| entry.file_name() != ".git")
            .build();
        for entry in walker.flatten() {
            if entry.file_type().is_some_and(|ft| ft.is_file())
                && let Ok(rel) = entry.path().strip_prefix(root)
            {
                let rel_str = rel.to_string_lossy().replace('\\', "/");
                files.push(rel_str);
            }
        }
        files.sort();
        Self {
            root: root.to_path_buf(),
            files,
        }
    }

    /// Root folder of the index.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// All indexed relative paths.
    #[must_use]
    pub fn files(&self) -> &[String] {
        &self.files
    }

    /// Fuzzy-matches indexed files against `query`, returning up to `limit` best matches.
    #[must_use]
    pub fn search_files(&self, query: &str, limit: usize) -> Vec<FuzzyMatch<String>> {
        fuzzy_rank(&self.files, query, |s| s.as_str(), limit)
            .into_iter()
            .map(|m| FuzzyMatch {
                item: m.item.clone(),
                score: m.score,
            })
            .collect()
    }
}

/// Generic fuzzy ranking over any slice using `nucleo` (path-aware scoring).
#[must_use]
pub fn fuzzy_rank<'a, T>(
    items: &'a [T],
    query: &str,
    key: impl Fn(&T) -> &str,
    limit: usize,
) -> Vec<FuzzyMatch<&'a T>> {
    let query = query.trim();
    if query.is_empty() {
        return items
            .iter()
            .take(limit)
            .map(|item| FuzzyMatch { item, score: 0 })
            .collect();
    }
    let mut matcher = Matcher::new(Config::DEFAULT.match_paths());
    let pattern = Pattern::parse(query, CaseMatching::Smart, Normalization::Smart);
    let mut buf = Vec::new();
    let mut scored: Vec<FuzzyMatch<&'a T>> = items
        .iter()
        .filter_map(|item| {
            let text = key(item);
            let haystack = Utf32Str::new(text, &mut buf);
            pattern
                .score(haystack, &mut matcher)
                .map(|score| FuzzyMatch { item, score })
        })
        .collect();
    scored.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| key(a.item).cmp(key(b.item))));
    scored.truncate(limit);
    scored
}

/// Full-text search across a project root (gitignore-aware, optional glob filter, regex or literal).
pub fn search_text(
    root: &Path,
    pattern: &str,
    is_regex: bool,
    glob: Option<&str>,
    max_results: usize,
    exclude: impl Fn(&str) -> bool,
) -> Result<Vec<TextMatch>, String> {
    if pattern.is_empty() {
        return Ok(Vec::new());
    }
    let matcher = RegexMatcherBuilder::new()
        .fixed_strings(!is_regex)
        .case_smart(true)
        .build(pattern)
        .map_err(|e| format!("invalid search pattern: {e}"))?;

    let glob_set = if let Some(g) = glob.filter(|s| !s.trim().is_empty()) {
        let mut builder = GlobSetBuilder::new();
        let compiled = Glob::new(g).map_err(|e| format!("invalid glob `{g}`: {e}"))?;
        builder.add(compiled);
        Some(
            builder
                .build()
                .map_err(|e| format!("failed to build glob: {e}"))?,
        )
    } else {
        None
    };

    let mut searcher = SearcherBuilder::new()
        .binary_detection(BinaryDetection::quit(b'\x00'))
        .line_number(true)
        .build();

    let mut results = Vec::new();
    let walker = WalkBuilder::new(root)
        .hidden(false)
        .filter_entry(|entry| entry.file_name() != ".git")
        .build();

    for entry in walker.flatten() {
        if results.len() >= max_results {
            break;
        }
        if !entry.file_type().is_some_and(|ft| ft.is_file()) {
            continue;
        }
        let Ok(rel) = entry.path().strip_prefix(root) else {
            continue;
        };
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        if exclude(&rel_str) {
            continue;
        }
        if let Some(gs) = &glob_set
            && !gs.is_match(&rel_str)
            && !entry
                .path()
                .file_name()
                .is_some_and(|n| gs.is_match(n.to_string_lossy().as_ref()))
        {
            continue;
        }

        let _ = searcher.search_path(
            &matcher,
            entry.path(),
            UTF8(|line_num, line| {
                if results.len() >= max_results {
                    return Ok(false);
                }
                let trimmed = line.trim_end_matches(['\r', '\n']);
                results.push(TextMatch {
                    path: rel_str.clone(),
                    line: u32::try_from(line_num).unwrap_or(u32::MAX),
                    text: trimmed.to_owned(),
                });
                Ok(true)
            }),
        );
    }

    Ok(results)
}
