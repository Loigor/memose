/** Folding in a textarea: the field shows folded text while `value` and the caret stay in source terms. */

import {
  braceFolds,
  displayToSource,
  expandFolds,
  FOLD_SENTINEL,
  foldsAfterEdit,
  foldView,
  holesAfterEdit,
  isFoldHole,
  sentinelCount,
  sourceToDisplay,
} from "../code-fold.ts";
import { paintEditorField } from "../editor-field.ts";
import { copyIndentAfterBreak, taskListOnEnter } from "../markdown-edit.ts";
import { foldSyntax } from "./language.ts";
import { syncMarks } from "./marks.ts";
import {
  codeSurface,
  foldState,
  type FoldState,
  linePitch,
  nativeEnd,
  nativeStart,
  notifyEditorView,
  protoDesc,
  readNative,
  rowHeights,
  setNativeRange,
  sourceText,
  writeNative,
} from "./state.ts";

export function keepWrapEnter(area: HTMLTextAreaElement, event: KeyboardEvent) {
  if (
    event.key !== "Enter" ||
    event.shiftKey ||
    event.altKey ||
    event.metaKey ||
    event.ctrlKey ||
    event.isComposing ||
    area.readOnly ||
    !area.closest(".md-field")?.hasAttribute("data-wrap")
  ) {
    return;
  }
  const value = readNative(area);
  const start = nativeStart(area);
  const end = nativeEnd(area);
  if (area.dataset.kind !== "code" && taskListOnEnter(value, start, end)) {
    return;
  }
  event.preventDefault();
  foldWrite = true;
  writeNative(area, value.slice(0, start) + "\n" + value.slice(end));
  setNativeRange(area, start + 1, start + 1);
  foldWrite = false;
  area.dataset.indentBreak = "1";
  area.dispatchEvent(new InputEvent("input", { bubbles: true, inputType: "insertLineBreak" }));
}

let foldWrite = false;

function toSource(area: HTMLTextAreaElement, offset: number): number {
  const state = foldState.get(area);
  if (!state || state.folds.size === 0) {
    return offset;
  }
  return displayToSource(readNative(area), state.holes, offset);
}

function toDisplay(area: HTMLTextAreaElement, offset: number): number {
  const state = foldState.get(area);
  if (!state || state.folds.size === 0) {
    return offset;
  }
  return sourceToDisplay(readNative(area), state.holes, offset);
}

function defineCaret(
  area: HTMLTextAreaElement,
  name: "selectionStart" | "selectionEnd",
  desc: PropertyDescriptor | undefined,
) {
  if (!desc?.get || !desc.set || Object.prototype.hasOwnProperty.call(area, name)) {
    return;
  }
  const read = desc.get;
  const write = desc.set;
  Object.defineProperty(area, name, {
    configurable: true,
    get() {
      return toSource(area, read.call(area));
    },
    set(next: number) {
      write.call(area, toDisplay(area, Number(next)));
    },
  });
}

function installValue(area: HTMLTextAreaElement) {
  if (Object.prototype.hasOwnProperty.call(area, "value")) {
    return;
  }
  Object.defineProperty(area, "value", {
    configurable: true,
    get() {
      const state = foldState.get(area);
      if (!state || state.folds.size === 0) {
        return readNative(area);
      }
      return state.source;
    },
    set(next: string) {
      const state = foldState.get(area);
      writeNative(area, String(next));
      if (state) {
        state.source = String(next);
        state.folds.clear();
        state.holes = [];
        state.view = foldView(state.source, state.folds, state.syntax);
      }
    },
  });
  defineCaret(area, "selectionStart", protoDesc("selectionStart"));
  defineCaret(area, "selectionEnd", protoDesc("selectionEnd"));
  area.setSelectionRange = (start: number, end: number, direction?: "forward" | "backward" | "none") => {
    HTMLTextAreaElement.prototype.setSelectionRange.call(area, toDisplay(area, start), toDisplay(area, end), direction);
  };
}

function rememberView(state: FoldState) {
  state.view = foldView(state.source, state.folds, state.syntax);
  state.folds = new Set(state.view.foldedLines);
  state.holes = state.view.holes;
}

function showFolded(area: HTMLTextAreaElement, caret: number) {
  const state = foldState.get(area);
  if (!state) {
    return;
  }
  state.syntax = foldSyntax(area);
  rememberView(state);
  const at = sourceToDisplay(state.view.display, state.view.holes, caret);
  foldWrite = true;
  writeNative(area, state.view.display);
  setNativeRange(area, at, at);
  foldWrite = false;
  fitFoldHeight(area);
  paintEditorField(area);
}

function fitFoldHeight(area: HTMLTextAreaElement) {
  const blocks = area.closest<HTMLElement>("#blocks, .stack-blocks");
  const top = blocks?.scrollTop ?? 0;
  area.style.height = "0px";
  const minH = area.classList.contains("grow") ? 64 : 22;
  area.style.height = `${Math.max(minH, area.scrollHeight)}px`;
  if (blocks) {
    blocks.scrollTop = top;
  }
}

export function attachFolding(area: HTMLTextAreaElement) {
  if (area.dataset.folding === "1") {
    return;
  }
  area.dataset.folding = "1";
  area.addEventListener("keydown", (event) => {
    const state = foldState.get(area);
    if (!state || state.folds.size === 0 || foldWrite || area.readOnly) {
      return;
    }
    const native = readNative(area);
    const at = nativeStart(area);
    const end = nativeEnd(area);
    if (at !== end) {
      return;
    }
    const hit = event.key === "Backspace" ? native[at - 1] : event.key === "Delete" ? native[at] : "";
    if (hit !== FOLD_SENTINEL) {
      return;
    }
    const hole = sentinelCount(native.slice(0, event.key === "Backspace" ? at - 1 : at));
    if (!isFoldHole(state.holes[hole])) {
      return;
    }
    event.preventDefault();
    const line = state.view.foldedLines[state.holes.slice(0, hole).filter(isFoldHole).length];
    if (line === undefined) {
      return;
    }
    const sourceAt = displayToSource(native, state.holes, at);
    state.folds.delete(line);
    showFolded(area, sourceAt);
    notifyEditorView(area);
  });
  area.addEventListener("copy", (event) => takeFolded(area, event));
  area.addEventListener("cut", (event) => takeFolded(area, event));
  area.addEventListener(
    "beforeinput",
    (event) => {
      if (event.inputType === "insertLineBreak" || event.inputType === "insertParagraph") {
        area.dataset.indentBreak = "1";
      }
    },
    true,
  );
  area.addEventListener(
    "input",
    () => {
      const breaking = area.dataset.indentBreak === "1";
      delete area.dataset.indentBreak;
      if (foldWrite) {
        return;
      }
      if (breaking && codeSurface(area)) {
        applyBreakIndent(area);
      }
      const state = foldState.get(area);
      if (state && state.folds.size > 0) {
        const display = readNative(area);
        state.holes = holesAfterEdit(state.view.display, display, nativeStart(area), state.holes);
        const sourceAt = displayToSource(display, state.holes, nativeStart(area));
        state.source = expandFolds(display, state.holes);
        state.syntax = foldSyntax(area);
        state.folds = foldsAfterEdit(state.source, state.holes, state.syntax);
        const next = foldView(state.source, state.folds, state.syntax);
        if (next.display !== display) {
          showFolded(area, sourceAt);
        } else {
          state.view = next;
          state.folds = new Set(next.foldedLines);
          state.holes = next.holes;
        }
        notifyEditorView(area);
      }
      syncMarks(area);
    },
    true,
  );
}

/** Copies the selected text with the lines folded inside it, which the textarea does not have. */
function takeFolded(area: HTMLTextAreaElement, event: ClipboardEvent) {
  const state = foldState.get(area);
  const native = readNative(area);
  const start = nativeStart(area);
  const end = nativeEnd(area);
  if (!state || state.folds.size === 0 || !event.clipboardData || sentinelCount(native.slice(start, end)) === 0) {
    return;
  }
  event.preventDefault();
  event.clipboardData.setData("text/plain", state.source.slice(toSource(area, start), toSource(area, end)));
  if (event.type !== "cut" || area.readOnly) {
    return;
  }
  // An undo step of its own, taken before the text changes.
  area.dispatchEvent(new CustomEvent("memose-undo", { bubbles: true }));
  foldWrite = true;
  writeNative(area, native.slice(0, start) + native.slice(end));
  setNativeRange(area, start, start);
  foldWrite = false;
  area.dispatchEvent(new InputEvent("input", { bubbles: true, inputType: "deleteByCut" }));
}

function applyBreakIndent(area: HTMLTextAreaElement) {
  const edit = copyIndentAfterBreak(readNative(area), nativeStart(area));
  if (!edit) {
    return;
  }
  foldWrite = true;
  writeNative(area, edit.value);
  setNativeRange(area, edit.start, edit.end);
  foldWrite = false;
}

export function toggleFold(area: HTMLTextAreaElement, event: MouseEvent) {
  const button = event.target instanceof Element ? event.target.closest(".md-fold") : null;
  if (!(button instanceof HTMLElement)) {
    return;
  }
  event.preventDefault();
  const line = Number(button.dataset.line);
  if (!Number.isInteger(line)) {
    return;
  }
  let state = foldState.get(area);
  if (!state) {
    const syntax = foldSyntax(area);
    const source = readNative(area);
    state = { source, folds: new Set(), holes: [], view: foldView(source, new Set(), syntax), syntax };
    foldState.set(area, state);
    installValue(area);
  } else if (state.folds.size === 0) {
    // Text typed while nothing was folded is only in the textarea.
    state.source = readNative(area);
  }
  if (state.folds.has(line)) {
    state.folds.delete(line);
  } else {
    state.folds.add(line);
  }
  showFolded(area, area.selectionStart ?? 0);
  notifyEditorView(area);
}

/** The field's foldable ranges in source lines, each from its opener to its closer line. */
export function foldRanges(area: HTMLTextAreaElement): Array<{ start: number; end: number }> {
  return braceFolds(sourceText(area), foldSyntax(area));
}

export function readFolds(root: ParentNode, current: number[][] = []): number[][] {
  const folds = current.map((lines) => [...lines]);
  for (const area of root.querySelectorAll<HTMLTextAreaElement>("textarea")) {
    const index = Number(area.dataset.index);
    if (!Number.isInteger(index) || index < 0) {
      continue;
    }
    const lines = foldState.get(area)?.folds;
    folds[index] = lines && lines.size > 0 ? [...lines].sort((a, b) => a - b) : [];
  }
  return folds;
}

export function writeFolds(root: ParentNode, folds: number[][] | undefined) {
  const saved = folds ?? [];
  for (const area of root.querySelectorAll<HTMLTextAreaElement>("textarea")) {
    const index = Number(area.dataset.index);
    const lines = Number.isInteger(index) ? (saved[index] ?? []) : [];
    const kept = lines.filter((line) => Number.isInteger(line) && line >= 0);
    if (kept.length === 0) {
      const state = foldState.get(area);
      if (state && state.folds.size > 0) {
        const caret = area.selectionStart ?? 0;
        state.folds.clear();
        showFolded(area, caret);
        foldState.delete(area);
      }
      continue;
    }
    const caret = area.selectionStart ?? 0;
    const source = sourceText(area);
    const syntax = foldSyntax(area);
    const state: FoldState = {
      source,
      folds: new Set(kept),
      holes: [],
      view: foldView(source, new Set(), syntax),
      syntax,
    };
    foldState.set(area, state);
    installValue(area);
    showFolded(area, caret);
  }
}

export function paintFoldMarks(area: HTMLTextAreaElement, field: HTMLElement) {
  const host = field.querySelector<HTMLElement>(":scope > .md-folds");
  if (!host) {
    return;
  }
  const coder = field.hasAttribute("data-coder");
  // The column stays in place for every coder field so gutters and text line up across blocks.
  host.hidden = !coder;
  const state = foldState.get(area);
  const shown =
    state && state.folds.size > 0 ? state.view : coder ? foldView(readNative(area), new Set(), foldSyntax(area)) : null;
  const markers = shown?.markers ?? [];
  const numbers = shown?.numbers ?? [];
  if (!coder || !markers.some((mark) => mark != null)) {
    host.replaceChildren();
    delete host.dataset.key;
    return;
  }
  const style = getComputedStyle(area);
  const padTop = Number.parseFloat(style.paddingTop) || 0;
  const lineHeight = linePitch(style);
  const heights = rowHeights(area, markers.length, lineHeight);
  const key = `${padTop}:${lineHeight}:${markers.join(",")}:${heights.join(",")}`;
  if (host.dataset.key === key) {
    return;
  }
  host.dataset.key = key;
  const spacer = document.createElement("div");
  spacer.className = "md-fold-spacer";
  spacer.style.height = `${padTop + heights.reduce((sum, height) => sum + height, 0)}px`;
  let top = padTop;
  markers.forEach((mark, index) => {
    const height = heights[index] ?? lineHeight;
    if (mark) {
      const button = document.createElement("button");
      button.type = "button";
      button.className = "md-fold";
      button.dataset.line = String((numbers[index] ?? 1) - 1);
      button.dataset.mark = mark;
      button.setAttribute("aria-expanded", mark === "open" ? "true" : "false");
      button.setAttribute("aria-label", mark === "shut" ? "Unfold" : "Fold");
      button.style.top = `${top}px`;
      button.style.height = `${lineHeight}px`;
      spacer.append(button);
    }
    top += height;
  });
  host.replaceChildren(spacer);
}
