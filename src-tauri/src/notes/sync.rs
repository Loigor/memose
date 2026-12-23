//! Sync with a useMemos server: the worker, what a cycle pushes, and what it pulls.

use std::time::Duration;

use tauri::{AppHandle, Emitter, Manager};

use crate::error::AppError;
use crate::media;
use crate::state::AppState;

use super::db::{
    canonical_visibility, now_ms, Db, Pushed, API_FLAVOR, BASE_URL, MEMO_SPACE, MEMO_VISIBILITY,
    PURGE_AFTER_MS,
};
use super::model::{is_offline_private, Note, CONFLICT, ERROR, OFFLINE_PRIVATE, PENDING, REMOTE};

mod api;
mod attachments;
pub mod limits;
mod parse;
mod purge;

#[cfg(test)]
mod data_loss_tests;

pub use api::{create_space, list_spaces, probe, ApiFlavor};
pub use parse::{push_audience, remote_change, space_uid, RemoteChange};

use api::{create_memo, delete_remote_memo, get_memo, list_memos, update_memo};
use attachments::{download_remote_attachments, not_here, sync_memo_attachments};
use parse::{append_markdown_lines, preview_line, RemoteMemo};

/// How far the clock of the server may be behind the one of this computer.
const CLOCK_SKEW_MS: i64 = 10 * 60 * 1000;

pub enum Job {
    Cycle,
    Materialize(String, tokio::sync::oneshot::Sender<Result<Note, AppError>>),
    KeepLocal(String, tokio::sync::oneshot::Sender<Result<Note, AppError>>),
    /// One push pass started by the user, with its failure sent back.
    Retry(tokio::sync::oneshot::Sender<Result<(), AppError>>),
}

pub fn start_worker(app: AppHandle) {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    {
        let state = app.state::<AppState>();
        *state
            .sync_tx
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(tx);
    }
    tauri::async_runtime::spawn(async move {
        while let Some(job) = rx.recv().await {
            run_job(&app, &mut rx, job).await;
        }
    });
}

pub fn request_sync(app: &AppHandle) {
    send(app, Job::Cycle);
}

pub async fn request_materialize(app: &AppHandle, id: String) -> Result<Note, AppError> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    if !send(app, Job::Materialize(id.clone(), tx)) {
        let state = app.state::<AppState>();
        return materialize_remote(&state.db, &state.http, &state.media_dir, &id).await;
    }
    match rx.await {
        Ok(result) => result,
        Err(_) => Err(AppError::Message("sync stopped".into())),
    }
}

/// Runs a push pass now and waits for it. A memo that still fails keeps its reason in `last_error`.
pub async fn request_retry(app: &AppHandle) -> Result<(), AppError> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    if !send(app, Job::Retry(tx)) {
        return Err(AppError::Message("sync is not running".into()));
    }
    match rx.await {
        Ok(result) => result,
        Err(_) => Err(AppError::Message("sync stopped".into())),
    }
}

pub async fn request_keep_local(app: &AppHandle, id: String) -> Result<Note, AppError> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    send(app, Job::KeepLocal(id, tx));
    match rx.await {
        Ok(result) => result,
        Err(_) => Err(AppError::Message("sync stopped".into())),
    }
}

fn send(app: &AppHandle, job: Job) -> bool {
    let state = app.state::<AppState>();
    let guard = state
        .sync_tx
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    guard.as_ref().is_some_and(|tx| tx.send(job).is_ok())
}

async fn run_job(app: &AppHandle, rx: &mut tokio::sync::mpsc::UnboundedReceiver<Job>, job: Job) {
    match job {
        Job::Cycle => {
            tokio::time::sleep(Duration::from_millis(400)).await;
            let mut later = Vec::new();
            while let Ok(next) = rx.try_recv() {
                match next {
                    Job::Cycle => {}
                    other => later.push(other),
                }
            }
            for job in later {
                finish_job(app, job).await;
            }
            run_cycle(app).await;
        }
        other => finish_job(app, other).await,
    }
}

async fn finish_job(app: &AppHandle, job: Job) {
    match job {
        Job::Cycle => {}
        Job::Materialize(id, reply) => {
            let state = app.state::<AppState>();
            let db = state.db.clone();
            let http = state.http.clone();
            let media_dir = state.media_dir.clone();
            let _ = reply.send(materialize_remote(&db, &http, &media_dir, &id).await);
        }
        Job::KeepLocal(id, reply) => {
            let state = app.state::<AppState>();
            let db = state.db.clone();
            let http = state.http.clone();
            let media_dir = state.media_dir.clone();
            let result = push_local_choice(&db, &http, &media_dir, &id).await;
            if result.as_ref().is_ok_and(|note| note.sync_state == PENDING) {
                request_sync(app);
            }
            let _ = reply.send(result);
            let _ = app.emit("notes-changed", ());
        }
        Job::Retry(reply) => {
            let state = app.state::<AppState>();
            let db = state.db.clone();
            let http = state.http.clone();
            let media_dir = state.media_dir.clone();
            let result = drain(db, &http, &media_dir, false).await.map(|_| ());
            let _ = app.emit("notes-changed", ());
            let _ = reply.send(result);
        }
    }
}

const INDEX_INTERVAL: Duration = Duration::from_secs(20);

fn index_due(app: &AppHandle) -> bool {
    let state = app.state::<AppState>();
    let last = state
        .last_index
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    last.as_ref()
        .is_none_or(|stamp| stamp.elapsed() >= INDEX_INTERVAL)
}

fn mark_index(app: &AppHandle) {
    let state = app.state::<AppState>();
    *state
        .last_index
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(std::time::Instant::now());
}

async fn run_cycle(app: &AppHandle) {
    let refresh = index_due(app);
    let state = app.state::<AppState>();
    let db = state.db.clone();
    let http = state.http.clone();
    let media_dir = state.media_dir.clone();
    match purge::purge_deleted(&db, &http, now_ms() - PURGE_AFTER_MS).await {
        Ok(false) => {}
        Ok(true) => {
            let _ = app.emit("notes-changed", ());
        }
        Err(err) => eprintln!("memose: delete on the server failed: {err}"),
    }
    let mut retries = 0;
    let mut report = DrainReport::default();
    loop {
        match drain(db.clone(), &http, &media_dir, refresh && retries == 0).await {
            Ok(next) => {
                report.pushed |= next.pushed;
                report.pulled |= next.pulled;
                report.indexed |= next.indexed;
                report.spaces |= next.spaces;
                if next.retry && retries < 2 {
                    retries += 1;
                    continue;
                }
                break;
            }
            Err(err) => {
                eprintln!("memose: sync failed: {err}");
                break;
            }
        }
    }
    if report.indexed {
        mark_index(app);
    }
    if report.indexed || report.pushed || report.pulled {
        let _ = app.emit("notes-changed", ());
    }
    if report.spaces {
        let _ = app.emit("spaces-changed", ());
    }
}

#[derive(Default)]
struct DrainReport {
    retry: bool,
    indexed: bool,
    pushed: bool,
    /// The check before a push found a newer version on the server.
    pulled: bool,
    spaces: bool,
}

async fn drain(
    db: Db,
    http: &reqwest::Client,
    media_dir: &std::path::Path,
    refresh: bool,
) -> Result<DrainReport, AppError> {
    let base = match db_call(db.clone(), |db| db.get_meta(BASE_URL)).await? {
        Some(url) if !url.is_empty() => url,
        _ => return Ok(DrainReport::default()),
    };
    let Some(token) = db_call(db.clone(), |db| db.access_token()).await? else {
        return Ok(DrainReport::default());
    };
    let flavor = match db_call(db.clone(), |db| db.get_meta(API_FLAVOR)).await? {
        Some(stored) => match ApiFlavor::parse(&stored) {
            Some(flavor) => flavor,
            None => detect_and_store(http, &db, &base, &token).await?,
        },
        None => detect_and_store(http, &db, &base, &token).await?,
    };
    let mut report = DrainReport::default();
    if refresh {
        match refresh_index(http, &db, media_dir, &base, &token, flavor).await {
            Ok(()) => report.indexed = true,
            Err(err) => eprintln!("memose: remote list failed: {err}"),
        }
        match refresh_spaces(http, &db, &base, &token, flavor).await {
            Ok(changed) => report.spaces = changed,
            Err(err) => eprintln!("memose: space list failed: {err}"),
        }
    }
    let limits = limits::current(http, &db, &base, &token, flavor).await;
    let server = Server {
        http,
        db: &db,
        media_dir,
        base: &base,
        token: &token,
        flavor,
    };
    for note in db_call(db.clone(), |db| db.pending_and_errors()).await? {
        push_note(&server, &limits, &note.id, &mut report).await?;
    }
    Ok(report)
}

/// The server a pass talks to, and where the memos and their files are.
struct Server<'a> {
    http: &'a reqwest::Client,
    db: &'a Db,
    media_dir: &'a std::path::Path,
    base: &'a str,
    token: &'a str,
    flavor: ApiFlavor,
}

/// The memo as it is now, if it still waits for a push.
async fn waiting(db: &Db, id: &str) -> Result<Option<Note>, AppError> {
    let id = id.to_string();
    db_call(db.clone(), move |db| {
        let Some(note) = db.get(&id)? else {
            return Ok(None);
        };
        if note.sync_state != PENDING && note.sync_state != ERROR {
            return Ok(None);
        }
        if note.visibility.as_deref().is_some_and(is_offline_private) {
            db.mark_local(&id)?;
            return Ok(None);
        }
        Ok(Some(note))
    })
    .await
}

/// Finds the server copy of a memo whose first push failed. The server may have stored the memo and
/// only the answer got lost; pushing again would then make a second one. True when it was found.
async fn adopt_lost_copy(server: &Server<'_>, note: &Note) -> Result<bool, AppError> {
    let Ok(page) = list_memos(server.http, server.base, server.flavor, server.token, "").await
    else {
        return Ok(false);
    };
    let (visibility, space) = audience_for_push(server.db, note).await?;
    for memo in page.memos {
        let ours = !memo.content.trim().is_empty()
            && media::same_as_remote(&note.content, &memo.content)
            && canonical_visibility(&memo.visibility) == canonical_visibility(&visibility)
            && memo.space == space
            // The clocks of the server and this computer may differ a little.
            && memo.created_at >= note.created_at - CLOCK_SKEW_MS;
        if !ours {
            continue;
        }
        let id = note.id.clone();
        let adopted = db_call(server.db.clone(), move |db| {
            db.adopt_remote(&id, &memo.name, memo.updated_at)
        })
        .await?;
        if adopted {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Pushes one memo. A failure at the server is stored on the memo; an error here is the database's.
async fn push_note(
    server: &Server<'_>,
    limits: &limits::ServerLimits,
    id: &str,
    report: &mut DrainReport,
) -> Result<(), AppError> {
    let Server {
        http,
        db,
        media_dir,
        base,
        token,
        flavor,
    } = *server;
    let Some(mut note) = waiting(db, id).await? else {
        return Ok(());
    };
    if note.remote_name.is_none()
        && note.sync_state == ERROR
        && adopt_lost_copy(server, &note).await?
    {
        let Some(now) = waiting(db, id).await? else {
            return Ok(());
        };
        note = now;
    }
    let mut on_server = Vec::new();
    if let Some(name) = note.remote_name.clone() {
        // The memo may have changed on another device since the last list.
        let memo = match get_memo(http, base, flavor, token, &name).await {
            Ok(memo) => memo,
            Err(err) => return push_failed(db, id, err.to_string()).await,
        };
        on_server = memo.attachments.clone();
        if !apply_remote_memo(http, db, media_dir, base, token, memo).await? {
            report.retry = true;
            return Ok(());
        }
        let Some(now) = waiting(db, id).await? else {
            report.pulled = true;
            return Ok(());
        };
        report.pulled |= now.content != note.content;
        note = now;
    }
    let refs = media::extract_refs(&note.content);
    let remote = media::content_for_remote(&note.content);
    if remote.is_empty() && refs.is_empty() && note.remote_name.is_none() {
        let id = id.to_string();
        return db_call(db.clone(), move |db| db.mark_local(&id)).await;
    }
    if !limits.content_fits(&remote) {
        let message = limits::too_long_message(remote.len(), limits.memo_content_bytes);
        return push_failed(db, id, message).await;
    }
    let (visibility, space) = audience_for_push(db, &note).await?;
    let sent = match note.remote_name.clone() {
        Some(name) => update_memo(
            http,
            base,
            flavor,
            token,
            &name,
            &remote,
            &visibility,
            &space,
        )
        .await
        .map(|updated| (name, updated)),
        None => create_memo(http, base, flavor, token, &remote, &visibility, &space).await,
    };
    let (name, updated) = match sent {
        Ok(sent) => sent,
        Err(err) => {
            let refused = match &err {
                AppError::Memos { body, .. } => limits::quota_content_limit(body),
                _ => None,
            };
            let Some(limit) = refused else {
                return push_failed(db, id, err.to_string()).await;
            };
            db_call(db.clone(), move |db| {
                limits::remember_content_limit(&db, limit)
            })
            .await?;
            return push_failed(db, id, limits::too_long_message(remote.len(), limit)).await;
        }
    };
    let created = note.remote_name.is_none();
    if created {
        // Stored before the files are sent, so quitting meanwhile does not create the memo twice.
        remember_name(db, id, &name).await?;
    }
    let mut files_failed = None;
    if (!refs.is_empty() || !on_server.is_empty()) && waiting(db, id).await?.is_some() {
        let synced_text = synced_text(db, &name).await?;
        files_failed = sync_memo_attachments(
            http,
            db,
            media_dir,
            base,
            flavor,
            token,
            &name,
            &refs,
            &on_server,
            synced_text.as_deref(),
        )
        .await
        .err();
    }
    let pushed = Pushed {
        remote_name: name.clone(),
        content: note.content,
        visibility_before: note.visibility,
        space_before: note.space,
        visibility,
        space,
        updated_at: updated.unwrap_or_else(now_ms),
    };
    let stored = db_call(db.clone(), {
        let id = id.to_string();
        move |db| db.complete_push(&id, &pushed)
    })
    .await?;
    if stored.is_some() {
        tell_files_failed(db, id, files_failed).await?;
    }
    match stored {
        Some(true) => report.pushed = true,
        Some(false) => report.retry = true,
        None if created => {
            let id_owned = id.to_string();
            if db_call(db.clone(), move |db| db.get(&id_owned))
                .await?
                .is_none()
            {
                // Deleted meanwhile: the delete pass removes the server copy.
                remember_name(db, id, &name).await?;
            } else if let Err(err) = delete_remote_memo(http, base, flavor, token, &name).await {
                // Made offline-only meanwhile, when there was no server copy to delete yet.
                eprintln!("memose: an offline-only memo is still on the server: {err}");
            }
        }
        None => {}
    }
    Ok(())
}

async fn push_failed(db: &Db, id: &str, message: String) -> Result<(), AppError> {
    let id = id.to_string();
    db_call(db.clone(), move |db| db.mark_error(&id, &message)).await
}

/// The text of a memo when it was last in sync.
async fn synced_text(db: &Db, name: &str) -> Result<Option<String>, AppError> {
    let name = name.to_string();
    db_call(db.clone(), move |db| {
        Ok(db.remote_link(&name)?.and_then(|link| link.base_content))
    })
    .await
}

/// Shows on the memo that its text is on the server but a file is not. It is not sent again on its
/// own: a file the server refuses would be uploaded every few seconds. The user can retry.
async fn tell_files_failed(db: &Db, id: &str, failure: Option<AppError>) -> Result<(), AppError> {
    let Some(failure) = failure else {
        return Ok(());
    };
    let id = id.to_string();
    let message = failure.to_string();
    db_call(db.clone(), move |db| db.set_last_error(&id, &message)).await
}

async fn remember_name(db: &Db, id: &str, name: &str) -> Result<(), AppError> {
    let id = id.to_string();
    let name = name.to_string();
    db_call(db.clone(), move |db| db.remember_remote_name(&id, &name)).await
}

/// Visibility and space of a memo on the server: its own, or the defaults.
async fn audience_for_push(db: &Db, note: &Note) -> Result<(String, String), AppError> {
    let (default_visibility, default_space) = db_call(db.clone(), |db| {
        Ok((
            db.get_meta(MEMO_VISIBILITY)?
                .unwrap_or_else(|| "PRIVATE".into()),
            db.get_meta(MEMO_SPACE)?.unwrap_or_default(),
        ))
    })
    .await?;
    Ok(push_audience(
        note.visibility.as_deref(),
        note.space.as_deref(),
        &default_visibility,
        &default_space,
    ))
}

async fn refresh_index(
    http: &reqwest::Client,
    db: &Db,
    media_dir: &std::path::Path,
    base: &str,
    token: &str,
    flavor: ApiFlavor,
) -> Result<(), AppError> {
    let mut page_token = String::new();
    for _ in 0..4 {
        let page = list_memos(http, base, flavor, token, &page_token).await?;
        for memo in page.memos {
            apply_remote_memo(http, db, media_dir, base, token, memo).await?;
        }
        if page.next_page_token.is_empty() {
            break;
        }
        page_token = page.next_page_token;
    }
    Ok(())
}

/// Compares one server memo with the local one and stores what is new. False when the memo was edited
/// while its files were fetched: the server's text is not taken in yet, so nothing may be pushed over it.
async fn apply_remote_memo(
    http: &reqwest::Client,
    db: &Db,
    media_dir: &std::path::Path,
    base: &str,
    token: &str,
    memo: RemoteMemo,
) -> Result<bool, AppError> {
    let link = db_call(db.clone(), {
        let name = memo.name.clone();
        move |db| db.remote_link(&name)
    })
    .await?;
    let change = remote_change(link.as_ref(), memo.updated_at, &memo.content);
    match change {
        RemoteChange::Unchanged => Ok(true),
        RemoteChange::New => {
            let preview = preview_line(&memo.content);
            let created = memo.created_at;
            let updated = memo.updated_at;
            let name = memo.name;
            let visibility = memo.visibility.clone();
            let space = memo.space.clone();
            db_call(db.clone(), move |db| {
                db.insert_remote_stub(&name, &preview, created, updated, &visibility, &space)
            })
            .await
            .map(|()| true)
        }
        RemoteChange::UpdateStub => {
            let Some(link) = link else {
                return Ok(true);
            };
            let preview = preview_line(&memo.content);
            let updated = memo.updated_at;
            let visibility = memo.visibility.clone();
            let space = memo.space.clone();
            db_call(db.clone(), move |db| {
                db.touch_remote_stub(&link.id, &preview, updated, &visibility, &space)
            })
            .await
            .map(|()| true)
        }
        RemoteChange::Pull | RemoteChange::Conflict => {
            let Some(link) = link else {
                return Ok(true);
            };
            let id = link.id;
            let raw = link.content;
            let downloaded = download_remote_attachments(
                http,
                db,
                media_dir,
                base,
                token,
                &memo.name,
                &memo.attachments,
            )
            .await;
            let updated = memo.updated_at;
            let refs = media::extract_refs(&raw);
            let nothing_new = downloaded.iter().all(|line| {
                media::parse_media_token(line)
                    .is_some_and(|file| refs.iter().any(|item| item.name == file.name))
            });
            if nothing_new && media::same_as_remote(&raw, &memo.content) {
                return db_call(db.clone(), move |db| db.acknowledge_remote(&id, updated))
                    .await
                    .map(|()| true);
            }
            let server_with_att = append_markdown_lines(&memo.content, &downloaded);
            let merged = media::merge_local_media(&raw, &server_with_att);
            if change == RemoteChange::Conflict {
                return db_call(db.clone(), move |db| {
                    db.store_conflict(&id, &merged, updated)
                })
                .await
                .map(|()| true);
            }
            let visibility = memo.visibility.clone();
            let space = memo.space.clone();
            // An edit made while the files were fetched stays. The next pass compares again.
            db_call(db.clone(), move |db| {
                db.apply_server_body(&id, &raw, &merged, updated, &visibility, &space)
            })
            .await
        }
    }
}

pub async fn materialize_remote(
    db: &Db,
    http: &reqwest::Client,
    media_dir: &std::path::Path,
    id: &str,
) -> Result<super::model::Note, AppError> {
    let id_owned = id.to_string();
    let note = db_call(db.clone(), move |db| db.get(&id_owned)).await?;
    let Some(note) = note else {
        return Err(AppError::Message("note not found".into()));
    };
    if note.sync_state != REMOTE {
        return Ok(note);
    }
    let Some(name) = note.remote_name.clone() else {
        return Ok(note);
    };
    let (base, token, flavor) = sync_context(db, http).await?;
    let full = get_memo(http, &base, flavor, &token, &name).await?;
    let downloaded = download_remote_attachments(
        http,
        db,
        media_dir,
        &base,
        &token,
        &full.name,
        &full.attachments,
    )
    .await;
    let updated = full.updated_at;
    let content = append_markdown_lines(&full.content, &downloaded);
    let visibility = full.visibility.clone();
    let space = full.space.clone();
    let id_owned = note.id.clone();
    let preview = note.content;
    let applied = db_call(db.clone(), move |db| {
        db.apply_server_body(&id_owned, &preview, &content, updated, &visibility, &space)
    })
    .await?;
    if !applied {
        return Err(AppError::Message(
            "The memo changed while it was opened. Try again.".into(),
        ));
    }
    let id_owned = note.id;
    db_call(db.clone(), move |db| {
        db.get(&id_owned)?
            .ok_or_else(|| AppError::Message("note disappeared".into()))
    })
    .await
}

pub async fn push_local_choice(
    db: &Db,
    http: &reqwest::Client,
    media_dir: &std::path::Path,
    id: &str,
) -> Result<super::model::Note, AppError> {
    let id_owned = id.to_string();
    let note = db_call(db.clone(), move |db| {
        db.get(&id_owned)?
            .ok_or_else(|| AppError::Message("note not found".into()))
    })
    .await?;
    let name = note
        .remote_name
        .clone()
        .ok_or_else(|| AppError::Message("memo has no server copy".into()))?;
    let (base, token, flavor) = sync_context(db, http).await?;
    let memo = get_memo(http, &base, flavor, &token, &name).await?;
    let on_server = memo.attachments.clone();
    let shown = db_call(db.clone(), {
        let id = note.id.clone();
        move |db| db.conflict_content(&id)
    })
    .await?;
    if shown.is_some_and(|text| !media::same_as_remote(&text, &memo.content)) {
        // The user chose without having seen this version.
        apply_remote_memo(http, db, media_dir, &base, &token, memo).await?;
        return Err(AppError::Message(
            "The server version changed again. Compare it and choose once more.".into(),
        ));
    }
    let refs = media::extract_refs(&note.content);
    let remote = media::content_for_remote(&note.content);
    let (visibility, space) = audience_for_push(db, &note).await?;
    let updated = update_memo(
        http,
        &base,
        flavor,
        &token,
        &name,
        &remote,
        &visibility,
        &space,
    )
    .await?
    .unwrap_or_else(now_ms);
    let mut files_failed = None;
    if !refs.is_empty() || !on_server.is_empty() {
        let synced_text = synced_text(db, &name).await?;
        files_failed = sync_memo_attachments(
            http,
            db,
            media_dir,
            &base,
            flavor,
            &token,
            &name,
            &refs,
            &on_server,
            synced_text.as_deref(),
        )
        .await
        .err();
    }
    let id_owned = note.id.clone();
    let pushed = note.content;
    db_call(db.clone(), move |db| {
        db.resolve_local(&id_owned, &pushed, updated)
    })
    .await?;
    tell_files_failed(db, &note.id, files_failed).await?;
    let id_owned = note.id;
    db_call(db.clone(), move |db| {
        db.get(&id_owned)?
            .ok_or_else(|| AppError::Message("note disappeared".into()))
    })
    .await
}

/// Makes a memo offline-only and deletes its server copy, after everything the server has of it is
/// here. Refused when text or a file would be lost.
pub async fn take_offline(
    db: &Db,
    http: &reqwest::Client,
    media_dir: &std::path::Path,
    id: &str,
) -> Result<(), AppError> {
    let read = |db: &Db| {
        let id = id.to_string();
        db_call(db.clone(), move |db| {
            db.get(&id)?
                .ok_or_else(|| AppError::Message("note not found".into()))
        })
    };
    let note = read(db).await?;
    let signed_in = db_call(db.clone(), |db| {
        Ok(db.get_meta(BASE_URL)?.is_some_and(|url| !url.is_empty())
            && db.access_token()?.is_some_and(|token| !token.is_empty()))
    })
    .await?;
    match note.remote_name.clone() {
        Some(name) if signed_in => {
            let (base, token, flavor) = sync_context(db, http).await?;
            match get_memo(http, &base, flavor, &token, &name).await {
                Ok(memo) => fetch_rest(http, db, media_dir, &base, &token, &note, memo).await?,
                // Already gone there, and the text is here.
                Err(AppError::Memos { status: 404, .. }) if note.sync_state != REMOTE => {}
                Err(err) => return Err(err),
            }
            match read(db).await?.sync_state.as_str() {
                CONFLICT => {
                    return Err(AppError::Message(
                        "This memo has two versions. Choose one before you make it offline-only."
                            .into(),
                    ));
                }
                REMOTE => {
                    return Err(AppError::Message(
                        "The memo's text could not be fetched, so it stays on the server.".into(),
                    ));
                }
                _ => {}
            }
            delete_remote_memo(http, &base, flavor, &token, &name).await?;
        }
        _ if note.sync_state == REMOTE => {
            return Err(AppError::Message(
                "Only the first line of this memo is here. Connect useMemos first.".into(),
            ));
        }
        _ => {}
    }
    let id = id.to_string();
    db_call(db.clone(), move |db| {
        db.set_audience(&id, OFFLINE_PRIVATE, "")?;
        Ok(())
    })
    .await
}

/// Brings the text and files of a server memo here that are not here yet.
async fn fetch_rest(
    http: &reqwest::Client,
    db: &Db,
    media_dir: &std::path::Path,
    base: &str,
    token: &str,
    note: &Note,
    memo: RemoteMemo,
) -> Result<(), AppError> {
    let missing = not_here(db, &memo.attachments).await;
    let lines =
        download_remote_attachments(http, db, media_dir, base, token, &memo.name, &missing).await;
    if lines.len() < missing.len() {
        return Err(AppError::Message(
            "A file of this memo could not be fetched, so the memo stays on the server.".into(),
        ));
    }
    if note.sync_state == REMOTE {
        return materialize_remote(db, http, media_dir, &note.id)
            .await
            .map(|_| ());
    }
    if !apply_remote_memo(http, db, media_dir, base, token, memo).await? {
        return Err(AppError::Message(
            "The memo changed on the server and here at the same time. Try again.".into(),
        ));
    }
    let id = note.id.clone();
    db_call(db.clone(), move |db| {
        let Some(note) = db.get(&id)? else {
            return Ok(());
        };
        let refs = media::extract_refs(&note.content);
        let new: Vec<String> = lines
            .into_iter()
            .filter(|line| {
                media::parse_media_token(line)
                    .is_some_and(|file| !refs.iter().any(|item| item.name == file.name))
            })
            .collect();
        if !new.is_empty() {
            db.save_edit(&id, &append_markdown_lines(&note.content, &new))?;
        }
        Ok(())
    })
    .await
}

async fn sync_context(
    db: &Db,
    http: &reqwest::Client,
) -> Result<(String, String, ApiFlavor), AppError> {
    let base = db_call(db.clone(), |db| db.get_meta(BASE_URL))
        .await?
        .filter(|url| !url.is_empty())
        .ok_or_else(|| AppError::Message("server URL is not set".into()))?;
    let token = db_call(db.clone(), |db| db.access_token())
        .await?
        .filter(|token| !token.is_empty())
        .ok_or_else(|| AppError::Message("access token is not set".into()))?;
    let flavor = match db_call(db.clone(), |db| db.get_meta(API_FLAVOR)).await? {
        Some(stored) => ApiFlavor::parse(&stored),
        None => None,
    };
    // A guess could be wrong, and a delete at the wrong address looks like a memo that is gone.
    let flavor = match flavor {
        Some(flavor) => flavor,
        None => detect_and_store(http, db, &base, &token).await?,
    };
    Ok((base, token, flavor))
}

async fn detect_and_store(
    http: &reqwest::Client,
    db: &Db,
    base: &str,
    token: &str,
) -> Result<ApiFlavor, AppError> {
    let flavor = probe(http, base, token).await?;
    let stored = flavor.as_str().to_string();
    db_call(db.clone(), move |db| {
        db.set_meta(API_FLAVOR, &stored)?;
        Ok(())
    })
    .await?;
    Ok(flavor)
}

async fn refresh_spaces(
    http: &reqwest::Client,
    db: &Db,
    base: &str,
    token: &str,
    flavor: ApiFlavor,
) -> Result<bool, AppError> {
    let remote = list_spaces(http, base, flavor, token).await?;
    db_call(db.clone(), move |db| db.store_space_catalog(&remote)).await
}

async fn db_call<T: Send + 'static>(
    db: Db,
    f: impl FnOnce(Db) -> Result<T, AppError> + Send + 'static,
) -> Result<T, AppError> {
    tokio::task::spawn_blocking(move || f(db))
        .await
        .map_err(|err| AppError::Message(format!("database thread stopped: {err}")))?
}

#[cfg(test)]
mod tests {
    use super::super::db::RemoteLink;
    use super::*;

    use super::parse::{
        append_markdown_lines, create_body, create_space_body, parse_memo_page, parse_rfc3339_ms,
        parse_space_page, preview_line,
    };

    #[test]
    fn remote_list_keeps_names_and_times() {
        let page = parse_memo_page(
            r#"{"memos":[{"name":"memos/abc","content":"Hello\n\nmore","createTime":"2024-06-01T12:00:00Z","updateTime":"2024-06-02T08:30:00Z","state":"NORMAL"},{"name":"memos/old","content":"gone","state":"ARCHIVED"}],"nextPageToken":"next"}"#,
        )
        .unwrap();
        assert_eq!(page.next_page_token, "next");
        assert_eq!(page.memos.len(), 1);
        assert_eq!(page.memos[0].name, "memos/abc");
        assert_eq!(page.memos[0].created_at, 1_717_243_200_000);
        assert_eq!(preview_line(&page.memos[0].content), "Hello");
    }

    #[test]
    fn unchanged_server_memo_is_left_alone() {
        let local = RemoteLink {
            id: "1".into(),
            content: "hello".into(),
            sync_state: "synced".into(),
            base_content: Some("hello".into()),
            remote_updated_at: Some(50),
            visibility: Some("PRIVATE".into()),
        };
        assert_eq!(remote_change(None, 10, "hello"), RemoteChange::New);
        let change = |local: &RemoteLink, time, text| remote_change(Some(local), time, text);
        assert_eq!(change(&local, 50, "hello"), RemoteChange::Unchanged);
        assert_eq!(change(&local, 60, "changed"), RemoteChange::Pull);
        // Servers keep whole seconds, so a second edit can have the same time.
        assert_eq!(change(&local, 50, "changed"), RemoteChange::Pull);
        assert_eq!(change(&local, 40, "changed"), RemoteChange::Unchanged);
        let dirty = RemoteLink {
            base_content: Some("hello".into()),
            content: "edited".into(),
            ..local
        };
        assert_eq!(change(&dirty, 60, "changed"), RemoteChange::Conflict);
        // Only the audience changed on the server.
        assert_eq!(change(&dirty, 60, "hello"), RemoteChange::Unchanged);
        let stub = RemoteLink {
            content: "Hello".into(),
            sync_state: REMOTE.into(),
            base_content: None,
            remote_updated_at: Some(50),
            ..dirty
        };
        assert_eq!(change(&stub, 50, "Hello\nmore"), RemoteChange::Unchanged);
        assert_eq!(change(&stub, 60, "Hello"), RemoteChange::UpdateStub);
        let offline = RemoteLink {
            visibility: Some("OFFLINE_PRIVATE".into()),
            ..stub
        };
        assert_eq!(change(&offline, 99, "changed"), RemoteChange::Unchanged);
    }

    #[test]
    fn create_space_body_matches_api_flavor() {
        let latest = create_space_body("Team notes", ApiFlavor::Latest, "team");
        assert_eq!(latest["title"], "Team notes");
        assert!(latest.get("space").is_none());
        let v1 = create_space_body("Team notes", ApiFlavor::V1, "team");
        assert_eq!(v1["space"]["title"], "Team notes");
        assert_eq!(v1["spaceId"], "team");
        let (spaces, next) = parse_space_page(
            r#"{"spaces":[{"name":"spaces/team","title":"Team"}],"nextPageToken":"abc"}"#,
        );
        assert_eq!(spaces[0].name, "spaces/team");
        assert_eq!(spaces[0].title, "Team");
        assert_eq!(next, "abc");
        assert_eq!(space_uid("spaces/team"), Some("team"));
    }

    #[test]
    fn create_body_is_private_markdown() {
        let body = create_body("hello **there**", "PRIVATE", "");
        assert_eq!(body["content"], "hello **there**");
        assert_eq!(body["visibility"], "PRIVATE");
        assert!(body.get("space").is_none());
        let placed = create_body("hello", "space", "spaces/team");
        assert_eq!(placed["visibility"], "SPACE");
        assert_eq!(placed["space"], "spaces/team");
    }

    #[test]
    fn push_audience_prefers_the_note_then_the_default() {
        assert_eq!(
            push_audience(None, None, "PROTECTED", "spaces/team"),
            ("PROTECTED".into(), "spaces/team".into())
        );
        assert_eq!(
            push_audience(Some("PUBLIC"), Some(""), "PRIVATE", "spaces/team"),
            ("PUBLIC".into(), String::new())
        );
        assert_eq!(
            push_audience(Some("SPACE"), Some(""), "PRIVATE", ""),
            ("PRIVATE".into(), String::new())
        );
    }

    #[test]
    fn rfc3339_timestamps_and_local_media_merging_stay_consistent() {
        assert_eq!(parse_rfc3339_ms("1970-01-01T00:00:01Z"), Some(1_000));
        assert_eq!(parse_rfc3339_ms("1970-01-01T00:00:01.250Z"), Some(1_250));
        assert_eq!(parse_rfc3339_ms("1970-01-01T02:00:00+02:00"), Some(0));
        assert_eq!(parse_rfc3339_ms("invalid-date"), None);

        let local = "hello\n![pic](memose-media/12345678-pic.png)";
        let merged = crate::media::merge_local_media(local, "updated remote text");
        assert_eq!(
            merged,
            "updated remote text\n![pic](memose-media/12345678-pic.png)"
        );

        let appended = append_markdown_lines(
            &merged,
            &[
                "![pic](memose-media/12345678-pic.png)".to_string(),
                "[doc.pdf](memose-media/87654321-doc.pdf)".to_string(),
            ],
        );
        assert_eq!(
            appended,
            "updated remote text\n![pic](memose-media/12345678-pic.png)\n[doc.pdf](memose-media/87654321-doc.pdf)"
        );
    }
}
