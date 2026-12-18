//! File path to `file://` URI conversion.

use std::fmt::Write;
use std::path::{Path, PathBuf};

use lsp_types::Uri;

/// Converts an absolute path to a `file://` URI (Windows drive paths become `file:///C:/...`).
///
/// # Panics
/// Never: every byte outside the URI-safe set is percent-encoded before parsing.
#[must_use]
pub fn path_to_uri(path: &Path) -> Uri {
    let text = path.to_string_lossy().replace('\\', "/");
    let mut uri = String::from("file://");
    if !text.starts_with('/') {
        uri.push('/');
    }
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/:".contains(&byte) {
            uri.push(char::from(byte));
        } else {
            // Writing to a String cannot fail.
            let _ = write!(uri, "%{byte:02X}");
        }
    }
    #[allow(clippy::expect_used)] // every byte outside the unreserved set is percent-encoded
    uri.parse()
        .expect("percent-encoded file URI is always valid")
}

/// Converts a `file://` URI back to a path; `None` for other schemes or malformed escapes.
/// Accepts the forms servers send back (`file:///C:/...`, `file:///c%3A/...`).
#[must_use]
pub fn uri_to_path(uri: &Uri) -> Option<PathBuf> {
    let rest = uri.as_str().strip_prefix("file://")?;
    let mut bytes = Vec::with_capacity(rest.len());
    let mut iter = rest.bytes();
    while let Some(b) = iter.next() {
        if b == b'%' {
            let hex = [iter.next()?, iter.next()?];
            let hex = std::str::from_utf8(&hex).ok()?;
            bytes.push(u8::from_str_radix(hex, 16).ok()?);
        } else {
            bytes.push(b);
        }
    }
    let text = String::from_utf8(bytes).ok()?;
    // `/C:/x` is a Windows drive path.
    let is_drive = text.len() >= 3 && text.as_bytes()[2] == b':' && text.starts_with('/');
    Some(if is_drive {
        PathBuf::from(text[1..].replace('/', "\\"))
    } else {
        PathBuf::from(text)
    })
}
