//! Carries out deletes once the time for Undo is over. See `db/deleted.rs`.

use super::api::trim_base;
use super::{db_call, delete_remote_memo, sync_context, BASE_URL};
use crate::error::AppError;
use crate::notes::db::DueDelete;
use crate::notes::Db;

/// Removes memos deleted at or before `before`, here and on the server. A server that cannot be reached
/// is asked again in the next cycle. Returns true when the server refused one, which is then listed again.
pub(super) async fn purge_deleted(
    db: &Db,
    http: &reqwest::Client,
    before: i64,
) -> Result<bool, AppError> {
    let due = db_call(db.clone(), move |db| db.claim_deletes(before)).await?;
    let mut refused = false;
    for item in due {
        match delete_on_server(db, http, &item).await? {
            Outcome::Gone => {
                db_call(db.clone(), move |db| db.forget_deleted(&item.id)).await?;
            }
            Outcome::Later => {}
            Outcome::Refused(status) => {
                refused = true;
                let reason = format!("The server did not delete this memo ({status}).");
                db_call(db.clone(), move |db| db.undelete_refused(&item.id, &reason)).await?;
            }
        }
    }
    Ok(refused)
}

enum Outcome {
    Gone,
    /// Kept for the next cycle.
    Later,
    Refused(u16),
}

async fn delete_on_server(
    db: &Db,
    http: &reqwest::Client,
    item: &DueDelete,
) -> Result<Outcome, AppError> {
    let Some(name) = item.remote_name.as_deref() else {
        return Ok(Outcome::Gone);
    };
    if item.base_url.is_empty() {
        return Ok(Outcome::Gone);
    }
    let current = db_call(db.clone(), |db| db.get_meta(BASE_URL))
        .await?
        .unwrap_or_default();
    // Another server may have a different memo with this name.
    if !current.is_empty() && trim_base(&current) != trim_base(&item.base_url) {
        return Ok(Outcome::Gone);
    }
    // Signed out: the delete waits until the user signs in again.
    let Ok((base, token, flavor)) = sync_context(db, http).await else {
        return Ok(Outcome::Later);
    };
    match delete_remote_memo(http, &base, flavor, &token, name).await {
        Ok(()) => Ok(Outcome::Gone),
        Err(AppError::Memos { status, .. }) if matches!(status, 400 | 403 | 405) => {
            Ok(Outcome::Refused(status))
        }
        Err(AppError::Memos { status, .. }) => {
            eprintln!("memose: delete on the server failed ({status}), trying again later");
            Ok(Outcome::Later)
        }
        // No connection: the other memos would fail as well.
        Err(err) => Err(err),
    }
}
