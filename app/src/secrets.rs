//! OS-keychain-backed secret storage for plugins (and, later, the
//! app's own API keys).
//!
//! Secrets **never** live in the vault — not plaintext, not
//! obfuscated, not "encrypted" with a key stored beside them. They
//! live in the operating system's credential store via the
//! `keyring` crate: macOS Keychain Services, Windows Credential
//! Manager, or the freedesktop Secret Service on Linux. If no OS
//! store is available (headless Linux without a Secret Service
//! daemon is the common case), secret operations fail with an
//! honest error instead of silently falling back to a file; an
//! encrypted local fallback with a user passphrase is deferred
//! (see `context/plugin-api.md` §8) rather than faked.
//!
//! Namespacing: every entry is stored under service `mindvault`
//! with username `plugin:<vault-fingerprint>:<plugin-id>:<key>`, so
//! a plugin can only ever reach its own secrets in its own vault —
//! the host builds the username, the plugin supplies only `<key>`.
//! The vault fingerprint is FNV-1a over the canonical vault path:
//! stable across runs and Rust versions, and not security-critical
//! (a vault path is not a secret); it exists so the same plugin in
//! two vaults does not share credentials.

use std::path::Path;

/// The keychain service name all MindVault secrets live under.
const SERVICE: &str = "mindvault";

/// A secret backend. The plugin host depends on this trait so tests
/// run against memory and never touch the developer's real
/// keychain; production uses [`KeyringStore`].
pub(crate) trait SecretStore {
    fn get(&self, username: &str) -> Result<Option<String>, String>;
    fn set(&self, username: &str, value: &str) -> Result<(), String>;
    fn delete(&self, username: &str) -> Result<(), String>;
    /// Human-readable backend status for Settings: `Ok(())` when
    /// the store is usable, else why not.
    fn status(&self) -> Result<(), String>;
}

/// The production backend: the OS credential store.
pub(crate) struct KeyringStore;

impl SecretStore for KeyringStore {
    fn get(&self, username: &str) -> Result<Option<String>, String> {
        let entry = keyring::Entry::new(SERVICE, username)
            .map_err(|error| format!("OS keychain unavailable: {error}"))?;
        match entry.get_password() {
            Ok(value) => Ok(Some(value)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(format!("reading secret from OS keychain: {error}")),
        }
    }

    fn set(&self, username: &str, value: &str) -> Result<(), String> {
        let entry = keyring::Entry::new(SERVICE, username)
            .map_err(|error| format!("OS keychain unavailable: {error}"))?;
        entry
            .set_password(value)
            .map_err(|error| format!("storing secret in OS keychain: {error}"))
    }

    fn delete(&self, username: &str) -> Result<(), String> {
        let entry = keyring::Entry::new(SERVICE, username)
            .map_err(|error| format!("OS keychain unavailable: {error}"))?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => Err(format!("deleting secret from OS keychain: {error}")),
        }
    }

    fn status(&self) -> Result<(), String> {
        keyring::Entry::store_status()
            .as_ref()
            .map_err(|error| error.to_string())
            .copied()
    }
}

/// In-memory backend for tests. Never used in production: secrets
/// must not be process-memory-only pretending to persist, and must
/// never be written to the vault as a fallback.
#[cfg(test)]
#[derive(Default)]
pub(crate) struct MemoryStore {
    entries: std::cell::RefCell<std::collections::BTreeMap<String, String>>,
}

#[cfg(test)]
impl SecretStore for MemoryStore {
    fn get(&self, username: &str) -> Result<Option<String>, String> {
        Ok(self.entries.borrow().get(username).cloned())
    }

    fn set(&self, username: &str, value: &str) -> Result<(), String> {
        self.entries
            .borrow_mut()
            .insert(username.to_string(), value.to_string());
        Ok(())
    }

    fn delete(&self, username: &str) -> Result<(), String> {
        self.entries.borrow_mut().remove(username);
        Ok(())
    }

    fn status(&self) -> Result<(), String> {
        Ok(())
    }
}

/// Stable fingerprint of a vault path for secret namespacing.
pub(crate) fn vault_fingerprint(vault: &Path) -> String {
    let canonical = vault.canonicalize().unwrap_or_else(|_| vault.to_path_buf());
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in canonical.to_string_lossy().bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// The keychain username for one sync credential (WebDAV password /
/// S3 secret key; see `sync.rs`). Namespaced per vault like plugin
/// secrets, so one vault's sync credential never leaks into another.
pub(crate) fn sync_username(vault_fingerprint: &str, secret_id: &str) -> String {
    format!("sync:{vault_fingerprint}:{secret_id}")
}

/// The keychain username for the AI panel's bring-your-own API key
/// (see `ai.rs`). Global, not per vault: the key is the user's, and
/// one vault's chat should not need re-entering it. The endpoint and
/// model are plain settings; only the key lives here.
pub(crate) fn ai_username() -> &'static str {
    "ai:api-key"
}

/// The keychain username for one plugin secret. Built only by the
/// host; plugin-supplied keys are slug-validated before this.
/// The keychain username for the share-note GitHub token (gist
/// scope). Global like the AI key: the token is the user's.
pub(crate) fn share_username() -> &'static str {
    "share:github-token"
}

pub(crate) fn plugin_username(vault_fingerprint: &str, plugin_id: &str, key: &str) -> String {
    format!("plugin:{vault_fingerprint}:{plugin_id}:{key}")
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn fingerprint_is_stable_and_path_sensitive() {
        let a = vault_fingerprint(Path::new("/tmp"));
        let b = vault_fingerprint(Path::new("/tmp"));
        let c = vault_fingerprint(Path::new("/"));
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_eq!(a.len(), 16);
    }

    #[test]
    fn usernames_namespace_by_vault_and_plugin() {
        assert_eq!(ai_username(), "ai:api-key");
        assert_eq!(
            plugin_username("abc", "word-count", "api-key"),
            "plugin:abc:word-count:api-key"
        );
    }
}
