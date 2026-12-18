#![allow(clippy::expect_used)]
//! Windows Credential Manager wrapper (FR-028). Uses a test-only service name and removes every
//! entry it creates.

use chimp_core::secrets::{SecretStore, SecretString, credential_ref};

fn store() -> SecretStore {
    SecretStore::with_service("ChimpIDE-test")
}

fn unique(name: &str) -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!("{name}-{nanos}-{}", std::process::id())
}

#[test]
fn credential_refs_are_namespaced() {
    assert_eq!(credential_ref("ado", "Contoso"), "ado:contoso");
    assert_eq!(credential_ref("anthropic", "default"), "anthropic:default");
}

#[test]
fn set_get_overwrite_delete_round_trip() {
    let s = store();
    let key = unique("ado:roundtrip");
    assert_eq!(
        s.get(&key)
            .expect("get missing")
            .map(|v| v.expose().to_owned()),
        None
    );

    s.set(&key, &SecretString::new("first-value-123"))
        .expect("set");
    assert_eq!(
        s.get(&key)
            .expect("get")
            .map(|v| v.expose().to_owned())
            .as_deref(),
        Some("first-value-123")
    );

    s.set(&key, &SecretString::new("second-value-456"))
        .expect("overwrite");
    assert_eq!(
        s.get(&key)
            .expect("get")
            .map(|v| v.expose().to_owned())
            .as_deref(),
        Some("second-value-456")
    );

    s.delete(&key).expect("delete");
    assert_eq!(
        s.get(&key)
            .expect("get deleted")
            .map(|v| v.expose().to_owned()),
        None
    );
    s.delete(&key).expect("deleting a missing entry is fine");
}

#[test]
fn secret_string_never_prints_its_value() {
    let secret = SecretString::new("hunter2-hunter2");
    assert_eq!(format!("{secret:?}"), "SecretString([REDACTED])");
    assert_eq!(secret.expose(), "hunter2-hunter2");
}
