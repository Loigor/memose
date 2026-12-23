import { invoke } from "@tauri-apps/api/core";

import type { EditorPrefs } from "../editor/editor-field";
import type { MemoSpace, Note } from "../types";
import type { ConflictChoice } from "../look/conflict-banner";
import type { Look } from "../look/look";
import type { DeletedNote } from "../look/undo-toast";
import type { ShortcutBinds } from "../shortcuts";

export type AudienceSettings = {
  baseUrl: string;
  visibility: string;
  space: string;
  /** Delete asks first. Missing means yes. */
  confirmDelete?: boolean;
};

export interface RecentBackend {
  listRecent(limit: number): Promise<Note[]>;
  setPinned(id: string, pinned: boolean, fromComposer: boolean): Promise<void>;
  /** Pushes waiting and failed memos now and returns this memo as it is after the try. */
  retrySync(id: string): Promise<Note>;
}

export interface AudienceBackend {
  getAudienceSettings(): Promise<AudienceSettings>;
  listMemoSpaces(): Promise<MemoSpace[]>;
  setNoteAudience(id: string, visibility: string, space: string): Promise<void>;
}

export interface LookBackend {
  getTheme(): Promise<string>;
  saveLook(id: string, look: Look): Promise<void>;
  setPinnedOpacity(opacity: number, persist?: boolean): Promise<void>;
}

export interface EditorBackend {
  openMediaPreview(name: string): Promise<void>;
  saveMedia(bytes: Uint8Array, filename: string | null, mime: string | null): Promise<string>;
  saveEditorView(
    id: string,
    lineWrap: boolean,
    folds: number[][],
    marks: number[][],
    codeLang: string | null,
    fontStep: number,
  ): Promise<void>;
  getEditorPrefs(): Promise<EditorPrefs>;
}

export interface SessionBackend {
  saveNoteSize(id: string, width: number, height: number): Promise<void>;
  applyComposerSize(width: number | null, height: number | null): Promise<void>;
  slideIntoView(label: string): Promise<void>;
  saveEdit(id: string, content: string): Promise<void>;
  upsertDraft(content: string): Promise<Note | null>;
  commitNote(content: string): Promise<void>;
  getNote(id: string, materialize?: boolean): Promise<Note>;
  loadDraft(): Promise<Note | null>;
  /** Takes a memo away. Null when there is no such memo. */
  deleteNote(id: string): Promise<DeletedNote | null>;
  /** Undo of a delete. Rejects when it is too late. */
  restoreNote(id: string): Promise<Note>;
  /** The memo just deleted from above this one, whose window this one has taken over. */
  deletedAbove(id: string): Promise<DeletedNote | null>;
  publishNote(id: string | null, content: string): Promise<Note>;
  hideComposer(): Promise<void>;
  /** The server's text of a memo in conflict, or null when it is not in conflict. */
  conflictContent(id: string): Promise<string | null>;
  resolveConflict(id: string, choice: ConflictChoice): Promise<Note>;
  finalizeComposer(generation: number, content: string, noteId: string | null): Promise<void>;
}

export interface InputBackend {
  pasteClipboardMedia(): Promise<string[]>;
  hideMemos(): Promise<void>;
  getShortcuts(): Promise<ShortcutBinds>;
  mouseChord(button: number, alt: boolean, ctrl: boolean, shift: boolean, meta: boolean): Promise<void>;
}

export type AppBackend = RecentBackend & AudienceBackend & LookBackend & EditorBackend & SessionBackend & InputBackend;

export function createAppBackend(): AppBackend {
  return {
    listRecent(limit) {
      return invoke<Note[]>("list_recent", { limit });
    },
    retrySync(id) {
      return invoke<Note>("retry_sync", { id });
    },
    setPinned(id, pinned, fromComposer) {
      return invoke("set_pinned", { id, pinned, fromComposer });
    },
    getAudienceSettings() {
      return invoke<AudienceSettings>("get_settings");
    },
    listMemoSpaces() {
      return invoke<MemoSpace[]>("list_memo_spaces");
    },
    setNoteAudience(id, visibility, space) {
      return invoke("set_note_audience", { id, visibility, space });
    },
    getTheme() {
      return invoke<string>("get_theme");
    },
    saveLook(id, look) {
      return invoke("save_look", {
        id,
        opacity: look.opacity,
        hueLight: look.hueLight,
        hueDark: look.hueDark,
        swatches: [...look.swatches],
        theme: look.theme,
        coder: look.coder,
      });
    },
    setPinnedOpacity(opacity, persist) {
      return invoke("set_pinned_opacity", persist === undefined ? { opacity } : { opacity, persist });
    },
    openMediaPreview(name) {
      return invoke("open_media_preview", { name });
    },
    saveMedia(bytes, filename, mime) {
      return invoke<string>("save_media", { bytes, filename, mime });
    },
    saveEditorView(id, lineWrap, folds, marks, codeLang, fontStep) {
      return invoke("save_editor_view", { id, lineWrap, folds, marks, codeLang, fontStep });
    },
    getEditorPrefs() {
      return invoke<EditorPrefs>("get_settings");
    },
    saveNoteSize(id, width, height) {
      return invoke("save_note_size", { id, width, height });
    },
    applyComposerSize(width, height) {
      return invoke("apply_composer_size", { width, height });
    },
    slideIntoView(label) {
      return invoke("slide_into_view", { label });
    },
    saveEdit(id, content) {
      return invoke("save_edit", { id, content });
    },
    upsertDraft(content) {
      return invoke<Note | null>("upsert_draft", { content });
    },
    commitNote(content) {
      return invoke("commit_note", { content });
    },
    getNote(id, materialize) {
      return invoke<Note>("get_note", materialize === undefined ? { id } : { id, materialize });
    },
    loadDraft() {
      return invoke<Note | null>("load_draft");
    },
    deleteNote(id) {
      return invoke<DeletedNote | null>("delete_note", { id });
    },
    restoreNote(id) {
      return invoke<Note>("restore_note", { id });
    },
    deletedAbove(id) {
      return invoke<DeletedNote | null>("deleted_above", { id });
    },
    publishNote(id, content) {
      return invoke<Note>("publish_note", { id, content });
    },
    hideComposer() {
      return invoke("hide_composer");
    },
    conflictContent(id) {
      return invoke<string | null>("conflict_content", { id });
    },
    resolveConflict(id, choice) {
      return invoke<Note>("resolve_conflict", { id, choice });
    },
    finalizeComposer(generation, content, noteId) {
      return invoke("finalize_composer", { generation, content, noteId });
    },
    pasteClipboardMedia() {
      return invoke<string[]>("paste_clipboard_media");
    },
    hideMemos() {
      return invoke("hide_memos");
    },
    getShortcuts() {
      return invoke<ShortcutBinds>("get_shortcuts");
    },
    mouseChord(button, alt, ctrl, shift, meta) {
      return invoke("mouse_chord", { button, alt, ctrl, shift, meta });
    },
  };
}
