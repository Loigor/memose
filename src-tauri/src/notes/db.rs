mod deleted;
mod remote;
mod secrets;
mod spaces;
mod stack;

pub use deleted::{DueDelete, PURGE_AFTER_MS, UNDO_MS};
pub use remote::{Pushed, RemoteLink};

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection, OptionalExtension};
use uuid::Uuid;

use crate::error::AppError;
use crate::secrets::{Keychain, Secret, Vault};

use super::model::{commit_state, is_offline_private, Note, DRAFT, ERROR, LOCAL, PENDING, SYNCED};

#[derive(Clone)]
pub struct Db {
    conn: Arc<Mutex<Connection>>,
    /// Holds the sync token and model key. See `secrets.rs`.
    vault: Arc<dyn Vault>,
    /// Secrets read this session, so the keychain is asked once per value.
    secret_cache: Arc<Mutex<HashMap<Secret, Option<String>>>>,
    /// Lets one caller at a time use the keychain. See `Db::secret`.
    secret_gate: Arc<Mutex<()>>,
}

impl Db {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, AppError> {
        Self::from_connection(Connection::open(path)?, Arc::new(Keychain::default()))
    }

    #[cfg(test)]
    pub fn open_memory() -> Result<Self, AppError> {
        Self::open_memory_with(Arc::new(crate::secrets::MemoryVault::default()))
    }

    #[cfg(test)]
    pub fn open_memory_with(vault: Arc<dyn Vault>) -> Result<Self, AppError> {
        Self::from_connection(Connection::open_in_memory()?, vault)
    }

    #[cfg(test)]
    pub fn open_with(path: impl AsRef<Path>, vault: Arc<dyn Vault>) -> Result<Self, AppError> {
        Self::from_connection(Connection::open(path)?, vault)
    }

    fn from_connection(conn: Connection, vault: Arc<dyn Vault>) -> Result<Self, AppError> {
        conn.execute_batch(
            "
            PRAGMA foreign_keys = ON;
            PRAGMA secure_delete = ON;
            PRAGMA busy_timeout = 2000;
            CREATE TABLE IF NOT EXISTS notes (
                id TEXT PRIMARY KEY,
                content TEXT NOT NULL,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL,
                sync_state TEXT NOT NULL,
                remote_name TEXT,
                last_error TEXT
            );
            CREATE TABLE IF NOT EXISTS meta (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS recordings (
                name TEXT PRIMARY KEY,
                heard TEXT NOT NULL DEFAULT '',
                text TEXT NOT NULL DEFAULT '',
                created_at INTEGER NOT NULL
            );
            ",
        )?;
        ensure_note_columns(&conn)?;
        create_media_uploads(&conn)?;
        deleted::create_table(&conn)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            vault,
            secret_cache: Arc::new(Mutex::new(HashMap::new())),
            secret_gate: Arc::new(Mutex::new(())),
        })
    }

    fn with<T>(&self, f: impl FnOnce(&Connection) -> Result<T, AppError>) -> Result<T, AppError> {
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        f(&conn)
    }

    pub fn upsert_draft(&self, content: &str) -> Result<Option<Note>, AppError> {
        let trimmed = content.trim();
        self.with(|conn| {
            if trimmed.is_empty() {
                conn.execute("DELETE FROM notes WHERE sync_state = ?1", params![DRAFT])?;
                return Ok(None);
            }
            let now = now_ms();
            if let Some(existing) = draft(conn)? {
                conn.execute(
                    "UPDATE notes SET content = ?1, updated_at = ?2 WHERE id = ?3",
                    params![trimmed, now, existing.id],
                )?;
                return note_by_id(conn, &existing.id);
            }
            let id = Uuid::new_v4().to_string();
            conn.execute(
                "INSERT INTO notes (id, content, created_at, updated_at, sync_state, remote_name, last_error)
                 VALUES (?1, ?2, ?3, ?3, ?4, NULL, NULL)",
                params![id, trimmed, now, DRAFT],
            )?;
            note_by_id(conn, &id)
        })
    }

    pub fn load_draft(&self) -> Result<Option<Note>, AppError> {
        self.with(draft)
    }

    pub fn finalize_content(&self, content: &str) -> Result<bool, AppError> {
        let trimmed = content.trim().to_string();
        self.with(|conn| {
            if trimmed.is_empty() {
                conn.execute("DELETE FROM notes WHERE sync_state = ?1", params![DRAFT])?;
                return Ok(false);
            }
            let (default_vis, default_space) = default_audience(conn)?;
            let now = now_ms();
            if let Some(existing) = draft(conn)? {
                let visibility = existing
                    .visibility
                    .as_deref()
                    .filter(|value| !value.trim().is_empty())
                    .map(canonical_visibility)
                    .unwrap_or_else(|| default_vis.clone());
                let space = if is_offline_private(&visibility) {
                    String::new()
                } else {
                    existing
                        .space
                        .clone()
                        .unwrap_or_else(|| default_space.clone())
                };
                let state = commit_state(has_base_url(conn)?, &visibility);
                let hue_space = if space.is_empty() {
                    default_space.as_str()
                } else {
                    space.as_str()
                };
                let hue = spaces::space_hue_value(conn, hue_space)?;
                conn.execute(
                    "UPDATE notes
                     SET content = ?1,
                         updated_at = ?2,
                         sync_state = ?3,
                         last_error = NULL,
                         visibility = ?5,
                         remote_space = ?6,
                         hue_light = COALESCE(hue_light, ?7),
                         hue_dark = COALESCE(hue_dark, ?8)
                     WHERE id = ?4",
                    params![trimmed, now, state, existing.id, visibility, space, hue, hue],
                )?;
            } else {
                let state = commit_state(has_base_url(conn)?, &default_vis);
                let id = Uuid::new_v4().to_string();
                let hue = spaces::space_hue_value(conn, &default_space)?;
                conn.execute(
                    "INSERT INTO notes (id, content, created_at, updated_at, sync_state, remote_name, last_error, visibility, remote_space, hue_light, hue_dark)
                     VALUES (?1, ?2, ?3, ?3, ?4, NULL, NULL, ?5, ?6, ?7, ?8)",
                    params![id, trimmed, now, state, default_vis, default_space, hue, hue],
                )?;
            }
            Ok(true)
        })
    }

    pub fn finalize_stored_draft(&self) -> Result<bool, AppError> {
        let content = self
            .with(draft)?
            .map(|note| note.content)
            .unwrap_or_default();
        self.finalize_content(&content)
    }

    pub fn save_edit(&self, id: &str, content: &str) -> Result<(bool, bool), AppError> {
        let trimmed = content.trim().to_string();
        if trimmed.is_empty() {
            return Ok((false, false));
        }
        self.with(|conn| {
            let linked = conn
                .query_row(
                    "SELECT sync_state, remote_name, content FROM notes WHERE id = ?1 AND sync_state != ?2",
                    params![id, DRAFT],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, Option<String>>(1)?,
                            row.get::<_, String>(2)?,
                        ))
                    },
                )
                .optional()?;
            let Some((state, remote_name, existing)) = linked else {
                return Ok((false, false));
            };
            let queued = state == PENDING || state == ERROR;
            if existing == trimmed {
                return Ok((false, queued));
            }
            let push_edit = state == SYNCED && remote_name.is_some();
            conn.execute(
                "UPDATE notes
                 SET base_content = COALESCE(base_content, content),
                     content = ?1,
                     updated_at = ?2,
                     sync_state = CASE WHEN ?3 THEN ?4 ELSE sync_state END
                 WHERE id = ?5",
                params![trimmed, now_ms(), push_edit, PENDING, id],
            )?;
            Ok((true, push_edit || queued))
        })
    }

    pub fn list_recent(&self, limit: u32) -> Result<Vec<Note>, AppError> {
        let limit = limit.clamp(1, 200);
        self.with(|conn| {
            let mut stmt = conn.prepare(LIST_RECENT)?;
            let rows = stmt.query_map(params![DRAFT, limit], map_note)?;
            rows.collect::<Result<Vec<_>, _>>().map_err(AppError::from)
        })
    }

    pub fn pending_and_errors(&self) -> Result<Vec<Note>, AppError> {
        self.with(|conn| {
            let mut stmt = conn.prepare(LIST_PENDING)?;
            let rows = stmt.query_map(params![PENDING, ERROR], map_note)?;
            rows.collect::<Result<Vec<_>, _>>().map_err(AppError::from)
        })
    }

    pub fn get(&self, id: &str) -> Result<Option<Note>, AppError> {
        self.with(|conn| note_by_id(conn, id))
    }

    /// Audience a memo has, or the default it gets when it is placed. Unknown ids get the default.
    pub fn audience_of(&self, id: &str) -> Result<String, AppError> {
        self.with(|conn| {
            let own = note_by_id(conn, id)?
                .and_then(|note| note.visibility)
                .filter(|visibility| !visibility.trim().is_empty());
            match own {
                Some(visibility) => Ok(canonical_visibility(&visibility)),
                None => Ok(default_audience(conn)?.0),
            }
        })
    }

    pub fn publish_note(&self, id: Option<&str>, content: &str) -> Result<Note, AppError> {
        let trimmed = content.trim();
        if trimmed.is_empty() {
            return self.publish_blank(id);
        }
        if let Some(id) = id {
            if let Some(existing) = self.get(id)? {
                if existing.sync_state == DRAFT {
                    self.finalize_content(trimmed)?;
                } else {
                    let _ = self.save_edit(id, trimmed)?;
                }
                return self
                    .get(id)?
                    .ok_or_else(|| AppError::Message("note disappeared".into()));
            }
        }
        let draft = self
            .upsert_draft(trimmed)?
            .ok_or_else(|| AppError::Message("empty note".into()))?;
        self.finalize_content(trimmed)?;
        self.get(&draft.id)?
            .ok_or_else(|| AppError::Message("note disappeared".into()))
    }

    fn publish_blank(&self, id: Option<&str>) -> Result<Note, AppError> {
        if let Some(id) = id {
            if let Some(existing) = self.get(id)? {
                if existing.sync_state == DRAFT {
                    self.with(|conn| {
                        let (default_vis, default_space) = default_audience(conn)?;
                        let hue_space = existing
                            .space
                            .as_deref()
                            .filter(|space| !space.trim().is_empty())
                            .unwrap_or(default_space.as_str());
                        let hue = spaces::space_hue_value(conn, hue_space)?;
                        conn.execute(
                            "UPDATE notes
                             SET content = '',
                                 updated_at = ?1,
                                 sync_state = ?2,
                                 last_error = NULL,
                                 visibility = COALESCE(NULLIF(visibility, ''), ?4),
                                 remote_space = COALESCE(remote_space, ?5),
                                 hue_light = COALESCE(hue_light, ?6),
                                 hue_dark = COALESCE(hue_dark, ?7)
                             WHERE id = ?3",
                            params![now_ms(), LOCAL, id, default_vis, default_space, hue, hue],
                        )?;
                        Ok(())
                    })?;
                }
                return self
                    .get(id)?
                    .ok_or_else(|| AppError::Message("note disappeared".into()));
            }
        }
        let id = Uuid::new_v4().to_string();
        self.with(|conn| {
            let (default_vis, default_space) = default_audience(conn)?;
            let hue = spaces::space_hue_value(conn, &default_space)?;
            let now = now_ms();
            conn.execute(
                "INSERT INTO notes (id, content, created_at, updated_at, sync_state, remote_name, last_error, visibility, remote_space, hue_light, hue_dark)
                 VALUES (?1, '', ?2, ?2, ?3, NULL, NULL, ?4, ?5, ?6, ?7)",
                params![id, now, LOCAL, default_vis, default_space, hue, hue],
            )?;
            note_by_id(conn, &id)?.ok_or_else(|| AppError::Message("note disappeared".into()))
        })
    }

    pub fn set_audience(&self, id: &str, visibility: &str, space: &str) -> Result<bool, AppError> {
        let visibility = canonical_visibility(visibility);
        let mut space = space.trim().to_string();
        if visibility == "SPACE" && space.is_empty() {
            return Err(AppError::Message(
                "space members visibility needs a space".into(),
            ));
        }
        if is_offline_private(&visibility) {
            space.clear();
        }
        self.with(|conn| {
            let linked: Option<(String, Option<String>)> = conn
                .query_row(
                    "SELECT sync_state, remote_name FROM notes WHERE id = ?1",
                    params![id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((state, remote_name)) = linked else {
                return Ok(false);
            };
            if is_offline_private(&visibility) {
                conn.execute(
                    "UPDATE notes
                     SET visibility = ?1,
                         remote_space = '',
                         sync_state = ?2,
                         remote_name = NULL,
                         base_content = NULL,
                         remote_content = NULL,
                         remote_updated_at = NULL,
                         last_error = NULL
                     WHERE id = ?3",
                    params![visibility, LOCAL, id],
                )?;
                return Ok(false);
            }
            let has_server = has_base_url(conn)?;
            let linked_remote =
                (state == SYNCED || state == PENDING || state == ERROR) && remote_name.is_some();
            let promote_local = state == LOCAL && has_server;
            let queue = (linked_remote && state == SYNCED) || promote_local;
            conn.execute(
                "UPDATE notes
                 SET visibility = ?1,
                     remote_space = ?2,
                     sync_state = CASE WHEN ?3 THEN ?4 ELSE sync_state END
                 WHERE id = ?5",
                params![visibility, space, queue, PENDING, id],
            )?;
            Ok(linked_remote || promote_local)
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn save_look(
        &self,
        id: &str,
        opacity: u8,
        hue_light: Option<u16>,
        hue_dark: Option<u16>,
        swatches: &[u16],
        theme: Option<&str>,
        coder: Option<bool>,
    ) -> Result<(), AppError> {
        let opacity = opacity.min(100);
        let hue_light = hue_light.filter(|hue| *hue <= crate::notes::MAX_HUE);
        let hue_dark = hue_dark.filter(|hue| *hue <= crate::notes::MAX_HUE);
        let stored = encode_swatches(swatches);
        let theme = match theme {
            Some("dark") => Some("dark"),
            Some("light") => Some("light"),
            _ => None,
        };
        let coder = coder.map(|on| i64::from(u8::from(on)));
        self.with(|conn| {
            conn.execute(
                "UPDATE notes
                 SET opacity = ?1, hue_light = ?2, hue_dark = ?3, swatches = ?4, theme = ?5, coder = ?6
                 WHERE id = ?7",
                params![opacity, hue_light, hue_dark, stored, theme, coder, id],
            )?;
            Ok(())
        })
    }

    pub fn save_editor_view(
        &self,
        id: &str,
        line_wrap: bool,
        folds: &[Vec<u32>],
        marks: &[Vec<u32>],
        code_lang: Option<&str>,
        font_step: i8,
    ) -> Result<(), AppError> {
        let stored = encode_editor_view(line_wrap, folds, marks, code_lang, font_step);
        self.with(|conn| {
            conn.execute(
                "UPDATE notes SET editor_view = ?1 WHERE id = ?2",
                params![stored, id],
            )?;
            Ok(())
        })
    }

    pub fn set_pinned_opacity(&self, opacity: u8) -> Result<(), AppError> {
        let opacity = opacity.min(100);
        self.with(|conn| {
            conn.execute(
                "UPDATE notes SET opacity = ?1 WHERE pinned = 1 AND sync_state != ?2",
                params![opacity, DRAFT],
            )?;
            Ok(())
        })
    }

    pub fn set_meta(&self, key: &str, value: &str) -> Result<(), AppError> {
        self.with(|conn| {
            conn.execute(
                "INSERT INTO meta (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![key, value],
            )?;
            Ok(())
        })
    }

    pub fn get_meta(&self, key: &str) -> Result<Option<String>, AppError> {
        self.with(|conn| get_meta(conn, key))
    }

    pub fn clear_meta(&self, key: &str) -> Result<(), AppError> {
        self.with(|conn| {
            conn.execute("DELETE FROM meta WHERE key = ?1", params![key])?;
            Ok(())
        })
    }

    pub fn hue_swatches(&self) -> Result<Vec<u16>, AppError> {
        Ok(parse_swatches(self.get_meta(HUE_SWATCHES)?))
    }

    pub fn set_hue_swatches(&self, swatches: &[u16]) -> Result<Vec<u16>, AppError> {
        let stored = encode_swatches(swatches);
        let hues = parse_swatches(stored.clone());
        if let Some(raw) = stored {
            self.set_meta(HUE_SWATCHES, &raw)?;
        } else {
            self.clear_meta(HUE_SWATCHES)?;
        }
        Ok(hues)
    }

    /// The server's copy of a local file for one memo. Each memo has its own.
    pub fn media_upload_for_local(
        &self,
        local_name: &str,
        remote_memo: &str,
    ) -> Result<Option<String>, AppError> {
        self.with(|conn| {
            conn.query_row(
                "SELECT remote_name FROM media_uploads WHERE local_name = ?1 AND remote_memo = ?2",
                params![local_name, remote_memo],
                |row| row.get(0),
            )
            .optional()
            .map_err(AppError::from)
        })
    }

    pub fn media_local_for_remote(
        &self,
        remote_name: &str,
    ) -> Result<Option<(String, String)>, AppError> {
        self.with(|conn| {
            conn.query_row(
                "SELECT local_name, filename FROM media_uploads WHERE remote_name = ?1 LIMIT 1",
                params![remote_name],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(AppError::from)
        })
    }

    /// Remembers a recording made in the app. `heard` is what the recognizer gave.
    pub fn save_recording(&self, name: &str, heard: &str) -> Result<(), AppError> {
        self.with(|conn| {
            conn.execute(
                "INSERT INTO recordings (name, heard, text, created_at) VALUES (?1, ?2, ?2, ?3)
                 ON CONFLICT(name) DO UPDATE SET heard = excluded.heard",
                params![name, heard, now_ms()],
            )?;
            Ok(())
        })
    }

    /// The text of a recording as it stands in the memo now.
    pub fn set_recording_text(&self, name: &str, text: &str) -> Result<bool, AppError> {
        self.with(|conn| {
            Ok(conn.execute(
                "UPDATE recordings SET text = ?2 WHERE name = ?1",
                params![name, text],
            )? > 0)
        })
    }

    /// Known recordings among `names`: name, what was heard, and the text in the memo.
    pub fn recordings(&self, names: &[String]) -> Result<Vec<(String, String, String)>, AppError> {
        self.with(|conn| {
            let mut stmt =
                conn.prepare("SELECT name, heard, text FROM recordings WHERE name = ?1")?;
            let mut found = Vec::new();
            for name in names {
                let mut rows = stmt.query(params![name])?;
                if let Some(row) = rows.next()? {
                    found.push((row.get(0)?, row.get(1)?, row.get(2)?));
                }
            }
            Ok(found)
        })
    }

    pub fn record_media_upload(
        &self,
        local_name: &str,
        remote_name: &str,
        remote_memo: &str,
        filename: &str,
    ) -> Result<(), AppError> {
        self.with(|conn| {
            // A file fetched again gets a new local name.
            conn.execute(
                "DELETE FROM media_uploads WHERE remote_name = ?1",
                params![remote_name],
            )?;
            conn.execute(
                "INSERT INTO media_uploads (local_name, remote_name, remote_memo, filename)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(local_name, remote_memo) DO UPDATE SET
                     remote_name = excluded.remote_name,
                     filename = excluded.filename",
                params![local_name, remote_name, remote_memo, filename],
            )?;
            Ok(())
        })
    }

    pub fn set_base_url(&self, url: &str) -> Result<(), AppError> {
        let trimmed = url.trim().trim_end_matches('/').to_string();
        if trimmed.is_empty() {
            self.clear_meta(BASE_URL)?;
            self.clear_meta(API_FLAVOR)?;
            self.clear_meta(SPACE_CATALOG)?;
            self.forget_server_limits()?;
            return Ok(());
        }
        if !trimmed.starts_with("http://") && !trimmed.starts_with("https://") {
            return Err(AppError::Message(
                "server URL must start with http:// or https://".into(),
            ));
        }
        let previous = self.get_meta(BASE_URL)?;
        self.set_meta(BASE_URL, &trimmed)?;
        if previous.as_deref() != Some(trimmed.as_str()) {
            self.clear_meta(API_FLAVOR)?;
            self.clear_meta(SPACE_CATALOG)?;
            self.forget_server_limits()?;
        }
        Ok(())
    }

    /// Limits belong to one server and one user, so a new URL or token reads them again.
    pub fn forget_server_limits(&self) -> Result<(), AppError> {
        self.clear_meta(MEMO_CONTENT_BYTES)?;
        self.clear_meta(UPLOAD_BYTES)?;
        self.clear_meta(LIMITS_CHECKED_AT)
    }

    pub fn access_token(&self) -> Result<Option<String>, AppError> {
        self.secret(Secret::MemosToken)
    }

    pub fn set_access_token(&self, token: &str) -> Result<(), AppError> {
        let trimmed = token.trim();
        if trimmed.is_empty() {
            return self.clear_access_token();
        }
        if self.access_token()?.as_deref() != Some(trimmed) {
            self.forget_server_limits()?;
        }
        self.set_secret(Secret::MemosToken, trimmed)
    }

    pub fn clear_access_token(&self) -> Result<(), AppError> {
        self.forget_server_limits()?;
        self.clear_secret(Secret::MemosToken)
    }
}

pub const BASE_URL: &str = "base_url";
pub const MEMO_VISIBILITY: &str = "memo_visibility";
pub const MEMO_SPACE: &str = "memo_space";
pub const SPACE_CATALOG: &str = "space_catalog";
pub const SNAP_MEMOS: &str = "snap_memos";
pub const CONFIRM_DELETE: &str = "confirm_delete";
pub const PIN_TAB_BAR_ENABLED: &str = "pin_tab_bar_enabled";
pub const PIN_TAB_SCREEN: &str = "pin_tab_screen";
pub const PIN_TAB_EDGE: &str = "pin_tab_edge";
pub const PIN_TAB_SPOT: &str = "pin_tab_spot";
pub const SHOW_IN_SWITCHER: &str = "show_in_switcher";
pub const PINNED_ALWAYS_ON_TOP: &str = "pinned_always_on_top";
pub const CODER_EDITOR: &str = "coder_editor";
pub const INDENT_WIDTH: &str = "indent_width";
pub const MEMO_FONT_SIZE: &str = "memo_font_size";
pub const CODE_FONT_SIZE: &str = "code_font_size";
pub const MARKDOWN_HIGHLIGHT: &str = "markdown_highlight";
pub const MARKDOWN_SCHEME: &str = "markdown_scheme";
pub const HUE_SWATCHES: &str = "hue_swatches";

pub fn canonical_visibility(value: &str) -> String {
    match value.trim().to_ascii_uppercase().as_str() {
        "OFFLINE_PRIVATE" => "OFFLINE_PRIVATE".into(),
        "PROTECTED" => "PROTECTED".into(),
        "PUBLIC" => "PUBLIC".into(),
        "SPACE" => "SPACE".into(),
        _ => "PRIVATE".into(),
    }
}

pub const API_FLAVOR: &str = "api_flavor";
/// Largest memo body the server accepts, in bytes. Zero is unlimited.
pub const MEMO_CONTENT_BYTES: &str = "memo_content_bytes";
/// Largest single upload the server accepts, in bytes. Zero is unlimited or unknown.
pub const UPLOAD_BYTES: &str = "upload_bytes";
pub const LIMITS_CHECKED_AT: &str = "limits_checked_at";
pub const THEME: &str = "theme";
/// Set by builds that copied the keychain token into SQLite. See `migrate_secrets`.
pub const KEYCHAIN_IMPORTED: &str = "keychain_imported";
/// Set once the leftover keychain token of those builds has been dealt with.
pub const SECRETS_IN_KEYCHAIN: &str = "secrets_in_keychain";

/// Milliseconds since the Unix epoch. The one clock helper of the app.
pub(crate) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

/// The server copies of local files. Up to 1.1.0 a file had one row, so a file used in two memos was
/// taken from one of them on the server.
fn create_media_uploads(conn: &Connection) -> Result<(), AppError> {
    let keys: i64 = conn.query_row(
        "SELECT COUNT(*) FROM pragma_table_info('media_uploads') WHERE pk > 0",
        [],
        |row| row.get(0),
    )?;
    if keys == 2 {
        return Ok(());
    }
    let tx = conn.unchecked_transaction()?;
    if keys == 1 {
        tx.execute_batch("ALTER TABLE media_uploads RENAME TO media_uploads_old;")?;
    }
    tx.execute_batch(
        "CREATE TABLE media_uploads (
            local_name TEXT NOT NULL,
            remote_name TEXT NOT NULL,
            remote_memo TEXT NOT NULL DEFAULT '',
            filename TEXT NOT NULL DEFAULT '',
            PRIMARY KEY (local_name, remote_memo)
        );",
    )?;
    if keys == 1 {
        tx.execute_batch(
            "INSERT INTO media_uploads (local_name, remote_name, remote_memo, filename)
                 SELECT local_name, remote_name, remote_memo, filename FROM media_uploads_old;
             DROP TABLE media_uploads_old;",
        )?;
    }
    tx.commit()?;
    Ok(())
}

fn has_base_url(conn: &Connection) -> Result<bool, AppError> {
    Ok(get_meta(conn, BASE_URL)?
        .map(|url| !url.is_empty())
        .unwrap_or(false))
}

fn default_audience(conn: &Connection) -> Result<(String, String), AppError> {
    let visibility =
        canonical_visibility(&get_meta(conn, MEMO_VISIBILITY)?.unwrap_or_else(|| "PRIVATE".into()));
    let space = get_meta(conn, MEMO_SPACE)?
        .unwrap_or_default()
        .trim()
        .to_string();
    if is_offline_private(&visibility) {
        Ok(("OFFLINE_PRIVATE".into(), String::new()))
    } else if visibility == "SPACE" && space.is_empty() {
        Ok(("PRIVATE".into(), String::new()))
    } else {
        Ok((visibility, space))
    }
}

fn get_meta(conn: &Connection, key: &str) -> Result<Option<String>, AppError> {
    let mut stmt = conn.prepare("SELECT value FROM meta WHERE key = ?1")?;
    let mut rows = stmt.query(params![key])?;
    if let Some(row) = rows.next()? {
        Ok(Some(row.get(0)?))
    } else {
        Ok(None)
    }
}

macro_rules! note_sql {
    ($tail:literal) => {
        concat!(
            "SELECT id, content, created_at, updated_at, sync_state, remote_name, last_error, pinned, win_x, win_y, win_w, win_h, opacity, hue_light, hue_dark, swatches, visibility, remote_space, collapsed, stack_host, theme, coder, editor_view ",
            $tail
        )
    };
}

const LIST_RECENT: &str = note_sql!(
    "FROM notes WHERE sync_state != ?1 ORDER BY updated_at DESC, created_at DESC LIMIT ?2"
);
const LIST_PENDING: &str =
    note_sql!("FROM notes WHERE sync_state IN (?1, ?2) ORDER BY created_at ASC");
const LIST_PINNED: &str =
    note_sql!("FROM notes WHERE pinned = 1 AND sync_state != ?1 ORDER BY updated_at DESC");
const LOAD_DRAFT: &str = note_sql!("FROM notes WHERE sync_state = ?1 LIMIT 1");
const LOAD_NOTE: &str = note_sql!("FROM notes WHERE id = ?1");

fn draft(conn: &Connection) -> Result<Option<Note>, AppError> {
    let mut stmt = conn.prepare(LOAD_DRAFT)?;
    let mut rows = stmt.query(params![DRAFT])?;
    if let Some(row) = rows.next()? {
        Ok(Some(map_note(row)?))
    } else {
        Ok(None)
    }
}

fn note_by_id(conn: &Connection, id: &str) -> Result<Option<Note>, AppError> {
    let mut stmt = conn.prepare(LOAD_NOTE)?;
    let mut rows = stmt.query(params![id])?;
    if let Some(row) = rows.next()? {
        Ok(Some(map_note(row)?))
    } else {
        Ok(None)
    }
}

fn ensure_note_columns(conn: &Connection) -> Result<(), AppError> {
    let mut stmt = conn.prepare("PRAGMA table_info(notes)")?;
    let names = stmt
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<Result<Vec<_>, _>>()?;
    for (name, ddl) in [
        (
            "pinned",
            "ALTER TABLE notes ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0",
        ),
        ("win_x", "ALTER TABLE notes ADD COLUMN win_x INTEGER"),
        ("win_y", "ALTER TABLE notes ADD COLUMN win_y INTEGER"),
        ("win_w", "ALTER TABLE notes ADD COLUMN win_w INTEGER"),
        ("win_h", "ALTER TABLE notes ADD COLUMN win_h INTEGER"),
        (
            "base_content",
            "ALTER TABLE notes ADD COLUMN base_content TEXT",
        ),
        (
            "remote_content",
            "ALTER TABLE notes ADD COLUMN remote_content TEXT",
        ),
        (
            "remote_updated_at",
            "ALTER TABLE notes ADD COLUMN remote_updated_at INTEGER",
        ),
        (
            "opacity",
            "ALTER TABLE notes ADD COLUMN opacity INTEGER NOT NULL DEFAULT 100",
        ),
        (
            "hue_light",
            "ALTER TABLE notes ADD COLUMN hue_light INTEGER",
        ),
        ("hue_dark", "ALTER TABLE notes ADD COLUMN hue_dark INTEGER"),
        ("swatches", "ALTER TABLE notes ADD COLUMN swatches TEXT"),
        ("theme", "ALTER TABLE notes ADD COLUMN theme TEXT"),
        ("coder", "ALTER TABLE notes ADD COLUMN coder INTEGER"),
        (
            "editor_view",
            "ALTER TABLE notes ADD COLUMN editor_view TEXT",
        ),
        ("visibility", "ALTER TABLE notes ADD COLUMN visibility TEXT"),
        (
            "remote_space",
            "ALTER TABLE notes ADD COLUMN remote_space TEXT",
        ),
        (
            "collapsed",
            "ALTER TABLE notes ADD COLUMN collapsed INTEGER NOT NULL DEFAULT 0",
        ),
        ("stack_host", "ALTER TABLE notes ADD COLUMN stack_host TEXT"),
    ] {
        if !names.iter().any(|existing| existing == name) {
            conn.execute(ddl, [])?;
        }
    }
    Ok(())
}

fn encode_swatches(swatches: &[u16]) -> Option<String> {
    let hues: Vec<u16> = swatches
        .iter()
        .copied()
        .filter(|hue| *hue <= crate::notes::MAX_HUE)
        .take(6)
        .collect();
    if hues.is_empty() {
        None
    } else {
        Some(
            hues.iter()
                .map(|hue| hue.to_string())
                .collect::<Vec<_>>()
                .join(","),
        )
    }
}

fn parse_swatches(raw: Option<String>) -> Vec<u16> {
    let Some(raw) = raw else {
        return Vec::new();
    };
    raw.split(',')
        .filter_map(|part| part.trim().parse::<u16>().ok())
        .filter(|hue| *hue <= crate::notes::MAX_HUE)
        .take(6)
        .collect()
}

fn hue_column(value: Option<i64>) -> Option<u16> {
    value
        .and_then(|hue| u16::try_from(hue).ok())
        .filter(|hue| *hue <= crate::notes::MAX_HUE)
}

fn map_note(row: &rusqlite::Row<'_>) -> rusqlite::Result<Note> {
    let pinned: i64 = row.get(7)?;
    let opacity: i64 = row.get(12)?;
    let editor_view = map_editor_view(row)?;
    Ok(Note {
        id: row.get(0)?,
        content: row.get(1)?,
        created_at: row.get(2)?,
        updated_at: row.get(3)?,
        sync_state: row.get(4)?,
        remote_name: row.get(5)?,
        last_error: row.get(6)?,
        pinned: pinned != 0,
        win_x: row.get(8)?,
        win_y: row.get(9)?,
        win_w: row.get(10)?,
        win_h: row.get(11)?,
        opacity: opacity.clamp(0, 100) as u8,
        hue_light: hue_column(row.get(13)?),
        hue_dark: hue_column(row.get(14)?),
        swatches: parse_swatches(row.get(15)?),
        visibility: row.get(16)?,
        space: row.get(17)?,
        collapsed: row.get::<_, i64>(18)? != 0,
        stack_host: row.get(19)?,
        theme: theme_column(row.get(20)?),
        coder: row.get::<_, Option<i64>>(21)?.map(|value| value != 0),
        line_wrap: editor_view.line_wrap,
        folds: editor_view.folds,
        marks: editor_view.marks,
        code_lang: editor_view.code_lang,
        font_step: editor_view.font_step,
    })
}

fn map_editor_view(row: &rusqlite::Row<'_>) -> rusqlite::Result<EditorView> {
    Ok(parse_editor_view(row.get(22)?))
}

#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct EditorView {
    #[serde(default)]
    line_wrap: bool,
    #[serde(default)]
    folds: Vec<Vec<u32>>,
    #[serde(default)]
    marks: Vec<Vec<u32>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    code_lang: Option<String>,
    #[serde(default, skip_serializing_if = "is_zero")]
    font_step: i8,
}

fn is_zero(value: &i8) -> bool {
    *value == 0
}

/// Per-memo text size offset in px, as the Cmd/Ctrl + "+" / "-" shortcuts set it. The editor
/// keeps it within what the default sizes can show; this only bounds what is stored.
fn font_step(value: i8) -> i8 {
    value.clamp(-40, 40)
}

fn parse_editor_view(raw: Option<String>) -> EditorView {
    let Some(raw) = raw.filter(|value| value.len() <= 32_000) else {
        return EditorView::default();
    };
    let Ok(view) = serde_json::from_str::<EditorView>(&raw) else {
        return EditorView::default();
    };
    EditorView {
        line_wrap: view.line_wrap,
        folds: bound_lines(view.folds),
        marks: bound_lines(view.marks),
        code_lang: code_lang(view.code_lang.as_deref()),
        font_step: font_step(view.font_step),
    }
}

/// A short language id such as `ts`, `c++` or `c#`; anything else means auto-detect.
fn code_lang(value: Option<&str>) -> Option<String> {
    let lang = value?.trim().to_ascii_lowercase();
    let valid = !lang.is_empty()
        && lang.len() <= 24
        && lang
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || "+#.-_".contains(ch));
    valid.then_some(lang)
}

fn bound_lines(rows: Vec<Vec<u32>>) -> Vec<Vec<u32>> {
    let mut out = Vec::new();
    let mut used = 0usize;
    for row in rows.into_iter().take(40) {
        let mut lines: Vec<u32> = row.into_iter().filter(|n| *n < 100_000).take(80).collect();
        lines.sort_unstable();
        lines.dedup();
        used += lines.len() * 6 + 2;
        if used > 16_000 {
            break;
        }
        out.push(lines);
    }
    out
}

fn encode_editor_view(
    line_wrap: bool,
    folds: &[Vec<u32>],
    marks: &[Vec<u32>],
    lang: Option<&str>,
    step: i8,
) -> String {
    serde_json::to_string(&EditorView {
        line_wrap,
        folds: bound_lines(folds.to_vec()),
        marks: bound_lines(marks.to_vec()),
        code_lang: code_lang(lang),
        font_step: font_step(step),
    })
    .unwrap_or_else(|_| "{}".into())
}

fn theme_column(value: Option<String>) -> Option<String> {
    match value.as_deref() {
        Some("dark") => Some("dark".into()),
        Some("light") => Some("light".into()),
        _ => None,
    }
}

#[cfg(test)]
mod recording_tests {
    use super::*;

    #[test]
    fn a_recording_keeps_what_was_heard_and_its_text() {
        let db = Db::open_memory().unwrap();
        db.save_recording("a.wav", "teh words").unwrap();
        assert!(db.set_recording_text("a.wav", "The words.").unwrap());
        assert!(!db.set_recording_text("missing.wav", "x").unwrap());
        let found = db
            .recordings(&["a.wav".into(), "missing.wav".into()])
            .unwrap();
        assert_eq!(
            found,
            vec![("a.wav".into(), "teh words".into(), "The words.".into())]
        );
        db.save_recording("a.wav", "again").unwrap();
        let again = db.recordings(&["a.wav".into()]).unwrap();
        assert_eq!(again[0].1, "again");
        assert_eq!(again[0].2, "The words.");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notes::model::{MemoSpace, CONFLICT, LOCAL, PENDING, SYNCED};

    fn db() -> Db {
        Db::open_memory().expect("memory db")
    }

    #[test]
    fn upsert_draft_then_load() {
        let db = db();
        let saved = db.upsert_draft("  hello  ").unwrap().unwrap();
        assert_eq!(saved.content, "hello");
        assert_eq!(saved.sync_state, DRAFT);
        let loaded = db.load_draft().unwrap().unwrap();
        assert_eq!(loaded.id, saved.id);
        let updated = db.upsert_draft("hello again").unwrap().unwrap();
        assert_eq!(updated.id, saved.id);
        assert_eq!(updated.content, "hello again");
    }

    #[test]
    fn empty_upsert_discards_draft() {
        let db = db();
        db.upsert_draft("keep").unwrap();
        assert!(db.upsert_draft("   ").unwrap().is_none());
        assert!(db.load_draft().unwrap().is_none());
    }

    #[test]
    fn finalize_empty_discards_draft() {
        let db = db();
        db.upsert_draft("temp").unwrap();
        assert!(!db.finalize_content("  ").unwrap());
        assert!(db.load_draft().unwrap().is_none());
        assert!(db.list_recent(10).unwrap().is_empty());
    }

    #[test]
    fn finalize_without_server_is_local() {
        let db = db();
        assert!(db.finalize_content("a local note").unwrap());
        let notes = db.list_recent(10).unwrap();
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].content, "a local note");
        assert_eq!(notes[0].sync_state, LOCAL);
        assert!(db.pending_and_errors().unwrap().is_empty());
    }

    #[test]
    fn finalize_with_server_is_pending_then_sync_updates() {
        let db = db();
        db.set_base_url("https://memos.example").unwrap();
        db.upsert_draft("ship it").unwrap();
        assert!(db.finalize_content("ship it").unwrap());
        let pending = db.pending_and_errors().unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].sync_state, PENDING);
        db.mark_synced(&pending[0].id, "memos/abc").unwrap();
        let notes = db.list_recent(10).unwrap();
        assert_eq!(notes[0].sync_state, SYNCED);
        assert_eq!(notes[0].remote_name.as_deref(), Some("memos/abc"));
        db.mark_error(&notes[0].id, "offline").unwrap();
        let errored = db.pending_and_errors().unwrap();
        assert_eq!(errored[0].sync_state, ERROR);
        assert_eq!(errored[0].last_error.as_deref(), Some("offline"));
    }

    #[test]
    fn save_edit_updates_a_synced_note_without_queueing_another() {
        let db = db();
        db.finalize_content("original title\nbody").unwrap();
        let note = db.list_recent(10).unwrap().remove(0);
        db.mark_synced(&note.id, "memos/abc").unwrap();
        assert_eq!(
            db.save_edit(&note.id, "original title\nbody").unwrap(),
            (false, false)
        );
        assert_eq!(db.list_recent(10).unwrap()[0].sync_state, SYNCED);
        assert_eq!(
            db.save_edit(&note.id, "renamed\nstill here").unwrap(),
            (true, true)
        );
        let notes = db.list_recent(10).unwrap();
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].id, note.id);
        assert_eq!(notes[0].content, "renamed\nstill here");
        assert_eq!(notes[0].sync_state, PENDING);
        assert_eq!(notes[0].remote_name.as_deref(), Some("memos/abc"));
        assert_eq!(db.save_edit(&note.id, "   ").unwrap(), (false, false));
        assert_eq!(
            db.list_recent(10).unwrap()[0].content,
            "renamed\nstill here"
        );

        db.set_base_url("https://memos.example").unwrap();
        db.finalize_content("queued").unwrap();
        let pending = db.pending_and_errors().unwrap().remove(0);
        assert_eq!(
            db.save_edit(&pending.id, "queued edit").unwrap(),
            (true, true)
        );
        assert_eq!(db.pending_and_errors().unwrap()[0].content, "queued edit");
        assert_eq!(db.pending_and_errors().unwrap()[0].sync_state, PENDING);
    }

    #[test]
    fn editing_a_synced_note_keeps_the_server_baseline() {
        let db = db();
        db.finalize_content("server copy").unwrap();
        let note = db.list_recent(10).unwrap().remove(0);
        db.mark_synced(&note.id, "memos/abc").unwrap();
        let link = db.remote_link("memos/abc").unwrap().unwrap();
        assert_eq!(link.base_content.as_deref(), Some("server copy"));
        db.save_edit(&note.id, "local edit").unwrap();
        let link = db.remote_link("memos/abc").unwrap().unwrap();
        assert_eq!(link.content, "local edit");
        assert_eq!(link.base_content.as_deref(), Some("server copy"));
    }

    #[test]
    fn access_token_is_stored_with_settings() {
        let db = db();
        assert!(db.access_token().unwrap().is_none());
        db.set_access_token("  secret  ").unwrap();
        assert_eq!(db.access_token().unwrap().as_deref(), Some("secret"));
        db.clear_access_token().unwrap();
        assert!(db.access_token().unwrap().is_none());
    }

    #[test]
    fn look_stays_on_the_note() {
        let db = db();
        let draft = db.upsert_draft("colored").unwrap().unwrap();
        assert_eq!(draft.opacity, 100);
        assert!(draft.hue_light.is_none());
        assert!(draft.swatches.is_empty());
        db.save_look(
            &draft.id,
            40,
            Some(200),
            Some(400),
            &[12, 200, 400],
            Some("dark"),
            Some(true),
        )
        .unwrap();
        db.finalize_content("colored").unwrap();
        db.save_edit(&draft.id, "colored more").unwrap();
        let note = db.get(&draft.id).unwrap().unwrap();
        assert_eq!(note.opacity, 40);
        assert_eq!(note.hue_light, Some(200));
        assert!(note.hue_dark.is_none());
        assert_eq!(note.swatches, vec![12, 200]);
        assert_eq!(note.theme.as_deref(), Some("dark"));
        assert_eq!(note.coder, Some(true));
    }

    #[test]
    fn editor_view_stays_on_the_note() {
        let db = db();
        let draft = db.upsert_draft("{\n  \"a\": 1\n}").unwrap().unwrap();
        assert!(!draft.line_wrap);
        assert!(draft.folds.is_empty());
        assert!(draft.marks.is_empty());
        assert_eq!(draft.code_lang, None);
        db.save_editor_view(
            &draft.id,
            true,
            &[vec![0]],
            &[vec![1, 1, 3]],
            Some(" TS "),
            3,
        )
        .unwrap();
        db.save_edit(&draft.id, "{\n  \"a\": 1\n}").unwrap();
        let note = db.get(&draft.id).unwrap().unwrap();
        assert!(note.line_wrap);
        assert_eq!(note.folds, vec![vec![0]]);
        assert_eq!(note.marks, vec![vec![1, 3]]);
        assert_eq!(note.code_lang.as_deref(), Some("ts"));
        assert_eq!(note.font_step, 3);
        assert_eq!(note.content, "{\n  \"a\": 1\n}");
        let broken = parse_editor_view(Some("nope".into()));
        assert!(!broken.line_wrap);
        assert!(broken.folds.is_empty());
        assert!(broken.marks.is_empty());
        assert_eq!(broken.code_lang, None);
        let old = parse_editor_view(Some(r#"{"lineWrap":true,"folds":[],"marks":[]}"#.into()));
        assert!(old.line_wrap);
        assert_eq!(old.code_lang, None);
        assert_eq!(old.font_step, 0);
        db.save_editor_view(&draft.id, false, &[], &[], Some("<script>"), 120)
            .unwrap();
        let cleaned = db.get(&draft.id).unwrap().unwrap();
        assert_eq!(cleaned.code_lang, None);
        assert_eq!(cleaned.font_step, 40);
    }

    #[test]
    fn hue_swatches_are_global() {
        let db = db();
        assert!(db.hue_swatches().unwrap().is_empty());
        assert_eq!(db.set_hue_swatches(&[48, 210, 400]).unwrap(), vec![48, 210]);
        assert_eq!(db.hue_swatches().unwrap(), vec![48, 210]);
        assert!(db.set_hue_swatches(&[]).unwrap().is_empty());
        assert!(db.hue_swatches().unwrap().is_empty());
    }

    #[test]
    fn an_empty_memo_can_be_published() {
        let db = db();
        let note = db.publish_note(None, "  ").unwrap();
        assert_eq!(note.content, "");
        assert_eq!(note.sync_state, LOCAL);
        db.set_pinned(&note.id, true).unwrap();
        assert!(db.get(&note.id).unwrap().unwrap().pinned);
    }

    #[test]
    fn pinned_opacity_sets_the_same_value_on_every_pin() {
        let db = db();
        let first = db.upsert_draft("one").unwrap().unwrap();
        db.finalize_content("one").unwrap();
        let second = db.upsert_draft("two").unwrap().unwrap();
        db.finalize_content("two").unwrap();
        let loose = db.upsert_draft("loose").unwrap().unwrap();
        db.finalize_content("loose").unwrap();
        db.set_pinned(&first.id, true).unwrap();
        db.set_pinned(&second.id, true).unwrap();
        db.save_look(&first.id, 80, Some(12), None, &[], None, None)
            .unwrap();
        db.set_pinned_opacity(25).unwrap();
        let first = db.get(&first.id).unwrap().unwrap();
        assert_eq!(first.opacity, 25);
        assert_eq!(first.hue_light, Some(12));
        assert_eq!(db.get(&second.id).unwrap().unwrap().opacity, 25);
        assert_eq!(db.get(&loose.id).unwrap().unwrap().opacity, 100);
    }

    #[test]
    fn pinned_note_keeps_its_frame() {
        let db = db();
        let draft = db.upsert_draft("keep me").unwrap().unwrap();
        db.finalize_content("keep me").unwrap();
        db.set_pinned(&draft.id, true).unwrap();
        db.save_frame(&draft.id, 12, 34, 400, 480).unwrap();
        let pinned = db.list_pinned().unwrap();
        assert_eq!(pinned.len(), 1);
        assert_eq!(pinned[0].id, draft.id);
        assert!(pinned[0].pinned);
        assert_eq!(pinned[0].win_x, Some(12));
        assert_eq!(pinned[0].win_y, Some(34));
        assert_eq!(pinned[0].win_w, Some(400));
        assert_eq!(pinned[0].win_h, Some(480));
        db.save_size(&draft.id, 520, 700).unwrap();
        let resized = db.get(&draft.id).unwrap().unwrap();
        assert_eq!(resized.win_x, Some(12));
        assert_eq!(resized.win_y, Some(34));
        assert_eq!(resized.win_w, Some(520));
        assert_eq!(resized.win_h, Some(700));
        db.set_pinned(&draft.id, false).unwrap();
        assert!(db.list_pinned().unwrap().is_empty());
    }

    #[test]
    fn list_recent_puts_the_latest_edit_first() {
        let db = db();
        db.finalize_content("older").unwrap();
        let older = db.list_recent(10).unwrap().remove(0);
        std::thread::sleep(std::time::Duration::from_millis(5));
        db.finalize_content("newer").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
        db.save_edit(&older.id, "older, edited last").unwrap();
        let notes = db.list_recent(10).unwrap();
        assert_eq!(notes[0].id, older.id);
        assert_eq!(notes[1].content, "newer");
    }

    #[test]
    fn a_failed_or_local_sync_keeps_the_list_order() {
        let db = db();
        db.finalize_content("older").unwrap();
        let older = db.list_recent(10).unwrap().remove(0);
        std::thread::sleep(std::time::Duration::from_millis(5));
        db.finalize_content("newer").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
        db.mark_error(&older.id, "server said no").unwrap();
        db.mark_local(&older.id).unwrap();
        db.mark_error(&older.id, "server said no").unwrap();
        let notes = db.list_recent(10).unwrap();
        assert_eq!(notes[0].content, "newer");
        assert_eq!(notes[1].id, older.id);
        assert_eq!(notes[1].updated_at, older.updated_at);
        assert_eq!(notes[1].last_error.as_deref(), Some("server said no"));
    }

    #[test]
    fn list_recent_skips_the_open_draft() {
        let db = db();
        db.finalize_content("saved").unwrap();
        db.upsert_draft("still typing").unwrap();
        let notes = db.list_recent(10).unwrap();
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].content, "saved");
    }

    #[test]
    fn changing_base_url_clears_detected_flavor() {
        let db = db();
        db.set_base_url("https://one.example").unwrap();
        db.set_meta(API_FLAVOR, "v1").unwrap();
        db.set_base_url("https://one.example").unwrap();
        assert_eq!(db.get_meta(API_FLAVOR).unwrap().as_deref(), Some("v1"));
        db.set_base_url("https://two.example/").unwrap();
        assert_eq!(
            db.get_meta(BASE_URL).unwrap().as_deref(),
            Some("https://two.example")
        );
        assert!(db.get_meta(API_FLAVOR).unwrap().is_none());
    }

    #[test]
    fn audience_change_on_a_synced_note_queues_it_and_delete_removes_it() {
        let db = db();
        let draft = db.upsert_draft("keep").unwrap().unwrap();
        db.finalize_content("keep").unwrap();
        db.mark_synced(&draft.id, "memos/abc").unwrap();
        assert!(db.set_audience(&draft.id, "PUBLIC", "").unwrap());
        let note = db.get(&draft.id).unwrap().unwrap();
        assert_eq!(note.visibility.as_deref(), Some("PUBLIC"));
        assert_eq!(note.space.as_deref(), Some(""));
        assert_eq!(note.sync_state, PENDING);
        assert!(db.set_audience(&draft.id, "SPACE", "").is_err());
        db.delete_note(&draft.id).unwrap();
        assert!(db.get(&draft.id).unwrap().is_none());
    }

    #[test]
    fn offline_private_stays_local_even_with_server() {
        let db = db();
        db.set_base_url("https://memos.example").unwrap();
        db.set_meta(MEMO_VISIBILITY, "OFFLINE_PRIVATE").unwrap();
        db.set_meta(MEMO_SPACE, "spaces/team").unwrap();
        assert!(db.finalize_content("offline only").unwrap());
        let note = db.list_recent(10).unwrap().remove(0);
        assert_eq!(note.sync_state, LOCAL);
        assert_eq!(note.visibility.as_deref(), Some("OFFLINE_PRIVATE"));
        assert_eq!(note.space.as_deref(), Some(""));
        assert!(db.pending_and_errors().unwrap().is_empty());
        assert!(!db
            .set_audience(&note.id, "OFFLINE_PRIVATE", "spaces/team")
            .unwrap());
        let kept = db.get(&note.id).unwrap().unwrap();
        assert_eq!(kept.sync_state, LOCAL);
        assert_eq!(kept.space.as_deref(), Some(""));
        assert!(db.set_audience(&note.id, "PRIVATE", "").unwrap());
        assert_eq!(db.get(&note.id).unwrap().unwrap().sync_state, PENDING);
    }

    #[test]
    fn synced_note_going_offline_stops_syncing() {
        let db = db();
        db.set_base_url("https://memos.example").unwrap();
        let draft = db.upsert_draft("was synced").unwrap().unwrap();
        db.finalize_content("was synced").unwrap();
        db.mark_synced(&draft.id, "memos/abc").unwrap();
        assert!(!db
            .set_audience(&draft.id, "OFFLINE_PRIVATE", "spaces/team")
            .unwrap());
        let note = db.get(&draft.id).unwrap().unwrap();
        assert_eq!(note.sync_state, LOCAL);
        assert_eq!(note.visibility.as_deref(), Some("OFFLINE_PRIVATE"));
        assert_eq!(note.space.as_deref(), Some(""));
        assert!(note.remote_name.is_none());
        assert!(db.pending_and_errors().unwrap().is_empty());
    }

    #[test]
    fn a_guest_note_points_at_its_host_until_the_host_is_deleted() {
        let db = db();
        let host = db.upsert_draft("host").unwrap().unwrap();
        db.finalize_content("host").unwrap();
        let guest = db.upsert_draft("guest").unwrap().unwrap();
        db.finalize_content("guest").unwrap();
        db.set_stack_host(&guest.id, Some(&host.id)).unwrap();
        db.set_collapsed(&guest.id, true).unwrap();
        let stored = db.guest_of(&host.id).unwrap().unwrap();
        assert_eq!(stored.id, guest.id);
        assert!(stored.collapsed);
        assert!(db.set_stack_host(&host.id, Some(&host.id)).is_err());
        db.delete_note(&host.id).unwrap();
        assert!(db.get(&guest.id).unwrap().unwrap().stack_host.is_none());
    }

    #[test]
    fn a_middle_memo_keeps_the_tail_and_delete_joins_the_tail_up() {
        let db = db();
        let host = db.upsert_draft("one").unwrap().unwrap();
        db.finalize_content("one").unwrap();
        let middle = db.upsert_draft("two").unwrap().unwrap();
        db.finalize_content("two").unwrap();
        let tail = db.upsert_draft("three").unwrap().unwrap();
        db.finalize_content("three").unwrap();
        db.set_stack_host(&middle.id, Some(&host.id)).unwrap();
        db.set_stack_host(&tail.id, Some(&middle.id)).unwrap();
        db.set_stack_host(&middle.id, None).unwrap();
        assert!(db.get(&middle.id).unwrap().unwrap().stack_host.is_none());
        assert_eq!(
            db.get(&tail.id).unwrap().unwrap().stack_host.as_deref(),
            Some(middle.id.as_str())
        );
        assert_eq!(db.chain_after(&middle.id).unwrap().len(), 1);
        db.set_stack_host(&middle.id, Some(&host.id)).unwrap();
        db.delete_note(&middle.id).unwrap();
        assert_eq!(
            db.get(&tail.id).unwrap().unwrap().stack_host.as_deref(),
            Some(host.id.as_str())
        );
    }

    #[test]
    fn conflict_resolution_and_media_upload_records_roundtrip() {
        let db = db();
        db.set_base_url("https://memos.example.com").unwrap();
        db.set_access_token("token").unwrap();
        let draft = db.upsert_draft("original").unwrap().unwrap();
        db.finalize_content("original").unwrap();
        db.mark_synced(&draft.id, "memos/1").unwrap();

        // Simulate local edit + conflicting remote update
        db.save_edit(&draft.id, "local edit").unwrap();
        assert_eq!(db.conflict_content(&draft.id).unwrap(), None);
        db.store_conflict(&draft.id, "remote edit", 2_000).unwrap();
        let conflicted = db.get(&draft.id).unwrap().unwrap();
        assert_eq!(conflicted.sync_state, CONFLICT);
        assert_eq!(conflicted.content, "local edit");
        assert_eq!(
            db.conflict_content(&draft.id).unwrap().as_deref(),
            Some("remote edit")
        );

        db.resolve_remote(&draft.id).unwrap();
        assert_eq!(db.conflict_content(&draft.id).unwrap(), None);
        let resolved = db.get(&draft.id).unwrap().unwrap();
        assert_eq!(resolved.sync_state, SYNCED);
        assert_eq!(resolved.content, "remote edit");

        db.record_media_upload("12345678-a.png", "attachments/99", "memos/1", "a.png")
            .unwrap();
        assert_eq!(
            db.media_upload_for_local("12345678-a.png", "memos/1")
                .unwrap()
                .as_deref(),
            Some("attachments/99")
        );
        assert_eq!(
            db.media_upload_for_local("12345678-a.png", "memos/2")
                .unwrap(),
            None
        );
        assert_eq!(
            db.media_local_for_remote("attachments/99").unwrap(),
            Some(("12345678-a.png".into(), "a.png".into()))
        );
    }

    #[test]
    fn file_rows_of_an_older_version_are_kept() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE media_uploads (
                local_name TEXT PRIMARY KEY,
                remote_name TEXT NOT NULL,
                remote_memo TEXT NOT NULL DEFAULT '',
                filename TEXT NOT NULL DEFAULT ''
            );
            INSERT INTO media_uploads VALUES ('a.png', 'attachments/1', 'memos/1', 'a.png');",
        )
        .unwrap();
        create_media_uploads(&conn).unwrap();
        create_media_uploads(&conn).unwrap();
        conn.execute_batch(
            "INSERT INTO media_uploads VALUES ('a.png', 'attachments/2', 'memos/2', 'a.png');",
        )
        .unwrap();
        let rows: i64 = conn
            .query_row("SELECT COUNT(*) FROM media_uploads", [], |row| row.get(0))
            .unwrap();
        assert_eq!(rows, 2);
    }

    #[test]
    fn default_memo_visibility_applies_to_new_memos_without_changing_existing_memos() {
        let db = db();
        let first_draft = db.upsert_draft("first memo").unwrap().unwrap();
        assert!(first_draft.visibility.is_none());
        db.finalize_content("first memo").unwrap();
        let first = db.get(&first_draft.id).unwrap().unwrap();
        assert_eq!(first.visibility.as_deref(), Some("PRIVATE"));

        db.set_meta(MEMO_VISIBILITY, "PUBLIC").unwrap();

        let first_again = db.get(&first.id).unwrap().unwrap();
        assert_eq!(first_again.visibility.as_deref(), Some("PRIVATE"));

        let second_draft = db.upsert_draft("second memo").unwrap().unwrap();
        db.finalize_content("second memo").unwrap();
        let second = db.get(&second_draft.id).unwrap().unwrap();
        assert_eq!(second.visibility.as_deref(), Some("PUBLIC"));
    }

    #[test]
    fn space_catalog_keeps_missing_spaces_and_stamps_their_default_hue() {
        let db = db();
        db.store_space_catalog(&[MemoSpace {
            name: "spaces/team".into(),
            title: "Team".into(),
        }])
        .unwrap();
        db.set_space_hue("spaces/team", Some(40)).unwrap();
        db.set_meta(MEMO_VISIBILITY, "SPACE").unwrap();
        db.set_meta(MEMO_SPACE, "spaces/team").unwrap();
        db.finalize_content("team note").unwrap();
        let note = db.list_recent(10).unwrap().remove(0);
        assert_eq!(note.space.as_deref(), Some("spaces/team"));
        assert_eq!(note.hue_light, Some(40));
        assert_eq!(note.hue_dark, Some(40));
        assert!(db.forget_space("spaces/team").is_err());

        db.set_audience(&note.id, "SPACE", "spaces/gone").unwrap();
        db.store_space_catalog(&[]).unwrap();
        let spaces = db.list_known_spaces().unwrap();
        let team = spaces
            .iter()
            .find(|space| space.name == "spaces/team")
            .unwrap();
        let gone = spaces
            .iter()
            .find(|space| space.name == "spaces/gone")
            .unwrap();
        assert!(!team.synced);
        assert_eq!(team.hue, Some(40));
        assert!(!gone.synced);

        assert!(db.forget_space("spaces/gone").unwrap());
        let forgotten = db.get(&note.id).unwrap().unwrap();
        assert_eq!(forgotten.space.as_deref(), Some(""));
        assert_eq!(forgotten.visibility.as_deref(), Some("PRIVATE"));
        assert!(db
            .list_known_spaces()
            .unwrap()
            .iter()
            .all(|space| space.name != "spaces/gone"));
    }

    #[test]
    fn a_new_memo_uses_the_chosen_space_default_hue() {
        let db = db();
        db.store_space_catalog(&[
            MemoSpace {
                name: "spaces/team".into(),
                title: "Team".into(),
            },
            MemoSpace {
                name: "spaces/lab".into(),
                title: "Lab".into(),
            },
        ])
        .unwrap();
        db.set_space_hue("spaces/team", Some(40)).unwrap();
        db.set_space_hue("spaces/lab", Some(200)).unwrap();
        db.set_meta(MEMO_SPACE, "spaces/team").unwrap();
        let draft = db.upsert_draft("lab note").unwrap().unwrap();
        db.set_audience(&draft.id, "PRIVATE", "spaces/lab").unwrap();
        db.finalize_content("lab note").unwrap();
        let note = db.get(&draft.id).unwrap().unwrap();
        assert_eq!(note.space.as_deref(), Some("spaces/lab"));
        assert_eq!(note.hue_light, Some(200));
        assert_eq!(note.hue_dark, Some(200));
    }

    #[test]
    #[ignore]
    fn scale_stress_ten_thousand_memos_and_stack_chains() {
        let db = db();
        db.with(|conn| {
            let tx = conn.unchecked_transaction()?;
            let now = now_ms();
            for i in 0..10_000 {
                let id = Uuid::new_v4().to_string();
                let state = if i < 50 {
                    PENDING
                } else if i < 60 {
                    ERROR
                } else {
                    LOCAL
                };
                tx.execute(
                    "INSERT INTO notes (id, content, created_at, updated_at, sync_state, remote_name, last_error)
                     VALUES (?1, ?2, ?3, ?4, ?5, NULL, NULL)",
                    params![id, format!("memo {i}"), now, now + i as i64, state],
                )?;
            }
            tx.commit()?;
            Ok(())
        })
        .unwrap();

        let started = std::time::Instant::now();
        let recent = db.list_recent(200).unwrap();
        let recent_ms = started.elapsed();
        assert_eq!(recent.len(), 200);
        assert!(
            recent_ms < std::time::Duration::from_millis(100),
            "list_recent(200) over 10k rows took {recent_ms:?}"
        );

        let started = std::time::Instant::now();
        let pending = db.pending_and_errors().unwrap();
        let pending_ms = started.elapsed();
        assert_eq!(pending.len(), 60);
        assert!(
            pending_ms < std::time::Duration::from_millis(200),
            "pending_and_errors over 10k rows took {pending_ms:?}"
        );

        let mut ids = Vec::new();
        for i in 0..10 {
            let note = db.upsert_draft(&format!("stack {i}")).unwrap().unwrap();
            db.finalize_content(&format!("stack {i}")).unwrap();
            ids.push(note.id);
        }
        for i in 1..ids.len() {
            db.set_stack_host(&ids[i], Some(&ids[i - 1])).unwrap();
        }
        assert_eq!(db.chain_after(&ids[0]).unwrap().len(), 8);
        assert!(db.set_stack_host(&ids[0], Some(&ids[0])).is_err());
        assert!(db.set_stack_host(&ids[0], Some(&ids[1])).is_err());
    }
}
