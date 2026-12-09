//! Where the useMemos token, the model server key and the speech server key live.
//!
//! They go to the OS keychain (macOS Keychain, Windows Credential Manager,
//! Secret Service on Linux). Where no keychain works, for example Linux without
//! a Secret Service daemon, they stay in `memose.db` as before. See
//! `Db::secret` for the read order and `Db::migrate_secrets` for the move.

use keyring::Entry;

use crate::error::AppError;

pub const SERVICE: &str = "app.memose";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Secret {
    MemosToken,
    LlmApiKey,
    SpeechApiKey,
}

impl Secret {
    pub const ALL: [Secret; 3] = [Secret::MemosToken, Secret::LlmApiKey, Secret::SpeechApiKey];

    /// Keychain account. `memos-token` is what early builds used, so a token
    /// they left in the keychain is read as is.
    pub fn account(self) -> &'static str {
        match self {
            Secret::MemosToken => "memos-token",
            Secret::LlmApiKey => "llm-api-key",
            Secret::SpeechApiKey => "speech-api-key",
        }
    }

    /// `meta` key that holds the value in plaintext: before the migration, or
    /// when no keychain is available.
    pub fn meta_key(self) -> &'static str {
        match self {
            Secret::MemosToken => "access_token",
            Secret::LlmApiKey => "llm_api_key",
            Secret::SpeechApiKey => "speech_api_key",
        }
    }

    /// `meta` key that says whether the keychain may hold the value: `1` yes,
    /// `0` no. Missing means not known yet. A `0` keeps the app away from the
    /// keychain, so the system asks for nothing when nothing is saved.
    pub fn saved_meta_key(self) -> &'static str {
        match self {
            Secret::MemosToken => "keychain_memos_token",
            Secret::LlmApiKey => "keychain_llm_api_key",
            Secret::SpeechApiKey => "keychain_speech_api_key",
        }
    }

    /// Name for log lines. Never log the value.
    pub fn label(self) -> &'static str {
        match self {
            Secret::MemosToken => "useMemos token",
            Secret::LlmApiKey => "model server key",
            Secret::SpeechApiKey => "speech server key",
        }
    }
}

/// A secret store keyed by account name.
pub trait Vault: Send + Sync {
    fn get(&self, account: &str) -> Result<Option<String>, AppError>;
    fn set(&self, account: &str, value: &str) -> Result<(), AppError>;
    /// Deleting a missing entry is not an error.
    fn delete(&self, account: &str) -> Result<(), AppError>;
}

/// The OS keychain through the `keyring` crate.
pub struct Keychain {
    service: String,
}

impl Keychain {
    pub fn new(service: &str) -> Self {
        Self {
            service: service.to_string(),
        }
    }

    fn entry(&self, account: &str) -> Result<Entry, AppError> {
        Ok(Entry::new(&self.service, account)?)
    }
}

impl Default for Keychain {
    fn default() -> Self {
        Self::new(SERVICE)
    }
}

impl Vault for Keychain {
    fn get(&self, account: &str) -> Result<Option<String>, AppError> {
        match self.entry(account)?.get_password() {
            Ok(value) if !value.is_empty() => Ok(Some(value)),
            Ok(_) | Err(keyring::Error::NoEntry) => Ok(None),
            Err(err) => Err(err.into()),
        }
    }

    fn set(&self, account: &str, value: &str) -> Result<(), AppError> {
        Ok(self.entry(account)?.set_password(value)?)
    }

    fn delete(&self, account: &str) -> Result<(), AppError> {
        match self.entry(account)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(err) => Err(err.into()),
        }
    }
}

/// In-memory vault for tests. `set_available(false)` makes every call fail the
/// way a missing Secret Service does.
#[cfg(test)]
#[derive(Default)]
pub struct MemoryVault {
    entries: std::sync::Mutex<std::collections::HashMap<String, String>>,
    unavailable: std::sync::atomic::AtomicBool,
    reads: std::sync::atomic::AtomicUsize,
}

#[cfg(test)]
impl MemoryVault {
    pub fn set_available(&self, available: bool) {
        self.unavailable
            .store(!available, std::sync::atomic::Ordering::SeqCst);
    }

    /// How often the keychain was asked for a value.
    pub fn reads(&self) -> usize {
        self.reads.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Reads the stored value even while unavailable.
    pub fn peek(&self, account: &str) -> Option<String> {
        self.entries.lock().unwrap().get(account).cloned()
    }

    fn check(&self) -> Result<(), AppError> {
        if self.unavailable.load(std::sync::atomic::Ordering::SeqCst) {
            Err(keyring::Error::PlatformFailure("no secret service".into()).into())
        } else {
            Ok(())
        }
    }
}

#[cfg(test)]
impl Vault for MemoryVault {
    fn get(&self, account: &str) -> Result<Option<String>, AppError> {
        self.reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.check()?;
        Ok(self.peek(account).filter(|value| !value.is_empty()))
    }

    fn set(&self, account: &str, value: &str) -> Result<(), AppError> {
        self.check()?;
        self.entries
            .lock()
            .unwrap()
            .insert(account.to_string(), value.to_string());
        Ok(())
    }

    fn delete(&self, account: &str) -> Result<(), AppError> {
        self.check()?;
        self.entries.lock().unwrap().remove(account);
        Ok(())
    }
}
