//! Secret redaction for logs, history and AI context (FR-028).
//!
//! [`Redactor`] removes known secret shapes (API keys, bearer/basic credentials, Azure DevOps
//! PATs, JWTs, connection-string secrets, URL credentials) plus any exact values registered at
//! runtime. [`RedactingMakeWriter`] applies it to every formatted `tracing` event, so every field
//! of every event is covered without per-call-site discipline.

use std::borrow::Cow;
use std::io::{self, Write};
use std::sync::{Arc, LazyLock};

use regex::Regex;
use tracing_subscriber::fmt::MakeWriter;

/// Replacement text for anything redacted.
pub const REDACTED: &str = "[REDACTED]";

/// Registered secrets shorter than this are ignored: they would redact ordinary text.
const MIN_REGISTERED_LEN: usize = 8;

/// `(pattern, replacement)`; `$1` keeps a non-secret prefix such as a header name.
const PATTERNS: &[(&str, &str)] = &[
    // Authorization headers: keep the scheme, drop the credential.
    (
        r#"(?i)(\b(?:proxy-)?authorization"?\s*[:=]\s*"?(?:bearer|basic|token)\s+)[^\s"',;]+"#,
        "${1}[REDACTED]",
    ),
    (r"(?i)(\bbearer\s+)[A-Za-z0-9._~+/=-]+", "${1}[REDACTED]"),
    // key=value / key: value secrets (connection strings, query strings, headers, JSON).
    (
        r#"(?i)(\b(?:x-api-key|api[_-]?key|access[_-]?token|refresh[_-]?token|client[_-]?secret|password|pwd|pat|accountkey|sharedaccesskey|sharedaccesssignature|sig|secret)"?\s*[:=]\s*"?)[^\s"';&,]+"#,
        "${1}[REDACTED]",
    ),
    // Credentials embedded in URLs.
    (
        r"(?i)\b([a-z][a-z0-9+.-]*://)[^/\s:@]+:[^/\s@]+@",
        "${1}[REDACTED]@",
    ),
    // Provider API keys (Anthropic `sk-ant-…`, other `sk-…`), GitHub tokens.
    (r"\bsk-[A-Za-z0-9_-]{16,}", "[REDACTED]"),
    (r"\bgh[pousr]_[A-Za-z0-9]{20,}", "[REDACTED]"),
    // JSON Web Tokens (Entra access/ID tokens).
    (
        r"\beyJ[A-Za-z0-9_-]{5,}\.[A-Za-z0-9_-]{5,}\.[A-Za-z0-9_-]{5,}",
        "[REDACTED]",
    ),
    // Azure DevOps PATs: current 84-char format with the AZDO signature, and legacy base32.
    (r"\b[A-Za-z0-9]{76}AZDO[A-Za-z0-9]{4}\b", "[REDACTED]"),
    (r"\b[a-z2-7]{52}\b", "[REDACTED]"),
];

static COMPILED: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
    // Every pattern is a constant exercised by tests/redaction.rs.
    PATTERNS
        .iter()
        .filter_map(|(pattern, replacement)| Regex::new(pattern).ok().map(|re| (re, *replacement)))
        .collect()
});

/// Removes secrets from text.
#[derive(Debug, Clone, Default)]
pub struct Redactor {
    known: Vec<String>,
}

impl Redactor {
    /// Registers an exact secret value (e.g. a PAT the user just entered). Values shorter than
    /// 8 characters are ignored.
    pub fn add_secret(&mut self, secret: impl Into<String>) {
        let secret = secret.into();
        if secret.len() >= MIN_REGISTERED_LEN && !self.known.contains(&secret) {
            self.known.push(secret);
        }
    }

    /// Returns `text` with every secret replaced by [`REDACTED`].
    #[must_use]
    pub fn redact<'a>(&self, text: &'a str) -> Cow<'a, str> {
        let mut out = Cow::Borrowed(text);
        for secret in &self.known {
            if out.contains(secret.as_str()) {
                out = Cow::Owned(out.replace(secret.as_str(), REDACTED));
            }
        }
        for (re, replacement) in COMPILED.iter() {
            if let Cow::Owned(replaced) = re.replace_all(&out, *replacement) {
                out = Cow::Owned(replaced);
            }
        }
        out
    }
}

/// A `tracing_subscriber` writer factory that redacts each formatted event before it reaches
/// the underlying writer.
pub struct RedactingMakeWriter<F> {
    redactor: Arc<Redactor>,
    make_inner: F,
}

impl<F> RedactingMakeWriter<F> {
    /// Wraps a writer factory, e.g. `|| std::io::stderr()` or a rolling log file.
    pub fn new(redactor: Arc<Redactor>, make_inner: F) -> Self {
        Self {
            redactor,
            make_inner,
        }
    }
}

impl<'a, F, W> MakeWriter<'a> for RedactingMakeWriter<F>
where
    F: Fn() -> W + 'a,
    W: Write,
{
    type Writer = RedactingWriter<W>;

    fn make_writer(&'a self) -> Self::Writer {
        RedactingWriter {
            redactor: Arc::clone(&self.redactor),
            inner: (self.make_inner)(),
            buf: Vec::new(),
        }
    }
}

/// Buffers one formatted event and writes it redacted when flushed or dropped.
pub struct RedactingWriter<W: Write> {
    redactor: Arc<Redactor>,
    inner: W,
    buf: Vec<u8>,
}

impl<W: Write> RedactingWriter<W> {
    fn drain(&mut self) -> io::Result<()> {
        if self.buf.is_empty() {
            return Ok(());
        }
        let text = String::from_utf8_lossy(&self.buf);
        let redacted = self.redactor.redact(&text);
        self.inner.write_all(redacted.as_bytes())?;
        self.buf.clear();
        self.inner.flush()
    }
}

impl<W: Write> Write for RedactingWriter<W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.buf.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.drain()
    }
}

impl<W: Write> Drop for RedactingWriter<W> {
    fn drop(&mut self) {
        // A logging failure must not panic the app; there is nowhere left to report it.
        let _ = self.drain();
    }
}
