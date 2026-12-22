//! Model prompts about a memo, and the settings of the model server.

use std::collections::HashMap;

use serde::Serialize;
use tauri::{AppHandle, Emitter, State};

use crate::error::AppError;
use crate::llm;
use crate::notes;
use crate::secrets::Secret;
use crate::state::AppState;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AiSettingsView {
    llm_enabled: bool,
    llm_base_url: String,
    has_llm_key: bool,
    /// The keychain did not take the key, so it is in `memose.db`.
    llm_key_in_plaintext: bool,
    llm_model: String,
    /// Host of the model server, shown before text is sent to it.
    llm_host: String,
    /// The model server runs on this computer.
    llm_local: bool,
    /// Scheme, host, and port of the model server. Allowing offline-only memos is tied to it.
    llm_origin: String,
    /// Text to the model server is encrypted on the way, or does not leave this computer.
    llm_encrypted: bool,
    /// Host already allowed to receive offline-only memos.
    private_ok_host: String,
    presets: Vec<llm::Preset>,
    /// What "Restore defaults" puts back.
    default_presets: Vec<llm::Preset>,
}

#[tauri::command]
pub fn get_ai_settings(state: State<AppState>) -> Result<AiSettingsView, AppError> {
    let base = state.db.get_meta(llm::LLM_BASE_URL)?.unwrap_or_default();
    Ok(AiSettingsView {
        llm_enabled: state.db.get_meta(llm::LLM_ENABLED)?.as_deref() == Some("1"),
        has_llm_key: state.db.secret(Secret::LlmApiKey)?.is_some(),
        llm_key_in_plaintext: state.db.secret_in_plaintext(Secret::LlmApiKey)?,
        llm_model: state.db.get_meta(llm::LLM_MODEL)?.unwrap_or_default(),
        llm_host: llm::host_of(&base),
        llm_local: llm::is_local(&base),
        llm_origin: llm::origin_of(&base),
        llm_encrypted: llm::is_encrypted(&base),
        private_ok_host: state
            .db
            .get_meta(llm::LLM_PRIVATE_OK_HOST)?
            .unwrap_or_default(),
        presets: llm::presets(&state.db)?,
        default_presets: llm::default_presets(),
        llm_base_url: base,
    })
}

/// Saves the given fields and leaves the rest. An empty key removes the saved key.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn save_ai_settings(
    app: AppHandle,
    state: State<AppState>,
    llm_enabled: Option<bool>,
    llm_base_url: Option<String>,
    llm_key: Option<String>,
    llm_model: Option<String>,
    presets: Option<Vec<llm::Preset>>,
    private_ok_host: Option<String>,
) -> Result<(), AppError> {
    if let Some(base) = llm_base_url {
        let next = llm::clean_base(&base)?;
        let previous = state.db.get_meta(llm::LLM_BASE_URL)?.unwrap_or_default();
        // A key belongs to one server. It must not follow the URL to another host.
        if llm::host_of(&previous) != llm::host_of(&next) && llm_key.is_none() {
            state.db.clear_secret(Secret::LlmApiKey)?;
        }
        state.db.set_meta(llm::LLM_BASE_URL, &next)?;
    }
    if let Some(enabled) = llm_enabled {
        state
            .db
            .set_meta(llm::LLM_ENABLED, if enabled { "1" } else { "0" })?;
    }
    if let Some(key) = llm_key {
        state.db.set_secret(Secret::LlmApiKey, &key)?;
    }
    if let Some(model) = llm_model {
        state.db.set_meta(llm::LLM_MODEL, model.trim())?;
    }
    if let Some(presets) = presets {
        llm::store_presets(&state.db, &presets)?;
    }
    if let Some(host) = private_ok_host {
        state.db.set_meta(llm::LLM_PRIVATE_OK_HOST, host.trim())?;
    }
    let _ = app.emit("ai-settings-changed", ());
    Ok(())
}

fn llm_server(state: &AppState) -> Result<(String, Option<String>), AppError> {
    let base = state
        .db
        .get_meta(llm::LLM_BASE_URL)?
        .filter(|url| !url.is_empty())
        .ok_or_else(|| AppError::Message("model server URL is not set".into()))?;
    Ok((base, state.db.secret(Secret::LlmApiKey)?))
}

#[tauri::command]
pub async fn llm_models(state: State<'_, AppState>) -> Result<llm::ModelList, AppError> {
    let (base, key) = llm_server(&state)?;
    llm::list_models(&state.llm_http, &base, key.as_deref()).await
}

fn chats(state: &AppState) -> std::sync::MutexGuard<'_, HashMap<String, Vec<llm::ChatEntry>>> {
    state
        .llm_chats
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Sends one prompt about a memo and records it in that memo's chat.
/// The result is an answer or a proposed edit. `llm_cancel` with the same id stops it.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn llm_ask(
    app: AppHandle,
    state: State<'_, AppState>,
    request_id: String,
    note_id: String,
    title: String,
    instruction: String,
    mode: llm::Mode,
    text: String,
    context: Option<String>,
    line_start: Option<u32>,
    line_end: Option<u32>,
    visibility: Option<String>,
) -> Result<llm::ChatEntry, AppError> {
    if state.db.get_meta(llm::LLM_ENABLED)?.as_deref() != Some("1") {
        return Err(AppError::Message("model prompts are turned off".into()));
    }
    if instruction.trim().is_empty() {
        return Err(AppError::Message("write an instruction first".into()));
    }
    // An empty memo is fine: the prompt then asks for new text. An empty selection is not.
    if context.is_some() && text.trim().is_empty() {
        return Err(AppError::Message(
            "the selected lines have no text to send".into(),
        ));
    }
    let (base, key) = llm_server(&state)?;
    llm::check_offline_private(&state.db, &base, &note_id, visibility.as_deref())?;
    let model = state
        .db
        .get_meta(llm::LLM_MODEL)?
        .filter(|model| !model.is_empty())
        .ok_or_else(|| AppError::Message("model is not set".into()))?;
    let history = llm::history(chats(&state).get(&note_id).map_or(&[][..], Vec::as_slice));
    let (cancel_tx, cancel_rx) = tokio::sync::oneshot::channel();
    state
        .llm_requests
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(request_id.clone(), cancel_tx);
    let entry = llm::ChatEntry {
        id: request_id.clone(),
        note_id: note_id.clone(),
        title: title.trim().chars().take(80).collect(),
        instruction: instruction.trim().to_string(),
        mode,
        status: llm::RUNNING.into(),
        text: String::new(),
        source: text.clone(),
        line_start,
        line_end,
        selection: context.is_some(),
        started_at: notes::now_ms(),
        finished_at: None,
        accepted: Vec::new(),
    };
    {
        let mut all = chats(&state);
        let log = all.entry(note_id.clone()).or_default();
        log.push(entry);
        let extra = log.len().saturating_sub(llm::CHAT_KEEP);
        let mut dropped = 0;
        log.retain(|item| {
            if dropped < extra && item.status != llm::RUNNING {
                dropped += 1;
                return false;
            }
            true
        });
    }
    let _ = app.emit("llm-changed", &note_id);
    let http = state.llm_http.clone();
    let result = tokio::select! {
        reply = llm::ask(&http, &base, key.as_deref(), &model, mode, &instruction, &text, context.as_deref(), &history) => reply.map(Some),
        _ = cancel_rx => Ok(None),
    };
    state
        .llm_requests
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .remove(&request_id);
    let (status, body) = match result {
        Ok(Some(reply)) => match reply.kind {
            llm::ReplyKind::Answer => ("answer", reply.text),
            llm::ReplyKind::Edit => ("edit", reply.text),
        },
        Ok(None) => ("cancelled", String::new()),
        Err(err) => ("error", err.to_string()),
    };
    let finished = {
        let mut all = chats(&state);
        let found = all
            .get_mut(&note_id)
            .and_then(|log| log.iter_mut().find(|item| item.id == request_id));
        found.map(|item| {
            item.status = status.into();
            item.text = body;
            item.finished_at = Some(notes::now_ms());
            item.clone()
        })
    };
    let _ = app.emit("llm-changed", &note_id);
    finished.ok_or_else(|| AppError::Message("the prompt was cleared".into()))
}

#[tauri::command]
pub fn llm_cancel(state: State<AppState>, request_id: String) {
    let cancel = state
        .llm_requests
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .remove(&request_id);
    if let Some(cancel) = cancel {
        let _ = cancel.send(());
    }
}

/// Prompts and results of one memo, oldest first.
#[tauri::command]
pub fn llm_chat(state: State<AppState>, note_id: String) -> Vec<llm::ChatEntry> {
    chats(&state).get(&note_id).cloned().unwrap_or_default()
}

/// Prompts still running, across all memos. Memo text is left out.
#[tauri::command]
pub fn llm_jobs(state: State<AppState>) -> Vec<llm::ChatEntry> {
    let mut jobs: Vec<llm::ChatEntry> = chats(&state)
        .values()
        .flatten()
        .filter(|item| item.status == llm::RUNNING)
        .map(|item| llm::ChatEntry {
            source: String::new(),
            ..item.clone()
        })
        .collect();
    jobs.sort_by_key(|item| item.started_at);
    jobs
}

/// Records what happened to a proposed edit: `applied` or `dismissed`, and which changes were taken.
#[tauri::command]
pub fn llm_mark(
    app: AppHandle,
    state: State<AppState>,
    note_id: String,
    request_id: String,
    status: String,
    accepted: Option<Vec<u32>>,
) -> Result<(), AppError> {
    if status != "applied" && status != "dismissed" {
        return Err(AppError::Message("unknown prompt state".into()));
    }
    {
        let mut all = chats(&state);
        let found = all
            .get_mut(&note_id)
            .and_then(|log| log.iter_mut().find(|item| item.id == request_id));
        if let Some(item) = found {
            if item.status == "edit" {
                item.status = status;
                item.accepted = accepted.unwrap_or_default();
            }
        }
    }
    let _ = app.emit("llm-changed", &note_id);
    Ok(())
}

/// Drops the finished prompts of one memo. Running ones stay.
#[tauri::command]
pub fn llm_clear_chat(app: AppHandle, state: State<AppState>, note_id: String) {
    if let Some(log) = chats(&state).get_mut(&note_id) {
        log.retain(|item| item.status == llm::RUNNING);
    }
    let _ = app.emit("llm-changed", &note_id);
}
