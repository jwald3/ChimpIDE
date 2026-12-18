//! Secrets live only in Windows Credential Manager (FR-028); everything else stores a
//! `credential_ref` key (data-model.md `AzureDevOpsConnection.credential_ref`).

use std::fmt;

const SERVICE: &str = "ChimpIDE";

/// A secret value whose `Debug` output never shows the value.
#[derive(Clone, PartialEq, Eq)]
pub struct SecretString(String);

impl SecretString {
    /// Wraps a secret value.
    #[must_use]
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// The secret itself; pass it straight to the request that needs it.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretString([REDACTED])")
    }
}

/// Builds the key stored in config/history in place of a secret, e.g. `ado:contoso`.
#[must_use]
pub fn credential_ref(kind: &str, account: &str) -> String {
    format!("{kind}:{}", account.to_lowercase())
}

/// Windows Credential Manager entries under one service name.
#[derive(Debug, Clone)]
pub struct SecretStore {
    service: String,
}

impl Default for SecretStore {
    fn default() -> Self {
        Self::with_service(SERVICE)
    }
}

impl SecretStore {
    /// A store under a custom service name (tests use one that cannot collide with real data).
    #[must_use]
    pub fn with_service(service: impl Into<String>) -> Self {
        Self {
            service: service.into(),
        }
    }

    /// Saves or replaces a secret.
    ///
    /// # Errors
    /// Credential Manager failures.
    pub fn set(&self, credential_ref: &str, secret: &SecretString) -> crate::Result<()> {
        self.entry(credential_ref)?.set_password(secret.expose())?;
        Ok(())
    }

    /// Reads a secret; `None` when there is no entry.
    ///
    /// # Errors
    /// Credential Manager failures other than "no entry".
    pub fn get(&self, credential_ref: &str) -> crate::Result<Option<SecretString>> {
        match self.entry(credential_ref)?.get_password() {
            Ok(value) => Ok(Some(SecretString(value))),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// Removes a secret; removing a missing entry succeeds.
    ///
    /// # Errors
    /// Credential Manager failures other than "no entry".
    pub fn delete(&self, credential_ref: &str) -> crate::Result<()> {
        match self.entry(credential_ref)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(e.into()),
        }
    }

    fn entry(&self, credential_ref: &str) -> crate::Result<keyring::Entry> {
        Ok(keyring::Entry::new(&self.service, credential_ref)?)
    }
}
