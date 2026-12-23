//! The tables, and the changes older databases need.

use rusqlite::Connection;

use crate::error::AppError;

pub(super) fn create(conn: &Connection) -> Result<(), AppError> {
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
    ensure_note_columns(conn)?;
    create_media_uploads(conn)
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
