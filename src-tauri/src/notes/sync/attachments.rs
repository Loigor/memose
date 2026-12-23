//! Files of a memo: sent after a push, and fetched with a pull.

use std::time::Duration;

use serde_json::{json, Value};

use crate::error::AppError;
use crate::media;

use super::super::db::Db;
use super::api::{memo_url, trim_base, truncate, urlencoding_token, ApiFlavor};
use super::db_call;
use super::parse::RemoteAttachment;

/// A transfer that stands still this long has failed.
const STALLED: Duration = Duration::from_secs(30);

/// Time for one file: what it takes at 100 KB a second, and some more.
fn transfer_timeout(bytes: usize) -> Duration {
    STALLED + Duration::from_secs(bytes as u64 / 100_000)
}

/// Fetches one file, or None when that fails or stands still.
async fn fetch_file(http: &reqwest::Client, url: &str, token: &str) -> Option<Vec<u8>> {
    let request = http
        .get(url)
        .timeout(transfer_timeout(media::MAX_MEDIA_BYTES))
        .bearer_auth(token)
        .send();
    let mut response = tokio::time::timeout(STALLED, request).await.ok()?.ok()?;
    if !response.status().is_success() {
        return None;
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = tokio::time::timeout(STALLED, response.chunk())
        .await
        .ok()?
        .ok()?
    {
        bytes.extend_from_slice(&chunk);
        if bytes.len() > media::MAX_MEDIA_BYTES {
            return None;
        }
    }
    Some(bytes)
}

/// The files among `attachments` that were never downloaded or uploaded here.
pub(super) async fn not_here(db: &Db, attachments: &[RemoteAttachment]) -> Vec<RemoteAttachment> {
    let mut out = Vec::new();
    for item in attachments {
        let name = item.name.clone();
        let known = db_call(db.clone(), move |db| db.media_local_for_remote(&name)).await;
        if !matches!(known, Ok(Some(_))) {
            out.push(item.clone());
        }
    }
    out
}

/// The files on the server that the user took out of the memo: the text of the last sync shows them
/// and the text now does not. A file the memo never showed here, such as one added on another
/// device, is not among them.
async fn taken_out(
    db: &Db,
    on_server: &[RemoteAttachment],
    refs: &[media::MediaRef],
    synced_text: Option<&str>,
) -> Vec<String> {
    let before = media::extract_refs(synced_text.unwrap_or_default());
    let shows = |refs: &[media::MediaRef], name: &str| refs.iter().any(|item| item.name == name);
    let mut out = Vec::new();
    for item in on_server {
        let name = item.name.clone();
        let local = db_call(db.clone(), move |db| db.media_local_for_remote(&name)).await;
        if let Ok(Some((local, _))) = local {
            if shows(&before, &local) && !shows(refs, &local) {
                out.push(item.name.clone());
            }
        }
    }
    out
}

/// Makes the files of a memo on the server the same as in its text: sends the missing ones and
/// unlinks those the user took out. `on_server` are the files the server lists now, and
/// `synced_text` is the memo's text at the last sync.
/// One file that fails does not hold back the others; the first failure is returned at the end.
#[allow(clippy::too_many_arguments)]
pub(super) async fn sync_memo_attachments(
    http: &reqwest::Client,
    db: &Db,
    media_dir: &std::path::Path,
    base: &str,
    flavor: ApiFlavor,
    token: &str,
    memo_name: &str,
    refs: &[media::MediaRef],
    on_server: &[RemoteAttachment],
    synced_text: Option<&str>,
) -> Result<(), AppError> {
    let removed = taken_out(db, on_server, refs, synced_text).await;
    let mut remote_names: Vec<String> = on_server
        .iter()
        .map(|item| item.name.clone())
        .filter(|name| !removed.contains(name))
        .collect();
    let mut failure = None;
    for item in refs {
        let local_name = item.name.clone();
        let existing = db_call(db.clone(), {
            let local_name = local_name.clone();
            let memo_name = memo_name.to_string();
            move |db| db.media_upload_for_local(&local_name, &memo_name)
        })
        .await?;
        if let Some(remote_name) = existing {
            if !remote_names.contains(&remote_name) {
                remote_names.push(remote_name);
            }
            continue;
        }
        let Ok(path) = media::resolve(media_dir, &item.name) else {
            continue;
        };
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        let filename = if !item.label.trim().is_empty() {
            item.label.trim().to_string()
        } else {
            item.name.clone()
        };
        let mime_type = media::mime_for_name(&filename);
        let uploaded = upload_attachment(
            http, base, flavor, token, memo_name, &filename, mime_type, &bytes,
        )
        .await;
        let remote_res = match uploaded {
            Ok(name) => name,
            Err(err) => {
                failure.get_or_insert(AppError::Message(format!(
                    "the file {filename} was not uploaded: {err}"
                )));
                continue;
            }
        };
        remote_names.push(remote_res.clone());
        let memo_owned = memo_name.to_string();
        let filename_owned = filename.clone();
        let _ = db_call(db.clone(), move |db| {
            db.record_media_upload(&local_name, &remote_res, &memo_owned, &filename_owned)
        })
        .await;
    }
    // Linking counts as a change on the server, so it is left out when nothing would change.
    let linked = remote_names.len() == on_server.len()
        && on_server
            .iter()
            .all(|item| remote_names.contains(&item.name));
    if !linked
        && link_memo_attachments(
            http,
            base,
            flavor,
            token,
            memo_name,
            &remote_names,
            on_server,
        )
        .await
    {
        // The server deletes an unlinked file. Put back into the memo, it is sent again.
        db_call(db.clone(), move |db| db.forget_media_uploads(&removed)).await?;
    }
    failure.map_or(Ok(()), Err)
}

#[allow(clippy::too_many_arguments)]
async fn upload_attachment(
    http: &reqwest::Client,
    base: &str,
    flavor: ApiFlavor,
    token: &str,
    memo_name: &str,
    filename: &str,
    mime_type: &str,
    bytes: &[u8],
) -> Result<String, AppError> {
    let encoded = media::base64_encode(bytes);
    let encoded_len = encoded.len();
    let body = json!({
        "filename": filename,
        "type": mime_type,
        "content": encoded,
        "memo": memo_name,
    });
    let endpoints = match flavor {
        ApiFlavor::Latest => [
            "/api/v1/attachments",
            "/api/v1/resources",
            "/api/attachments",
            "/api/resources",
        ],
        ApiFlavor::V1 => [
            "/api/v1/resources",
            "/api/v1/attachments",
            "/api/resources",
            "/api/attachments",
        ],
    };
    let mut last_err = AppError::Message("attachment upload failed".into());
    for endpoint in endpoints {
        let url = format!("{}{}", trim_base(base), endpoint);
        let response = http
            .post(&url)
            .timeout(transfer_timeout(encoded_len))
            .bearer_auth(token)
            .json(&body)
            .send()
            .await?;
        let status = response.status();
        if status.is_success() {
            if let Ok(payload) = response.json::<Value>().await {
                if let Some(name) = payload
                    .get("name")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    return Ok(name.to_string());
                }
            }
        } else {
            let text = response.text().await.unwrap_or_default();
            last_err = AppError::Memos {
                status: status.as_u16(),
                body: truncate(&text),
            };
            // Only a missing endpoint is worth sending the file again to the next one.
            if !matches!(status.as_u16(), 400 | 404 | 405 | 501) {
                break;
            }
        }
    }
    Err(last_err)
}

async fn link_memo_attachments(
    http: &reqwest::Client,
    base: &str,
    flavor: ApiFlavor,
    token: &str,
    memo_name: &str,
    remote_names: &[String],
    on_server: &[RemoteAttachment],
) -> bool {
    let items: Vec<Value> = remote_names.iter().map(|n| json!({ "name": n })).collect();
    let uses_attachments = remote_names
        .iter()
        .chain(on_server.iter().map(|item| &item.name))
        .any(|n| n.starts_with("attachments/"));
    let field = if uses_attachments {
        "attachments"
    } else {
        "resources"
    };
    let url = memo_url(base, flavor, memo_name);
    http.patch(&url)
        .bearer_auth(token)
        .query(&[("updateMask", field)])
        .json(&json!({ field: items }))
        .send()
        .await
        .is_ok_and(|response| response.status().is_success())
}

pub(super) async fn download_remote_attachments(
    http: &reqwest::Client,
    db: &Db,
    media_dir: &std::path::Path,
    base: &str,
    token: &str,
    memo_name: &str,
    attachments: &[RemoteAttachment],
) -> Vec<String> {
    let mut lines = Vec::new();
    for att in attachments {
        let remote_name = att.name.clone();
        let cached = db_call(db.clone(), {
            let remote_name = remote_name.clone();
            move |db| db.media_local_for_remote(&remote_name)
        })
        .await
        .ok()
        .flatten();
        if let Some((local_name, filename)) = cached {
            if media::resolve(media_dir, &local_name).is_ok() {
                lines.push(media::format_markdown(&local_name, &filename));
                continue;
            }
        }
        let encoded_file = urlencoding_token(&att.filename);
        let url = format!(
            "{}/file/{}/{}",
            trim_base(base),
            att.name.trim_start_matches('/'),
            encoded_file
        );
        let Some(bytes) = fetch_file(http, &url, token).await else {
            continue;
        };
        let Ok(md) =
            media::save_named(media_dir, &bytes, Some(&att.filename), Some(&att.mime_type))
        else {
            continue;
        };
        if let Some(parsed) = media::parse_media_token(&md) {
            let local_name = parsed.name;
            let remote_owned = att.name.clone();
            let memo_owned = memo_name.to_string();
            let filename_owned = att.filename.clone();
            let _ = db_call(db.clone(), move |db| {
                db.record_media_upload(&local_name, &remote_owned, &memo_owned, &filename_owned)
            })
            .await;
        }
        lines.push(md);
    }
    lines
}
