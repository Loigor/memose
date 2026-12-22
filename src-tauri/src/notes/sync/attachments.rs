//! Files of a memo: sent after a push, and fetched with a pull.

use serde_json::{json, Value};

use crate::error::AppError;
use crate::media;

use super::super::db::Db;
use super::api::{memo_url, trim_base, truncate, urlencoding_token, ApiFlavor};
use super::db_call;
use super::parse::RemoteAttachment;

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
) -> Result<(), AppError> {
    let mut remote_names = Vec::new();
    for item in refs {
        let local_name = item.name.clone();
        let existing = db_call(db.clone(), {
            let local_name = local_name.clone();
            move |db| db.media_upload_for_local(&local_name)
        })
        .await?;
        if let Some((remote_name, uploaded_memo)) = existing {
            remote_names.push(remote_name.clone());
            if uploaded_memo == memo_name {
                continue;
            }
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
        let remote_res = upload_attachment(
            http, base, flavor, token, memo_name, &filename, mime_type, &bytes,
        )
        .await?;
        remote_names.push(remote_res.clone());
        let memo_owned = memo_name.to_string();
        let filename_owned = filename.clone();
        let _ = db_call(db.clone(), move |db| {
            db.record_media_upload(&local_name, &remote_res, &memo_owned, &filename_owned)
        })
        .await;
    }
    if !remote_names.is_empty() {
        let _ = link_memo_attachments(http, base, flavor, token, memo_name, &remote_names).await;
    }
    Ok(())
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
        let Ok(response) = http.post(&url).bearer_auth(token).json(&body).send().await else {
            continue;
        };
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
) -> Result<(), AppError> {
    let items: Vec<Value> = remote_names.iter().map(|n| json!({ "name": n })).collect();
    let uses_attachments = remote_names.iter().any(|n| n.starts_with("attachments/"));
    let field = if uses_attachments {
        "attachments"
    } else {
        "resources"
    };
    let url = memo_url(base, flavor, memo_name);
    let _ = http
        .patch(&url)
        .bearer_auth(token)
        .query(&[("updateMask", field)])
        .json(&json!({ field: items }))
        .send()
        .await;
    Ok(())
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
        let Ok(response) = http.get(&url).bearer_auth(token).send().await else {
            continue;
        };
        if !response.status().is_success() {
            continue;
        }
        let Ok(bytes) = response.bytes().await else {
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
