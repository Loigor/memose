//! Sync with a useMemos server: the worker, what a cycle pushes, and what it pulls.

use std::time::Duration;

use tauri::{AppHandle, Emitter, Manager};

use crate::error::AppError;
use crate::media;
use crate::state::AppState;

use super::db::{now_ms, Db, API_FLAVOR, BASE_URL, MEMO_SPACE, MEMO_VISIBILITY, PURGE_AFTER_MS};
use super::model::{is_offline_private, Note, REMOTE};

mod api;
mod attachments;
pub mod limits;
mod parse;
mod purge;

#[cfg(test)]
mod data_loss_tests;

pub use api::{create_space, delete_remote_memo, list_spaces, probe, ApiFlavor};
pub use parse::{push_audience, remote_change, space_uid, RemoteChange};

use api::{create_memo, get_memo, list_memos, update_memo};
use attachments::{download_remote_attachments, sync_memo_attachments};
use parse::{append_markdown_lines, preview_line, RemoteMemo};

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
            let _ = reply.send(push_local_choice(&db, &http, &media_dir, &id).await);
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
    if report.indexed || report.pushed {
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
    let mut indexed = false;
    let mut spaces = false;
    if refresh {
        match refresh_index(http, &db, media_dir, &base, &token, flavor).await {
            Ok(()) => indexed = true,
            Err(err) => eprintln!("memose: remote list failed: {err}"),
        }
        match refresh_spaces(http, &db, &base, &token, flavor).await {
            Ok(changed) => spaces = changed,
            Err(err) => eprintln!("memose: space list failed: {err}"),
        }
    }
    let limits = limits::current(http, &db, &base, &token, flavor).await;
    let notes = db_call(db.clone(), |db| db.pending_and_errors()).await?;
    let mut retry = false;
    let mut did_push = false;
    for note in notes {
        if note.visibility.as_deref().is_some_and(is_offline_private) {
            db_call(db.clone(), {
                let id = note.id.clone();
                move |db| {
                    db.mark_local(&id)?;
                    Ok(())
                }
            })
            .await?;
            continue;
        }
        let refs = media::extract_refs(&note.content);
        let remote = media::content_for_remote(&note.content);
        if remote.is_empty() && refs.is_empty() && note.remote_name.is_none() {
            db_call(db.clone(), {
                let id = note.id.clone();
                move |db| {
                    db.mark_local(&id)?;
                    Ok(())
                }
            })
            .await?;
            continue;
        }
        if !limits.content_fits(&remote) {
            let message = limits::too_long_message(remote.len(), limits.memo_content_bytes);
            db_call(db.clone(), {
                let id = note.id.clone();
                move |db| {
                    db.mark_error(&id, &message)?;
                    Ok(())
                }
            })
            .await?;
            continue;
        }
        let (default_visibility, default_space) = db_call(db.clone(), |db| {
            Ok((
                db.get_meta(MEMO_VISIBILITY)?
                    .unwrap_or_else(|| "PRIVATE".into()),
                db.get_meta(MEMO_SPACE)?.unwrap_or_default(),
            ))
        })
        .await?;
        let (visibility, space) = push_audience(
            note.visibility.as_deref(),
            note.space.as_deref(),
            &default_visibility,
            &default_space,
        );
        let pushed = if let Some(name) = note.remote_name.clone() {
            update_memo(
                http,
                &base,
                flavor,
                &token,
                &name,
                &remote,
                &visibility,
                &space,
            )
            .await
            .map(|()| name)
        } else {
            create_memo(http, &base, flavor, &token, &remote, &visibility, &space).await
        };
        match pushed {
            Ok(name) => {
                if !refs.is_empty() {
                    if let Err(err) = sync_memo_attachments(
                        http, &db, media_dir, &base, flavor, &token, &name, &refs,
                    )
                    .await
                    {
                        eprintln!("memose: attachment upload failed: {err}");
                    }
                }
                let id = note.id.clone();
                let content = note.content.clone();
                let stored = db_call(db.clone(), {
                    let id = id.clone();
                    let name = name.clone();
                    move |db| db.complete_push(&id, &name, &content)
                })
                .await?;
                if stored {
                    did_push = true;
                    let visibility = visibility.clone();
                    let space = space.clone();
                    let _ = db_call(db.clone(), move |db| {
                        db.remember_audience(&id, &visibility, &space)
                    })
                    .await;
                } else {
                    db_call(db.clone(), move |db| db.remember_remote_name(&id, &name)).await?;
                    retry = true;
                }
            }
            Err(err) => {
                let refused = match &err {
                    AppError::Memos { body, .. } => limits::quota_content_limit(body),
                    _ => None,
                };
                let message = match refused {
                    Some(limit) => limits::too_long_message(remote.len(), limit),
                    None => err.to_string(),
                };
                db_call(db.clone(), {
                    let id = note.id.clone();
                    move |db| {
                        if let Some(limit) = refused {
                            limits::remember_content_limit(&db, limit)?;
                        }
                        db.mark_error(&id, &message)?;
                        Ok(())
                    }
                })
                .await?;
            }
        }
    }
    Ok(DrainReport {
        retry,
        indexed,
        pushed: did_push,
        spaces,
    })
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

async fn apply_remote_memo(
    http: &reqwest::Client,
    db: &Db,
    media_dir: &std::path::Path,
    base: &str,
    token: &str,
    memo: RemoteMemo,
) -> Result<(), AppError> {
    let link = db_call(db.clone(), {
        let name = memo.name.clone();
        move |db| db.remote_link(&name)
    })
    .await?;
    let change = remote_change(link.as_ref(), memo.updated_at);
    match change {
        RemoteChange::Unchanged => Ok(()),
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
        }
        RemoteChange::UpdateStub => {
            let Some(link) = link else {
                return Ok(());
            };
            let preview = preview_line(&memo.content);
            let updated = memo.updated_at;
            let visibility = memo.visibility.clone();
            let space = memo.space.clone();
            db_call(db.clone(), move |db| {
                db.touch_remote_stub(&link.id, &preview, updated, &visibility, &space)
            })
            .await
        }
        RemoteChange::Pull | RemoteChange::Conflict => {
            let Some(link) = link else {
                return Ok(());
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
            let server_with_att = append_markdown_lines(&memo.content, &downloaded);
            let updated = memo.updated_at;
            let local_text = media::content_for_remote(&raw);
            if local_text == memo.content.trim() && downloaded.is_empty() {
                return db_call(db.clone(), move |db| db.acknowledge_remote(&id, updated)).await;
            }
            let merged = media::merge_local_media(&raw, &server_with_att);
            if change == RemoteChange::Conflict {
                return db_call(db.clone(), move |db| {
                    db.store_conflict(&id, &merged, updated)
                })
                .await;
            }
            let visibility = memo.visibility.clone();
            let space = memo.space.clone();
            db_call(db.clone(), move |db| {
                db.apply_server_body(&id, &merged, updated, &visibility, &space)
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
    db_call(db.clone(), move |db| {
        db.apply_server_body(&id_owned, &content, updated, &visibility, &space)
    })
    .await?;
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
    let (default_visibility, default_space) = db_call(db.clone(), |db| {
        Ok((
            db.get_meta(MEMO_VISIBILITY)?
                .unwrap_or_else(|| "PRIVATE".into()),
            db.get_meta(MEMO_SPACE)?.unwrap_or_default(),
        ))
    })
    .await?;
    let refs = media::extract_refs(&note.content);
    let remote = media::content_for_remote(&note.content);
    let (visibility, space) = push_audience(
        note.visibility.as_deref(),
        note.space.as_deref(),
        &default_visibility,
        &default_space,
    );
    update_memo(
        http,
        &base,
        flavor,
        &token,
        &name,
        &remote,
        &visibility,
        &space,
    )
    .await?;
    if !refs.is_empty() {
        let _ =
            sync_memo_attachments(http, db, media_dir, &base, flavor, &token, &name, &refs).await;
    }
    let updated = now_ms();
    let id_owned = note.id.clone();
    db_call(db.clone(), move |db| db.resolve_local(&id_owned, updated)).await?;
    let id_owned = note.id;
    db_call(db.clone(), move |db| {
        db.get(&id_owned)?
            .ok_or_else(|| AppError::Message("note disappeared".into()))
    })
    .await
}

async fn sync_context(
    db: &Db,
    _http: &reqwest::Client,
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
        Some(stored) => ApiFlavor::parse(&stored).unwrap_or(ApiFlavor::V1),
        None => ApiFlavor::V1,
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
        assert_eq!(remote_change(None, 10), RemoteChange::New);
        assert_eq!(remote_change(Some(&local), 50), RemoteChange::Unchanged);
        assert_eq!(remote_change(Some(&local), 60), RemoteChange::Pull);
        let dirty = RemoteLink {
            base_content: Some("hello".into()),
            content: "edited".into(),
            ..local
        };
        assert_eq!(remote_change(Some(&dirty), 60), RemoteChange::Conflict);
        let stub = RemoteLink {
            content: "Hello".into(),
            sync_state: REMOTE.into(),
            base_content: None,
            remote_updated_at: Some(50),
            ..dirty
        };
        assert_eq!(remote_change(Some(&stub), 60), RemoteChange::UpdateStub);
        let offline = RemoteLink {
            visibility: Some("OFFLINE_PRIVATE".into()),
            ..stub
        };
        assert_eq!(remote_change(Some(&offline), 99), RemoteChange::Unchanged);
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
