//! API keys: kept out of debug output, and stored only by the operating system.

use std::fmt;

/// An API key. Printing one shows dots.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    /// Returns `None` for an empty key.
    #[must_use]
    pub fn new(text: &str) -> Option<Self> {
        let text = text.trim();
        (!text.is_empty()).then(|| Self(text.to_string()))
    }

    pub(crate) fn expose(&self) -> &str {
        &self.0
    }

    /// Whether the key can be sent in a request header.
    pub(crate) fn is_sendable(&self) -> bool {
        self.0.bytes().all(|byte| byte.is_ascii_graphic())
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(•••)")
    }
}

/// The store could not be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StoreFailed;

/// Where keys live between sessions, each filed under the address it belongs to.
///
/// Calls can block, for example while the system asks to unlock its store.
pub trait KeyStore: Send + Sync {
    fn save(&self, address: &str, key: &Secret) -> Result<(), StoreFailed>;
    fn load(&self, address: &str) -> Result<Option<Secret>, StoreFailed>;
    /// Deleting a key that isn't there succeeds.
    fn delete(&self, address: &str) -> Result<(), StoreFailed>;
}

/// Windows Credential Manager, macOS Keychain, or the Linux Secret Service.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemStore;

impl SystemStore {
    fn entry(address: &str) -> Result<keyring::Entry, StoreFailed> {
        keyring::Entry::new("Blitz browser", address).map_err(|_| StoreFailed)
    }
}

impl KeyStore for SystemStore {
    fn save(&self, address: &str, key: &Secret) -> Result<(), StoreFailed> {
        let entry = Self::entry(address)?;
        entry.set_password(key.expose()).map_err(|_| StoreFailed)
    }

    fn load(&self, address: &str) -> Result<Option<Secret>, StoreFailed> {
        match Self::entry(address)?.get_password() {
            Ok(key) => Ok(Secret::new(&key)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(_) => Err(StoreFailed),
        }
    }

    fn delete(&self, address: &str) -> Result<(), StoreFailed> {
        match Self::entry(address)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(_) => Err(StoreFailed),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_never_printed() {
        let key = Secret::new("  sk-very-secret \n").expect("a key");
        assert_eq!(key.expose(), "sk-very-secret");
        assert!(!format!("{key:?}").contains("secret"));
        assert_eq!(Secret::new("  "), None);
        assert!(!Secret::new("two words").expect("a key").is_sendable());
    }
}
