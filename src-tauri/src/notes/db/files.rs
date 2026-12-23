//! What is known about files: their copies on the server, and the text of recordings.

use rusqlite::{params, OptionalExtension};

use crate::error::AppError;

use super::{now_ms, Db};

impl Db {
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

    /// Forgets files that are no longer on the server.
    pub fn forget_media_uploads(&self, remote_names: &[String]) -> Result<(), AppError> {
        self.with(|conn| {
            for name in remote_names {
                conn.execute(
                    "DELETE FROM media_uploads WHERE remote_name = ?1",
                    params![name],
                )?;
            }
            Ok(())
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
}

#[cfg(test)]
mod tests {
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
