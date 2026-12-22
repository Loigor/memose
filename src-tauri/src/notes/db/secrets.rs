use std::sync::MutexGuard;

use crate::error::AppError;
use crate::secrets::Secret;

use super::{Db, KEYCHAIN_IMPORTED, SECRETS_IN_KEYCHAIN};

impl Db {
    /// Reads a secret. A plaintext value in `meta` wins: after the migration it
    /// only exists when the keychain failed on the last save, so it is the
    /// newest. A keychain that cannot be reached counts as empty.
    ///
    /// One caller at a time gets past the cache. Callers that arrive while the
    /// system asks for keychain access wait for that answer, so they do not
    /// make it ask again.
    pub fn secret(&self, secret: Secret) -> Result<Option<String>, AppError> {
        if let Some(cached) = self.cached_secret(secret) {
            return Ok(cached);
        }
        let _gate = self.secret_gate();
        if let Some(cached) = self.cached_secret(secret) {
            return Ok(cached);
        }
        let value = match self.plaintext_secret(secret)? {
            Some(value) => Some(value),
            None => self.vault_secret(secret)?,
        };
        self.cache_secret(secret, value.clone());
        Ok(value)
    }

    /// Asks the keychain, unless it is known to hold nothing for this secret.
    /// The answer is kept in `meta`, so a secret nobody saved never makes the
    /// system ask for keychain access.
    fn vault_secret(&self, secret: Secret) -> Result<Option<String>, AppError> {
        if self.get_meta(secret.saved_meta_key())?.as_deref() == Some("0") {
            return Ok(None);
        }
        match self.vault.get(secret.account()) {
            Ok(value) => {
                let value = value.filter(|value| !value.is_empty());
                let saved = if value.is_some() { "1" } else { "0" };
                self.set_meta(secret.saved_meta_key(), saved)?;
                Ok(value)
            }
            Err(err) => {
                eprintln!("memose: keychain read of {} failed ({err})", secret.label());
                Ok(None)
            }
        }
    }

    /// Saves a secret to the keychain and removes any plaintext copy. Without a
    /// working keychain the value goes to `meta` instead. Empty clears it.
    pub fn set_secret(&self, secret: Secret, value: &str) -> Result<(), AppError> {
        let value = value.trim();
        if value.is_empty() {
            return self.clear_secret(secret);
        }
        let _gate = self.secret_gate();
        if self.store_in_vault(secret, value) {
            self.clear_meta(secret.meta_key())?;
        } else {
            eprintln!(
                "memose: no usable keychain, {} is kept in memose.db",
                secret.label()
            );
            self.set_meta(secret.meta_key(), value)?;
        }
        self.cache_secret(secret, Some(value.to_string()));
        Ok(())
    }

    pub fn clear_secret(&self, secret: Secret) -> Result<(), AppError> {
        let _gate = self.secret_gate();
        // Nothing saved in the keychain: nothing to delete, so no keychain access.
        if self.get_meta(secret.saved_meta_key())?.as_deref() != Some("0") {
            match self.vault.delete(secret.account()) {
                Ok(()) => self.set_meta(secret.saved_meta_key(), "0")?,
                Err(err) => eprintln!(
                    "memose: keychain delete of {} failed ({err})",
                    secret.label()
                ),
            }
        }
        self.clear_meta(secret.meta_key())?;
        self.cache_secret(secret, None);
        Ok(())
    }

    /// Runs at every start. Moves plaintext secrets into the keychain and
    /// deletes them from `memose.db`. Values stay where they are while no
    /// keychain works, so a later start retries.
    pub fn migrate_secrets(&self) -> Result<(), AppError> {
        self.drop_stale_keychain_token()?;
        let mut moved = false;
        for secret in Secret::ALL {
            let Some(raw) = self.get_meta(secret.meta_key())? else {
                continue;
            };
            let value = raw.trim();
            if value.is_empty() {
                self.clear_meta(secret.meta_key())?;
            } else if self.store_in_vault(secret, value) {
                self.clear_meta(secret.meta_key())?;
                self.cache_secret(secret, Some(value.to_string()));
                moved = true;
            } else {
                eprintln!(
                    "memose: no usable keychain, {} stays in memose.db",
                    secret.label()
                );
            }
        }
        if moved {
            // Deleted rows can linger in free pages from before `secure_delete`.
            self.with(|conn| Ok(conn.execute_batch("VACUUM")?))?;
        }
        Ok(())
    }

    /// Builds that set `keychain_imported` copied the keychain token into SQLite
    /// and kept reading SQLite only, but never deleted the keychain entry. If
    /// SQLite has no token now, the user signed out since, and the old entry
    /// must not come back. Done once; retried while the keychain fails.
    fn drop_stale_keychain_token(&self) -> Result<(), AppError> {
        if self.get_meta(SECRETS_IN_KEYCHAIN)?.as_deref() == Some("1") {
            return Ok(());
        }
        let imported = self.get_meta(KEYCHAIN_IMPORTED)?.as_deref() == Some("1");
        if imported && self.plaintext_secret(Secret::MemosToken)?.is_none() {
            if let Err(err) = self.vault.delete(Secret::MemosToken.account()) {
                eprintln!("memose: old keychain token was not removed ({err})");
                return Ok(());
            }
            self.set_meta(Secret::MemosToken.saved_meta_key(), "0")?;
            self.cache_secret(Secret::MemosToken, None);
        }
        self.set_meta(SECRETS_IN_KEYCHAIN, "1")
    }

    /// Writes to the keychain and reads it back, so a plaintext copy is only
    /// deleted once the keychain really holds the value.
    fn store_in_vault(&self, secret: Secret, value: &str) -> bool {
        let account = secret.account();
        match self
            .vault
            .set(account, value)
            .and_then(|()| self.vault.get(account))
        {
            Ok(Some(stored)) if stored == value => {
                self.set_meta(secret.saved_meta_key(), "1").is_ok()
            }
            Ok(_) => {
                eprintln!("memose: keychain did not keep {}", secret.label());
                false
            }
            Err(err) => {
                eprintln!(
                    "memose: keychain write of {} failed ({err})",
                    secret.label()
                );
                false
            }
        }
    }

    fn plaintext_secret(&self, secret: Secret) -> Result<Option<String>, AppError> {
        Ok(self
            .get_meta(secret.meta_key())?
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty()))
    }

    /// Whether the value is in `memose.db` because the keychain did not take it.
    /// Settings shows this. It does not ask the keychain.
    pub fn secret_in_plaintext(&self, secret: Secret) -> Result<bool, AppError> {
        Ok(self.plaintext_secret(secret)?.is_some())
    }

    /// Held while a secret is read, saved or cleared. Not reentrant.
    fn secret_gate(&self) -> MutexGuard<'_, ()> {
        self.secret_gate
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn cached_secret(&self, secret: Secret) -> Option<Option<String>> {
        self.secret_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(&secret)
            .cloned()
    }

    fn cache_secret(&self, secret: Secret, value: Option<String>) {
        self.secret_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(secret, value);
    }

    #[cfg(test)]
    pub fn forget_cached_secrets(&self) {
        self.secret_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::secrets::{Keychain, MemoryVault, Vault};

    fn setup() -> (Db, Arc<MemoryVault>) {
        let vault = Arc::new(MemoryVault::default());
        let db = Db::open_memory_with(vault.clone()).expect("memory db");
        (db, vault)
    }

    /// Opens a fresh handle, as a restart would: no cached secrets.
    fn restart(db: &Db) -> Db {
        db.forget_cached_secrets();
        db.clone()
    }

    #[test]
    fn saved_secrets_go_to_the_keychain_not_sqlite() {
        let (db, vault) = setup();
        db.set_access_token("  memos-secret  ").unwrap();
        db.set_secret(Secret::LlmApiKey, "sk-model").unwrap();

        assert_eq!(vault.peek("memos-token").as_deref(), Some("memos-secret"));
        assert_eq!(vault.peek("llm-api-key").as_deref(), Some("sk-model"));
        assert!(db.get_meta("access_token").unwrap().is_none());
        assert!(db.get_meta("llm_api_key").unwrap().is_none());

        let db = restart(&db);
        assert_eq!(db.access_token().unwrap().as_deref(), Some("memos-secret"));
        assert_eq!(
            db.secret(Secret::LlmApiKey).unwrap().as_deref(),
            Some("sk-model")
        );
    }

    #[test]
    fn clearing_removes_both_copies() {
        let (db, vault) = setup();
        db.set_access_token("memos-secret").unwrap();
        db.set_meta("access_token", "leftover").unwrap();
        db.clear_access_token().unwrap();
        db.set_secret(Secret::LlmApiKey, "sk-model").unwrap();
        db.set_secret(Secret::LlmApiKey, "   ").unwrap();

        assert!(vault.peek("memos-token").is_none());
        assert!(vault.peek("llm-api-key").is_none());
        assert!(db.get_meta("access_token").unwrap().is_none());
        let db = restart(&db);
        assert!(db.access_token().unwrap().is_none());
        assert!(db.secret(Secret::LlmApiKey).unwrap().is_none());
    }

    #[test]
    fn migration_moves_plaintext_into_the_keychain_once() {
        let (db, vault) = setup();
        db.set_meta("access_token", "old-token").unwrap();
        db.set_meta("llm_api_key", " sk-old ").unwrap();
        db.set_meta(KEYCHAIN_IMPORTED, "1").unwrap();

        db.migrate_secrets().unwrap();

        assert_eq!(vault.peek("memos-token").as_deref(), Some("old-token"));
        assert_eq!(vault.peek("llm-api-key").as_deref(), Some("sk-old"));
        assert!(db.get_meta("access_token").unwrap().is_none());
        assert!(db.get_meta("llm_api_key").unwrap().is_none());
        assert_eq!(
            db.get_meta(SECRETS_IN_KEYCHAIN).unwrap().as_deref(),
            Some("1")
        );

        // A second start changes nothing.
        let db = restart(&db);
        db.migrate_secrets().unwrap();
        assert_eq!(db.access_token().unwrap().as_deref(), Some("old-token"));
        assert_eq!(
            db.secret(Secret::LlmApiKey).unwrap().as_deref(),
            Some("sk-old")
        );
    }

    #[test]
    fn the_speech_server_key_moves_to_the_keychain() {
        let (db, vault) = setup();
        db.set_meta("speech_api_key", " sk-speech-old ").unwrap();
        db.migrate_secrets().unwrap();

        assert_eq!(
            vault.peek("speech-api-key").as_deref(),
            Some("sk-speech-old")
        );
        assert!(db.get_meta("speech_api_key").unwrap().is_none());

        // A key saved later goes straight to the keychain and is removed from both places.
        db.set_secret(Secret::SpeechApiKey, "sk-speech-new")
            .unwrap();
        assert!(db.get_meta("speech_api_key").unwrap().is_none());
        let db = restart(&db);
        assert_eq!(
            db.secret(Secret::SpeechApiKey).unwrap().as_deref(),
            Some("sk-speech-new")
        );
        db.clear_secret(Secret::SpeechApiKey).unwrap();
        assert!(vault.peek("speech-api-key").is_none());
        assert!(db.secret(Secret::SpeechApiKey).unwrap().is_none());
    }

    #[test]
    fn migration_leaves_no_plaintext_in_the_database_file() {
        let dir = std::env::temp_dir().join(format!("memose-secrets-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("memose.db");
        let vault = Arc::new(MemoryVault::default());
        {
            let db = Db::open_with(&path, vault.clone()).unwrap();
            db.set_meta("access_token", "plaintext-token-4f2a").unwrap();
            db.set_meta("llm_api_key", "plaintext-key-9c1d").unwrap();
            db.migrate_secrets().unwrap();
        }
        let bytes = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let contains = |needle: &[u8]| bytes.windows(needle.len()).any(|w| w == needle);
        assert!(!contains(b"plaintext-token-4f2a"));
        assert!(!contains(b"plaintext-key-9c1d"));
        assert_eq!(
            vault.peek("memos-token").as_deref(),
            Some("plaintext-token-4f2a")
        );
    }

    #[test]
    fn without_a_keychain_secrets_stay_in_sqlite_and_move_later() {
        let (db, vault) = setup();
        vault.set_available(false);

        db.set_access_token("token-a").unwrap();
        db.set_secret(Secret::LlmApiKey, "sk-a").unwrap();
        assert_eq!(
            db.get_meta("access_token").unwrap().as_deref(),
            Some("token-a")
        );
        assert_eq!(db.access_token().unwrap().as_deref(), Some("token-a"));

        // Restart, still no keychain: values are read from SQLite.
        let db = restart(&db);
        db.migrate_secrets().unwrap();
        assert_eq!(db.access_token().unwrap().as_deref(), Some("token-a"));
        assert_eq!(
            db.secret(Secret::LlmApiKey).unwrap().as_deref(),
            Some("sk-a")
        );

        // A Secret Service appears: the next start moves them.
        vault.set_available(true);
        let db = restart(&db);
        db.migrate_secrets().unwrap();
        assert!(db.get_meta("access_token").unwrap().is_none());
        assert!(db.get_meta("llm_api_key").unwrap().is_none());
        assert_eq!(vault.peek("memos-token").as_deref(), Some("token-a"));
        assert_eq!(db.access_token().unwrap().as_deref(), Some("token-a"));
    }

    #[test]
    fn a_secret_kept_in_sqlite_is_reported_until_the_keychain_takes_it() {
        let (db, vault) = setup();
        vault.set_available(false);
        assert!(!db.secret_in_plaintext(Secret::MemosToken).unwrap());
        db.set_access_token("token-a").unwrap();
        let reads = vault.reads();
        assert!(db.secret_in_plaintext(Secret::MemosToken).unwrap());
        assert!(!db.secret_in_plaintext(Secret::LlmApiKey).unwrap());
        assert_eq!(vault.reads(), reads);

        // Moved at a later start.
        vault.set_available(true);
        let db = restart(&db);
        db.migrate_secrets().unwrap();
        assert!(!db.secret_in_plaintext(Secret::MemosToken).unwrap());

        // Failed again, then saved again with a working keychain, then removed.
        vault.set_available(false);
        db.set_access_token("token-b").unwrap();
        assert!(db.secret_in_plaintext(Secret::MemosToken).unwrap());
        vault.set_available(true);
        db.set_access_token("token-c").unwrap();
        assert!(!db.secret_in_plaintext(Secret::MemosToken).unwrap());
        vault.set_available(false);
        db.set_access_token("token-d").unwrap();
        db.clear_access_token().unwrap();
        assert!(!db.secret_in_plaintext(Secret::MemosToken).unwrap());
    }

    #[test]
    fn unreachable_keychain_reads_as_empty() {
        let (db, vault) = setup();
        vault.set_available(false);
        assert!(db.access_token().unwrap().is_none());
        assert!(db.secret(Secret::LlmApiKey).unwrap().is_none());
        db.clear_access_token().unwrap();
    }

    #[test]
    fn nothing_saved_means_the_keychain_is_not_asked_again() {
        let (db, vault) = setup();
        assert!(db.access_token().unwrap().is_none());
        assert!(db.secret(Secret::LlmApiKey).unwrap().is_none());
        assert_eq!(vault.reads(), 2);

        // Later starts and settings views ask nothing.
        let db = restart(&db);
        assert!(db.access_token().unwrap().is_none());
        assert!(db.secret(Secret::LlmApiKey).unwrap().is_none());
        assert!(db.secret(Secret::SpeechApiKey).unwrap().is_none());
        assert_eq!(vault.reads(), 3);

        // Clearing a key that was never saved does not touch the keychain either.
        db.clear_secret(Secret::LlmApiKey).unwrap();
        assert_eq!(vault.reads(), 3);
    }

    #[test]
    fn a_saved_secret_is_read_from_the_keychain_once_per_start() {
        let (db, vault) = setup();
        db.set_access_token("memos-secret").unwrap();
        let reads = vault.reads();

        let db = restart(&db);
        assert_eq!(db.access_token().unwrap().as_deref(), Some("memos-secret"));
        assert_eq!(db.access_token().unwrap().as_deref(), Some("memos-secret"));
        assert_eq!(vault.reads(), reads + 1);

        db.clear_access_token().unwrap();
        let reads = vault.reads();
        let db = restart(&db);
        assert!(db.access_token().unwrap().is_none());
        assert_eq!(vault.reads(), reads);
    }

    /// The sync worker and the windows all want the token at start. On macOS every
    /// keychain read can ask for the password, so only the first may reach it.
    #[test]
    fn readers_at_the_same_time_share_one_keychain_read() {
        /// Answers slowly, like a keychain that waits for the user.
        #[derive(Default)]
        struct SlowVault(MemoryVault);

        impl Vault for SlowVault {
            fn get(&self, account: &str) -> Result<Option<String>, AppError> {
                std::thread::sleep(std::time::Duration::from_millis(100));
                self.0.get(account)
            }

            fn set(&self, account: &str, value: &str) -> Result<(), AppError> {
                self.0.set(account, value)
            }

            fn delete(&self, account: &str) -> Result<(), AppError> {
                self.0.delete(account)
            }
        }

        let vault = Arc::new(SlowVault::default());
        vault.set("memos-token", "memos-secret").unwrap();
        let db = Db::open_memory_with(vault.clone()).unwrap();
        let start = std::sync::Barrier::new(4);

        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    start.wait();
                    assert_eq!(db.access_token().unwrap().as_deref(), Some("memos-secret"));
                });
            }
        });

        assert_eq!(vault.0.reads(), 1);
    }

    #[test]
    fn a_failed_save_is_not_hidden_by_an_older_keychain_value() {
        let (db, vault) = setup();
        db.set_access_token("token-old").unwrap();
        vault.set_available(false);
        db.set_access_token("token-new").unwrap();
        vault.set_available(true);

        let db = restart(&db);
        assert_eq!(db.access_token().unwrap().as_deref(), Some("token-new"));
        db.migrate_secrets().unwrap();
        assert_eq!(vault.peek("memos-token").as_deref(), Some("token-new"));
        assert!(db.get_meta("access_token").unwrap().is_none());
    }

    #[test]
    fn signed_out_users_do_not_get_their_old_keychain_token_back() {
        let (db, vault) = setup();
        vault.set("memos-token", "token-from-2025").unwrap();
        // An earlier build imported it, then the user signed out.
        db.set_meta(KEYCHAIN_IMPORTED, "1").unwrap();

        db.migrate_secrets().unwrap();

        assert!(vault.peek("memos-token").is_none());
        assert!(db.access_token().unwrap().is_none());
        assert_eq!(
            db.get_meta(SECRETS_IN_KEYCHAIN).unwrap().as_deref(),
            Some("1")
        );
    }

    #[test]
    fn stale_token_cleanup_waits_for_a_working_keychain() {
        let (db, vault) = setup();
        vault.set("memos-token", "token-from-2025").unwrap();
        db.set_meta(KEYCHAIN_IMPORTED, "1").unwrap();

        vault.set_available(false);
        db.migrate_secrets().unwrap();
        assert!(db.get_meta(SECRETS_IN_KEYCHAIN).unwrap().is_none());

        vault.set_available(true);
        let db = restart(&db);
        db.migrate_secrets().unwrap();
        assert!(vault.peek("memos-token").is_none());
        assert!(db.access_token().unwrap().is_none());
    }

    #[test]
    fn a_token_from_builds_before_the_sqlite_import_is_kept() {
        let (db, vault) = setup();
        vault.set("memos-token", "token-from-keychain").unwrap();

        db.migrate_secrets().unwrap();

        assert_eq!(
            db.access_token().unwrap().as_deref(),
            Some("token-from-keychain")
        );
        // A later sign-out is not undone by the one-time cleanup.
        db.clear_access_token().unwrap();
        db.set_meta(KEYCHAIN_IMPORTED, "1").unwrap();
        let db = restart(&db);
        db.migrate_secrets().unwrap();
        assert!(db.access_token().unwrap().is_none());
    }

    /// Runs against the real OS keychain under a throwaway service name. On
    /// Linux without a Secret Service it checks the SQLite fallback instead.
    /// `cargo test -- --ignored os_keychain_roundtrip`
    #[test]
    #[ignore = "touches the OS keychain"]
    fn os_keychain_roundtrip() {
        let service = format!("app.memose.test-{}", uuid::Uuid::new_v4());
        let keychain = Arc::new(Keychain::new(&service));
        let available = keychain.set("probe", "1").is_ok();
        let _ = keychain.delete("probe");
        let db = Db::open_memory_with(keychain.clone()).unwrap();

        db.set_meta("llm_api_key", "sk-roundtrip").unwrap();
        db.migrate_secrets().unwrap();
        let db = restart(&db);
        assert_eq!(
            db.secret(Secret::LlmApiKey).unwrap().as_deref(),
            Some("sk-roundtrip")
        );
        assert_eq!(db.get_meta("llm_api_key").unwrap().is_none(), available);
        eprintln!("keychain available: {available}");

        db.clear_secret(Secret::LlmApiKey).unwrap();
        assert!(keychain.get("llm-api-key").unwrap_or(None).is_none());
    }
}
