import { getCurrentWindow } from "@tauri-apps/api/window";

import { memoUsesCoder } from "../../editor/editor-field";
import { mountConflictBanner, type ConflictChoice } from "../../look/conflict-banner";
import { defaultLook, lookFromNote } from "../../look/look";
import { wireMemoMenu } from "../../look/memo-menu";
import { showUndoToast, type DeletedNote } from "../../look/undo-toast";
import { inTauri } from "../../platform";
import { exactStamp, relativeTime } from "../../time";
import type { Note } from "../../types";
import type { AppContext } from "../context";
import type { SessionState } from "../state";
import type { AudienceController } from "./audience-controller";
import type { EditorController } from "./editor-controller";
import type { LookController } from "./look-controller";
import type { RecentController } from "./recent-controller";

export interface StackSession {
  focusNote(id: string): boolean;
  setHostCollapsed(collapsed: boolean): void;
  load(): Promise<void>;
  paintChrome(): void;
}

export interface SessionController {
  currentNoteId(): string | null;
  /** Saves a new memo now if it has no id yet, and returns the id. */
  ensureNoteId(): Promise<string | null>;
  currentComposerId(): string | null;
  selectedId(): string | null;
  editingId(): string | null;
  placeKey(): string;
  isNewMemo(): boolean;
  showingPinned(): boolean;
  scheduleDraft(): void;
  openRecent(note: Note): Promise<void>;
  focusComposer(generation: number): Promise<void>;
  startFresh(generation: number): Promise<void>;
  cycleComposer(generation: number): Promise<void>;
  flushComposer(generation: number): Promise<void>;
  loadPinned(id: string): Promise<void>;
  offerUndoAbove(): Promise<void>;
}

const emptyEditorView = {
  lineWrap: false,
  folds: [] as number[][],
  marks: [] as number[][],
  codeLang: null,
  fontStep: 0,
};

export function createSessionController(
  context: AppContext,
  state: SessionState,
  editor: EditorController,
  audience: AudienceController,
  look: LookController,
  recent: RecentController,
  stack: StackSession,
): SessionController {
  const { card, pinToggle, editedAt, conflict } = context.dom;
  const pinnedNoteId = context.mode.pinnedNoteId;
  let pinnedDeleted = false;

  function currentNoteId(): string | null {
    return pinnedNoteId || state.editingId || state.draftId;
  }

  function currentComposerId(): string | null {
    return state.editingId || state.draftId;
  }

  const conflictBanner = mountConflictBanner(conflict, {
    text: () => editor.content(),
    serverText: (id) => context.backend.conflictContent(id),
    resolve: resolveConflict,
  });

  function setConflict(id: string | null) {
    conflictBanner.show(id);
  }

  function setPinPressed(on: boolean) {
    pinToggle.setAttribute("aria-pressed", String(on));
  }

  function setEditedAt(ms: number | null) {
    if (ms == null || ms <= 0) {
      editedAt.hidden = true;
      editedAt.textContent = "";
      editedAt.removeAttribute("title");
      audience.refreshMeta();
      return;
    }
    editedAt.hidden = false;
    editedAt.textContent = relativeTime(ms);
    editedAt.title = exactStamp(ms);
    audience.refreshMeta();
  }

  async function rememberMemoSize() {
    if (!inTauri() || pinnedNoteId || state.applyingComposerSize) {
      return;
    }
    const id = state.editingId ?? state.draftId;
    if (!id) {
      return;
    }
    const size = await getCurrentWindow().outerSize();
    if (size.width < 80 || size.height < 80) {
      return;
    }
    await context.backend.saveNoteSize(id, Math.round(size.width), Math.round(size.height));
  }

  function scheduleMemoSize() {
    if (pinnedNoteId) {
      return;
    }
    clearTimeout(state.sizeTimer);
    state.sizeTimer = window.setTimeout(() => {
      void rememberMemoSize().catch((error: unknown) => {
        console.error(error);
      });
    }, 200);
  }

  async function applyMemoSize(width?: number | null, height?: number | null) {
    if (!inTauri() || pinnedNoteId) {
      return;
    }
    state.applyingComposerSize = true;
    try {
      const nextWidth = width && width > 0 ? Math.round(width) : null;
      const nextHeight = height && height > 0 ? Math.round(height) : null;
      await context.backend.applyComposerSize(nextWidth, nextHeight);
      if (nextWidth && nextHeight) {
        await context.backend.slideIntoView(getCurrentWindow().label);
      }
    } finally {
      window.setTimeout(() => {
        state.applyingComposerSize = false;
      }, 200);
    }
  }

  function scheduleDraft() {
    if (!inTauri()) {
      return;
    }
    state.editRevision += 1;
    conflictBanner.refresh();
    clearTimeout(state.draftTimer);
    state.draftTimer = setTimeout(() => {
      void persistDraft().catch((error: unknown) => {
        console.error(error);
      });
    }, 300);
  }

  async function ensureNoteId(): Promise<string | null> {
    if (!currentNoteId()) {
      clearTimeout(state.draftTimer);
      await persistDraft();
    }
    return currentNoteId();
  }

  async function persistDraft() {
    const content = editor.content();
    const noteId = state.editingId || pinnedNoteId || null;
    if (noteId) {
      if (noteId === pinnedNoteId) {
        // Set before the call: the save's own "notes-changed" can arrive before it returns.
        state.loadedContent = content;
      }
      state.savesInFlight += 1;
      try {
        await context.backend.saveEdit(noteId, content);
      } finally {
        state.savesInFlight -= 1;
      }
      setEditedAt(Date.now());
      await editor.saveView(noteId);
      if (look.hasPending()) {
        await look.flush();
      }
      return;
    }
    const saved = await context.backend.upsertDraft(content);
    if (!saved) {
      state.draftId = null;
      setEditedAt(null);
      return;
    }
    setEditedAt(saved.updatedAt);
    if (audience.isDirty()) {
      await audience.save(saved.id);
    }
    const idChanged = state.draftId !== saved.id;
    state.draftId = saved.id;
    if (idChanged || look.hasPending()) {
      await look.saveImmediately(saved.id);
    }
    await editor.saveView(saved.id);
  }

  async function attachPendingLook() {
    const content = editor.content();
    if (!pinnedNoteId && !state.editingId && look.hasPending() && !state.draftId && content.trim()) {
      const saved = await context.backend.upsertDraft(content);
      if (saved) {
        state.draftId = saved.id;
      }
    }
    await look.flush();
  }

  async function openRecent(item: Note) {
    if (pinnedNoteId) {
      recent.dismiss();
      if (item.id === pinnedNoteId) {
        editor.resumePlace();
        return;
      }
      if (stack.focusNote(item.id)) {
        return;
      }
      if (inTauri()) {
        await context.backend.setPinned(item.id, true, false);
      }
      return;
    }
    if (state.editingId === item.id) {
      editor.rememberPlace();
      await returnToNewMemo(state.openGeneration);
      return;
    }
    editor.rememberPlace();
    await rememberMemoSize();
    clearTimeout(state.draftTimer);
    const typed = editor.content();
    const savingNewMemo = state.editingId === null && typed.trim().length > 0;
    if (inTauri() && savingNewMemo) {
      if (audience.isDirty() || editor.viewUnsaved()) {
        await persistDraft();
      }
      await attachPendingLook();
      await editor.flushView();
      await context.backend.commitNote(typed);
    } else {
      if (inTauri() && state.editingId !== null && typed.trim().length > 0) {
        await context.backend.saveEdit(state.editingId, typed);
      }
      await look.flush();
      await editor.flushView();
    }
    let opened = item;
    if (inTauri() && (item.syncState === "remote" || item.syncState === "conflict")) {
      try {
        opened = await context.backend.getNote(item.id);
      } catch (error) {
        console.error(error);
        return;
      }
    }
    state.editingId = opened.id;
    state.draftId = null;
    editor.showStored(opened.content);
    look.adopt(lookFromNote(opened), opened);
    setConflict(opened.syncState === "conflict" ? opened.id : null);
    setPinPressed(opened.pinned);
    setEditedAt(opened.updatedAt);
    audience.paint(opened);
    recent.markSelected();
    editor.resumePlace();
    await applyMemoSize(opened.winW, opened.winH);
    if (savingNewMemo || opened.syncState !== item.syncState) {
      await recent.refresh();
    }
  }

  async function loadDraft() {
    await look.flush();
    const draft = await context.backend.loadDraft();
    state.draftId = draft?.id ?? null;
    editor.showStored(draft?.content ?? "");
    state.editingId = null;
    setEditedAt(draft?.updatedAt ?? null);
    audience.paint(draft);
    look.adopt(draft ? lookFromNote(draft) : defaultLook(), draft ?? emptyEditorView);
    if (!draft || (draft.hueLight == null && draft.hueDark == null)) {
      audience.applySpaceDefault(draft?.space || audience.selectedSpace());
    }
  }

  // The composer keeps its last frame while hidden. Hiding the card on the way
  // out means the next open does not flash the previous memo or its theme.
  function concealCard() {
    document.documentElement.classList.add("memo-swap");
  }

  function revealCard() {
    document.documentElement.classList.remove("memo-swap");
  }

  async function focusComposer(generation: number) {
    state.openGeneration = generation;
    setConflict(null);
    recent.reveal();
    try {
      await loadDraft();
    } finally {
      revealCard();
    }
    setPinPressed(false);
    await recent.refresh();
    editor.resumePlace();
  }

  async function openLastModified() {
    clearTimeout(state.draftTimer);
    const notes = await context.backend.listRecent(1);
    const latest = notes.find((note) => note.id !== state.draftId);
    if (!latest) {
      editor.focus();
      return;
    }
    const typed = editor.content();
    if (state.editingId === null && typed.trim().length > 0) {
      if (audience.isDirty()) {
        await persistDraft();
      }
      await attachPendingLook();
      await context.backend.commitNote(typed);
    }
    await openRecent(latest);
  }

  async function returnToNewMemo(generation: number) {
    editor.rememberPlace();
    await rememberMemoSize();
    state.openGeneration = generation;
    setConflict(null);
    recent.resetForComposer();
    clearTimeout(state.draftTimer);
    const noteId = state.editingId;
    const content = editor.content();
    if (noteId && content.trim().length > 0) {
      await context.backend.saveEdit(noteId, content);
    }
    await look.flush();
    await editor.flushView();
    state.editingId = null;
    state.draftId = null;
    editor.showStored("");
    look.adopt(defaultLook(), emptyEditorView);
    setPinPressed(false);
    setEditedAt(null);
    audience.paint(null);
    editor.focusEditing();
    await recent.refresh();
    await applyMemoSize();
    editor.focusEditing();
  }

  async function startFresh(generation: number) {
    try {
      await swapToFresh(generation);
    } finally {
      revealCard();
    }
  }

  async function swapToFresh(generation: number) {
    editor.rememberPlace();
    await rememberMemoSize();
    state.openGeneration = generation;
    setConflict(null);
    recent.resetForComposer();
    clearTimeout(state.draftTimer);
    const noteId = state.editingId;
    const content = editor.content();
    if (noteId) {
      if (content.trim().length > 0) {
        await context.backend.saveEdit(noteId, content);
      }
      await look.flush();
      await editor.flushView();
    } else if (content.trim().length > 0 && !pinnedNoteId) {
      if (audience.isDirty() || editor.viewUnsaved()) {
        await persistDraft();
      }
      await attachPendingLook();
      await editor.flushView();
      await context.backend.commitNote(content);
    } else {
      await look.flush();
      await editor.flushView();
    }
    state.editingId = null;
    state.draftId = null;
    editor.showStored("");
    look.adopt(defaultLook(), emptyEditorView);
    setPinPressed(false);
    setEditedAt(null);
    audience.paint(null);
    revealCard();
    editor.focusEditing();
    await recent.refresh();
    await applyMemoSize();
    editor.focusEditing();
  }

  async function cycleComposer(generation: number) {
    revealCard();
    state.openGeneration = generation;
    editor.rememberPlace();
    if (state.editingId === null) {
      await openLastModified();
      return;
    }
    await returnToNewMemo(generation);
  }

  async function flushComposer(generation: number) {
    if (generation === state.openGeneration) {
      concealCard();
    }
    editor.rememberPlace();
    const content = editor.content();
    const noteId = state.editingId;
    recent.collapseForFlush();
    await rememberMemoSize().catch((error: unknown) => {
      console.error(error);
    });
    clearTimeout(state.draftTimer);
    if (state.editingId === null && content.trim().length > 0 && audience.isDirty()) {
      // Who sees a new memo is chosen before the memo is stored. The commit would use the default.
      await persistDraft();
    }
    await editor.flushView();
    if (generation === state.openGeneration) {
      editor.resetView();
      editor.showStored("");
      editor.paintCoder(memoUsesCoder(look.value().coder));
      state.editingId = null;
      state.draftId = null;
      setPinPressed(false);
      setEditedAt(null);
      audience.paint(null);
    }
    await context.backend.finalizeComposer(generation, content, noteId);
    await recent.refresh();
  }

  function applyPinned(note: Note, stale = false) {
    document.documentElement.classList.remove("memo-loading");
    // `loadedContent` is what this window last loaded or saved. Text equal to it is
    // the echo of our own save; text typed since then is not overwritten. `stale` means
    // the user typed or saved while this note was being fetched, so `note` is older than
    // the editor and must not replace it.
    const first = state.editingId !== note.id;
    const dirty = !first && (stale || editor.content() !== state.loadedContent);
    let reloaded = false;
    if (first || (!dirty && state.loadedContent !== note.content)) {
      if (!first) {
        editor.rememberPlace();
      }
      state.editingId = note.id;
      editor.showStored(note.content);
      state.loadedContent = note.content;
      editor.resumePlace();
      reloaded = true;
    }
    setConflict(note.syncState === "conflict" ? note.id : null);
    setPinPressed(note.pinned);
    setEditedAt(note.updatedAt);
    stack.setHostCollapsed(Boolean(note.collapsed));
    audience.paint(note);
    if (!look.hasScheduledWrite()) {
      look.adopt(lookFromNote(note), reloaded ? note : undefined);
    }
  }

  async function loadPinned(id: string) {
    if (id !== pinnedNoteId || pinnedDeleted) {
      return;
    }
    const ticket = ++state.pinnedLoadGeneration;
    // An edit made, or a save still running, while the fetch is in flight makes the
    // fetched note older than the editor.
    const outdated = (revision: number) => revision !== state.editRevision || state.savesInFlight > 0;
    let revision = state.editRevision;
    const startedBusy = state.savesInFlight > 0;
    const stored = await context.backend.getNote(pinnedNoteId, false);
    if (ticket !== state.pinnedLoadGeneration || stored.id !== pinnedNoteId) {
      return;
    }
    applyPinned(stored, startedBusy || outdated(revision));
    await stack.load();
    stack.paintChrome();
    await look.loadTheme();
    if (stored.syncState !== "remote") {
      return;
    }
    revision = state.editRevision;
    const busy = state.savesInFlight > 0;
    const note = await context.backend.getNote(pinnedNoteId);
    if (ticket !== state.pinnedLoadGeneration || note.id !== pinnedNoteId) {
      return;
    }
    applyPinned(note, busy || outdated(revision));
    stack.paintChrome();
  }

  async function resolveConflict(id: string, choice: ConflictChoice) {
    // A save still waiting would put the old text back after "Use server", and "Keep this"
    // sends the saved text, so typed text is saved first.
    clearTimeout(state.draftTimer);
    if (choice === "local") {
      await persistDraft();
    }
    const note = await context.backend.resolveConflict(id, choice);
    if (state.editingId === note.id || pinnedNoteId === note.id) {
      state.editingId = note.id;
      editor.showStored(note.content);
      if (pinnedNoteId === note.id) {
        state.loadedContent = note.content;
      }
      setConflict(null);
      setPinPressed(note.pinned);
      setEditedAt(note.updatedAt);
      audience.paint(note);
    }
    await recent.refresh();
  }

  const memoHeader = card.querySelector("header");
  if (memoHeader) {
    wireMemoMenu(memoHeader, {
      canDelete: () => Boolean(currentNoteId()) || !editor.isEmpty(),
      remove: deleteCurrent,
    });
  }

  async function deleteCurrent() {
    if (!currentNoteId() && editor.isEmpty()) {
      return;
    }
    clearTimeout(state.draftTimer);
    if (inTauri() && editor.content().trim()) {
      // The last typed text is stored first, so Undo brings it back too.
      await persistDraft().catch((error: unknown) => {
        console.error(error);
      });
    }
    const id = currentNoteId();
    const deleted = id && inTauri() ? await context.backend.deleteNote(id) : null;
    if (pinnedNoteId) {
      if (deleted?.windowStays) {
        offerUndoHere(deleted);
      }
      return;
    }
    state.editingId = null;
    state.draftId = null;
    editor.resetView();
    editor.showStored("");
    editor.paintCoder(memoUsesCoder(look.value().coder));
    setConflict(null);
    setPinPressed(false);
    setEditedAt(null);
    audience.paint(null);
    if (deleted) {
      showUndoToast(deleted, () => undoInComposer(deleted.id));
    }
    await recent.refresh();
  }

  /** The memo of this pinned window is deleted: only Undo is left, until the backend closes the window. */
  function offerUndoHere(deleted: DeletedNote) {
    pinnedDeleted = true;
    document.documentElement.classList.add("memo-deleted");
    showUndoToast(deleted, async () => {
      await context.backend.restoreNote(deleted.id);
      pinnedDeleted = false;
      document.documentElement.classList.remove("memo-deleted");
      await loadPinned(deleted.id);
    });
  }

  async function undoInComposer(id: string) {
    const note = await context.backend.restoreNote(id);
    await recent.refresh();
    // Text typed since then stays in the editor; the memo is back in the list.
    if (state.editingId === null && editor.isEmpty()) {
      await openRecent(note);
    }
  }

  /** This memo took over the window of a deleted one above it, so Undo is offered here. */
  async function offerUndoAbove() {
    const deleted = await context.backend.deletedAbove(pinnedNoteId);
    if (deleted) {
      showUndoToast(deleted, async () => {
        await context.backend.restoreNote(deleted.id);
      });
    }
  }

  pinToggle.addEventListener("click", () => {
    void (async () => {
      const pressed = pinToggle.getAttribute("aria-pressed") === "true";
      const id = pinnedNoteId || state.editingId;
      if (pressed) {
        if (!id) {
          return;
        }
        await context.backend.setPinned(id, false, false);
        setPinPressed(false);
        await recent.refresh();
        return;
      }
      if (!state.editingId && audience.isDirty() && state.draftId) {
        await audience.save(state.draftId);
      }
      const note = await context.backend.publishNote(state.editingId || state.draftId || null, editor.content());
      if (!state.editingId && audience.isDirty()) {
        await audience.save(note.id);
      }
      await look.saveImmediately(note.id);
      await context.backend.setPinned(note.id, true, !pinnedNoteId);
      recent.dismiss();
      if (!pinnedNoteId) {
        state.editingId = null;
        state.draftId = null;
        editor.showStored("");
        setPinPressed(false);
        setEditedAt(null);
        audience.paint(null);
        await context.backend.hideComposer();
      } else {
        setPinPressed(true);
        setEditedAt(note.updatedAt);
      }
      await recent.refresh();
    })().catch((error: unknown) => {
      console.error(error);
    });
  });

  if (inTauri() && context.mode.kind !== "preview") {
    window.addEventListener("resize", () => {
      editor.resize();
      scheduleMemoSize();
    });
  }

  return {
    currentNoteId,
    ensureNoteId,
    currentComposerId,
    selectedId: () => state.editingId,
    editingId: () => state.editingId,
    placeKey: () => pinnedNoteId || state.editingId || "new",
    isNewMemo: () => !pinnedNoteId && state.editingId === null,
    showingPinned: () => pinnedNoteId !== "" || pinToggle.getAttribute("aria-pressed") === "true",
    scheduleDraft,
    openRecent,
    focusComposer,
    startFresh,
    cycleComposer,
    flushComposer,
    loadPinned,
    offerUndoAbove,
  };
}
