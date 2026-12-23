//! The prompts of a memo and their results.

use serde::Serialize;

use super::Mode;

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
