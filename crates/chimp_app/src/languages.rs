//! Editor language (tree-sitter grammar name) by file type (FR-001).

use std::path::Path;

/// Grammar name understood by the gpui-component editor; `text` means no highlighting.
/// XML-family files use the HTML grammar, which highlights tags and attributes correctly.
#[must_use]
pub fn editor_language(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    match ext.as_str() {
        "cs" | "csx" => "csharp",
        "ts" | "mts" | "cts" => "typescript",
        "tsx" => "tsx",
        "js" | "mjs" | "cjs" | "jsx" => "javascript",
        "json" | "jsonc" => "json",
        "xml" | "csproj" | "props" | "targets" | "slnx" | "config" | "resx" | "xaml" | "html"
        | "htm" => "html",
        "yml" | "yaml" => "yaml",
        "md" | "markdown" => "markdown",
        "toml" => "toml",
        _ => "text",
    }
}
