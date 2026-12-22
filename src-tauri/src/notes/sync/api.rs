//! The useMemos HTTP API: memos and spaces. Nothing here touches the database.

use reqwest::StatusCode;
use serde_json::{json, Value};

use crate::error::AppError;

use super::super::db::canonical_visibility;
use super::super::model::MemoSpace;
use super::parse::{
    create_body, create_space_body, parse_memo_object, parse_memo_page, parse_space_item,
    parse_space_page, update_time, MemoPage, RemoteMemo,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApiFlavor {
    Latest,
    V1,
}

impl ApiFlavor {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Latest => "latest",
            Self::V1 => "v1",
        }
    }

    pub fn path(self) -> &'static str {
        match self {
            Self::Latest => "/api/memos",
            Self::V1 => "/api/v1/memos",
        }
    }

    pub fn spaces_path(self) -> &'static str {
        match self {
            Self::Latest => "/api/spaces",
            Self::V1 => "/api/v1/spaces",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "latest" => Some(Self::Latest),
            "v1" => Some(Self::V1),
            _ => None,
        }
    }
}

pub async fn probe(http: &reqwest::Client, base: &str, token: &str) -> Result<ApiFlavor, AppError> {
    let latest = format!("{}{}?pageSize=1", trim_base(base), ApiFlavor::Latest.path());
    let latest_status = request_status(http, &latest, token).await?;
    if latest_status == StatusCode::NOT_FOUND || latest_status == StatusCode::GONE {
        let v1 = format!("{}{}", trim_base(base), ApiFlavor::V1.path());
        let v1_status = request_status(http, &format!("{v1}?pageSize=1"), token).await?;
        if v1_status.is_success() {
            return Ok(ApiFlavor::V1);
        }
        return Err(AppError::Memos {
            status: v1_status.as_u16(),
            body: "memos API probe failed".into(),
        });
    }
    if latest_status.is_success() {
        return Ok(ApiFlavor::Latest);
    }
    Err(AppError::Memos {
        status: latest_status.as_u16(),
        body: "memos API probe failed".into(),
    })
}

/// Creates a memo. Returns its name and the server's time of it, when the server tells.
pub async fn create_memo(
    http: &reqwest::Client,
    base: &str,
    flavor: ApiFlavor,
    token: &str,
    content: &str,
    visibility: &str,
    space: &str,
) -> Result<(String, Option<i64>), AppError> {
    let url = format!("{}{}", trim_base(base), flavor.path());
    let response = http
        .post(url)
        .bearer_auth(token)
        .json(&create_body(content, visibility, space))
        .send()
        .await?;
    let status = response.status();
    if status == StatusCode::BAD_REQUEST && !space.is_empty() {
        return Box::pin(create_memo(
            http, base, flavor, token, content, visibility, "",
        ))
        .await;
    }
    if !status.is_success() {
        let body = response.text().await.unwrap_or_default();
        return Err(AppError::Memos {
            status: status.as_u16(),
            body: truncate(&body),
        });
    }
    let payload: Value = response.json().await?;
    let name = payload
        .get("name")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .ok_or_else(|| AppError::Message("memos response missing name".into()))?;
    Ok((name.to_string(), update_time(&payload)))
}

pub(super) async fn list_memos(
    http: &reqwest::Client,
    base: &str,
    flavor: ApiFlavor,
    token: &str,
    page_token: &str,
) -> Result<MemoPage, AppError> {
    let mut url = format!("{}{}?pageSize=50", trim_base(base), flavor.path());
    if !page_token.is_empty() {
        url.push_str("&pageToken=");
        url.push_str(&urlencoding_token(page_token));
    }
    let response = http.get(url).bearer_auth(token).send().await?;
    let status = response.status();
    if !status.is_success() {
        let body = response.text().await.unwrap_or_default();
        return Err(AppError::Memos {
            status: status.as_u16(),
            body: truncate(&body),
        });
    }
    let body = response.text().await?;
    parse_memo_page(&body)
}

pub(super) fn urlencoding_token(token: &str) -> String {
    token
        .bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                char::from(byte).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

pub(super) async fn get_memo(
    http: &reqwest::Client,
    base: &str,
    flavor: ApiFlavor,
    token: &str,
    name: &str,
) -> Result<RemoteMemo, AppError> {
    let response = http
        .get(memo_url(base, flavor, name))
        .bearer_auth(token)
        .send()
        .await?;
    let status = response.status();
    if !status.is_success() {
        let body = response.text().await.unwrap_or_default();
        return Err(AppError::Memos {
            status: status.as_u16(),
            body: truncate(&body),
        });
    }
    let body = response.text().await?;
    parse_memo_object(&serde_json::from_str(&body).unwrap_or(Value::Null))
        .ok_or_else(|| AppError::Message("memos response missing memo".into()))
}

/// Changes a memo. Returns the server's time of the change, when the server tells.
#[allow(clippy::too_many_arguments)]
pub(super) async fn update_memo(
    http: &reqwest::Client,
    base: &str,
    flavor: ApiFlavor,
    token: &str,
    name: &str,
    content: &str,
    visibility: &str,
    space: &str,
) -> Result<Option<i64>, AppError> {
    let response = http
        .patch(memo_url(base, flavor, name))
        .bearer_auth(token)
        .query(&[("updateMask", "content,visibility,space")])
        .json(&json!({
            "content": content,
            "visibility": canonical_visibility(visibility),
            "space": if space.is_empty() { Value::Null } else { json!(space) },
        }))
        .send()
        .await?;
    let status = response.status();
    if status.is_success() {
        return Ok(time_in(response).await);
    }
    if status == StatusCode::BAD_REQUEST {
        let response = http
            .patch(memo_url(base, flavor, name))
            .bearer_auth(token)
            .query(&[("updateMask", "content,visibility")])
            .json(&json!({
                "content": content,
                "visibility": canonical_visibility(visibility),
            }))
            .send()
            .await?;
        let retry_status = response.status();
        if retry_status.is_success() {
            return Ok(time_in(response).await);
        }
        let body = response.text().await.unwrap_or_default();
        return Err(AppError::Memos {
            status: retry_status.as_u16(),
            body: truncate(&body),
        });
    }
    let body = response.text().await.unwrap_or_default();
    Err(AppError::Memos {
        status: status.as_u16(),
        body: truncate(&body),
    })
}

async fn time_in(response: reqwest::Response) -> Option<i64> {
    update_time(&response.json::<Value>().await.ok()?)
}

pub async fn list_spaces(
    http: &reqwest::Client,
    base: &str,
    flavor: ApiFlavor,
    token: &str,
) -> Result<Vec<MemoSpace>, AppError> {
    let mut out = Vec::new();
    let mut page_token = String::new();
    for _ in 0..4 {
        let url = {
            let mut url = format!("{}{}?pageSize=100", trim_base(base), flavor.spaces_path());
            if !page_token.is_empty() {
                url.push_str("&pageToken=");
                url.push_str(&urlencoding_token(&page_token));
            }
            url
        };
        let response = http.get(&url).bearer_auth(token).send().await?;
        let status = response.status();
        if status == StatusCode::NOT_FOUND || status == StatusCode::GONE {
            return Ok(out);
        }
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            return Err(AppError::Memos {
                status: status.as_u16(),
                body: truncate(&body),
            });
        }
        let body = response.text().await?;
        let (items, next) = parse_space_page(&body);
        out.extend(items);
        if next.is_empty() {
            break;
        }
        page_token = next;
    }
    Ok(out)
}

pub async fn create_space(
    http: &reqwest::Client,
    base: &str,
    flavor: ApiFlavor,
    token: &str,
    title: &str,
    space_id: Option<&str>,
) -> Result<MemoSpace, AppError> {
    let title = title.trim();
    if title.is_empty() {
        return Err(AppError::Message("space needs a title".into()));
    }
    let space_id = space_id.map(str::trim).filter(|id| !id.is_empty());
    let mut url = format!("{}{}", trim_base(base), flavor.spaces_path());
    if flavor == ApiFlavor::Latest {
        if let Some(id) = space_id {
            url.push_str("?spaceId=");
            url.push_str(&urlencoding_token(id));
        }
    }
    let response = http
        .post(&url)
        .bearer_auth(token)
        .json(&create_space_body(title, flavor, space_id.unwrap_or("")))
        .send()
        .await?;
    let status = response.status();
    if !status.is_success() {
        let body = response.text().await.unwrap_or_default();
        return Err(AppError::Memos {
            status: status.as_u16(),
            body: truncate(&body),
        });
    }
    let body = response.text().await?;
    let value: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    parse_space_item(&value).ok_or_else(|| AppError::Message("memos response missing space".into()))
}

pub async fn delete_remote_memo(
    http: &reqwest::Client,
    base: &str,
    flavor: ApiFlavor,
    token: &str,
    name: &str,
) -> Result<(), AppError> {
    let url = memo_url(base, flavor, name);
    let forced = delete_once(http, token, &format!("{url}?force=true")).await?;
    if forced.is_success() || forced == StatusCode::NOT_FOUND {
        return Ok(());
    }
    if forced == StatusCode::BAD_REQUEST {
        let plain = delete_once(http, token, &url).await?;
        if plain.is_success() || plain == StatusCode::NOT_FOUND {
            return Ok(());
        }
        return Err(AppError::Memos {
            status: plain.as_u16(),
            body: String::new(),
        });
    }
    Err(AppError::Memos {
        status: forced.as_u16(),
        body: String::new(),
    })
}

async fn delete_once(
    http: &reqwest::Client,
    token: &str,
    url: &str,
) -> Result<StatusCode, AppError> {
    let response = http.delete(url).bearer_auth(token).send().await?;
    let status = response.status();
    if status.is_success() || status == StatusCode::NOT_FOUND || status == StatusCode::BAD_REQUEST {
        return Ok(status);
    }
    let body = response.text().await.unwrap_or_default();
    Err(AppError::Memos {
        status: status.as_u16(),
        body: truncate(&body),
    })
}

pub(super) fn memo_url(base: &str, flavor: ApiFlavor, name: &str) -> String {
    let uid = name
        .rsplit('/')
        .next()
        .filter(|part| !part.is_empty())
        .unwrap_or(name);
    format!("{}{}/{}", trim_base(base), flavor.path(), uid)
}

pub(super) fn trim_base(url: &str) -> &str {
    url.trim().trim_end_matches('/')
}

pub(super) fn truncate(value: &str) -> String {
    value.chars().take(500).collect()
}

async fn request_status(
    http: &reqwest::Client,
    url: &str,
    token: &str,
) -> Result<StatusCode, AppError> {
    let response = http.get(url).bearer_auth(token).send().await?;
    Ok(response.status())
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::Duration;

    use super::super::limits;
    use super::*;

    #[tokio::test]
    async fn limits_come_from_the_usage_endpoint() {
        let hits = Arc::new(Mutex::new(Vec::new()));
        let base = spawn_server(
            vec![
                (200, r#"{"user":{"name":"users/ann"}}"#),
                (200, r#"{"limits":{"memoContentBytes":"20000"}}"#),
            ],
            hits.clone(),
        );
        let found = limits::fetch(&test_client(), &base, "memos_pat_test", ApiFlavor::Latest)
            .await
            .unwrap();
        assert_eq!(found.memo_content_bytes, 20000);
        assert_eq!(found.upload_bytes, 0);
        let paths = hits.lock().unwrap().clone();
        assert!(paths[0].contains("/api/auth/me"));
        assert!(paths[1].contains("/api/users/ann/usage"));
    }

    #[tokio::test]
    async fn limits_fall_back_to_the_older_setting() {
        let hits = Arc::new(Mutex::new(Vec::new()));
        let base = spawn_server(
            vec![
                (404, "{}"),
                (
                    200,
                    r#"{"memoRelatedSetting":{"contentLengthLimit":12000}}"#,
                ),
            ],
            hits.clone(),
        );
        let found = limits::fetch(&test_client(), &base, "memos_pat_test", ApiFlavor::V1)
            .await
            .unwrap();
        assert_eq!(found.memo_content_bytes, 12000);
        let paths = hits.lock().unwrap().clone();
        assert!(paths[0].contains("/api/v1/instance/settings/MEMO_RELATED"));
        assert!(paths[1].contains("/api/v1/workspace/settings/MEMO_RELATED"));
    }

    #[tokio::test]
    async fn limits_default_to_8192_when_the_server_reports_none() {
        let hits = Arc::new(Mutex::new(Vec::new()));
        let base = spawn_server(vec![(404, "{}"); 4], hits);
        let found = limits::fetch(&test_client(), &base, "memos_pat_test", ApiFlavor::V1)
            .await
            .unwrap();
        assert_eq!(found, limits::ServerLimits::FALLBACK);
    }

    #[tokio::test]
    async fn a_failing_server_does_not_reset_the_limits() {
        let hits = Arc::new(Mutex::new(Vec::new()));
        let base = spawn_server(vec![(503, "{}")], hits);
        let found = limits::fetch(&test_client(), &base, "memos_pat_test", ApiFlavor::V1).await;
        assert!(found.is_err());
    }

    #[tokio::test]
    async fn probe_falls_back_when_latest_is_gone() {
        let hits = Arc::new(Mutex::new(Vec::new()));
        let base = spawn_server(vec![(410, "{}"), (200, r#"{"memos":[]}"#)], hits.clone());
        let flavor = probe(&test_client(), &base, "memos_pat_test")
            .await
            .unwrap();
        assert_eq!(flavor, ApiFlavor::V1);
        let paths = hits.lock().unwrap().clone();
        assert!(paths.iter().any(|path| path.contains("/api/memos")));
        assert!(paths.iter().any(|path| path.contains("/api/v1/memos")));
    }

    #[tokio::test]
    async fn delete_retries_without_force_when_the_server_rejects_it() {
        let hits = Arc::new(Mutex::new(Vec::new()));
        let base = spawn_server(vec![(400, "{}"), (200, "{}")], hits.clone());
        delete_remote_memo(
            &test_client(),
            &base,
            ApiFlavor::V1,
            "memos_pat_test",
            "memos/abc",
        )
        .await
        .unwrap();
        let paths = hits.lock().unwrap().clone();
        assert!(paths[0].contains("DELETE") && paths[0].contains("force=true"));
        assert!(paths[1].contains("DELETE") && !paths[1].contains("force=true"));
    }

    #[tokio::test]
    async fn create_memo_posts_private_body_and_reads_name() {
        let hits = Arc::new(Mutex::new(Vec::new()));
        let bodies = Arc::new(Mutex::new(Vec::new()));
        let base = spawn_server_capturing(
            vec![(200, r#"{"name":"memos/abc123"}"#)],
            hits,
            bodies.clone(),
        );
        let (name, _) = create_memo(
            &test_client(),
            &base,
            ApiFlavor::Latest,
            "memos_pat_test",
            "note body",
            "PRIVATE",
            "",
        )
        .await
        .unwrap();
        assert_eq!(name, "memos/abc123");
        let captured = bodies.lock().unwrap().join("");
        assert!(captured.contains("\"content\":\"note body\""));
        assert!(captured.contains("\"visibility\":\"PRIVATE\""));
        assert!(!captured.contains("memos_pat_test"));
    }

    fn test_client() -> reqwest::Client {
        reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(5))
            .pool_max_idle_per_host(0)
            .build()
            .unwrap()
    }

    fn spawn_server(responses: Vec<(u16, &'static str)>, hits: Arc<Mutex<Vec<String>>>) -> String {
        spawn_server_capturing(responses, hits, Arc::new(Mutex::new(Vec::new())))
    }

    fn spawn_server_capturing(
        responses: Vec<(u16, &'static str)>,
        hits: Arc<Mutex<Vec<String>>>,
        bodies: Arc<Mutex<Vec<String>>>,
    ) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        thread::spawn(move || {
            for (status, body) in responses {
                let (mut stream, _) = listener.accept().unwrap();
                let text = read_request(&mut stream);
                if let Some(line) = text.lines().next() {
                    hits.lock().unwrap().push(line.to_string());
                }
                if let Some(index) = text.find("\r\n\r\n") {
                    bodies.lock().unwrap().push(text[index + 4..].to_string());
                }
                let header = format!(
                    "HTTP/1.1 {status} STATUS\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(header.as_bytes());
                let _ = stream.write_all(body.as_bytes());
            }
        });
        format!("http://{addr}")
    }

    fn read_request(stream: &mut TcpStream) -> String {
        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
        let mut buf = Vec::new();
        let mut tmp = [0_u8; 2048];
        loop {
            match stream.read(&mut tmp) {
                Ok(0) => break,
                Ok(n) => {
                    buf.extend_from_slice(&tmp[..n]);
                    let text = String::from_utf8_lossy(&buf);
                    if let Some(header_end) = text.find("\r\n\r\n") {
                        let body_len = text[..header_end]
                            .lines()
                            .find_map(|line| {
                                let (name, value) = line.split_once(':')?;
                                if name.eq_ignore_ascii_case("content-length") {
                                    value.trim().parse::<usize>().ok()
                                } else {
                                    None
                                }
                            })
                            .unwrap_or(0);
                        if text.len() >= header_end + 4 + body_len {
                            break;
                        }
                    }
                }
                Err(_) => break,
            }
        }
        String::from_utf8_lossy(&buf).into_owned()
    }

    /// Live smoke test against a real memos server; see scripts/memos-test-server/README.md.
    /// Run with MEMOS_TEST_URL and MEMOS_TEST_TOKEN set:
    /// `cargo test --manifest-path src-tauri/Cargo.toml live_memos_ -- --ignored --nocapture`
    #[tokio::test]
    #[ignore = "needs a live memos server (MEMOS_TEST_URL, MEMOS_TEST_TOKEN)"]
    async fn live_memos_round_trip() {
        let (Ok(base), Ok(token)) = (
            std::env::var("MEMOS_TEST_URL"),
            std::env::var("MEMOS_TEST_TOKEN"),
        ) else {
            eprintln!("MEMOS_TEST_URL / MEMOS_TEST_TOKEN not set; skipping");
            return;
        };
        let http = test_client();

        let flavor = probe(&http, &base, &token).await.expect("probe");
        eprintln!("api flavor: {}", flavor.as_str());

        let server_limits = limits::fetch(&http, &base, &token, flavor)
            .await
            .expect("limits");
        eprintln!(
            "limits: memo_content_bytes={} upload_bytes={}",
            server_limits.memo_content_bytes, server_limits.upload_bytes
        );

        let spaces = list_spaces(&http, &base, flavor, &token)
            .await
            .expect("list spaces");
        eprintln!("spaces: {}", spaces.len());

        let marker = format!("memose live smoke {}", std::process::id());
        let (name, _) = create_memo(&http, &base, flavor, &token, &marker, "PRIVATE", "")
            .await
            .expect("create memo");
        eprintln!("created {name}");

        let page = list_memos(&http, &base, flavor, &token, "")
            .await
            .expect("list memos");
        let found = page
            .memos
            .iter()
            .find(|memo| memo.name == name)
            .expect("created memo is listed");
        assert_eq!(found.content, marker);
        assert_eq!(found.visibility, "PRIVATE");

        delete_remote_memo(&http, &base, flavor, &token, &name)
            .await
            .expect("delete memo");
        let page = list_memos(&http, &base, flavor, &token, "")
            .await
            .expect("list memos after delete");
        assert!(page.memos.iter().all(|memo| memo.name != name));
    }
}
