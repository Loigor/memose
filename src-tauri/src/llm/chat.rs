//! The prompts of a memo and their results.

use serde::Serialize;

use crate::error::AppError;

use super::{Mode, Reply, ReplyKind};

/// Earlier prompts of the same memo sent along as chat history.
const HISTORY_TURNS: usize = 6;
/// Longest earlier reply kept in the history, in characters.
const HISTORY_REPLY_CHARS: usize = 1500;

/// One prompt in a memo's chat, with its state and result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatEntry {
    pub id: String,
    pub note_id: String,
    /// Memo title when the prompt was sent, for the running list.
    pub title: String,
    pub instruction: String,
    pub mode: Mode,
    /// `running`, `answer`, `edit`, `applied`, `dismissed`, `error`, or `cancelled`.
    pub status: String,
    /// The answer, the proposed memo text, or the error.
    pub text: String,
    /// Memo text the prompt is about: the whole memo or the selected lines. An edit replaces it.
    pub source: String,
    /// First and last memo line of a selection, counted from 1. Empty for the whole memo.
    pub line_start: Option<u32>,
    pub line_end: Option<u32>,
    /// The prompt is about a selection, even when its lines could not be found.
    pub selection: bool,
    pub started_at: i64,
    pub finished_at: Option<i64>,
    /// Ids of the changes the user took from a proposed edit, once it is applied.
    pub accepted: Vec<u32>,
}

pub const RUNNING: &str = "running";
/// Finished prompts kept per memo.
pub const CHAT_KEEP: usize = 30;

/// Whether a prompt has something to send. `text` is the selected part or the whole memo.
pub fn check_prompt(instruction: &str, text: &str, selection: bool) -> Result<(), AppError> {
    if instruction.trim().is_empty() {
        return Err(AppError::Message("write an instruction first".into()));
    }
    // An empty memo is fine: the prompt then asks for new text. An empty selection is not.
    if selection && text.trim().is_empty() {
        return Err(AppError::Message(
            "the selected lines have no text to send".into(),
        ));
    }
    Ok(())
}

/// Adds a prompt and drops the oldest finished ones over `CHAT_KEEP`. Running ones stay.
pub fn add(log: &mut Vec<ChatEntry>, entry: ChatEntry) {
    log.push(entry);
    let extra = log.len().saturating_sub(CHAT_KEEP);
    let mut dropped = 0;
    log.retain(|item| {
        if dropped < extra && item.status != RUNNING {
            dropped += 1;
            return false;
        }
        true
    });
}

/// Records how a prompt ended. `None` as the reply means it was cancelled.
/// Returns the entry, or nothing when it is no longer in the log.
pub fn finish(
    log: &mut [ChatEntry],
    id: &str,
    result: Result<Option<Reply>, AppError>,
    now: i64,
) -> Option<ChatEntry> {
    let (status, text) = match result {
        Ok(Some(reply)) => match reply.kind {
            ReplyKind::Answer => ("answer", reply.text),
            ReplyKind::Edit => ("edit", reply.text),
        },
        Ok(None) => ("cancelled", String::new()),
        Err(err) => ("error", err.to_string()),
    };
    log.iter_mut().find(|item| item.id == id).map(|item| {
        item.status = status.into();
        item.text = text;
        item.finished_at = Some(now);
        item.clone()
    })
}

/// Records what the user did with a proposed edit. Anything that is not a proposed edit stays as it is.
pub fn mark(log: &mut [ChatEntry], id: &str, status: String, accepted: Vec<u32>) {
    if let Some(item) = log.iter_mut().find(|item| item.id == id) {
        if item.status == "edit" {
            item.status = status;
            item.accepted = accepted;
        }
    }
}

/// One earlier exchange: the request and what the model replied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Turn {
    pub request: String,
    pub reply: String,
}

/// The finished prompts of a memo's chat as history: the newest few, oldest first.
/// A proposed edit is noted in one line, because the note in the next message already shows its outcome.
pub fn history(log: &[ChatEntry]) -> Vec<Turn> {
    let mut turns: Vec<Turn> = log
        .iter()
        .rev()
        .filter_map(|entry| {
            let reply = match entry.status.as_str() {
                "answer" => {
                    let mut text: String = entry.text.chars().take(HISTORY_REPLY_CHARS).collect();
                    if entry.text.chars().count() > HISTORY_REPLY_CHARS {
                        text.push('…');
                    }
                    text
                }
                "applied" => "(I proposed a revised text and the user applied it.)".to_string(),
                "edit" | "dismissed" => {
                    "(I proposed a revised text. The user has not applied it.)".to_string()
                }
                _ => return None,
            };
            Some(Turn {
                request: entry.instruction.clone(),
                reply,
            })
        })
        .take(HISTORY_TURNS)
        .collect();
    turns.reverse();
    turns
}

#[cfg(test)]
mod tests {
    use super::super::messages;
    use super::*;

    fn entry(instruction: &str, status: &str, text: &str) -> ChatEntry {
        ChatEntry {
            id: instruction.into(),
            note_id: "n".into(),
            title: String::new(),
            instruction: instruction.into(),
            mode: Mode::Auto,
            status: status.into(),
            text: text.into(),
            source: "note".into(),
            line_start: None,
            line_end: None,
            selection: false,
            started_at: 0,
            finished_at: Some(1),
            accepted: Vec::new(),
        }
    }

    #[test]
    fn a_prompt_needs_an_instruction_and_a_selection_needs_text() {
        assert!(check_prompt(" ", "note", false).is_err());
        assert!(check_prompt("Write a poem", "", false).is_ok());
        assert!(check_prompt("Fix this", " \n", true).is_err());
        assert!(check_prompt("Fix this", "teh", true).is_ok());
    }

    #[test]
    fn a_full_log_drops_the_oldest_finished_prompt_and_keeps_running_ones() {
        let mut log = vec![entry("slow", RUNNING, "")];
        for i in 0..CHAT_KEEP {
            add(&mut log, entry(&format!("q{i}"), "answer", "a"));
        }
        assert_eq!(log.len(), CHAT_KEEP);
        assert_eq!(log[0].id, "slow");
        assert_eq!(log[1].id, "q1");
    }

    #[test]
    fn a_prompt_ends_as_an_answer_an_edit_cancelled_or_an_error() {
        let reply = |kind| {
            Ok(Some(Reply {
                kind,
                text: "t".into(),
            }))
        };
        for (result, status, text) in [
            (reply(ReplyKind::Answer), "answer", "t"),
            (reply(ReplyKind::Edit), "edit", "t"),
            (Ok(None), "cancelled", ""),
            (Err(AppError::Message("no".into())), "error", "no"),
        ] {
            let mut log = vec![entry("q", RUNNING, "")];
            let done = finish(&mut log, "q", result, 7).unwrap();
            assert_eq!((done.status.as_str(), done.text.as_str()), (status, text));
            assert_eq!(done.finished_at, Some(7));
            assert_eq!(log[0], done);
        }
        assert!(finish(&mut [], "q", Ok(None), 7).is_none());
    }

    #[test]
    fn only_a_proposed_edit_can_be_marked() {
        let mut log = vec![entry("e", "edit", "new"), entry("a", "answer", "yes")];
        mark(&mut log, "e", "applied".into(), vec![2]);
        mark(&mut log, "a", "applied".into(), vec![1]);
        assert_eq!(log[0].status, "applied");
        assert_eq!(log[0].accepted, vec![2]);
        assert_eq!(log[1].status, "answer");
        assert!(log[1].accepted.is_empty());
    }

    #[test]
    fn earlier_answers_are_sent_as_history_before_the_note() {
        let log = vec![
            entry("How many tasks?", "answer", "Three."),
            entry("Broken", "error", "timeout"),
            entry("Fix typos", "applied", "the whole note"),
            entry("Still going", RUNNING, ""),
        ];
        let turns = history(&log);
        assert_eq!(turns.len(), 2);
        assert_eq!(turns[0].request, "How many tasks?");
        assert_eq!(turns[0].reply, "Three.");
        assert!(turns[1].reply.contains("applied"));
        assert!(!turns[1].reply.contains("the whole note"));
        let sent = messages(Mode::Ask, "And how many are done?", "- a", None, &turns);
        assert_eq!(sent.len(), 6);
        assert!(sent[0]["content"]
            .as_str()
            .unwrap()
            .contains("Earlier requests"));
        assert_eq!(sent[1]["content"], "Request: How many tasks?");
        assert_eq!(sent[2]["role"], "assistant");
        assert!(sent[5]["content"]
            .as_str()
            .unwrap()
            .ends_with("Request: And how many are done?"));
        assert_eq!(messages(Mode::Ask, "q", "n", None, &[]).len(), 2);
    }

    #[test]
    fn history_keeps_the_newest_turns_and_cuts_long_replies() {
        let log: Vec<ChatEntry> = (0..10)
            .map(|i| entry(&format!("q{i}"), "answer", &"x".repeat(4000)))
            .collect();
        let turns = history(&log);
        assert_eq!(turns.len(), HISTORY_TURNS);
        assert_eq!(turns[0].request, "q4");
        assert_eq!(turns[5].request, "q9");
        assert_eq!(turns[0].reply.chars().count(), HISTORY_REPLY_CHARS + 1);
    }
}
