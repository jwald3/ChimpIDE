//! Branch-name validation matching `git check-ref-format --branch`.
//!
//! Kept in-process so config validation and branch proposals do not spawn Git.

/// Returns `true` when `name` is accepted by `git check-ref-format --branch`.
#[must_use]
pub fn is_valid_branch_name(name: &str) -> bool {
    if name.is_empty() || name == "@" || name == "HEAD" || name.starts_with('-') {
        return false;
    }
    if name.contains("..") || name.contains("@{") || name.ends_with('.') {
        return false;
    }
    if name.chars().any(|c| {
        c.is_ascii_control() || matches!(c, ' ' | '~' | '^' | ':' | '?' | '*' | '[' | '\\')
    }) {
        return false;
    }
    // Git's `.lock` rule is case-sensitive, so this comparison is too.
    #[allow(clippy::case_sensitive_file_extension_comparisons)]
    let valid_parts = name
        .split('/')
        .all(|part| !part.is_empty() && !part.starts_with('.') && !part.ends_with(".lock"));
    valid_parts
}
