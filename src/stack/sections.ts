import { denseLines, detectedMemoLanguage, memoUsesCoder, refreshEditorFields } from "../editor/editor-field";
import { BlockHistory, restoreCaret } from "../editor/history";
import { keepScroll } from "../editor/view-keep";
import {
  applyCode,
  applyJsonFormat,
  applyList,
  applyOrdered,
  applyQuote,
  applyTask,
  applyTitle,
  caretAt,
  noteTitle,
  parseBlocks,
  serializeBlocks,
  toggleTask,
  wrapText,
} from "../editor/markdown-edit";
import { resizeAllBlockTextareas } from "../editor/textarea";
import { revealPressedChoice } from "../look/audience-ui";
import { conflictHtml, mountConflictBanner, type ConflictBanner, type ConflictChoice } from "../look/conflict-banner";
import { paintLanguageMenu, pickedLanguage, toggleLanguageList } from "../look/language-menu";
import { namedTheme } from "../look/look";
import { mountDictation } from "../ai/dictation";
import { mountLlmBubble } from "../ai/llm-edit";
import { mountRecordingTools } from "../ai/recording-tools";
import {
  markdownToolbarHtml,
  paintNoteTitle,
  readHueSlider,
  stackHeaderHtml,
  writeHueSlider,
} from "../look/memo-chrome";
import { closeMemoMenus, paintPreviewRow, wireMemoMenu } from "../look/memo-menu";
import { hueSwatches, saveHueSwatches } from "../look/swatches";
import { showUndoToast, type DeletedNote } from "../look/undo-toast";
import { filesFromTransfer } from "../media/files";
import { mediaPointer } from "../media/media-elements";
import { inTauri, isPreviewWindow } from "../platform";
import { exactStamp, relativeTime } from "../time";
import type { Note } from "../types";
import { NOTE_BAR, type SectionState, type StackCtx } from "./context";
import { invoke } from "@tauri-apps/api/core";

export function mountSections(ctx: StackCtx) {
  /** Shows text that came from outside this window, such as a sync pull or a conflict choice. */
  function adoptText(section: HTMLElement, state: SectionState, content: string) {
    state.content = content;
    state.loaded = content;
    state.blocks = parseBlocks(content);
    // Undo steps lead back to text that is no longer the memo's. The main memo drops them too.
    state.history.reset();
    const container = section.querySelector<HTMLElement>(".stack-blocks");
    const focused = Boolean(container?.contains(document.activeElement));
    const caret = state.caret;
    const redraw = () => {
      ctx.api.renderSectionBlocks(section, state);
      if (container && focused) {
        restoreCaret(container, caret);
        if (!container.contains(document.activeElement)) {
          ctx.api.sectionTargetArea(section, state)?.focus();
        }
      }
    };
    if (container) {
      keepScroll([container], redraw);
    } else {
      redraw();
    }
    ctx.api.paintSectionPreview(section, state);
  }

  /**
   * Paints a stacked memo from the store. `stale` means text was typed here, or a save was still
   * running, while `note` was fetched, so `note` is older than the editor and its text is not used.
   */
  function syncSection(section: HTMLElement, note: Note, stale = false) {
    const state = ctx.notes.get(note.id);
    if (!state) {
      return;
    }
    // The store trims text, so only a difference beyond that is a change from elsewhere.
    if (!stale && note.content.trim() !== state.loaded.trim()) {
      adoptText(section, state, note.content);
    } else {
      const container = section.querySelector<HTMLElement>(".stack-blocks");
      if (container) {
        resizeAllBlockTextareas(container);
      }
    }
    const isBar = ctx.api.sectionBarOnly(note.id, state);
    section.classList.toggle("is-bar", isBar);
    section.classList.toggle("hover-open", state.collapsed && !isBar);
    const title = section.querySelector<HTMLElement>(".note-title");
    if (title) {
      paintNoteTitle(title, noteTitle(state.content));
    }
    const edited = section.querySelector<HTMLElement>(".edited-at");
    const sep = section.querySelector<HTMLElement>(".edited-sep");
    if (edited && sep) {
      if (note.updatedAt > 0) {
        edited.hidden = false;
        edited.textContent = relativeTime(note.updatedAt);
        edited.title = exactStamp(note.updatedAt);
      } else {
        edited.hidden = true;
      }
    }
    ctx.api.paintSectionAudience(section, state);
    const hue = section.querySelector<HTMLInputElement>(".hue-slider");
    if (hue && document.activeElement !== hue) {
      writeHueSlider(hue, ctx.api.sectionHue(state));
    }
    ctx.api.paintSectionSlots(section, state);
    ctx.api.paintSectionColor(section, state);
    conflicts.get(section)?.show(note.syncState === "conflict" ? note.id : null);
  }

  /** Conflict banners of the memos in this stack. */
  const conflicts = new WeakMap<HTMLElement, ConflictBanner>();

  function refreshSectionConflict(section: HTMLElement) {
    conflicts.get(section)?.refresh();
  }

  async function resolveSectionConflict(section: HTMLElement, id: string, choice: ConflictChoice) {
    // "Keep this" sends the saved text, so typed text is saved first. A save still waiting
    // would put the old text back after "Use server", so it is dropped.
    if (choice === "local") {
      await flushSectionSaves([id]);
    } else {
      clearTimeout(ctx.saveTimers.get(id));
      ctx.saveTimers.delete(id);
    }
    const note = await invoke<Note>("resolve_conflict", { id, choice });
    const state = ctx.notes.get(id);
    if (!state) {
      return;
    }
    // A reload that started before the choice must not bring the conflict's text back.
    state.revision += 1;
    state.syncState = note.syncState;
    state.lastError = note.lastError ?? null;
    adoptText(section, state, note.content);
    syncSection(section, note);
  }

  function beginSectionLift(section: HTMLElement, title: HTMLElement, event: PointerEvent) {
    const id = section.dataset.id;
    if (!id) {
      return;
    }
    ctx.pointer.sectionLift = {
      id,
      pointerId: event.pointerId,
      x: event.clientX,
      y: event.clientY,
      started: false,
    };
    title.setPointerCapture(event.pointerId);
  }

  function moveSectionLift(section: HTMLElement, title: HTMLElement, event: PointerEvent) {
    const lift = ctx.pointer.sectionLift;
    if (!lift || lift.started || event.pointerId !== lift.pointerId) {
      return;
    }
    const dx = event.clientX - lift.x;
    const dy = event.clientY - lift.y;
    if (dx * dx + dy * dy < 36) {
      return;
    }
    lift.started = true;
    title.dataset.moved = "1";
    const sources: HTMLElement[] = [section];
    let next = section.nextElementSibling;
    while (next instanceof HTMLElement && next.classList.contains("stack-note")) {
      sources.push(next);
      next = next.nextElementSibling;
    }
    for (const source of sources) {
      source.classList.add("lifting");
    }
    const first = section.getBoundingClientRect();
    const factor = window.devicePixelRatio || 1;
    const x = Math.round((event.screenX - (event.clientX - first.left) - 24) * factor);
    const y = Math.round((event.screenY - (event.clientY - first.top) - 24) * factor);
    const w = Math.round((first.width + 48) * factor);
    // The detached root always opens at default/expanded note height; any tail
    // memos attached beneath it keep their current open/collapsed state.
    let detachedCardsHeight = ctx.size.openNoteHeight;
    for (let i = 1; i < sources.length; i += 1) {
      const tailId = sources[i].dataset.id;
      const tailState = tailId ? ctx.notes.get(tailId) : undefined;
      detachedCardsHeight += tailState?.collapsed ? NOTE_BAR : ctx.size.openNoteHeight;
    }
    const h = Math.round((detachedCardsHeight + 56) * factor);
    const grabX = Math.round(event.screenX * factor) - x;
    const grabY = Math.round(event.screenY * factor) - y;
    const state = ctx.notes.get(lift.id);
    void invoke("detach_stack", {
      guestId: lift.id,
      x,
      y,
      w,
      h,
      theme: state ? ctx.api.sectionTheme(state) : ctx.deps.look.theme(),
      grabX,
      grabY,
      pull: Math.round(64 * factor),
    }).catch((error: unknown) => {
      console.error(error);
      for (const source of sources) {
        source.classList.remove("lifting");
      }
    });
  }

  function endSectionLift(title: HTMLElement, event: PointerEvent, _commit: boolean) {
    const lift = ctx.pointer.sectionLift;
    if (!lift || event.pointerId !== lift.pointerId) {
      return;
    }
    ctx.pointer.sectionLift = null;
    if (title.hasPointerCapture(event.pointerId)) {
      title.releasePointerCapture(event.pointerId);
    }
  }

  async function flushSectionSaves(ids?: Iterable<string>) {
    const targets = ids ? [...ids] : [...ctx.saveTimers.keys()];
    await Promise.all(
      targets.map(async (id) => {
        const timer = ctx.saveTimers.get(id);
        if (!timer) {
          return;
        }
        clearTimeout(timer);
        ctx.saveTimers.delete(id);
        const state = ctx.notes.get(id);
        if (!state) {
          return;
        }
        await ctx.api.saveSectionText(id, state);
        await ctx.api.saveSectionEditorView(id, state);
      }),
    );
  }

  function buildSection(note: Note): HTMLElement {
    const section = document.createElement("section");
    section.className = "stack-note";
    section.dataset.id = note.id;
    section.innerHTML = `${stackHeaderHtml()}
    ${conflictHtml()}
    ${markdownToolbarHtml()}
    <div class="stack-blocks"></div>
    <div class="stack-preview" hidden></div>
  `;
    const state = ctx.notes.get(note.id);
    if (state) {
      ctx.api.renderSectionBlocks(section, state);
    }
    section.addEventListener("dragover", (event) => {
      if (mediaPointer.draggingName || ![...(event.dataTransfer?.types ?? [])].includes("Files")) {
        return;
      }
      event.preventDefault();
      event.stopPropagation();
      section.classList.add("dropping");
    });
    section.addEventListener("dragleave", (event) => {
      if (event.relatedTarget instanceof Node && section.contains(event.relatedTarget)) {
        return;
      }
      section.classList.remove("dropping");
    });
    section.addEventListener("drop", (event) => {
      if (isPreviewWindow() || mediaPointer.draggingName) {
        return;
      }
      const files = filesFromTransfer(event.dataTransfer);
      if (files.length === 0) {
        return;
      }
      event.preventDefault();
      event.stopPropagation();
      section.classList.remove("dropping");
      void ctx.deps.editor.attachFiles(files, section);
    });
    const conflict = section.querySelector<HTMLElement>(".conflict");
    if (conflict) {
      conflicts.set(
        section,
        mountConflictBanner(conflict, {
          text: () => ctx.notes.get(note.id)?.content ?? "",
          serverText: (id) => invoke<string | null>("conflict_content", { id }),
          resolve: (id, choice) => resolveSectionConflict(section, id, choice),
        }),
      );
    }
    const header = section.querySelector<HTMLElement>("header");
    if (!header) {
      return section;
    }
    const liftFrom = (event: PointerEvent) => {
      header.dataset.moved = "0";
      void flushSectionSaves().catch((error: unknown) => {
        console.error(error);
      });
      beginSectionLift(section, header, event);
    };
    header.addEventListener("pointerdown", (event) => {
      if (event.button !== 0) {
        return;
      }
      const target = event.target;
      // A top-bar button clicks when pressed, and lifts the memo out when dragged.
      if (ctx.api.headerControl(target)) {
        ctx.api.armPressDrag(event, (move) => {
          liftFrom(event);
          moveSectionLift(section, header, move);
        });
        return;
      }
      if (ctx.api.dragBlocked(target)) {
        return;
      }
      event.stopPropagation();
      event.preventDefault();
      liftFrom(event);
    });
    header.addEventListener("pointermove", (event) => {
      moveSectionLift(section, header, event);
    });
    header.addEventListener("pointerup", (event) => {
      endSectionLift(header, event, true);
    });
    header.addEventListener("pointercancel", (event) => {
      endSectionLift(header, event, false);
    });
    section.addEventListener("click", (event) => {
      const state = ctx.notes.get(note.id);
      if (!state || !state.collapsed || ctx.pointer.pressTravel > 8 || header.dataset.moved === "1") {
        return;
      }
      if (
        event.target instanceof Element &&
        event.target.closest("textarea, .md-lines, button, input, .memo-menu, .audience-pop, .md-toolbar")
      ) {
        return;
      }
      if (ctx.api.holdCollapsed(note.id)) {
        ctx.api.paintChrome();
      }
    });
    section.addEventListener("pointerdown", (event) => {
      if (ctx.fold.autoOpenNewSection === note.id) {
        ctx.fold.autoOpenNewSection = null;
        ctx.fold.editingHoldSection = note.id;
      }
      if (event.button !== 0 || !inTauri() || isPreviewWindow()) {
        return;
      }
      const target = event.target;
      if (!(target instanceof Element)) {
        return;
      }
      if (
        target.closest(
          "header, button, input, textarea, .md-lines, .stack-preview, .media, .media-audio, .file-attachment, .audience-pop, .md-toolbar, .conflict, #resize-grip, .resize-handle",
        )
      ) {
        return;
      }
      ctx.api.startWindowDrag(event);
    });
    section.addEventListener("mouseenter", (event) => {
      ctx.pointer.cursorPoint = { x: event.clientX, y: event.clientY };
      ctx.pointer.cursorKnown = true;
      ctx.api.syncCollapsedPeek();
    });
    section.addEventListener("mouseleave", (event) => {
      ctx.pointer.cursorPoint = { x: event.clientX, y: event.clientY };
      ctx.pointer.cursorKnown = true;
      if (ctx.fold.autoOpenNewSection === note.id) {
        ctx.api.dismissAutoOpenNewSection();
      }
      ctx.api.syncCollapsedPeek();
      ctx.api.paintChrome();
    });
    const themeButton = section.querySelector<HTMLButtonElement>(".theme-toggle");
    const pop = section.querySelector<HTMLElement>(".color-pop");
    const hue = section.querySelector<HTMLInputElement>(".hue-slider");
    const colorButton = section.querySelector<HTMLButtonElement>(".color-toggle");
    colorButton?.addEventListener("click", () => {
      if (!pop) {
        return;
      }
      pop.hidden = !pop.hidden;
      colorButton.setAttribute("aria-expanded", String(!pop.hidden));
      if (!pop.hidden) {
        pop.scrollIntoView({ block: "nearest" });
      }
    });
    themeButton?.addEventListener("click", () => {
      const state = ctx.notes.get(note.id);
      if (!state) {
        return;
      }
      state.theme = ctx.api.sectionTheme(state) === "dark" ? "light" : "dark";
      ctx.api.paintSectionColor(section, state);
      ctx.api.paintSectionSlots(section, state);
      ctx.api.saveSectionLook(note.id, state);
    });
    hue?.addEventListener("input", () => {
      const state = ctx.notes.get(note.id);
      if (!state || !hue) {
        return;
      }
      ctx.api.setSectionHue(section, state, readHueSlider(hue));
    });
    section.querySelectorAll<HTMLButtonElement>(".hue-slot").forEach((slot) => {
      slot.addEventListener("click", () => {
        const state = ctx.notes.get(note.id);
        const raw = slot.dataset.hue;
        if (!state || raw == null || raw === "") {
          return;
        }
        ctx.api.setSectionHue(section, state, Number(raw));
      });
    });
    section.querySelector<HTMLButtonElement>(".hue-add")?.addEventListener("click", () => {
      const state = ctx.notes.get(note.id);
      if (!state || !hue) {
        return;
      }
      const value = ctx.api.sectionHue(state) ?? readHueSlider(hue);
      const swatches = hueSwatches();
      if (value == null || swatches.includes(value) || swatches.length >= 6) {
        return;
      }
      void saveHueSwatches([...swatches, value]).then(() => {
        ctx.api.setSectionHue(section, state, value);
      });
    });
    const markdownToggle = section.querySelector<HTMLButtonElement>(".markdown-toggle");
    const markdownToolbar = section.querySelector<HTMLElement>(".md-toolbar");
    const formatToggle = section.querySelector<HTMLButtonElement>(".format-toggle");
    const formatPop = section.querySelector<HTMLElement>(".format-pop");
    const applySectionMarkdown = (kind: string) => {
      const state = ctx.notes.get(note.id);
      if (!state) {
        return;
      }
      const field = ctx.api.sectionTargetArea(section, state);
      if (!field) {
        return;
      }
      const { start, end } = ctx.api.sectionAreaSelection(field, state);
      const value = field.value;
      const edit =
        kind === "bold"
          ? wrapText(value, start, end, "**", "**")
          : kind === "italic"
            ? wrapText(value, start, end, "*", "*")
            : kind === "title"
              ? applyTitle(value, start, end)
              : kind === "list"
                ? applyList(value, start, end)
                : kind === "ordered"
                  ? applyOrdered(value, start, end)
                  : kind === "task"
                    ? applyTask(value, start, end)
                    : kind === "quote"
                      ? applyQuote(value, start, end)
                      : kind === "code"
                        ? applyCode(value, start, end)
                        : kind === "json"
                          ? applyJsonFormat(value)
                          : null;
      if (!edit) {
        return;
      }
      ctx.api.applySectionEdit(section, state, field, edit);
    };
    if (state?.mdBar && markdownToggle && markdownToolbar) {
      markdownToggle.setAttribute("aria-pressed", "true");
      markdownToolbar.hidden = false;
    }
    markdownToolbar?.addEventListener("mousedown", (event) => {
      event.preventDefault();
    });
    markdownToggle?.addEventListener("click", () => {
      const held = ctx.notes.get(note.id);
      if (!markdownToggle || !markdownToolbar || !held) {
        return;
      }
      held.mdBar = !held.mdBar;
      markdownToggle.setAttribute("aria-pressed", String(held.mdBar));
      markdownToolbar.hidden = !held.mdBar;
      closeMemoMenus();
    });
    markdownToolbar?.addEventListener("click", (event) => {
      const button = event.target instanceof Element ? event.target.closest("button") : null;
      const kind = button?.dataset.markdown;
      if (!kind) {
        return;
      }
      applySectionMarkdown(kind);
    });
    formatToggle?.addEventListener("click", () => {
      if (!formatPop || !formatToggle) {
        return;
      }
      const open = formatPop.hidden;
      const held = ctx.notes.get(note.id);
      if (open && held) {
        paintLanguageMenu(formatPop, held.codeLang, detectedMemoLanguage(section));
      } else {
        toggleLanguageList(formatPop, false);
      }
      formatPop.hidden = !open;
      formatToggle.setAttribute("aria-expanded", String(open));
    });
    formatPop?.addEventListener("click", (event) => {
      const held = ctx.notes.get(note.id);
      const picked = pickedLanguage(event.target);
      if (picked !== undefined && held) {
        held.codeLang = picked;
        ctx.api.paintSectionCoder(section, held);
        refreshEditorFields(section);
        ctx.api.scheduleSectionSave(section, held);
        closeMemoMenus();
        return;
      }
      const button = event.target instanceof Element ? event.target.closest("button") : null;
      const action = button?.dataset.format;
      if (!action || !held) {
        return;
      }
      if (action === "lang" && formatPop) {
        toggleLanguageList(formatPop);
        return;
      }
      if (action === "wrap") {
        held.wrap = !held.wrap;
        ctx.api.paintSectionCoder(section, held);
        refreshEditorFields(section);
        resizeAllBlockTextareas(section);
        ctx.api.scheduleSectionSave(section, held);
        closeMemoMenus();
        return;
      }
      if (action === "document") {
        applySectionMarkdown("json");
        closeMemoMenus();
      }
    });
    const mode = section.querySelector<HTMLButtonElement>(".mode-toggle");
    const preview = section.querySelector<HTMLElement>(".stack-preview");
    if (mode) {
      paintPreviewRow(mode, false, ctx.deps.editor.previewShortcut());
    }
    mode?.addEventListener("click", () => {
      ctx.api.toggleSectionPreview(section);
      closeMemoMenus();
    });
    const coderToggle = section.querySelector<HTMLButtonElement>(".coder-toggle");
    coderToggle?.addEventListener("click", () => {
      const state = ctx.notes.get(note.id);
      if (!state) {
        return;
      }
      state.coder = !memoUsesCoder(state.coder);
      ctx.api.paintSectionCoder(section, state);
      const previewOpen = section.querySelector<HTMLElement>(".stack-preview");
      if (!previewOpen || previewOpen.hidden) {
        ctx.api.renderSectionBlocks(section, state);
      }
      refreshEditorFields(section);
      resizeAllBlockTextareas(section);
      ctx.api.saveSectionLook(note.id, state);
      closeMemoMenus();
    });
    preview?.addEventListener("change", (event) => {
      const target = event.target;
      const state = ctx.notes.get(note.id);
      if (!(target instanceof HTMLInputElement) || target.type !== "checkbox" || !state || !preview) {
        return;
      }
      const boxes = [...preview.querySelectorAll("input[type='checkbox']")];
      const index = boxes.indexOf(target);
      if (index < 0) {
        return;
      }
      const next = toggleTask(state.content, index, target.checked);
      if (next == null || next === state.content) {
        if (next == null) {
          target.checked = !target.checked;
        }
        return;
      }
      ctx.api.pushSectionUndo(state, true);
      state.content = next;
      state.blocks = parseBlocks(next);
      ctx.api.renderSectionBlocks(section, state);
      ctx.api.scheduleSectionSave(section, state);
    });
    preview?.addEventListener("dblclick", (event) => {
      if (
        event.target instanceof Element &&
        event.target.closest("a, input, img, video, audio, .media-audio, .file-attachment, button")
      ) {
        return;
      }
      const state = ctx.notes.get(note.id);
      mode?.click();
      if (state) {
        ctx.api.sectionTargetArea(section, state)?.focus();
      }
    });
    const visLabel = section.querySelector<HTMLButtonElement>(".visibility-label");
    const audPop = section.querySelector<HTMLElement>(".audience-pop");
    const spaceChoices = section.querySelector<HTMLElement>(".space-choices");
    const closeSectionAudience = () => {
      if (audPop) audPop.hidden = true;
      visLabel?.setAttribute("aria-expanded", "false");
    };
    visLabel?.addEventListener("click", () => {
      if (!audPop) {
        return;
      }
      if (audPop.hidden) {
        audPop.hidden = false;
        visLabel.setAttribute("aria-expanded", "true");
        if (spaceChoices) {
          revealPressedChoice(spaceChoices);
        }
        return;
      }
      closeSectionAudience();
    });
    const sectionHeader = section.querySelector("header");
    if (sectionHeader) {
      wireMemoMenu(sectionHeader, {
        remove: async () => {
          // The last typed text is stored first, so Undo brings it back too.
          await flushSectionSaves([note.id]).catch((error: unknown) => {
            console.error(error);
          });
          const deleted = await invoke<DeletedNote | null>("delete_note", { id: note.id });
          if (deleted) {
            showUndoToast(deleted, async () => {
              await invoke("restore_note", { id: deleted.id });
            });
          }
        },
      });
    }
    const aiAnchor = section.querySelector<HTMLElement>(".ai-anchor");
    if (aiAnchor && !isPreviewWindow()) {
      mountLlmBubble(aiAnchor, {
        host: section,
        noteId: () => note.id,
        ensureNoteId: () => Promise.resolve(note.id),
        title: () => noteTitle(ctx.notes.get(note.id)?.content ?? ""),
        text: () => ctx.notes.get(note.id)?.content ?? "",
        replace(next) {
          const held = ctx.notes.get(note.id);
          if (!held) {
            return;
          }
          ctx.api.pushSectionUndo(held, true);
          held.blocks = parseBlocks(next);
          held.content = serializeBlocks(held.blocks);
          ctx.api.renderSectionBlocks(section, held);
          ctx.api.scheduleSectionSave(section, held);
        },
        visibility: () => ctx.notes.get(note.id)?.visibility || null,
        selectionRoots: () =>
          [".stack-blocks", ".stack-preview"].flatMap((selector) => {
            const root = section.querySelector<HTMLElement>(selector);
            return root ? [root] : [];
          }),
        onAvailability: () => ctx.api.syncHeaderCompact(),
      });
    }
    if (!isPreviewWindow()) {
      mountRecordingTools({
        roots: () => {
          const root = section.querySelector<HTMLElement>(".stack-blocks");
          return root ? [root] : [];
        },
        noteId: () => note.id,
        visibility: () => ctx.notes.get(note.id)?.visibility || null,
        text: () => ctx.notes.get(note.id)?.content ?? "",
        replace(next) {
          const held = ctx.notes.get(note.id);
          if (!held) {
            return;
          }
          ctx.api.pushSectionUndo(held, true);
          held.blocks = parseBlocks(next);
          held.content = serializeBlocks(held.blocks);
          ctx.api.renderSectionBlocks(section, held);
          ctx.api.scheduleSectionSave(section, held);
        },
      });
    }
    const recAnchor = section.querySelector<HTMLElement>(".rec-anchor");
    if (recAnchor && !isPreviewWindow()) {
      mountDictation(recAnchor, {
        host: section,
        noteId: () => note.id,
        visibility: () => ctx.notes.get(note.id)?.visibility || null,
        text: () => ctx.notes.get(note.id)?.content ?? "",
        replace(next, quiet) {
          const held = ctx.notes.get(note.id);
          if (!held) {
            return;
          }
          if (!quiet) {
            ctx.api.pushSectionUndo(held, true);
          }
          held.blocks = parseBlocks(next);
          held.content = serializeBlocks(held.blocks);
          ctx.api.renderSectionBlocks(section, held);
          ctx.api.scheduleSectionSave(section, held);
        },
        insertAtCursor(text) {
          const held = ctx.notes.get(note.id);
          const area = held ? ctx.api.sectionTargetArea(section, held) : null;
          if (!held || !area) {
            return;
          }
          const { start, end } = ctx.api.sectionAreaSelection(area, held);
          const value = `${area.value.slice(0, start)}${text}${area.value.slice(end)}`;
          const cursor = start + text.length;
          ctx.api.applySectionEdit(section, held, area, { value, start: cursor, end: cursor });
        },
        placeCaret(offset) {
          const held = ctx.notes.get(note.id);
          const container = section.querySelector<HTMLElement>(".stack-blocks");
          const found = held ? caretAt(held.blocks, offset) : null;
          if (!held || !container || !found) {
            return;
          }
          const caret = { index: found.index, start: found.at, end: found.at };
          held.caret = caret;
          keepScroll([container], () => restoreCaret(container, caret));
        },
        fieldRoots: () =>
          [".stack-blocks", ".stack-preview"].flatMap((selector) => {
            const root = section.querySelector<HTMLElement>(selector);
            return root ? [root] : [];
          }),
        onAvailability: () => ctx.api.syncHeaderCompact(),
      });
    }
    section.querySelector<HTMLButtonElement>(".pin-toggle")?.addEventListener("click", () => {
      void (async () => {
        await flushSectionSaves([note.id]);
        await invoke("set_pinned", { id: note.id, pinned: false, fromComposer: false });
      })().catch((error: unknown) => {
        console.error(error);
      });
    });
    section.querySelector<HTMLButtonElement>(".fold-toggle")?.addEventListener("click", (event) => {
      event.stopPropagation();
      const id = section.dataset.id;
      const state = id ? ctx.notes.get(id) : undefined;
      if (!id || !state) {
        return;
      }
      void ctx.api.toggleSection(id);
    });
    return section;
  }

  let loadTicket = 0;

  async function loadStack() {
    if (!ctx.dom.stack) {
      return;
    }
    if (!ctx.deps.pinnedNoteId || !inTauri()) {
      ctx.notes.clear();
      ctx.dom.stack.replaceChildren();
      ctx.dom.frame?.classList.remove("has-stack");
      ctx.deps.card.classList.remove("stacked-host", "is-bar");
      return;
    }
    loadTicket += 1;
    const ticket = loadTicket;
    const unsaved = (id: string, state: SectionState) => ctx.saveTimers.has(id) || state.saving > 0;
    const before = new Map([...ctx.notes].map(([id, state]) => [id, unsaved(id, state) ? null : state.revision]));
    const notes = await invoke<Note[]>("stack_chain", { hostId: ctx.deps.pinnedNoteId });
    if (ticket !== loadTicket) {
      // A newer reload is running, and its answer is newer than this one.
      return;
    }
    const isStale = (id: string) => {
      const state = ctx.notes.get(id);
      return Boolean(state && before.has(id) && (unsaved(id, state) || before.get(id) !== state.revision));
    };
    const existing = [...ctx.dom.stack.children].map((node) => (node as HTMLElement).dataset.id);
    const previous = new Set(existing.filter((id): id is string => Boolean(id)));
    const nextIds = notes.map((note) => note.id);
    const same = existing.length === nextIds.length && existing.every((id, index) => id === nextIds[index]);
    const joinedIds = ctx.size.initialSizeSynced ? nextIds.filter((id) => !previous.has(id)) : [];
    // The backend folds the whole stack when a memo joins a large one. A memo that Undo put back
    // leaves the others as they are.
    const autoFoldedJoin = joinedIds.length > 0 && notes.length >= 3 && notes.every((note) => note.collapsed);
    if (autoFoldedJoin) {
      ctx.fold.hostCollapsed = true;
      ctx.fold.hostHover = false;
      ctx.fold.suppressHostHover = ctx.api.isElementHovered(ctx.deps.card);
      const joinedId = joinedIds[0];
      ctx.fold.editingHoldSection = joinedId;
      ctx.fold.autoOpenNewSection = joinedId;
      ctx.fold.lastActiveSection = joinedId;
    }
    const ids = new Set(nextIds);
    for (const id of [...ctx.notes.keys()]) {
      if (!ids.has(id)) {
        ctx.notes.delete(id);
      }
    }
    for (const note of notes) {
      const prev = ctx.notes.get(note.id);
      const isJoined = autoFoldedJoin && note.id === joinedIds[0];
      const stored = {
        collapsed: autoFoldedJoin ? true : Boolean(note.collapsed),
        hover: autoFoldedJoin ? false : (prev?.hover ?? false),
        suppressHover: autoFoldedJoin && !isJoined ? true : (prev?.suppressHover ?? false),
        hueLight: note.hueLight,
        hueDark: note.hueDark,
        swatches: [...note.swatches],
        opacity: note.opacity,
        visibility: note.visibility || "PRIVATE",
        space: note.space || "",
        syncState: note.syncState || "local",
        lastError: note.lastError ?? null,
      };
      if (prev) {
        // The fields on screen write to this object, so it is updated and never replaced.
        // syncSection decides about the text.
        Object.assign(prev, stored);
        prev.theme ??= namedTheme(note.theme);
        prev.coder ??= note.coder ?? null;
        continue;
      }
      ctx.notes.set(note.id, {
        ...stored,
        loaded: note.content,
        revision: 0,
        saving: 0,
        content: note.content,
        blocks: parseBlocks(note.content),
        caret: null,
        history: new BlockHistory(),
        theme: namedTheme(note.theme),
        coder: note.coder ?? null,
        wrap: note.lineWrap === true,
        codeLang: note.codeLang || null,
        fontStep: note.fontStep ?? 0,
        folds: denseLines(note.folds),
        marks: denseLines(note.marks),
        mdBar: false,
      });
    }
    if (!same) {
      const sections = notes.map((note) => buildSection(note));
      ctx.dom.stack.replaceChildren(...sections);
      for (const section of sections) {
        const id = section.dataset.id || "";
        const state = ctx.notes.get(id);
        if (!previous.has(id) && state && !ctx.api.sectionBarOnly(id, state)) {
          section.classList.add("joining");
        }
      }
    }
    const stackEl = ctx.dom.stack;
    notes.forEach((note, index) => {
      const section = stackEl.children[index];
      if (section instanceof HTMLElement) {
        syncSection(section, note, isStale(note.id));
      }
    });
    if (autoFoldedJoin) {
      const joinedId = joinedIds[0];
      const joinedSection = ctx.dom.stack.querySelector<HTMLElement>(`.stack-note[data-id="${CSS.escape(joinedId)}"]`);
      const joinedState = ctx.notes.get(joinedId);
      if (joinedSection && joinedState) {
        ctx.api.sectionTargetArea(joinedSection, joinedState)?.focus();
      }
    }
    ctx.dom.frame?.classList.toggle("has-stack", notes.length > 0);
    ctx.deps.card.classList.toggle("stacked-host", notes.length > 0);
    ctx.deps.card.classList.toggle("is-bar", notes.length > 0 && ctx.api.hostBarOnly());
    if (!ctx.size.initialSizeSynced) {
      ctx.size.initialSizeSynced = true;
      const box = ctx.dom.frame?.clientHeight ?? 0;
      const { opens, bars } = ctx.api.stackCounts();
      if (opens === 1 && bars === 0 && box > 100) {
        ctx.size.openNoteHeight = Math.max(160, Math.round(box));
        ctx.size.savedHostHeight = 56 + ctx.size.openNoteHeight;
      } else if (opens > 1 && box >= opens * 260 + bars * NOTE_BAR) {
        ctx.size.openNoteHeight = Math.max(160, Math.round((box - bars * NOTE_BAR) / opens));
        ctx.size.savedHostHeight = 56 + ctx.size.openNoteHeight;
      }
    }
    ctx.api.applyOpenHeight();
    if (autoFoldedJoin) {
      const joinedId = joinedIds[0];
      document.documentElement.classList.toggle("collapsed", ctx.fold.hostCollapsed);
      document.documentElement.classList.toggle("hover-open", ctx.fold.hostCollapsed && !ctx.api.hostBarOnly());
      ctx.deps.editor.syncTitle();
      ctx.deps.look.paintThemeIcon();
      ctx.api.syncActiveNoteHeader();
      ctx.fold.suppressHostHover = ctx.api.isElementHovered(ctx.deps.card);
      ctx.dom.stack.querySelectorAll<HTMLElement>(".stack-note").forEach((section) => {
        const id = section.dataset.id;
        const state = id ? ctx.notes.get(id) : undefined;
        if (state && id !== joinedId) {
          state.suppressHover = ctx.api.isElementHovered(section);
        }
      });
    }
    const target = ctx.api.targetWindowHeight();
    const current = await ctx.api.logicalHeight();
    if (!same || Math.abs(target - current) > 4) {
      ctx.api.cancelHeightTween();
      await ctx.api.setLogicalHeight(target);
    }
    ctx.size.chromeSignature = `${ctx.api.stackCounts().opens}:${ctx.api.stackCounts().bars}:${ctx.api.hasStack() ? 1 : 0}`;
  }

  return { loadStack, refreshSectionConflict };
}
