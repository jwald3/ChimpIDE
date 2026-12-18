//! File and code search tools confined to the run's isolated worktree (contracts/agent-tools.md §2).

use std::fmt::Write;
use std::fs;
use std::path::Path;

use chimp_core::config::AiConfig;
use chimp_core::run::FileChangeKind;
use chimp_core::search::search_text;
use globset::{Glob, GlobSetBuilder};
use ignore::WalkBuilder;
use serde_json::{Value, json};

use crate::claude::ToolDefinition;
use crate::policy::escapes_root;

const MAX_LIST_RESULTS: usize = 2_000;
const MAX_SEARCH_RESULTS: usize = 500;
const MAX_READ_LINES: usize = 2_000;

/// Tool definitions for file/search operations.
#[must_use]
pub fn definitions() -> Vec<ToolDefinition> {
    vec![
        ToolDefinition {
            name: "list_files".into(),
            description: "List files in the repository worktree (gitignore-aware).".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Optional relative subdirectory" },
                    "glob": { "type": "string", "description": "Optional glob pattern" },
                    "max_results": { "type": "integer", "description": "Max files to return (<= 2000)" }
                },
                "additionalProperties": false
            }),
            strict: true,
            eager_input_streaming: true,
        },
        ToolDefinition {
            name: "search_code".into(),
            description: "Search file contents in the worktree (literal or regex).".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "pattern": { "type": "string", "description": "Text or regex pattern to search for" },
                    "is_regex": { "type": "boolean", "description": "Treat pattern as regular expression" },
                    "glob": { "type": "string", "description": "Optional file glob filter" },
                    "max_results": { "type": "integer", "description": "Max matches to return (<= 500)" }
                },
                "required": ["pattern", "is_regex"],
                "additionalProperties": false
            }),
            strict: true,
            eager_input_streaming: true,
        },
        ToolDefinition {
            name: "read_file".into(),
            description: "Read a file inside the worktree with 1-based line numbers.".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Worktree-relative file path" },
                    "start_line": { "type": "integer", "description": "Optional 1-based start line" },
                    "end_line": { "type": "integer", "description": "Optional 1-based inclusive end line" }
                },
                "required": ["path"],
                "additionalProperties": false
            }),
            strict: true,
            eager_input_streaming: true,
        },
        ToolDefinition {
            name: "edit_file".into(),
            description: "Replace an exact unique substring in an existing file inside the worktree.".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "old_text": { "type": "string" },
                    "new_text": { "type": "string" }
                },
                "required": ["path", "old_text", "new_text"],
                "additionalProperties": false
            }),
            strict: true,
            eager_input_streaming: true,
        },
        ToolDefinition {
            name: "write_file".into(),
            description: "Create or overwrite a file inside the worktree.".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "content": { "type": "string" }
                },
                "required": ["path", "content"],
                "additionalProperties": false
            }),
            strict: true,
            eager_input_streaming: true,
        },
        ToolDefinition {
            name: "delete_file".into(),
            description: "Delete a file inside the worktree.".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" }
                },
                "required": ["path"],
                "additionalProperties": false
            }),
            strict: true,
            eager_input_streaming: true,
        },
    ]
}

/// Read-only tool definitions for inspecting attached sibling reference repositories.
#[must_use]
pub fn reference_definitions() -> Vec<ToolDefinition> {
    vec![
        ToolDefinition {
            name: "list_reference_files".into(),
            description: "List files inside an attached read-only reference repository.".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "repo": { "type": "string", "description": "Exact name of the attached reference repository" },
                    "path": { "type": "string", "description": "Optional relative subdirectory" },
                    "glob": { "type": "string", "description": "Optional glob pattern" },
                    "max_results": { "type": "integer", "description": "Max files (<= 2000)" }
                },
                "required": ["repo"],
                "additionalProperties": false
            }),
            strict: true,
            eager_input_streaming: true,
        },
        ToolDefinition {
            name: "search_reference_code".into(),
            description: "Search code inside an attached read-only reference repository.".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "repo": { "type": "string", "description": "Exact name of the attached reference repository" },
                    "pattern": { "type": "string" },
                    "is_regex": { "type": "boolean" },
                    "glob": { "type": "string" },
                    "max_results": { "type": "integer" }
                },
                "required": ["repo", "pattern", "is_regex"],
                "additionalProperties": false
            }),
            strict: true,
            eager_input_streaming: true,
        },
        ToolDefinition {
            name: "read_reference_file".into(),
            description: "Read a file inside an attached read-only reference repository (secrets excluded).".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "repo": { "type": "string", "description": "Exact name of the attached reference repository" },
                    "path": { "type": "string" },
                    "start_line": { "type": "integer" },
                    "end_line": { "type": "integer" }
                },
                "required": ["repo", "path"],
                "additionalProperties": false
            }),
            strict: true,
            eager_input_streaming: true,
        },
    ]
}

/// Output from executing a file tool, including an optional file-change event.
#[derive(Debug, Clone)]
pub struct FileToolOutcome {
    /// Text content returned in `tool_result`.
    pub output: String,
    /// Set when the tool modified/created/deleted a file.
    pub changed: Option<(String, FileChangeKind)>,
}

/// Executes `list_files`.
pub fn list_files(worktree: &Path, input: &Value, ai_config: &AiConfig) -> Result<String, String> {
    let sub = input.get("path").and_then(Value::as_str).unwrap_or("");
    if !sub.is_empty() && escapes_root(worktree, sub) {
        return Err(format!("path `{sub}` escapes worktree root"));
    }
    let glob = input.get("glob").and_then(Value::as_str);
    let max_results = input
        .get("max_results")
        .and_then(Value::as_u64)
        .map_or(MAX_LIST_RESULTS, |n| {
            usize::try_from(n).unwrap_or(MAX_LIST_RESULTS).min(MAX_LIST_RESULTS)
        });

    let glob_set = if let Some(g) = glob.filter(|s| !s.trim().is_empty()) {
        let mut b = GlobSetBuilder::new();
        b.add(Glob::new(g).map_err(|e| format!("invalid glob `{g}`: {e}"))?);
        Some(b.build().map_err(|e| format!("glob build error: {e}"))?)
    } else {
        None
    };

    let start_dir = if sub.is_empty() {
        worktree.to_path_buf()
    } else {
        worktree.join(sub)
    };
    if !start_dir.exists() {
        return Err(format!("directory not found: `{sub}`"));
    }

    let mut paths = Vec::new();
    let walker = WalkBuilder::new(&start_dir)
        .hidden(false)
        .filter_entry(|e| e.file_name() != ".git")
        .build();

    for entry in walker.flatten() {
        if paths.len() >= max_results {
            break;
        }
        if !entry.file_type().is_some_and(|ft| ft.is_file()) {
            continue;
        }
        let Ok(rel) = entry.path().strip_prefix(worktree) else {
            continue;
        };
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        if ai_config.is_excluded(&rel_str) {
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
        paths.push(rel_str);
    }
    paths.sort();
    if paths.is_empty() {
        Ok("(no matching files)".into())
    } else {
        Ok(paths.join("\n"))
    }
}

/// Executes `search_code`.
pub fn search_code(worktree: &Path, input: &Value, ai_config: &AiConfig) -> Result<String, String> {
    let pattern = required_str(input, "pattern")?;
    let is_regex = input
        .get("is_regex")
        .and_then(Value::as_bool)
        .ok_or_else(|| "missing boolean field `is_regex`".to_owned())?;
    let glob = input.get("glob").and_then(Value::as_str);
    let max_results = input
        .get("max_results")
        .and_then(Value::as_u64)
        .map_or(MAX_SEARCH_RESULTS, |n| {
            usize::try_from(n)
                .unwrap_or(MAX_SEARCH_RESULTS)
                .min(MAX_SEARCH_RESULTS)
        });

    let matches = search_text(worktree, pattern, is_regex, glob, max_results, |rel| {
        ai_config.is_excluded(rel)
    })?;
    if matches.is_empty() {
        return Ok("(no matches)".into());
    }
    let mut out = String::new();
    for m in matches {
        let _ = writeln!(out, "{}:{}: {}", m.path, m.line, m.text);
    }
    Ok(out)
}

/// Executes `read_file`.
pub fn read_file(worktree: &Path, input: &Value) -> Result<String, String> {
    let rel = required_str(input, "path")?;
    let target = resolve_safe_path(worktree, rel)?;
    let content = fs::read_to_string(&target)
        .map_err(|e| format!("could not read `{rel}`: {e}"))?;
    let lines: Vec<&str> = content.lines().collect();
    let total = lines.len();

    let start_line = input
        .get("start_line")
        .and_then(Value::as_u64)
        .map(|n| usize::try_from(n).unwrap_or(1).max(1));
    let end_line = input
        .get("end_line")
        .and_then(Value::as_u64)
        .map(|n| usize::try_from(n).unwrap_or(total).max(1));

    if total > MAX_READ_LINES && start_line.is_none() && end_line.is_none() {
        return Err(format!(
            "`{rel}` has {total} lines (> {MAX_READ_LINES}); pass start_line and end_line to read a range"
        ));
    }

    let start = start_line.unwrap_or(1).min(total.max(1));
    let mut end = end_line.unwrap_or(total).min(total);
    if end.saturating_sub(start) >= MAX_READ_LINES {
        end = (start + MAX_READ_LINES - 1).min(total);
    }

    let mut out = String::new();
    let _ = writeln!(out, "// {rel} (lines {start}-{end} of {total})");
    if total > 0 && start <= end {
        for (idx, line) in lines[start - 1..end].iter().enumerate() {
            let _ = writeln!(out, "{:>5}: {line}", start + idx);
        }
    }
    Ok(out)
}

/// Executes `edit_file` (`not_found` / `not_unique` checks per contract §2).
pub fn edit_file(worktree: &Path, input: &Value) -> Result<FileToolOutcome, String> {
    let rel = required_str(input, "path")?;
    let old_text = required_str(input, "old_text")?;
    let new_text = required_str(input, "new_text")?;
    let target = resolve_safe_path(worktree, rel)?;

    let existing = fs::read_to_string(&target)
        .map_err(|e| format!("could not read `{rel}`: {e}"))?;
    let count = existing.matches(old_text).count();
    if count == 0 {
        return Err(format!("not_found: `old_text` not found in `{rel}`"));
    }
    if count > 1 {
        return Err(format!(
            "not_unique: `old_text` matched {count} times in `{rel}`; provide more surrounding context"
        ));
    }
    let updated = existing.replacen(old_text, new_text, 1);
    fs::write(&target, updated).map_err(|e| format!("could not write `{rel}`: {e}"))?;

    Ok(FileToolOutcome {
        output: "ok".into(),
        changed: Some((rel.replace('\\', "/"), FileChangeKind::Modified)),
    })
}

/// Executes `write_file`.
pub fn write_file(worktree: &Path, input: &Value) -> Result<FileToolOutcome, String> {
    let rel = required_str(input, "path")?;
    let content = required_str(input, "content")?;
    let target = resolve_safe_path(worktree, rel)?;
    let existed = target.exists();
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("could not create directory: {e}"))?;
    }
    fs::write(&target, content).map_err(|e| format!("could not write `{rel}`: {e}"))?;

    Ok(FileToolOutcome {
        output: "ok".into(),
        changed: Some((
            rel.replace('\\', "/"),
            if existed {
                FileChangeKind::Modified
            } else {
                FileChangeKind::Created
            },
        )),
    })
}

/// Executes `delete_file`.
pub fn delete_file(worktree: &Path, input: &Value) -> Result<FileToolOutcome, String> {
    let rel = required_str(input, "path")?;
    let target = resolve_safe_path(worktree, rel)?;
    if !target.exists() {
        return Err(format!("file not found: `{rel}`"));
    }
    fs::remove_file(&target).map_err(|e| format!("could not delete `{rel}`: {e}"))?;

    Ok(FileToolOutcome {
        output: "ok".into(),
        changed: Some((rel.replace('\\', "/"), FileChangeKind::Deleted)),
    })
}

fn required_str<'a>(input: &'a Value, key: &str) -> Result<&'a str, String> {
    input
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("missing string field `{key}`"))
}

fn resolve_safe_path(worktree: &Path, rel: &str) -> Result<std::path::PathBuf, String> {
    if rel.trim().is_empty() {
        return Err("path must not be empty".into());
    }
    if escapes_root(worktree, rel) {
        return Err(format!("path `{rel}` escapes worktree root"));
    }
    Ok(worktree.join(rel))
}
