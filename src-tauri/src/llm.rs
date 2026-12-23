//! Chat model edits through an OpenAI-compatible server.
//!
//! The base URL carries the version prefix, such as `https://api.openai.com/v1`
//! or `http://localhost:11434/v1`. Paths are joined after it.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::error::AppError;
use crate::notes::Db;

mod chat;
mod server;

pub use chat::{add, check_prompt, finish, history, mark, ChatEntry, Turn, RUNNING};
use server::ollama_root;
pub use server::{
    api_url, check_key_transport, check_offline_private, check_offline_private_speech, clean_base,
    host_of, is_encrypted, is_local, origin_of, LLM_PRIVATE_OK_HOST,
};

pub const LLM_ENABLED: &str = "llm_enabled";
pub const LLM_BASE_URL: &str = "llm_base_url";
pub const LLM_MODEL: &str = "llm_model";
pub const LLM_PRESETS: &str = "llm_presets";
/// Local models on a CPU can take minutes for a long memo.
const CHAT_TIMEOUT: Duration = Duration::from_secs(360);
const MODELS_TIMEOUT: Duration = Duration::from_secs(8);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Largest answer or model list read from the server.
const MAX_REPLY_BYTES: usize = 8 * 1024 * 1024;
/// Largest error body read from the server. Only its start is shown.
pub(crate) const MAX_ERROR_BYTES: usize = 64 * 1024;
const MAX_PRESETS: usize = 12;

const ROLE: &str = "You are an assistant built into a note-taking app. The user is looking at a note and sends a request. Reply in the language of the request unless it asks for another one.";
const ASK_RULES: &str = "Answer the request directly and briefly. Use the note as context. If the note does not hold the answer, use your general knowledge. Do not repeat or rewrite the note.";
const EMPTY_CLASSIFY_RULES: &str = "A user of a note-taking app sends a request while their note is still empty. Decide whether the request asks you to write text that belongs in the note.\nYES: write, draft, compose, or generate something, such as a poem, a story, a letter, an email, a list, a plan, or a template.\nNO: a question, an explanation, an opinion, or a short fact to read and not keep.\nReply with exactly one word: YES or NO.";
const CLASSIFY_RULES: &str = "A user of a note-taking app sends a request about their note. Decide whether the request asks to change the text of the note itself.\nYES: rewrite, fix, correct, translate, reformat, shorten, extend, sort, reorder, or add or remove something in the note.\nNO: a question, a count, an explanation, a summary, an opinion, a list of items taken from the note, or writing something new.\nReply with exactly one word: YES or NO.";
const HISTORY_RULES: &str = "Earlier requests in this chat and your replies come first, for reference. The note may have changed since then. The last message holds the note as it is now and the request to answer.";
const CLASSIFY_TIMEOUT: Duration = Duration::from_secs(30);

/// The part of the note a request can replace.
fn subject(selected: bool) -> &'static str {
    if selected {
        "selected part"
    } else {
        "note"
    }
}

/// A note with no text yet. A request on it asks for new text or general knowledge.
fn is_empty_note(text: &str, context: Option<&str>) -> bool {
    context.is_none() && text.trim().is_empty()
}

fn system_prompt(mode: Mode, selected: bool, empty: bool) -> String {
    let what = subject(selected);
    let rules = match mode {
        Mode::Ask if empty => "The note is empty. Answer the request directly from your general knowledge, or write what it asks for.".to_string(),
        Mode::Ask => ASK_RULES.to_string(),
        Mode::Edit if empty => "The note is empty. Write the text the request asks for, to become the content of the note. Reply with that text only: no introduction, no explanation, no code fence. Use markdown where it helps.".to_string(),
        Mode::Edit => format!(
            "The request asks you to change the {what}. Reply with the complete revised {what} and nothing else: no introduction, no explanation, no code fence. Keep the markdown formatting, and keep everything the request does not ask to change."
        ),
        // `Auto` is settled by `wants_edit` before the prompt is built.
        Mode::Auto => ASK_RULES.to_string(),
    };
    format!("{ROLE}\n{rules}")
}

/// The note first and the request last, so the model answers the request instead of continuing the note.
fn user_prompt(instruction: &str, text: &str, context: Option<&str>) -> String {
    let request = instruction.trim();
    match context {
        Some(note) => format!(
            "<note>\n{note}\n</note>\n\n<selected>\n{text}\n</selected>\n\nThe request is about the selected part of the note.\n\nRequest: {request}"
        ),
        None if text.trim().is_empty() => format!("The note is empty.\n\nRequest: {request}"),
        None => format!("<note>\n{text}\n</note>\n\nRequest: {request}"),
    }
}

/// What a prompt is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// The model decides from the instruction.
    #[default]
    Auto,
    /// A question about the memo. The memo is not changed.
    Ask,
    /// A rewrite of the memo, reviewed as a diff.
    Edit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplyKind {
    Answer,
    Edit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub kind: ReplyKind,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Preset {
    pub name: String,
    pub instruction: String,
    #[serde(default)]
    pub mode: Mode,
}

pub fn default_presets() -> Vec<Preset> {
    let preset = |name: &str, mode: Mode, instruction: &str| Preset {
        name: name.into(),
        instruction: instruction.into(),
        mode,
    };
    vec![
        preset(
            "Summarize",
            Mode::Ask,
            "Summarize the text in a few short bullet points. Use the language of the text.",
        ),
        preset(
            "Action items",
            Mode::Ask,
            "List the action items from the text as a markdown task list (`- [ ] item`). Name the owner and date when the text gives them. Use the language of the text.",
        ),
        preset(
            "Clean up wording",
            Mode::Edit,
            "Fix spelling, grammar, and punctuation. Keep the meaning, the structure, and the language. Change as little as possible.",
        ),
    ]
}

pub fn presets(db: &Db) -> Result<Vec<Preset>, AppError> {
    let stored = db
        .get_meta(LLM_PRESETS)?
        .and_then(|raw| serde_json::from_str::<Vec<Preset>>(&raw).ok());
    Ok(stored.unwrap_or_else(default_presets))
}

pub fn store_presets(db: &Db, presets: &[Preset]) -> Result<(), AppError> {
    let clean: Vec<Preset> = presets
        .iter()
        .map(|preset| Preset {
            name: preset.name.trim().chars().take(40).collect(),
            instruction: preset.instruction.trim().chars().take(2000).collect(),
            mode: preset.mode,
        })
        .filter(|preset| !preset.name.is_empty() && !preset.instruction.is_empty())
        .take(MAX_PRESETS)
        .collect();
    let raw = serde_json::to_string(&clean)
        .map_err(|err| AppError::Message(format!("could not store presets: {err}")))?;
    db.set_meta(LLM_PRESETS, &raw)
}

/// HTTP client for model servers. It does not follow redirects, so text and key go only to the host the user set.
pub fn client() -> reqwest::Result<reqwest::Client> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(CHAT_TIMEOUT)
        .user_agent(concat!("memose/", env!("CARGO_PKG_VERSION")))
        .build()
}

fn with_key(request: reqwest::RequestBuilder, key: Option<&str>) -> reqwest::RequestBuilder {
    match key.map(str::trim).filter(|key| !key.is_empty()) {
        Some(key) => request.bearer_auth(key),
        None => request,
    }
}

fn too_big() -> AppError {
    AppError::Message("the model server sent too much data".into())
}

/// Reads the body, stopping once it passes `limit` bytes.
pub(crate) async fn read_capped(
    mut response: reqwest::Response,
    limit: usize,
) -> Result<Vec<u8>, AppError> {
    if response
        .content_length()
        .is_some_and(|length| length > limit as u64)
    {
        return Err(too_big());
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|err| unreachable(&err))? {
        if body.len() + chunk.len() > limit {
            return Err(too_big());
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

async fn read_json(response: reqwest::Response, limit: usize) -> Result<Value, AppError> {
    let body = read_capped(response, limit).await?;
    serde_json::from_slice(&body)
        .map_err(|_| AppError::Message("the model server sent an unreadable answer".into()))
}

/// Hides the key if the server echoes it back.
pub(crate) fn redact(text: &str, key: Option<&str>) -> String {
    match key.map(str::trim).filter(|key| key.len() >= 4) {
        Some(key) => text.replace(key, "[key]"),
        None => text.to_string(),
    }
}

/// Error text from a failed call. The body is cut short and never holds the key.
async fn failure(response: reqwest::Response, key: Option<&str>) -> AppError {
    let status = response.status().as_u16();
    let body = read_capped(response, MAX_ERROR_BYTES)
        .await
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .unwrap_or_default();
    error_text(status, &body, key)
}

fn error_text(status: u16, body: &str, key: Option<&str>) -> AppError {
    let detail = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|value| {
            let error = value.get("error")?;
            error
                .get("message")
                .and_then(Value::as_str)
                .or_else(|| error.as_str())
                .map(str::to_string)
        })
        .unwrap_or_else(|| body.to_string());
    let detail = redact(&detail, key);
    let detail: String = detail.trim().chars().take(300).collect();
    if detail.is_empty() {
        AppError::Message(format!("model server returned {status}"))
    } else {
        AppError::Message(format!("model server returned {status}: {detail}"))
    }
}

fn unreachable(err: &reqwest::Error) -> AppError {
    if err.is_timeout() {
        AppError::Message("the model server took too long to answer".into())
    } else if err.is_connect() {
        AppError::Message("could not reach the model server".into())
    } else {
        AppError::Message("the request to the model server failed".into())
    }
}

/// One system message and one user message, for helpers outside the memo chat.
/// Returns the model's text as it came.
pub async fn complete(
    http: &reqwest::Client,
    base: &str,
    key: Option<&str>,
    model: &str,
    system: &str,
    user: &str,
    timeout: Duration,
) -> Result<String, AppError> {
    check_key_transport(base, key)?;
    let body = json!({
        "model": model,
        "stream": false,
        "messages": [
            { "role": "system", "content": system },
            { "role": "user", "content": user },
        ],
    });
    let request = http
        .post(api_url(base, "chat/completions"))
        .timeout(timeout)
        .json(&body);
    let response = with_key(request, key)
        .send()
        .await
        .map_err(|err| unreachable(&err))?;
    if !response.status().is_success() {
        return Err(failure(response, key).await);
    }
    let payload = read_json(response, MAX_REPLY_BYTES).await?;
    Ok(payload
        .pointer("/choices/0/message/content")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string())
}

/// Asks the model whether a request wants the note changed. One short call without the note.
/// It sets no token limit or temperature: reasoning models need room to think before the word,
/// and some hosted models reject those fields.
/// Any failure or unclear reply counts as no, so an `Auto` prompt never replaces the memo by accident.
async fn wants_edit(
    http: &reqwest::Client,
    base: &str,
    key: Option<&str>,
    model: &str,
    instruction: &str,
    empty: bool,
) -> bool {
    let (rules, question) = if empty {
        (
            EMPTY_CLASSIFY_RULES,
            "Does it ask for text to put in the note? YES or NO.",
        )
    } else {
        (
            CLASSIFY_RULES,
            "Does it ask to change the note's text? YES or NO.",
        )
    };
    let body = json!({
        "model": model,
        "stream": false,
        "messages": [
            { "role": "system", "content": rules },
            { "role": "user", "content": format!("Request: {}\n\n{question}", instruction.trim()) },
        ],
    });
    let request = http
        .post(api_url(base, "chat/completions"))
        .timeout(CLASSIFY_TIMEOUT)
        .json(&body);
    let Ok(response) = with_key(request, key).send().await else {
        return false;
    };
    if !response.status().is_success() {
        return false;
    }
    let Ok(payload) = read_json(response, MAX_ERROR_BYTES).await else {
        return false;
    };
    payload
        .pointer("/choices/0/message/content")
        .and_then(Value::as_str)
        .is_some_and(says_yes)
}

fn says_yes(reply: &str) -> bool {
    let word: String = clean_answer(reply, "")
        .chars()
        .skip_while(|ch| !ch.is_ascii_alphabetic())
        .take_while(char::is_ascii_alphabetic)
        .collect();
    word.eq_ignore_ascii_case("yes")
}

fn messages(
    mode: Mode,
    instruction: &str,
    text: &str,
    context: Option<&str>,
    history: &[Turn],
) -> Vec<Value> {
    let mut system = system_prompt(mode, context.is_some(), is_empty_note(text, context));
    if !history.is_empty() {
        system = format!("{system}\n{HISTORY_RULES}");
    }
    let mut out = vec![json!({ "role": "system", "content": system })];
    for turn in history {
        out.push(json!({ "role": "user", "content": format!("Request: {}", turn.request) }));
        out.push(json!({ "role": "assistant", "content": turn.reply }));
    }
    out.push(json!({ "role": "user", "content": user_prompt(instruction, text, context) }));
    out
}

/// One prompt. `Auto` first asks the model whether the request is an edit.
/// `text` is what the request is about: the whole note, or the selected part with the whole note as `context`.
#[allow(clippy::too_many_arguments)]
pub async fn ask(
    http: &reqwest::Client,
    base: &str,
    key: Option<&str>,
    model: &str,
    mode: Mode,
    instruction: &str,
    text: &str,
    context: Option<&str>,
    history: &[Turn],
) -> Result<Reply, AppError> {
    check_key_transport(base, key)?;
    let mode = match mode {
        Mode::Auto
            if wants_edit(
                http,
                base,
                key,
                model,
                instruction,
                is_empty_note(text, context),
            )
            .await =>
        {
            Mode::Edit
        }
        Mode::Auto => Mode::Ask,
        fixed => fixed,
    };
    let body = json!({
        "model": model,
        "stream": false,
        "messages": messages(mode, instruction, text, context, history),
    });
    let request = http
        .post(api_url(base, "chat/completions"))
        .timeout(CHAT_TIMEOUT)
        .json(&body);
    let response = with_key(request, key)
        .send()
        .await
        .map_err(|err| unreachable(&err))?;
    if !response.status().is_success() {
        return Err(failure(response, key).await);
    }
    let payload = read_json(response, MAX_REPLY_BYTES).await?;
    let cut_off = payload
        .pointer("/choices/0/finish_reason")
        .and_then(Value::as_str)
        == Some("length");
    if mode == Mode::Edit && cut_off {
        // The edit replaces the text, so taking half of it would lose the rest.
        return Err(AppError::Message(
            "the model stopped before the end of the text. Select a shorter part, or raise the model's output or context limit".into(),
        ));
    }
    let raw = payload
        .pointer("/choices/0/message/content")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let reply = read_reply(mode, raw, text);
    if reply.text.is_empty() {
        return Err(AppError::Message("the model returned no text".into()));
    }
    Ok(reply)
}

/// Sorts the model's text into an answer or an edit. `Auto` is settled before this and counts as an answer.
pub fn read_reply(mode: Mode, raw: &str, source: &str) -> Reply {
    let kind = if mode == Mode::Edit {
        ReplyKind::Edit
    } else {
        ReplyKind::Answer
    };
    Reply {
        kind,
        text: clean_answer(raw, source),
    }
}

/// Removes a leading reasoning block and a code fence the model wrapped around the whole answer.
/// The indentation of the first line stays when `source` starts with one.
pub fn clean_answer(raw: &str, source: &str) -> String {
    let mut text = raw.trim();
    let mut whole = raw;
    if let Some(rest) = text.strip_prefix("<think>") {
        if let Some((_, after)) = rest.split_once("</think>") {
            text = after.trim();
            whole = after;
        }
    }
    if source.starts_with([' ', '\t']) && !text.starts_with("```") {
        let blank = whole.len() - whole.trim_start().len();
        let line = whole[..blank].rfind('\n').map_or(0, |at| at + 1);
        text = whole[line..].trim_end();
    }
    if !source.trim_start().starts_with("```") {
        if let Some(inner) = unwrap_fence(text) {
            text = inner;
        }
    }
    text.trim_matches('\n').trim_end().to_string()
}

fn unwrap_fence(text: &str) -> Option<&str> {
    let rest = text.strip_prefix("```")?;
    let (info, body) = rest.split_once('\n')?;
    if info.contains('`') {
        return None;
    }
    let inner = body.trim_end().strip_suffix("```")?;
    if inner
        .lines()
        .any(|line| line.trim_start().starts_with("```"))
    {
        return None;
    }
    Some(inner.trim_end_matches('\n'))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelList {
    pub models: Vec<String>,
    /// The server is Ollama, so missing models can be pulled by name.
    pub ollama: bool,
}

/// Model ids from `GET {base}/models`, plus whether the server is Ollama.
pub async fn list_models(
    http: &reqwest::Client,
    base: &str,
    key: Option<&str>,
) -> Result<ModelList, AppError> {
    check_key_transport(base, key)?;
    let request = http.get(api_url(base, "models")).timeout(MODELS_TIMEOUT);
    let response = with_key(request, key)
        .send()
        .await
        .map_err(|err| unreachable(&err))?;
    if !response.status().is_success() {
        return Err(failure(response, key).await);
    }
    let payload = read_json(response, MAX_REPLY_BYTES).await?;
    let models = parse_models(&payload);
    let version = format!("{}/api/version", ollama_root(base));
    let ollama = match http.get(version).timeout(MODELS_TIMEOUT).send().await {
        Ok(response) if response.status().is_success() => read_json(response, MAX_ERROR_BYTES)
            .await
            .is_ok_and(|value| value.get("version").is_some()),
        _ => false,
    };
    Ok(ModelList { models, ollama })
}

pub fn parse_models(payload: &Value) -> Vec<String> {
    let items = payload
        .get("data")
        .or_else(|| payload.get("models"))
        .and_then(Value::as_array);
    let mut models: Vec<String> = items
        .into_iter()
        .flatten()
        .filter_map(|item| {
            item.get("id")
                .or_else(|| item.get("name"))
                .and_then(Value::as_str)
                .or_else(|| item.as_str())
        })
        .filter(|id| !id.is_empty())
        .map(str::to_string)
        .collect();
    models.sort();
    models.dedup();
    models
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_hide_an_echoed_key_and_stay_short() {
        let body = r#"{"error":{"message":"Incorrect API key provided: sk-secret-123"}}"#;
        let text = error_text(401, body, Some("sk-secret-123")).to_string();
        assert!(!text.contains("sk-secret-123"), "{text}");
        assert!(text.contains("[key]"));
        let long = "x".repeat(5000);
        assert!(error_text(500, &long, None).to_string().len() < 400);
    }

    /// Serves one canned HTTP response on a loopback port. Returns the base URL and the request it got.
    fn serve_once(response: String) -> (String, std::thread::JoinHandle<String>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/v1", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_millis(300)))
                .unwrap();
            let mut request = Vec::new();
            let mut buf = [0u8; 4096];
            while let Ok(read) = stream.read(&mut buf) {
                if read == 0 {
                    break;
                }
                request.extend_from_slice(&buf[..read]);
            }
            let _ = stream.write_all(response.as_bytes());
            String::from_utf8_lossy(&request).into_owned()
        });
        (base, handle)
    }

    fn reply_json(status: &str, body: &str) -> String {
        format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    }

    #[tokio::test]
    async fn redirects_are_not_followed() {
        let (target, hit) = serve_once(reply_json("200 OK", r#"{"choices":[]}"#));
        let (base, _) = serve_once(format!(
            "HTTP/1.1 307 Temporary Redirect\r\nLocation: {target}/chat/completions\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        ));
        let http = client().unwrap();
        let err = ask(
            &http,
            &base,
            None,
            "m",
            Mode::Ask,
            "Hi",
            "secret memo",
            None,
            &[],
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains("307"), "{err}");
        // Nothing reached the redirect target. Connecting once more frees its thread.
        let _ = std::net::TcpStream::connect(
            target.trim_start_matches("http://").trim_end_matches("/v1"),
        );
        assert!(!hit.join().unwrap().contains("secret memo"));
    }

    #[tokio::test]
    async fn a_reply_is_read_and_the_key_goes_in_the_header() {
        let (base, seen) = serve_once(reply_json(
            "200 OK",
            r#"{"choices":[{"message":{"content":"Two tasks."}}]}"#,
        ));
        let http = client().unwrap();
        let reply = ask(
            &http,
            &base,
            Some("sk-local"),
            "m",
            Mode::Ask,
            "How many?",
            "- a\n- b",
            None,
            &[],
        )
        .await
        .unwrap();
        assert_eq!(reply.text, "Two tasks.");
        let request = seen.join().unwrap();
        assert!(
            request.contains("authorization: Bearer sk-local")
                || request.contains("Authorization: Bearer sk-local")
        );
    }

    #[tokio::test]
    async fn an_oversized_body_is_refused() {
        let body = "x".repeat(200);
        // No length header, so the limit is checked while reading.
        let (base, _) = serve_once(format!(
            "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{body}"
        ));
        let http = client().unwrap();
        let response = http.get(api_url(&base, "models")).send().await.unwrap();
        let err = read_capped(response, 100).await.unwrap_err();
        assert!(err.to_string().contains("too much"), "{err}");

        let (base, _) = serve_once(reply_json("200 OK", &body));
        let response = http.get(api_url(&base, "models")).send().await.unwrap();
        assert!(read_capped(response, 100).await.is_err());
    }

    #[tokio::test]
    async fn a_server_error_does_not_echo_the_key() {
        let (base, _) = serve_once(reply_json(
            "401 Unauthorized",
            r#"{"error":{"message":"bad key sk-local-9"}}"#,
        ));
        let http = client().unwrap();
        let err = ask(
            &http,
            &base,
            Some("sk-local-9"),
            "m",
            Mode::Ask,
            "Hi",
            "memo",
            None,
            &[],
        )
        .await
        .unwrap_err()
        .to_string();
        assert!(err.contains("401") && !err.contains("sk-local-9"), "{err}");
    }

    #[tokio::test]
    async fn an_edit_that_was_cut_off_is_not_offered() {
        let cut = r#"{"choices":[{"message":{"content":"first half"},"finish_reason":"length"}]}"#;
        for (mode, offered) in [(Mode::Edit, false), (Mode::Ask, true)] {
            let (base, server) = serve_once(reply_json("200 OK", cut));
            let http = client().unwrap();
            let reply = ask(
                &http,
                &base,
                None,
                "m",
                mode,
                "Fix typos",
                "first half and second half",
                None,
                &[],
            )
            .await;
            server.join().unwrap();
            assert_eq!(reply.is_ok(), offered, "{mode:?}: {reply:?}");
        }
    }

    #[test]
    fn an_edit_keeps_the_indentation_of_its_first_line() {
        let edit = |raw: &str, source: &str| read_reply(Mode::Edit, raw, source).text;
        assert_eq!(edit("\n    let a = 1;\n", "    let a=1;"), "    let a = 1;");
        assert_eq!(
            edit("<think>hm</think>\n\tone\n\ttwo", "\tone"),
            "\tone\n\ttwo"
        );
        assert_eq!(edit(" Text", "text"), "Text");
        assert_eq!(edit("```\n  a\n```", "  b"), "  a");
    }

    #[test]
    fn answer_loses_reasoning_and_an_outer_fence() {
        assert_eq!(
            clean_answer("<think>hmm</think>\n\nHello there", "hello"),
            "Hello there"
        );
        assert_eq!(
            clean_answer("```markdown\n- one\n- two\n```", "one two"),
            "- one\n- two"
        );
    }

    #[test]
    fn answer_keeps_fences_that_belong_to_the_text() {
        let two = "```js\na\n```\ntext\n```js\nb\n```";
        assert_eq!(clean_answer(two, "plain"), two);
        let code = "```js\nlet a = 1;\n```";
        assert_eq!(clean_answer(code, "```js\nvar a = 1\n```"), code);
    }

    #[test]
    fn only_a_clear_yes_makes_an_auto_prompt_an_edit() {
        assert!(says_yes("YES"));
        assert!(says_yes(" **Yes.**"));
        assert!(says_yes("<think>fix is a change</think>yes"));
        assert!(!says_yes("NO"));
        assert!(!says_yes("Yesterday"));
        assert!(!says_yes("count"));
        assert!(!says_yes(""));
    }

    #[test]
    fn a_fixed_mode_decides_the_kind() {
        let asked = read_reply(Mode::Ask, "It says <revised> once.", "note");
        assert_eq!(asked.kind, ReplyKind::Answer);
        let auto = read_reply(Mode::Auto, "There are 3 tasks.", "- a");
        assert_eq!(auto.kind, ReplyKind::Answer);
        let edited = read_reply(Mode::Edit, "Answer the phone.", "answer teh phone");
        assert_eq!(edited.kind, ReplyKind::Edit);
        assert_eq!(edited.text, "Answer the phone.");
        let xml = read_reply(
            Mode::Edit,
            "intro\n<revised>\nbody",
            "intro\n<revised>\nbdy",
        );
        assert_eq!(xml.text, "intro\n<revised>\nbody");
    }

    #[test]
    fn the_request_comes_after_the_note() {
        let whole = user_prompt(" How many tasks? ", "- a\n- b", None);
        assert!(whole.starts_with("<note>\n- a\n- b\n</note>"));
        assert!(whole.ends_with("Request: How many tasks?"));
        let part = user_prompt("Fix it", "- b", Some("- a\n- b"));
        assert!(part.contains("<selected>\n- b\n</selected>"));
        assert!(part.ends_with("Request: Fix it"));
        assert!(system_prompt(Mode::Edit, true, false).contains("revised selected part"));
        assert!(
            system_prompt(Mode::Ask, false, false).contains("Do not repeat or rewrite the note")
        );
    }

    #[test]
    fn an_empty_note_asks_for_new_text() {
        let prompt = user_prompt("Write me a poem", "  \n", None);
        assert_eq!(prompt, "The note is empty.\n\nRequest: Write me a poem");
        assert!(is_empty_note("", None));
        assert!(!is_empty_note("", Some("whole note")));
        assert!(
            system_prompt(Mode::Edit, false, true).contains("Write the text the request asks for")
        );
        let sent = messages(Mode::Edit, "Write me a poem", "", None, &[]);
        assert!(sent[0]["content"]
            .as_str()
            .unwrap()
            .contains("The note is empty"));
    }

    #[test]
    fn stored_presets_without_a_mode_are_auto() {
        let parsed: Vec<Preset> =
            serde_json::from_str(r#"[{"name":"Old","instruction":"Do it."}]"#).unwrap();
        assert_eq!(parsed[0].mode, Mode::Auto);
    }

    #[test]
    fn model_ids_come_from_openai_and_ollama_shapes() {
        let openai = json!({ "data": [{ "id": "gpt-4o-mini" }, { "id": "gpt-4o" }] });
        assert_eq!(parse_models(&openai), vec!["gpt-4o", "gpt-4o-mini"]);
        let ollama = json!({ "models": [{ "name": "qwen2.5:7b" }] });
        assert_eq!(parse_models(&ollama), vec!["qwen2.5:7b"]);
        assert!(parse_models(&json!({})).is_empty());
    }

    #[test]
    fn stored_presets_drop_empty_rows() {
        let db = Db::open_memory().unwrap();
        assert_eq!(presets(&db).unwrap(), default_presets());
        store_presets(
            &db,
            &[
                Preset {
                    name: " Shorten ".into(),
                    instruction: "Make it shorter.".into(),
                    mode: Mode::Edit,
                },
                Preset {
                    name: String::new(),
                    instruction: "x".into(),
                    mode: Mode::Auto,
                },
            ],
        )
        .unwrap();
        let stored = presets(&db).unwrap();
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].name, "Shorten");
    }
}
