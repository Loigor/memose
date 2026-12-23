//! The address of the model server, and what may be sent to it.

use std::net::IpAddr;

use reqwest::Url;

use crate::error::AppError;
use crate::notes::{is_offline_private, Db};

/// Host the user allowed to receive offline-only memos.
pub const LLM_PRIVATE_OK_HOST: &str = "llm_private_ok_host";

/// Trims the URL and checks its shape. Empty stays empty.
/// Credentials, queries, and fragments are refused: paths are joined after the URL, and a key belongs in the key field.
pub fn clean_base(url: &str) -> Result<String, AppError> {
    let trimmed = url.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    let lower = trimmed.to_ascii_lowercase();
    if !lower.starts_with("http://") && !lower.starts_with("https://") {
        return Err(AppError::Message(
            "model server URL must start with http:// or https://".into(),
        ));
    }
    let parsed = Url::parse(trimmed)
        .map_err(|_| AppError::Message("model server URL is not valid".into()))?;
    if parsed.host_str().is_none_or(str::is_empty) {
        return Err(AppError::Message("model server URL needs a host".into()));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(AppError::Message(
            "put the API key in the key field, not in the model server URL".into(),
        ));
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err(AppError::Message(
            "model server URL cannot have a ? or # part".into(),
        ));
    }
    Ok(trimmed.to_string())
}

/// Joins a path such as `/chat/completions` after the versioned base URL.
pub fn api_url(base: &str, path: &str) -> String {
    format!(
        "{}/{}",
        base.trim().trim_end_matches('/'),
        path.trim_start_matches('/')
    )
}

/// Ollama's own API sits beside its `/v1` compatibility prefix.
pub fn ollama_root(base: &str) -> String {
    let trimmed = base.trim().trim_end_matches('/');
    trimmed.strip_suffix("/v1").unwrap_or(trimmed).to_string()
}

/// The base URL as the HTTP client reads it. Only http and https count.
fn parse_base(base: &str) -> Option<Url> {
    let url = Url::parse(base.trim()).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

/// Host part of the base URL, without port, user info, or brackets.
/// Parsed the way the HTTP client parses it, so the shown host is the one that gets the text.
pub fn host_of(base: &str) -> String {
    parse_base(base)
        .and_then(|url| url.host_str().map(str::to_string))
        .map(|host| {
            host.trim_start_matches('[')
                .trim_end_matches(']')
                .to_ascii_lowercase()
        })
        .unwrap_or_default()
}

/// True when the server runs on this computer, so text does not leave it.
/// Only `localhost` and loopback addresses count. A name such as `127.example.com` does not.
pub fn is_local(base: &str) -> bool {
    let host = host_of(base);
    if host == "localhost" {
        return true;
    }
    match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => ip.is_loopback() || ip.is_unspecified(),
        Ok(IpAddr::V6(ip)) => {
            ip.is_loopback()
                || ip.is_unspecified()
                || ip.to_ipv4_mapped().is_some_and(|ip| ip.is_loopback())
        }
        Err(_) => false,
    }
}

/// Scheme, host, and port of the base URL, such as `https://api.openai.com`. Empty when the URL is not valid.
pub fn origin_of(base: &str) -> String {
    parse_base(base)
        .map(|url| url.origin().ascii_serialization())
        .filter(|origin| origin != "null")
        .unwrap_or_default()
}

/// True when text sent to the server cannot be read on the way: https, or a server on this computer.
pub fn is_encrypted(base: &str) -> bool {
    is_local(base) || parse_base(base).is_some_and(|url| url.scheme() == "https")
}

/// True when an offline-only memo may go to the server: it runs on this computer,
/// or the user allowed this exact origin. A host allowed over https is not allowed over http.
pub fn may_send_offline_private(base: &str, allowed: Option<&str>) -> bool {
    if is_local(base) {
        return true;
    }
    let origin = origin_of(base);
    !origin.is_empty() && allowed.map(str::trim) == Some(origin.as_str())
}

/// True when this memo may not go to `base`: it is offline-only and the server is neither on this
/// computer nor the origin the user allowed. This is the one rule for every path that sends memo
/// text or audio to a server: model prompts, dictation polish, and speech servers.
/// The memo counts as offline-only when its stored audience or the audience the window shows says so,
/// so a new memo, or one whose audience is still being saved, is covered too.
pub fn refuses_offline_private(
    db: &Db,
    base: &str,
    note_id: Option<&str>,
    shown: Option<&str>,
) -> Result<bool, AppError> {
    let stored = db.audience_of(note_id.unwrap_or_default())?;
    let offline = is_offline_private(&stored) || shown.is_some_and(is_offline_private);
    Ok(offline && !may_send_offline_private(base, db.get_meta(LLM_PRIVATE_OK_HOST)?.as_deref()))
}

/// Stops an offline-only memo from leaving this computer unless the user allowed this model server.
pub fn check_offline_private(
    db: &Db,
    base: &str,
    note_id: &str,
    shown: Option<&str>,
) -> Result<(), AppError> {
    if refuses_offline_private(db, base, Some(note_id), shown)? {
        return Err(AppError::Message(format!(
            "this memo is kept on this computer only. Allow sending it to {} first",
            host_of(base)
        )));
    }
    Ok(())
}

/// The same rule for a speech server. The user can allow only the model server, so the way out
/// for a speech server on another computer is the built-in recognizer.
pub fn check_offline_private_speech(
    db: &Db,
    base: &str,
    note_id: Option<&str>,
    shown: Option<&str>,
) -> Result<(), AppError> {
    if refuses_offline_private(db, base, note_id, shown)? {
        return Err(AppError::Message(format!(
            "this memo is kept on this computer only, so it is not sent to the speech server {}. Use the built-in recognizer or a server on this computer",
            host_of(base)
        )));
    }
    Ok(())
}

/// Refuses to send an API key over plain http to another computer.
pub fn check_key_transport(base: &str, key: Option<&str>) -> Result<(), AppError> {
    let has_key = key.is_some_and(|key| !key.trim().is_empty());
    if has_key && !is_encrypted(base) {
        return Err(AppError::Message(
            "the API key is sent only over https. Use an https:// URL, or remove the key".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_join_after_the_versioned_base() {
        assert_eq!(
            api_url("https://api.openai.com/v1", "/chat/completions"),
            "https://api.openai.com/v1/chat/completions"
        );
        assert_eq!(
            api_url("https://api.groq.com/openai/v1/", "models"),
            "https://api.groq.com/openai/v1/models"
        );
        assert_eq!(
            api_url("http://localhost:11434/v1", "chat/completions"),
            "http://localhost:11434/v1/chat/completions"
        );
    }

    #[test]
    fn ollama_root_drops_the_compatibility_prefix() {
        assert_eq!(
            ollama_root("http://localhost:11434/v1/"),
            "http://localhost:11434"
        );
        assert_eq!(ollama_root("http://box:11434"), "http://box:11434");
    }

    #[test]
    fn loopback_hosts_are_local() {
        assert!(is_local("http://localhost:11434/v1"));
        assert!(is_local("http://127.0.0.1:1234/v1"));
        assert!(is_local("http://[::1]:8080/v1"));
        assert!(!is_local("https://api.openai.com/v1"));
        assert!(!is_local("https://localhost.example.com/v1"));
        assert!(!is_local("https://127.example.com/v1"));
        assert!(!is_local("https://127.0.0.1.nip.io/v1"));
        assert!(is_local("http://0.0.0.0:8000/v1"));
        assert_eq!(
            host_of("https://user:pw@Api.Groq.com:443/openai/v1"),
            "api.groq.com"
        );
    }

    #[test]
    fn base_url_needs_a_scheme() {
        assert_eq!(clean_base("  ").unwrap(), "");
        assert_eq!(
            clean_base("http://localhost:11434/v1/").unwrap(),
            "http://localhost:11434/v1"
        );
        assert!(clean_base("localhost:11434").is_err());
        assert!(clean_base("HTTPS://api.openai.com/v1").is_ok());
    }

    #[test]
    fn base_url_refuses_credentials_queries_and_missing_hosts() {
        assert!(clean_base("https://user:sk-secret@api.example.com/v1").is_err());
        assert!(clean_base("https://api.example.com/v1?key=sk-secret").is_err());
        assert!(clean_base("https://api.example.com/v1#x").is_err());
        assert!(clean_base("http://").is_err());
        assert!(clean_base("http://exa mple.com").is_err());
    }

    #[test]
    fn hostnames_that_look_local_are_not_local() {
        assert!(!is_local("http://127.attacker.example/v1"));
        assert!(!is_local("http://127.0.0.1.attacker.example/v1"));
        assert!(!is_local("http://localhost.attacker.example/v1"));
        assert!(!is_local("http://localhost@attacker.example/v1"));
        assert!(!is_local("not a url"));
        assert!(!is_local("ftp://localhost/v1"));
    }

    #[test]
    fn host_check_reads_the_url_like_the_http_client() {
        // A backslash ends the authority for http URLs, so the request goes to attacker.example.
        let tricky = "http://attacker.example\\@localhost:11434/v1";
        assert_eq!(host_of(tricky), "attacker.example");
        assert!(!is_local(tricky));
        assert_eq!(host_of("http://[::1]:8080/v1"), "::1");
    }

    #[test]
    fn loopback_addresses_in_any_spelling_are_local() {
        assert!(is_local("http://127.1:11434/v1"));
        assert!(is_local("http://0.0.0.0:11434/v1"));
        assert!(is_local("http://[::ffff:127.0.0.1]:11434/v1"));
        assert!(is_local("http://LOCALHOST:11434/v1"));
    }

    #[test]
    fn origin_keeps_scheme_host_and_port() {
        assert_eq!(
            origin_of("https://api.openai.com/v1"),
            "https://api.openai.com"
        );
        assert_eq!(origin_of("http://box.lan:11434/v1"), "http://box.lan:11434");
        assert_eq!(
            origin_of("https://api.openai.com:443/v1"),
            "https://api.openai.com"
        );
        assert_eq!(origin_of("nonsense"), "");
    }

    #[test]
    fn offline_memos_go_only_to_an_allowed_origin() {
        let remote = "https://api.example.com/v1";
        assert!(!may_send_offline_private(remote, None));
        assert!(!may_send_offline_private(remote, Some("")));
        // A value stored by older versions held only the host.
        assert!(!may_send_offline_private(remote, Some("api.example.com")));
        assert!(may_send_offline_private(
            remote,
            Some("https://api.example.com")
        ));
        // Allowing https does not allow plain http or another port.
        assert!(!may_send_offline_private(
            "http://api.example.com/v1",
            Some("https://api.example.com")
        ));
        assert!(!may_send_offline_private(
            "https://api.example.com:8443/v1",
            Some("https://api.example.com")
        ));
        assert!(may_send_offline_private("http://localhost:11434/v1", None));
        assert!(!may_send_offline_private("nonsense", Some("")));
    }

    #[test]
    fn the_key_never_travels_over_plain_http_to_another_computer() {
        assert!(check_key_transport("http://box.lan:11434/v1", Some("sk-1")).is_err());
        assert!(check_key_transport("http://box.lan:11434/v1", None).is_ok());
        assert!(check_key_transport("http://box.lan:11434/v1", Some("  ")).is_ok());
        assert!(check_key_transport("https://api.openai.com/v1", Some("sk-1")).is_ok());
        assert!(check_key_transport("http://localhost:1234/v1", Some("sk-1")).is_ok());
        assert!(!is_encrypted("http://box.lan/v1"));
        assert!(is_encrypted("https://box.lan/v1"));
    }

    #[test]
    fn offline_memos_are_checked_in_the_backend() {
        let db = Db::open_memory().unwrap();
        let remote = "https://api.example.com/v1";
        db.set_meta(crate::notes::MEMO_VISIBILITY, "OFFLINE_PRIVATE")
            .unwrap();
        // A memo not placed yet gets the default audience.
        assert!(check_offline_private(&db, remote, "draft", None).is_err());
        assert!(check_offline_private(&db, "http://localhost:11434/v1", "draft", None).is_ok());
        db.set_meta(LLM_PRIVATE_OK_HOST, "https://api.example.com")
            .unwrap();
        assert!(check_offline_private(&db, remote, "draft", None).is_ok());
        assert!(check_offline_private(&db, "https://other.example/v1", "draft", None).is_err());

        db.set_meta(crate::notes::MEMO_VISIBILITY, "PRIVATE")
            .unwrap();
        db.clear_meta(LLM_PRIVATE_OK_HOST).unwrap();
        assert!(check_offline_private(&db, remote, "draft", None).is_ok());
        // The audience the window shows counts too.
        assert!(check_offline_private(&db, remote, "draft", Some("OFFLINE_PRIVATE")).is_err());
        assert!(check_offline_private(&db, remote, "draft", Some("PUBLIC")).is_ok());
    }

    #[test]
    fn a_stored_offline_audience_wins_over_the_window() {
        let db = Db::open_memory().unwrap();
        let note = db.upsert_draft("secret").unwrap().unwrap();
        db.finalize_content("secret").unwrap();
        db.set_audience(&note.id, "OFFLINE_PRIVATE", "").unwrap();
        let remote = "https://api.example.com/v1";
        assert!(check_offline_private(&db, remote, &note.id, Some("PUBLIC")).is_err());
        db.set_audience(&note.id, "PRIVATE", "").unwrap();
        assert!(check_offline_private(&db, remote, &note.id, Some("PRIVATE")).is_ok());
    }

    #[test]
    fn speech_servers_follow_the_same_offline_rule() {
        let db = Db::open_memory().unwrap();
        let remote = "https://speech.example.com/v1";
        db.set_meta(crate::notes::MEMO_VISIBILITY, "OFFLINE_PRIVATE")
            .unwrap();
        // A memo that is not stored yet, with or without an id, gets the default audience.
        let refused = check_offline_private_speech(&db, remote, None, None).unwrap_err();
        assert!(
            refused.to_string().contains("speech.example.com"),
            "{refused}"
        );
        assert!(check_offline_private_speech(&db, remote, Some("draft"), None).is_err());
        assert!(
            check_offline_private_speech(&db, "http://localhost:5092/v1", Some("draft"), None)
                .is_ok()
        );
        // The origin the user allowed for the model server also covers a speech server there.
        db.set_meta(LLM_PRIVATE_OK_HOST, "https://speech.example.com")
            .unwrap();
        assert!(check_offline_private_speech(&db, remote, None, None).is_ok());
        assert!(
            check_offline_private_speech(&db, "http://speech.example.com/v1", None, None).is_err()
        );
        db.clear_meta(LLM_PRIVATE_OK_HOST).unwrap();
        db.set_meta(crate::notes::MEMO_VISIBILITY, "PRIVATE")
            .unwrap();
        assert!(check_offline_private_speech(&db, remote, None, None).is_ok());
        assert!(check_offline_private_speech(&db, remote, None, Some("OFFLINE_PRIVATE")).is_err());
    }
}
