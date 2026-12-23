//! Deleted memos wait here until the time for Undo is over.
//!
//! A deleted memo leaves `notes` at once, so nothing lists, pushes, or stacks it. Its whole row is
//! kept in `deleted_notes` with its place in a stack and pin tab. Undo puts the row back. After the
//! undo time the sync worker deletes the server copy and drops the row, also when that happens after
//! a restart or a time without a connection.

use rusqlite::types::{Value as SqlValue, ValueRef};
use rusqlite::{params, params_from_iter, Connection, OptionalExtension};
use serde_json::{Map, Value};

use crate::error::AppError;
use crate::notes::model::{commit_state, Note, DRAFT};

use super::stack::MAX_GUESTS;
use super::{canonical_visibility, default_audience, get_meta, has_base_url, now_ms, Db, BASE_URL};

/// How long Undo is offered.
pub const UNDO_MS: i64 = 8_000;
/// When a deleted memo is removed for good. Later than `UNDO_MS`, so a click at the last moment counts.
pub const PURGE_AFTER_MS: i64 = UNDO_MS + 2_000;

/// Where a memo was before it was deleted: the memos above and below it in a stack, and its pin tab.
#[derive(Debug, Default)]
pub struct Place {
    pub parent: Option<String>,
    pub child: Option<String>,
    pub tab: Option<String>,
}

/// A memo that Undo brought back.
pub struct Restored {
    pub note: Note,
    /// The memo that had its own window meanwhile and is now again below `note`.
    pub guest: Option<String>,
}

/// A deleted memo whose undo time is over.
pub struct DueDelete {
    pub id: String,
    pub remote_name: Option<String>,
    /// The server the memo was on when it was deleted. Empty when there was none.
    pub base_url: String,
}

impl Db {
    pub fn place_of(&self, id: &str) -> Result<Place, AppError> {
        Ok(Place {
            parent: self.get(id)?.and_then(|note| note.stack_host),
            child: self.guest_of(id)?.map(|note| note.id),
            tab: self.pin_tab_of(id)?,
        })
    }

    /// Moves a memo out of `notes`. Returns when it was deleted, or None when there is no such memo.
    pub fn trash_note(&self, id: &str, place: &Place) -> Result<Option<i64>, AppError> {
        self.with(|conn| {
            let tx = conn.unchecked_transaction()?;
            let Some(row) = note_row(&tx, id)? else {
                return Ok(None);
            };
            let now = now_ms();
            let base_url = get_meta(&tx, BASE_URL)?.unwrap_or_default();
            let remote_name = row.get("remote_name").and_then(Value::as_str);
            tx.execute(
                "INSERT OR REPLACE INTO deleted_notes
                    (id, deleted_at, note, remote_name, base_url, parent, child, tab, purging)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0)",
                params![
                    id,
                    now,
                    Value::Object(row.clone()).to_string(),
                    remote_name,
                    base_url,
                    place.parent,
                    place.child,
                    place.tab
                ],
            )?;
            tx.execute(
                "UPDATE notes SET stack_host = ?1 WHERE stack_host = ?2",
                params![place.parent, id],
            )?;
            tx.execute("DELETE FROM notes WHERE id = ?1", params![id])?;
            tx.commit()?;
            Ok(Some(now))
        })
    }

    #[cfg(test)]
    pub fn delete_note(&self, id: &str) -> Result<(), AppError> {
        self.trash_note(id, &self.place_of(id)?)?;
        Ok(())
    }

    /// Puts a deleted memo back where it was. None when it is too late.
    pub fn restore_note(&self, id: &str) -> Result<Option<Restored>, AppError> {
        let place = self.with(|conn| {
            let tx = conn.unchecked_transaction()?;
            let place = take_back(&tx, id, false)?;
            tx.commit()?;
            Ok(place)
        })?;
        let Some(place) = place else {
            return Ok(None);
        };
        if let Some(tab) = &place.tab {
            self.put_in_pin_tab(tab, id)?;
        }
        let guest = self.rejoin_stack(id, &place)?;
        let note = self
            .get(id)?
            .ok_or_else(|| AppError::Message("note disappeared".into()))?;
        Ok(Some(Restored { note, guest }))
    }

    /// Links a restored memo to its old stack, if that is still there. Returns the memo below it
    /// when the restored one is the top of the stack again.
    fn rejoin_stack(&self, id: &str, place: &Place) -> Result<Option<String>, AppError> {
        if let Some(parent) = &place.parent {
            if self.get(parent)?.is_none() {
                return Ok(None);
            }
            let root = self.stack_root_id(parent)?;
            if self.chain_after(&root)?.len() >= MAX_GUESTS {
                return Ok(None);
            }
            let below = self.guest_of(parent)?;
            self.set_stack_host(id, Some(parent))?;
            if let Some(below) = below {
                self.set_stack_host(&below.id, Some(id))?;
            }
            return Ok(None);
        }
        let Some(child) = &place.child else {
            return Ok(None);
        };
        let free = self
            .get(child)?
            .is_some_and(|note| note.pinned && note.stack_host.is_none());
        if !free || self.chain_after(child)?.len() >= MAX_GUESTS {
            return Ok(None);
        }
        self.set_stack_host(child, Some(id))?;
        Ok(Some(child.clone()))
    }

    /// When a memo was deleted, while it can still come back.
    pub fn deleted_at(&self, id: &str) -> Result<Option<i64>, AppError> {
        self.with(|conn| {
            Ok(conn
                .query_row(
                    "SELECT deleted_at FROM deleted_notes WHERE id = ?1",
                    params![id],
                    |row| row.get(0),
                )
                .optional()?)
        })
    }

    /// The memo last deleted from above `child`, with its delete time, while Undo is offered.
    pub fn deleted_above(&self, child: &str) -> Result<Option<(String, i64)>, AppError> {
        self.with(|conn| {
            Ok(conn
                .query_row(
                    "SELECT id, deleted_at FROM deleted_notes
                     WHERE child = ?1 AND parent IS NULL AND purging = 0 AND deleted_at > ?2
                     ORDER BY deleted_at DESC LIMIT 1",
                    params![child, now_ms() - UNDO_MS],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?)
        })
    }

    /// Memos deleted at or before `before`. From here on they cannot be restored with Undo.
    pub fn claim_deletes(&self, before: i64) -> Result<Vec<DueDelete>, AppError> {
        self.with(|conn| {
            // A time in the future means the clock was set back; that memo would never be due.
            conn.execute(
                "UPDATE deleted_notes SET purging = 1 WHERE deleted_at <= ?1 OR deleted_at > ?2",
                params![before, now_ms()],
            )?;
            let mut stmt = conn.prepare(
                "SELECT id, remote_name, base_url FROM deleted_notes
                 WHERE purging = 1 ORDER BY deleted_at",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok(DueDelete {
                    id: row.get(0)?,
                    remote_name: row.get(1)?,
                    base_url: row.get(2)?,
                })
            })?;
            rows.collect::<Result<Vec<_>, _>>().map_err(AppError::from)
        })
    }

    pub fn forget_deleted(&self, id: &str) -> Result<(), AppError> {
        self.with(|conn| {
            conn.execute("DELETE FROM deleted_notes WHERE id = ?1", params![id])?;
            Ok(())
        })
    }

    /// Lists a memo again that the server refused to delete, with the reason. It is not pinned again.
    pub fn undelete_refused(&self, id: &str, reason: &str) -> Result<(), AppError> {
        self.with(|conn| {
            let tx = conn.unchecked_transaction()?;
            if take_back(&tx, id, true)?.is_some() {
                tx.execute(
                    "UPDATE notes SET pinned = 0, last_error = ?1 WHERE id = ?2",
                    params![reason, id],
                )?;
            }
            tx.commit()?;
            Ok(())
        })
    }
}

pub(super) fn create_table(conn: &Connection) -> Result<(), AppError> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS deleted_notes (
            id TEXT PRIMARY KEY,
            deleted_at INTEGER NOT NULL,
            note TEXT NOT NULL,
            remote_name TEXT,
            base_url TEXT NOT NULL DEFAULT '',
            parent TEXT,
            child TEXT,
            tab TEXT,
            purging INTEGER NOT NULL DEFAULT 0
        );",
    )?;
    Ok(())
}

/// Moves a row back into `notes`, without its stack. `claimed` also takes one the worker holds.
fn take_back(conn: &Connection, id: &str, claimed: bool) -> Result<Option<Place>, AppError> {
    let found = conn
        .query_row(
            "SELECT note, remote_name, parent, child, tab FROM deleted_notes
             WHERE id = ?1 AND purging <= ?2",
            params![id, claimed],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    Place {
                        parent: row.get(2)?,
                        child: row.get(3)?,
                        tab: row.get(4)?,
                    },
                ))
            },
        )
        .optional()?;
    let Some((stored, remote_name, place)) = found else {
        return Ok(None);
    };
    let mut row: Map<String, Value> = serde_json::from_str(&stored)
        .map_err(|err| AppError::Message(format!("deleted memo is unreadable: {err}")))?;
    row.insert("stack_host".into(), Value::Null);
    // A push that was running during the delete may have created the server copy since.
    row.insert("remote_name".into(), remote_name.into());
    if row.get("sync_state").and_then(Value::as_str) == Some(DRAFT) {
        settle_draft(conn, &mut row)?;
    }
    // The names come from the table itself, never from outside.
    let columns = row
        .keys()
        .map(|name| format!("\"{name}\""))
        .collect::<Vec<_>>();
    let marks = vec!["?"; columns.len()];
    conn.execute(
        &format!(
            "INSERT INTO notes ({}) VALUES ({})",
            columns.join(", "),
            marks.join(", ")
        ),
        params_from_iter(row.values().map(sql_value)),
    )?;
    conn.execute("DELETE FROM deleted_notes WHERE id = ?1", params![id])?;
    Ok(Some(place))
}

/// There is one draft at most, and a new one may exist by now, so a deleted draft comes back as a
/// saved memo, as if the composer had been closed.
fn settle_draft(conn: &Connection, row: &mut Map<String, Value>) -> Result<(), AppError> {
    let (default_visibility, default_space) = default_audience(conn)?;
    let visibility = row
        .get("visibility")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .map(canonical_visibility)
        .unwrap_or(default_visibility);
    let state = commit_state(has_base_url(conn)?, &visibility);
    if row.get("remote_space").is_none_or(Value::is_null) {
        row.insert("remote_space".into(), default_space.into());
    }
    row.insert("visibility".into(), visibility.into());
    row.insert("sync_state".into(), state.into());
    Ok(())
}

/// Every column of a memo by name, so columns added later are kept too.
fn note_row(conn: &Connection, id: &str) -> Result<Option<Map<String, Value>>, AppError> {
    let mut stmt = conn.prepare("SELECT * FROM notes WHERE id = ?1")?;
    let names: Vec<String> = stmt.column_names().iter().map(|n| n.to_string()).collect();
    let mut rows = stmt.query(params![id])?;
    let Some(row) = rows.next()? else {
        return Ok(None);
    };
    let mut out = Map::new();
    for (index, name) in names.into_iter().enumerate() {
        let value = match row.get_ref(index)? {
            ValueRef::Integer(number) => number.into(),
            ValueRef::Real(number) => number.into(),
            ValueRef::Text(text) => String::from_utf8_lossy(text).into_owned().into(),
            ValueRef::Null | ValueRef::Blob(_) => Value::Null,
        };
        out.insert(name, value);
    }
    Ok(Some(out))
}

fn sql_value(value: &Value) -> SqlValue {
    match value {
        Value::Number(number) => number
            .as_i64()
            .map(SqlValue::Integer)
            .or_else(|| number.as_f64().map(SqlValue::Real))
            .unwrap_or(SqlValue::Null),
        Value::String(text) => SqlValue::Text(text.clone()),
        _ => SqlValue::Null,
    }
}

#[cfg(test)]
mod tests {
    use super::super::MEMO_VISIBILITY;
    use super::*;
    use crate::notes::model::{PENDING, SYNCED};

    fn db() -> Db {
        Db::open_memory().expect("memory db")
    }

    fn pinned(db: &Db, content: &str) -> String {
        let id = db.publish_note(None, content).unwrap().id;
        db.set_pinned(&id, true).unwrap();
        db.assign_pinned_note(&id, false).unwrap();
        id
    }

    fn trash(db: &Db, id: &str) {
        let place = db.place_of(id).unwrap();
        assert!(db.trash_note(id, &place).unwrap().is_some());
    }

    #[test]
    fn undo_brings_back_the_whole_memo() {
        let db = db();
        db.set_base_url("https://memos.example").unwrap();
        let id = pinned(&db, "keep \"me\"\nä");
        db.save_look(&id, 70, Some(12), None, &[1, 2], Some("dark"), Some(true))
            .unwrap();
        db.save_frame(&id, 5, 6, 400, 300).unwrap();
        db.save_editor_view(&id, true, &[vec![1]], &[], Some("ts"), 2)
            .unwrap();
        db.mark_synced(&id, "memos/abc").unwrap();
        let before = serde_json::to_value(db.get(&id).unwrap().unwrap()).unwrap();
        trash(&db, &id);
        assert!(db.get(&id).unwrap().is_none());
        assert!(db.list_recent(10).unwrap().is_empty());
        assert!(db.pending_and_errors().unwrap().is_empty());
        let restored = db.restore_note(&id).unwrap().unwrap();
        assert_eq!(serde_json::to_value(&restored.note).unwrap(), before);
        assert!(db.restore_note(&id).unwrap().is_none());
        assert!(db
            .trash_note("missing", &Place::default())
            .unwrap()
            .is_none());
    }

    #[test]
    fn undo_returns_a_memo_to_its_pin_tab() {
        let db = db();
        let first = pinned(&db, "one");
        let tab = db.pin_tab_of(&first).unwrap().unwrap();
        db.add_pin_tab().unwrap();
        trash(&db, &first);
        db.pin_tabs().unwrap();
        db.restore_note(&first).unwrap().unwrap();
        db.pin_tabs().unwrap();
        assert_eq!(db.pin_tab_of(&first).unwrap(), Some(tab));
    }

    #[test]
    fn undo_puts_a_memo_back_into_its_stack() {
        let db = db();
        let ids: Vec<String> = ["one", "two", "three"].map(|text| pinned(&db, text)).into();
        db.set_stack_host(&ids[1], Some(&ids[0])).unwrap();
        db.set_stack_host(&ids[2], Some(&ids[1])).unwrap();
        let chain = |root: &str| -> Vec<String> {
            let chain = db.chain_after(root).unwrap();
            chain.into_iter().map(|note| note.id).collect()
        };
        // From the middle.
        trash(&db, &ids[1]);
        assert_eq!(chain(&ids[0]), [ids[2].clone()]);
        assert!(db.restore_note(&ids[1]).unwrap().unwrap().guest.is_none());
        assert_eq!(chain(&ids[0]), [ids[1].clone(), ids[2].clone()]);
        // From the top: the memo below had taken over the window.
        trash(&db, &ids[0]);
        assert_eq!(chain(&ids[1]), [ids[2].clone()]);
        assert_eq!(
            db.deleted_above(&ids[1]).unwrap().map(|found| found.0),
            Some(ids[0].clone())
        );
        let restored = db.restore_note(&ids[0]).unwrap().unwrap();
        assert_eq!(restored.guest.as_deref(), Some(ids[1].as_str()));
        assert_eq!(chain(&ids[0]), [ids[1].clone(), ids[2].clone()]);
        // The stack is gone: the memo comes back on its own.
        trash(&db, &ids[2]);
        trash(&db, &ids[1]);
        let alone = db.restore_note(&ids[2]).unwrap().unwrap();
        assert!(alone.note.stack_host.is_none());
    }

    #[test]
    fn a_deleted_draft_comes_back_as_a_saved_memo() {
        let db = db();
        db.set_base_url("https://memos.example").unwrap();
        db.set_meta(MEMO_VISIBILITY, "PUBLIC").unwrap();
        let draft = db.upsert_draft("typed").unwrap().unwrap();
        trash(&db, &draft.id);
        let newer = db.upsert_draft("newer").unwrap().unwrap();
        let note = db.restore_note(&draft.id).unwrap().unwrap().note;
        assert_eq!(note.sync_state, PENDING);
        assert_eq!(note.visibility.as_deref(), Some("PUBLIC"));
        assert_eq!(db.load_draft().unwrap().unwrap().id, newer.id);
    }

    #[test]
    fn undo_ends_when_the_delete_is_carried_out() {
        let db = db();
        let id = pinned(&db, "gone");
        trash(&db, &id);
        assert!(db.claim_deletes(now_ms() - 60_000).unwrap().is_empty());
        assert_eq!(db.claim_deletes(now_ms()).unwrap().len(), 1);
        assert!(db.restore_note(&id).unwrap().is_none());
        db.undelete_refused(&id, "refused").unwrap();
        let note = db.get(&id).unwrap().unwrap();
        assert!(!note.pinned);
        assert_eq!(note.last_error.as_deref(), Some("refused"));
        assert!(db.claim_deletes(now_ms()).unwrap().is_empty());
    }

    #[test]
    fn sync_does_not_bring_a_deleted_memo_back() {
        let db = db();
        let id = pinned(&db, "gone");
        db.mark_synced(&id, "memos/abc").unwrap();
        trash(&db, &id);
        let stub = |name: &str| db.insert_remote_stub(name, "text", 1, 1, "PRIVATE", "");
        stub("memos/abc").unwrap();
        assert!(db.list_recent(10).unwrap().is_empty());
        let note = db.restore_note(&id).unwrap().unwrap().note;
        assert_eq!(note.sync_state, SYNCED);
        // A list that was fetched before Undo does not make a second copy.
        stub("memos/abc").unwrap();
        assert_eq!(db.list_recent(10).unwrap().len(), 1);
    }

    #[test]
    fn a_push_finished_after_the_delete_leaves_its_server_name() {
        let db = db();
        db.set_base_url("https://memos.example").unwrap();
        let id = pinned(&db, "new");
        trash(&db, &id);
        let pushed = crate::notes::db::Pushed {
            remote_name: "memos/new".into(),
            content: "new".into(),
            visibility_before: None,
            space_before: None,
            visibility: "PRIVATE".into(),
            space: String::new(),
            updated_at: 1,
        };
        assert_eq!(db.complete_push(&id, &pushed).unwrap(), None);
        db.remember_remote_name(&id, "memos/new").unwrap();
        let due = db.claim_deletes(now_ms()).unwrap();
        assert_eq!(due[0].remote_name.as_deref(), Some("memos/new"));
        assert_eq!(due[0].base_url, "https://memos.example");
    }
}
