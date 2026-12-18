//! Secrets never reach logs, history or AI context (FR-028).

use std::io::Write;
use std::sync::{Arc, Mutex};

use chimp_core::redact::{REDACTED, RedactingMakeWriter, Redactor};

fn scrub(text: &str) -> String {
    Redactor::default().redact(text).into_owned()
}

#[test]
fn anthropic_and_generic_api_keys() {
    let key = "sk-ant-api03-AbCdEf0123456789_-AbCdEf0123456789AbCdEf";
    let out = scrub(&format!("using key {key} now"));
    assert!(!out.contains("AbCdEf0123456789"), "{out}");
    assert!(out.contains(REDACTED));
    assert!(out.starts_with("using key ") && out.ends_with(" now"));
}

#[test]
fn bearer_and_basic_authorization() {
    let out = scrub("Authorization: Bearer eyJhbGciOi.payload.sig123");
    assert_eq!(out, format!("Authorization: Bearer {REDACTED}"));
    let out = scrub("authorization: basic dXNlcjpwYXNzd29yZA==");
    assert_eq!(out, format!("authorization: basic {REDACTED}"));
    let out = scrub("x-api-key: abc123secret");
    assert_eq!(out, format!("x-api-key: {REDACTED}"));
}

#[test]
fn azure_devops_pats() {
    let legacy = "abcdefghijklmnopqrstuvwxyz234567abcdefghijklmnopqrst";
    assert_eq!(legacy.len(), 52);
    let out = scrub(&format!("pat={legacy}"));
    assert!(!out.contains(legacy), "{out}");

    let modern = format!("{}AZDO{}", "A1b2C3d4".repeat(9) + "A1b2", "x9Y8");
    assert_eq!(modern.len(), 84);
    let out = scrub(&format!("token {modern} end"));
    assert!(!out.contains(&modern), "{out}");
}

#[test]
fn connection_strings_and_urls() {
    let out = scrub(
        "Server=db;User Id=app;Password=hunter2;AccountKey=abc/def==;SharedAccessSignature=sv=1&sig=zzz",
    );
    assert!(
        !out.contains("hunter2") && !out.contains("abc/def==") && !out.contains("zzz"),
        "{out}"
    );
    assert!(
        out.contains("Server=db;User Id=app;"),
        "non-secret parts kept: {out}"
    );

    let out = scrub("https://jw:ghp_secret@dev.azure.com/org/_git/repo?access_token=t0k3n");
    assert!(
        !out.contains("ghp_secret") && !out.contains("t0k3n"),
        "{out}"
    );
    assert!(out.contains("dev.azure.com/org/_git/repo"), "{out}");
}

#[test]
fn json_web_tokens() {
    let jwt = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U";
    let out = scrub(&format!("id_token: {jwt}"));
    assert!(!out.contains("dozjgNryP4J3jVmNHl0w5N"), "{out}");
}

#[test]
fn registered_secrets_are_redacted_anywhere() {
    let mut red = Redactor::default();
    red.add_secret("plain-looking-value");
    red.add_secret("ab"); // too short to register safely; ignored
    let out = red.redact("value=plain-looking-value and ab");
    assert_eq!(out, format!("value={REDACTED} and ab"));
}

#[test]
fn ordinary_text_is_untouched() {
    let text =
        "commit 3f786850e387550fdab836ed7e6dc881de23001b on feature/1234-fix-login, 52 files";
    assert_eq!(scrub(text), text);
    let guid = "build 6f1c2c1e-6d2b-4a59-9a8e-0b9f3c0e4b7d passed";
    assert_eq!(scrub(guid), guid);
}

#[derive(Clone, Default)]
struct Sink(Arc<Mutex<Vec<u8>>>);

impl Write for Sink {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .map_err(|_| std::io::ErrorKind::Other)?
            .extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn tracing_output_is_redacted_for_every_field() {
    let sink = Sink::default();
    let make = RedactingMakeWriter::new(Arc::new(Redactor::default()), {
        let sink = sink.clone();
        move || sink.clone()
    });
    let subscriber = tracing_subscriber::fmt()
        .with_writer(make)
        .with_ansi(false)
        .finish();
    tracing::subscriber::with_default(subscriber, || {
        tracing::info!(
            header = "Bearer abc.def.ghi",
            conn = "Password=hunter2;",
            "calling with sk-ant-api03-zzzzzzzzzzzzzzzzzzzzzzzzzzzzzz"
        );
    });
    let bytes = sink.0.lock().map_or_else(|_| Vec::new(), |v| v.clone());
    let text = String::from_utf8_lossy(&bytes);
    assert!(text.contains("calling with"), "{text}");
    for secret in ["abc.def.ghi", "hunter2", "zzzzzzzzzzzz"] {
        assert!(!text.contains(secret), "{secret} leaked: {text}");
    }
}
