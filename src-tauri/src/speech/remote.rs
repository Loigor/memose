//! Speech to text on an OpenAI-compatible speech server.

use std::time::Duration;

use serde_json::Value;

use crate::error::AppError;
use crate::llm;

use super::Recognizer;

const SERVER_TIMEOUT: Duration = Duration::from_secs(120);

/// One slice sent to an OpenAI-compatible speech server.
pub async fn transcribe_remote(
    http: &reqwest::Client,
    recognizer: &Recognizer,
    wav: Vec<u8>,
    previous: &str,
) -> Result<String, AppError> {
    llm::check_key_transport(&recognizer.base, recognizer.key.as_deref())?;
    let file = reqwest::multipart::Part::bytes(wav)
        .file_name("speech.wav")
        .mime_str("audio/wav")
        .map_err(|err| AppError::Message(format!("could not build the upload: {err}")))?;
    let mut form = reqwest::multipart::Form::new()
        .part("file", file)
        .text("model", recognizer.model.clone())
        .text("response_format", "json");
    if !recognizer.language.is_empty() {
        form = form.text("language", recognizer.language.clone());
    }
    // The end of what was already heard keeps names and spelling steady across slices.
    let tail: String = {
        let chars: Vec<char> = previous.chars().collect();
        chars[chars.len().saturating_sub(200)..].iter().collect()
    };
    if !tail.trim().is_empty() {
        form = form.text("prompt", tail);
    }
    let mut request = http
        .post(llm::api_url(&recognizer.base, "audio/transcriptions"))
        .timeout(SERVER_TIMEOUT)
        .multipart(form);
    if let Some(key) = recognizer.key.as_deref().filter(|key| !key.is_empty()) {
        request = request.bearer_auth(key);
    }
    let response = request.send().await.map_err(|err| {
        if err.is_connect() {
            AppError::Message("could not reach the speech server".into())
        } else if err.is_timeout() {
            AppError::Message("the speech server took too long to answer".into())
        } else {
            AppError::Message("the request to the speech server failed".into())
        }
    })?;
    let status = response.status();
    let body = llm::read_capped(response, llm::MAX_ERROR_BYTES)
        .await
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())?;
    if !status.is_success() {
        let detail = llm::redact(body.trim(), recognizer.key.as_deref());
        let detail: String = detail.chars().take(200).collect();
        return Err(AppError::Message(format!(
            "speech server returned {}: {detail}",
            status.as_u16()
        )));
    }
    heard_text(&body)
}

/// The words in a server's answer. Some servers send plain text although JSON was asked for.
fn heard_text(body: &str) -> Result<String, AppError> {
    let text = match serde_json::from_str::<Value>(body) {
        Ok(Value::Object(answer)) => answer
            .get("text")
            .and_then(Value::as_str)
            .map(str::to_string)
            // An error report or another kind of answer must not end up in the memo.
            .ok_or_else(|| AppError::Message("the speech server sent no text".into()))?,
        Ok(Value::String(text)) => text,
        _ => body.to_string(),
    };
    Ok(text.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::speech::{engine, Source};

    #[test]
    fn only_words_are_taken_from_the_servers_answer() {
        assert_eq!(heard_text(r#"{"text":" Hello. "}"#).unwrap(), "Hello.");
        assert_eq!(heard_text(r#"{"text":""}"#).unwrap(), "");
        assert_eq!(heard_text("Hello.\n").unwrap(), "Hello.");
        assert_eq!(heard_text("42").unwrap(), "42");
        assert!(heard_text(r#"{"error":{"message":"model not loaded"}}"#).is_err());
        assert!(heard_text(r#"{"text":null}"#).is_err());
    }

    #[tokio::test]
    async fn an_api_key_does_not_go_to_a_speech_server_over_plain_http() {
        let http = llm::client().unwrap();
        let recognizer = Recognizer {
            source: Source::Server,
            base: "http://speech.example.com/v1".into(),
            key: Some("sk-speech".into()),
            model: "whisper".into(),
            language: String::new(),
            local_model: engine::ModelId::parse(None),
        };
        let err = transcribe_remote(&http, &recognizer, vec![0; 44], "")
            .await
            .unwrap_err();
        assert!(err.to_string().contains("https"), "{err}");
    }
}
