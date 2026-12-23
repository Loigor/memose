//! How a note is read from its row: the columns, the queries, and the values stored as text.

use rusqlite::{params, Connection};

use crate::error::AppError;
use crate::notes::model::{Note, DRAFT};

macro_rules! note_sql {
    ($tail:literal) => {
        concat!(
            "SELECT id, content, created_at, updated_at, sync_state, remote_name, last_error, pinned, win_x, win_y, win_w, win_h, opacity, hue_light, hue_dark, swatches, visibility, remote_space, collapsed, stack_host, theme, coder, editor_view ",
            $tail
        )
    };
}

pub(super) const LIST_RECENT: &str = note_sql!(
    "FROM notes WHERE sync_state != ?1 ORDER BY updated_at DESC, created_at DESC LIMIT ?2"
);
pub(super) const LIST_PENDING: &str =
    note_sql!("FROM notes WHERE sync_state IN (?1, ?2) ORDER BY created_at ASC");
pub(super) const LIST_PINNED: &str =
    note_sql!("FROM notes WHERE pinned = 1 AND sync_state != ?1 ORDER BY updated_at DESC");
const LOAD_DRAFT: &str = note_sql!("FROM notes WHERE sync_state = ?1 LIMIT 1");
const LOAD_NOTE: &str = note_sql!("FROM notes WHERE id = ?1");

pub(super) fn draft(conn: &Connection) -> Result<Option<Note>, AppError> {
    let mut stmt = conn.prepare(LOAD_DRAFT)?;
    let mut rows = stmt.query(params![DRAFT])?;
    if let Some(row) = rows.next()? {
        Ok(Some(map_note(row)?))
    } else {
        Ok(None)
    }
}

pub(super) fn note_by_id(conn: &Connection, id: &str) -> Result<Option<Note>, AppError> {
    let mut stmt = conn.prepare(LOAD_NOTE)?;
    let mut rows = stmt.query(params![id])?;
    if let Some(row) = rows.next()? {
        Ok(Some(map_note(row)?))
    } else {
        Ok(None)
    }
}

pub(super) fn encode_swatches(swatches: &[u16]) -> Option<String> {
    let hues: Vec<u16> = swatches
        .iter()
        .copied()
        .filter(|hue| *hue <= crate::notes::MAX_HUE)
        .take(6)
        .collect();
    if hues.is_empty() {
        None
    } else {
        Some(
            hues.iter()
                .map(|hue| hue.to_string())
                .collect::<Vec<_>>()
                .join(","),
        )
    }
}

pub(super) fn parse_swatches(raw: Option<String>) -> Vec<u16> {
    let Some(raw) = raw else {
        return Vec::new();
    };
    raw.split(',')
        .filter_map(|part| part.trim().parse::<u16>().ok())
        .filter(|hue| *hue <= crate::notes::MAX_HUE)
        .take(6)
        .collect()
}

fn hue_column(value: Option<i64>) -> Option<u16> {
    value
        .and_then(|hue| u16::try_from(hue).ok())
        .filter(|hue| *hue <= crate::notes::MAX_HUE)
}

pub(super) fn map_note(row: &rusqlite::Row<'_>) -> rusqlite::Result<Note> {
    let pinned: i64 = row.get(7)?;
    let opacity: i64 = row.get(12)?;
    let editor_view = map_editor_view(row)?;
    Ok(Note {
        id: row.get(0)?,
        content: row.get(1)?,
        created_at: row.get(2)?,
        updated_at: row.get(3)?,
        sync_state: row.get(4)?,
        remote_name: row.get(5)?,
        last_error: row.get(6)?,
        pinned: pinned != 0,
        win_x: row.get(8)?,
        win_y: row.get(9)?,
        win_w: row.get(10)?,
        win_h: row.get(11)?,
        opacity: opacity.clamp(0, 100) as u8,
        hue_light: hue_column(row.get(13)?),
        hue_dark: hue_column(row.get(14)?),
        swatches: parse_swatches(row.get(15)?),
        visibility: row.get(16)?,
        space: row.get(17)?,
        collapsed: row.get::<_, i64>(18)? != 0,
        stack_host: row.get(19)?,
        theme: theme_column(row.get(20)?),
        coder: row.get::<_, Option<i64>>(21)?.map(|value| value != 0),
        line_wrap: editor_view.line_wrap,
        folds: editor_view.folds,
        marks: editor_view.marks,
        code_lang: editor_view.code_lang,
        font_step: editor_view.font_step,
    })
}

fn map_editor_view(row: &rusqlite::Row<'_>) -> rusqlite::Result<EditorView> {
    Ok(parse_editor_view(row.get(22)?))
}

#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct EditorView {
    #[serde(default)]
    pub(super) line_wrap: bool,
    #[serde(default)]
    pub(super) folds: Vec<Vec<u32>>,
    #[serde(default)]
    pub(super) marks: Vec<Vec<u32>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) code_lang: Option<String>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub(super) font_step: i8,
}

fn is_zero(value: &i8) -> bool {
    *value == 0
}

/// Per-memo text size offset in px, as the Cmd/Ctrl + "+" / "-" shortcuts set it. The editor
/// keeps it within what the default sizes can show; this only bounds what is stored.
fn font_step(value: i8) -> i8 {
    value.clamp(-40, 40)
}

pub(super) fn parse_editor_view(raw: Option<String>) -> EditorView {
    let Some(raw) = raw.filter(|value| value.len() <= 32_000) else {
        return EditorView::default();
    };
    let Ok(view) = serde_json::from_str::<EditorView>(&raw) else {
        return EditorView::default();
    };
    EditorView {
        line_wrap: view.line_wrap,
        folds: bound_lines(view.folds),
        marks: bound_lines(view.marks),
        code_lang: code_lang(view.code_lang.as_deref()),
        font_step: font_step(view.font_step),
    }
}

/// A short language id such as `ts`, `c++` or `c#`; anything else means auto-detect.
fn code_lang(value: Option<&str>) -> Option<String> {
    let lang = value?.trim().to_ascii_lowercase();
    let valid = !lang.is_empty()
        && lang.len() <= 24
        && lang
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || "+#.-_".contains(ch));
    valid.then_some(lang)
}

fn bound_lines(rows: Vec<Vec<u32>>) -> Vec<Vec<u32>> {
    let mut out = Vec::new();
    let mut used = 0usize;
    for row in rows.into_iter().take(40) {
        let mut lines: Vec<u32> = row.into_iter().filter(|n| *n < 100_000).take(80).collect();
        lines.sort_unstable();
        lines.dedup();
        used += lines.len() * 6 + 2;
        if used > 16_000 {
            break;
        }
        out.push(lines);
    }
    out
}

pub(super) fn encode_editor_view(
    line_wrap: bool,
    folds: &[Vec<u32>],
    marks: &[Vec<u32>],
    lang: Option<&str>,
    step: i8,
) -> String {
    serde_json::to_string(&EditorView {
        line_wrap,
        folds: bound_lines(folds.to_vec()),
        marks: bound_lines(marks.to_vec()),
        code_lang: code_lang(lang),
        font_step: font_step(step),
    })
    .unwrap_or_else(|_| "{}".into())
}

fn theme_column(value: Option<String>) -> Option<String> {
    match value.as_deref() {
        Some("dark") => Some("dark".into()),
        Some("light") => Some("light".into()),
        _ => None,
    }
}
