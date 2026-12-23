use rusqlite::{params, OptionalExtension};
use uuid::Uuid;

use crate::error::AppError;
use crate::notes::model::{
    CONFLICT, DRAFT, ERROR, LOCAL, OFFLINE_PRIVATE, PENDING, REMOTE, SYNCED,
};

use super::{canonical_visibility, now_ms, Db};

pub struct RemoteLink {
    pub id: String,
    pub content: String,
    pub sync_state: String,
    pub base_content: Option<String>,
    pub remote_updated_at: Option<i64>,
    pub visibility: Option<String>,
}

/// What a push sent, and what the memo looked like when it was read for the push.
pub struct Pushed {
    pub remote_name: String,
    /// The memo's text then, with its local media.
    pub content: String,
    pub visibility_before: Option<String>,
    pub space_before: Option<String>,
    pub visibility: String,
    pub space: String,
    /// The server's time of the memo after the push.
    pub updated_at: i64,
}

impl Db {
    pub fn remember_remote_name(&self, id: &str, remote_name: &str) -> Result<(), AppError> {
        self.with(|conn| {
            conn.execute(
                "UPDATE notes SET remote_name = ?1 WHERE id = ?2 AND sync_state IN (?3, ?4)",
                params![remote_name, id, PENDING, ERROR],
            )?;
            // Deleted while its first push was running: the new server copy must go too.
            conn.execute(
                "UPDATE deleted_notes SET remote_name = ?1 WHERE id = ?2 AND remote_name IS NULL",
                params![remote_name, id],
            )?;
            Ok(())
        })
    }

    /// Records a push. True when the memo is in sync now. False when its text or audience changed
    /// meanwhile, so it needs another push. None when it was deleted or made offline-only.
    pub fn complete_push(&self, id: &str, pushed: &Pushed) -> Result<Option<bool>, AppError> {
        self.with(|conn| {
            let changed = conn.execute(
                "UPDATE notes
                 SET sync_state = CASE
                         WHEN content = ?1 AND IFNULL(visibility, '') = ?2 AND IFNULL(remote_space, '') = ?3
                         THEN ?4 ELSE ?5 END,
                     visibility = CASE
                         WHEN IFNULL(visibility, '') = ?2 AND IFNULL(remote_space, '') = ?3
                         THEN ?6 ELSE visibility END,
                     remote_space = CASE
                         WHEN IFNULL(visibility, '') = ?2 AND IFNULL(remote_space, '') = ?3
                         THEN ?7 ELSE remote_space END,
                     remote_name = ?8,
                     last_error = NULL,
                     base_content = ?1,
                     remote_content = NULL,
                     remote_updated_at = ?9
                 WHERE id = ?10 AND IFNULL(visibility, '') != ?11",
                params![
                    pushed.content,
                    pushed.visibility_before.as_deref().unwrap_or(""),
                    pushed.space_before.as_deref().unwrap_or(""),
                    SYNCED,
                    PENDING,
                    canonical_visibility(&pushed.visibility),
                    pushed.space.trim(),
                    pushed.remote_name,
                    pushed.updated_at,
                    id,
                    OFFLINE_PRIVATE,
                ],
            )?;
            if changed == 0 {
                return Ok(None);
            }
            let state: String = conn.query_row(
                "SELECT sync_state FROM notes WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )?;
            Ok(Some(state == SYNCED))
        })
    }

    #[cfg(test)]
    pub fn mark_synced(&self, id: &str, remote_name: &str) -> Result<(), AppError> {
        self.with(|conn| {
            let now = now_ms();
            conn.execute(
                "UPDATE notes
                 SET sync_state = ?1,
                     remote_name = ?2,
                     last_error = NULL,
                     updated_at = ?3,
                     base_content = content,
                     remote_content = NULL,
                     remote_updated_at = ?3
                 WHERE id = ?4",
                params![SYNCED, remote_name, now, id],
            )?;
            Ok(())
        })
    }

    /// A sync state change is not an edit, so `updated_at` stays and the memo keeps its place in the list.
    pub fn mark_local(&self, id: &str) -> Result<(), AppError> {
        self.with(|conn| {
            conn.execute(
                "UPDATE notes SET sync_state = ?1, last_error = NULL WHERE id = ?2",
                params![LOCAL, id],
            )?;
            Ok(())
        })
    }

    pub fn mark_error(&self, id: &str, message: &str) -> Result<(), AppError> {
        let message: String = message.chars().take(500).collect();
        self.with(|conn| {
            conn.execute(
                "UPDATE notes SET sync_state = ?1, last_error = ?2
                 WHERE id = ?3 AND IFNULL(visibility, '') != ?4",
                params![ERROR, message, id, OFFLINE_PRIVATE],
            )?;
            Ok(())
        })
    }

    /// Shows why something was refused. The memo's sync state stays.
    pub fn set_last_error(&self, id: &str, message: &str) -> Result<(), AppError> {
        self.with(|conn| {
            conn.execute(
                "UPDATE notes SET last_error = ?1 WHERE id = ?2",
                params![message, id],
            )?;
            Ok(())
        })
    }

    /// Links a memo to the server copy that an earlier push made, when the answer to it was lost.
    /// The list may have shown that copy as a memo of its own, not opened yet; that row goes away.
    /// False when another memo has the copy.
    pub fn adopt_remote(
        &self,
        id: &str,
        remote_name: &str,
        updated_at: i64,
    ) -> Result<bool, AppError> {
        self.with(|conn| {
            let tx = conn.unchecked_transaction()?;
            tx.execute(
                "DELETE FROM notes
                 WHERE remote_name = ?1 AND sync_state = ?2 AND pinned = 0 AND stack_host IS NULL",
                params![remote_name, REMOTE],
            )?;
            let changed = tx.execute(
                "UPDATE notes
                 SET remote_name = ?1, remote_updated_at = ?2, base_content = content
                 WHERE id = ?3 AND remote_name IS NULL
                   AND NOT EXISTS (SELECT 1 FROM notes WHERE remote_name = ?1)
                   AND NOT EXISTS (SELECT 1 FROM deleted_notes WHERE remote_name = ?1)",
                params![remote_name, updated_at, id],
            )?;
            if changed == 0 {
                return Ok(false);
            }
            tx.commit()?;
            Ok(true)
        })
    }

    /// Lets a memo whose files did not all arrive be pushed again, when the user asks for it.
    pub fn queue_retry(&self, id: &str) -> Result<(), AppError> {
        self.with(|conn| {
            conn.execute(
                "UPDATE notes SET sync_state = ?1
                 WHERE id = ?2 AND sync_state = ?3 AND last_error IS NOT NULL AND remote_name IS NOT NULL",
                params![PENDING, id, SYNCED],
            )?;
            Ok(())
        })
    }

    pub fn remote_link(&self, remote_name: &str) -> Result<Option<RemoteLink>, AppError> {
        self.with(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id, content, sync_state, base_content, remote_updated_at, visibility
                 FROM notes WHERE remote_name = ?1 AND sync_state != ?2
                 LIMIT 1",
            )?;
            let mut rows = stmt.query(params![remote_name, DRAFT])?;
            let Some(row) = rows.next()? else {
                return Ok(None);
            };
            Ok(Some(RemoteLink {
                id: row.get(0)?,
                content: row.get(1)?,
                sync_state: row.get(2)?,
                base_content: row.get(3)?,
                remote_updated_at: row.get(4)?,
                visibility: row.get(5)?,
            }))
        })
    }

    /// Lists a server memo not seen before. A memo deleted here a moment ago is still on the server
    /// and is not listed again.
    pub fn insert_remote_stub(
        &self,
        remote_name: &str,
        preview: &str,
        created_at: i64,
        updated_at: i64,
        visibility: &str,
        space: &str,
    ) -> Result<(), AppError> {
        let id = Uuid::new_v4().to_string();
        self.with(|conn| {
            conn.execute(
                "INSERT INTO notes (
                    id, content, created_at, updated_at, sync_state, remote_name, last_error, remote_updated_at, visibility, remote_space
                 ) SELECT ?1, ?2, ?3, ?4, ?5, ?6, NULL, ?4, ?7, ?8
                 WHERE NOT EXISTS (SELECT 1 FROM deleted_notes WHERE remote_name = ?6)
                   AND NOT EXISTS (SELECT 1 FROM notes WHERE remote_name = ?6 AND sync_state != ?9)",
                params![
                    id,
                    preview,
                    created_at,
                    updated_at,
                    REMOTE,
                    remote_name,
                    canonical_visibility(visibility),
                    space,
                    DRAFT
                ],
            )?;
            Ok(())
        })
    }

    pub fn touch_remote_stub(
        &self,
        id: &str,
        preview: &str,
        updated_at: i64,
        visibility: &str,
        space: &str,
    ) -> Result<(), AppError> {
        self.with(|conn| {
            conn.execute(
                "UPDATE notes
                 SET content = ?1, updated_at = ?2, remote_updated_at = ?2, visibility = ?3, remote_space = ?4
                 WHERE id = ?5 AND sync_state = ?6",
                params![
                    preview,
                    updated_at,
                    canonical_visibility(visibility),
                    space,
                    id,
                    REMOTE
                ],
            )?;
            Ok(())
        })
    }

    /// Takes over the server's text, if the memo still has the text `expected` and its server copy.
    /// An audience change that waits for a push stays and still waits. False when nothing was changed.
    pub fn apply_server_body(
        &self,
        id: &str,
        expected: &str,
        content: &str,
        updated_at: i64,
        visibility: &str,
        space: &str,
    ) -> Result<bool, AppError> {
        self.with(|conn| {
            let changed = conn.execute(
                "UPDATE notes
                 SET content = ?1,
                     base_content = ?1,
                     remote_content = NULL,
                     remote_updated_at = ?2,
                     sync_state = CASE WHEN sync_state IN (?7, ?8) THEN sync_state ELSE ?3 END,
                     last_error = NULL,
                     updated_at = ?2,
                     visibility = CASE WHEN sync_state IN (?7, ?8) THEN visibility ELSE ?5 END,
                     remote_space = CASE WHEN sync_state IN (?7, ?8) THEN remote_space ELSE ?6 END
                 WHERE id = ?4 AND content = ?9 AND remote_name IS NOT NULL",
                params![
                    content,
                    updated_at,
                    SYNCED,
                    id,
                    canonical_visibility(visibility),
                    space,
                    PENDING,
                    ERROR,
                    expected
                ],
            )?;
            Ok(changed == 1)
        })
    }

    pub fn acknowledge_remote(&self, id: &str, updated_at: i64) -> Result<(), AppError> {
        self.with(|conn| {
            conn.execute(
                "UPDATE notes SET remote_updated_at = ?1 WHERE id = ?2",
                params![updated_at, id],
            )?;
            Ok(())
        })
    }

    pub fn store_conflict(
        &self,
        id: &str,
        server_content: &str,
        updated_at: i64,
    ) -> Result<(), AppError> {
        self.with(|conn| {
            conn.execute(
                "UPDATE notes
                 SET sync_state = ?1, remote_content = ?2, remote_updated_at = ?3, last_error = NULL
                 WHERE id = ?4 AND remote_name IS NOT NULL",
                params![CONFLICT, server_content, updated_at, id],
            )?;
            Ok(())
        })
    }

    /// The server's text of a memo in conflict, or None when it is not in conflict.
    pub fn conflict_content(&self, id: &str) -> Result<Option<String>, AppError> {
        self.with(|conn| {
            let found = conn
                .query_row(
                    "SELECT remote_content FROM notes WHERE id = ?1 AND sync_state = ?2",
                    params![id, CONFLICT],
                    |row| row.get::<_, Option<String>>(0),
                )
                .optional()?;
            Ok(found.flatten())
        })
    }

    /// The user kept the local version and `pushed` is on the server now. A memo edited meanwhile
    /// waits for another push.
    pub fn resolve_local(
        &self,
        id: &str,
        pushed: &str,
        remote_updated_at: i64,
    ) -> Result<(), AppError> {
        self.with(|conn| {
            conn.execute(
                "UPDATE notes
                 SET sync_state = CASE WHEN content = ?1 THEN ?2 ELSE ?3 END,
                     base_content = ?1,
                     remote_content = NULL,
                     remote_updated_at = ?4,
                     last_error = NULL,
                     updated_at = ?5
                 WHERE id = ?6 AND remote_name IS NOT NULL",
                params![pushed, SYNCED, PENDING, remote_updated_at, now_ms(), id],
            )?;
            Ok(())
        })
    }

    pub fn resolve_remote(&self, id: &str) -> Result<(), AppError> {
        self.with(|conn| {
            conn.execute(
                "UPDATE notes
                 SET content = remote_content,
                     base_content = remote_content,
                     sync_state = ?1,
                     remote_content = NULL,
                     last_error = NULL,
                     updated_at = remote_updated_at
                 WHERE id = ?2 AND remote_content IS NOT NULL",
                params![SYNCED, id],
            )?;
            Ok(())
        })
    }
}
