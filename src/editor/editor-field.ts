/** An editor field: a textarea with a painted copy of its text behind it, line numbers, folds, and marks. */

import { showFoldMarks } from "./code-fold.ts";
import { highlightCode } from "./code-highlight.ts";
import { attachFolding, keepWrapEnter, paintFoldMarks, toggleFold } from "./field/folding.ts";
import {
  clearGutter,
  codeGutter,
  gutterNumbers,
  paintNumbers,
  primaryGutter,
  renumberGutters,
  sourceLineCount,
} from "./field/gutter.ts";
import { memoLanguage, paintLang, placeLangBadge } from "./field/language.ts";
import { markLongLines, overflowLayer, paintCaretLine, watchCaretLines } from "./field/lines.ts";
import { attachLineMarks, paintMarkBars } from "./field/marks.ts";
import {
  contiguous,
  fieldUsesCoder,
  foldState,
  lineCount,
  linePitch,
  readNative,
  rowHeights,
  sourceText,
} from "./field/state.ts";
import {
  applyFontVars,
  clampFont,
  clearFontVars,
  CODE_FONT,
  fontMetrics,
  MEMO_FONT,
  nextStep,
  usableStep,
  type ZoomKey,
} from "./font-size.ts";
import { setIndentWidth } from "./markdown-edit.ts";
import { highlightMarkdown } from "./md-highlight.ts";

export { codeSurface } from "./field/state.ts";
export { detectedMemoLanguage } from "./field/language.ts";
export { foldRanges, readFolds, writeFolds } from "./field/folding.ts";
export { readLineMarks, writeLineMarks } from "./field/marks.ts";

export type HighlightScheme = "paper" | "cool" | "mono";

export type EditorPrefs = {
  coderEditor: boolean;
  markdownHighlight: boolean;
  markdownScheme: HighlightScheme;
  indentWidth?: number;
  memoFontSize?: number;
  codeFontSize?: number;
};

let prefs: EditorPrefs = {
  coderEditor: false,
  markdownHighlight: true,
  markdownScheme: "paper",
  indentWidth: 2,
  memoFontSize: MEMO_FONT.fallback,
  codeFontSize: CODE_FONT.fallback,
};

export function editorPrefs(): EditorPrefs {
  return prefs;
}

export function namedScheme(value: string | null | undefined): HighlightScheme {
  if (value === "cool" || value === "mono") {
    return value;
  }
  return "paper";
}

export function memoUsesCoder(explicit: boolean | null | undefined): boolean {
  if (explicit === true || explicit === false) {
    return explicit;
  }
  return prefs.coderEditor;
}

export type EditorFieldOptions = {
  /**
   * False mounts a read-only view (markdown preview): text can be selected and blocks folded, but
   * not edited. It is not a block field, so editor navigation and shortcuts skip it.
   */
  editable?: boolean;
};

export function wrapEditorField(area: HTMLTextAreaElement, options: EditorFieldOptions = {}): HTMLElement {
  const editable = options.editable !== false;
  if (editable) {
    area.setAttribute("data-block-field", "");
  } else {
    area.readOnly = true;
  }
  attachFolding(area);
  const existing = area.closest(".md-field");
  if (existing instanceof HTMLElement) {
    attachLineMarks(existing, area);
    paintEditorField(area);
    return existing;
  }
  const field = document.createElement("div");
  field.className = "md-field";
  field.toggleAttribute("data-readonly", !editable);
  const folds = document.createElement("div");
  folds.className = "md-folds";
  folds.hidden = true;
  const gutter = document.createElement("div");
  gutter.className = "md-gutter";
  gutter.setAttribute("aria-hidden", "true");
  const surface = document.createElement("div");
  surface.className = "md-surface";
  const highlight = document.createElement("pre");
  highlight.className = "md-hl";
  highlight.setAttribute("aria-hidden", "true");
  surface.append(highlight, area, overflowLayer(surface));
  field.append(gutter, folds, surface);
  if (editable) {
    attachLineMarks(field, area);
  }
  folds.addEventListener("mousedown", (event) => toggleFold(area, event));
  area.addEventListener("scroll", () => syncEditorScroll(area));
  const caretLine = () => paintCaretLine(area);
  for (const name of ["focus", "blur", "keyup", "mouseup", "input", "select", "selectionchange"]) {
    area.addEventListener(name, caretLine);
  }
  watchCaretLines();
  area.addEventListener("keydown", (event) => {
    keepWrapEnter(area, event);
  });
  let resizeFrame = 0;
  new ResizeObserver(() => {
    // A window resize repaints every field once when it settles.
    if (resizeFrame || editorResizing) {
      return;
    }
    resizeFrame = requestAnimationFrame(() => {
      resizeFrame = 0;
      if (area.closest(".md-field")?.hasAttribute("data-wrap")) {
        paintEditorField(area);
      } else {
        markLongLines(highlight, fieldUsesCoder(area));
      }
    });
  }).observe(surface);
  paintEditorField(area);
  return field;
}

export function paintEditorField(area: HTMLTextAreaElement) {
  const field = area.closest(".md-field");
  if (!(field instanceof HTMLElement)) {
    return;
  }
  const highlight = field.querySelector<HTMLElement>(".md-hl");
  const gutter = primaryGutter(field);
  if (!highlight || !gutter) {
    return;
  }
  const coder = fieldUsesCoder(area);
  field.toggleAttribute("data-coder", coder);
  const note = area.closest("#card, .stack-note");
  const wrap = Boolean(note?.hasAttribute("data-wrap"));
  field.toggleAttribute("data-wrap", coder && wrap);
  area.wrap = "soft";
  const shown = readNative(area);
  const memoLang = memoLanguage(area);
  if (area.dataset.kind === "code") {
    const lang = area.dataset.lang ?? "";
    paintHighlight(highlight, `code:${lang}`, shown, () => highlightCode(shown, lang));
  } else if (memoLang) {
    paintHighlight(highlight, `memo:${memoLang}`, shown, () => highlightCode(shown, memoLang));
  } else if (prefs.markdownHighlight || coder) {
    paintHighlight(highlight, `md:${coder ? "coder" : "tags"}`, shown, () =>
      highlightMarkdown(shown, { tags: !coder }),
    );
  } else {
    paintHighlight(highlight, "none", "", () => "");
  }
  paintLang(field, area);
  paintFoldMarks(area, field);
  paintMarkBars(area, field);
  paintCaretLine(area);
  const scope = area.closest("#blocks, .stack-blocks");
  if (scope && batchScopes) {
    // Renumbered once for the whole batch; a scope's numbers depend on every block in it.
    batchScopes.set(scope, Boolean(note?.hasAttribute("data-coder")));
  } else if (scope) {
    renumberGutters(scope, Boolean(note?.hasAttribute("data-coder")));
  } else if (coder) {
    const numbers = gutterNumbers(area, 1);
    paintNumbers(gutter, area, numbers, Math.max(2, String(sourceLineCount(area)).length), 1);
    codeGutter(field, false);
  } else {
    clearGutter(gutter);
    codeGutter(field, false);
  }
  syncEditorScroll(area);
  markLongLines(highlight, coder);
  placeLangBadge(field);
  if (field.hasAttribute("data-wrap") && !relayingWrap) {
    relayWrap(area);
  }
}

/** What each overlay last rendered, so repaints that change nothing (resize, focus) skip the rebuild. */
const paintedHighlight = new WeakMap<HTMLElement, string>();

function paintHighlight(highlight: HTMLElement, mode: string, text: string, render: () => string) {
  const key = `${mode}\u0001${text}`;
  if (paintedHighlight.get(highlight) === key) {
    return;
  }
  paintedHighlight.set(highlight, key);
  if (mode === "none") {
    highlight.replaceChildren();
    return;
  }
  highlight.innerHTML = showFoldMarks(render());
}

let editorResizing = false;

/** Set by the resize scheduler; per-field observers stand down while a resize is in progress. */
export function setEditorResizing(on: boolean) {
  editorResizing = on;
}

let batchScopes: Map<Element, boolean> | null = null;

/**
 * Runs `run` with gutter renumbering deferred: each scope is renumbered once at the end instead
 * of once per painted field (which made repainting n blocks cost n² gutter passes).
 */
export function batchEditorPaint(run: () => void) {
  if (batchScopes) {
    run();
    return;
  }
  batchScopes = new Map();
  let scopes: Map<Element, boolean>;
  try {
    run();
  } finally {
    scopes = batchScopes;
    batchScopes = null;
  }
  for (const [scope, coderNote] of scopes) {
    renumberGutters(scope, coderNote);
    // The code gutter may have just appeared or changed width; these depend on it.
    for (const field of scope.querySelectorAll<HTMLElement>(".md-field")) {
      const area = field.querySelector<HTMLTextAreaElement>(":scope > .md-surface > textarea");
      placeLangBadge(field);
      if (area) {
        paintMarkBars(area, field);
      }
    }
  }
}

let relayingWrap = false;

function relayWrap(area: HTMLTextAreaElement) {
  requestAnimationFrame(() => {
    if (!area.isConnected || !area.closest(".md-field")?.hasAttribute("data-wrap")) {
      return;
    }
    relayingWrap = true;
    paintEditorField(area);
    relayingWrap = false;
  });
}

export function refreshEditorFields(root: ParentNode = document) {
  applyEditorDataset();
  batchEditorPaint(() => {
    for (const area of root.querySelectorAll<HTMLTextAreaElement>(
      "#blocks textarea, .stack-blocks textarea, .md-code-view textarea",
    )) {
      paintEditorField(area);
    }
  });
}

export function setEditorPrefs(next: EditorPrefs) {
  const width = Math.round(Number(next.indentWidth));
  prefs = {
    coderEditor: Boolean(next.coderEditor),
    markdownHighlight: next.markdownHighlight !== false,
    markdownScheme: namedScheme(next.markdownScheme),
    indentWidth: width >= 1 && width <= 8 ? width : 2,
    memoFontSize: clampFont(next.memoFontSize, MEMO_FONT),
    codeFontSize: clampFont(next.codeFontSize, CODE_FONT),
  };
  setIndentWidth(prefs.indentWidth ?? 2);
  if (typeof document !== "undefined") {
    document.documentElement.style.setProperty("--indent-ch", String(prefs.indentWidth ?? 2));
    applyFontVars(document.documentElement, defaultFontMetrics(0));
    // Zoomed memos are relative to the defaults, so they follow a changed default.
    for (const note of document.querySelectorAll<HTMLElement>("[data-font-step]")) {
      paintFontStep(note, Number(note.dataset.fontStep));
    }
  }
  refreshEditorFields();
}

function fontDefaults(): [memo: number, code: number] {
  return [prefs.memoFontSize ?? MEMO_FONT.fallback, prefs.codeFontSize ?? CODE_FONT.fallback];
}

function defaultFontMetrics(step: number) {
  return fontMetrics(...fontDefaults(), step);
}

/** A memo's step after a zoom key, counted from the size it shows under the current defaults. */
export function nextFontStep(step: number, key: ZoomKey): number {
  return nextStep(step, key, ...fontDefaults());
}

/**
 * Sets one memo's text size: `step` px over the default sizes, 0 for the defaults. Callers refit
 * the memo's textareas afterwards, since every line height changes.
 */
export function paintFontStep(note: HTMLElement, step: number) {
  const next = usableStep(step, ...fontDefaults());
  if (next === 0) {
    delete note.dataset.fontStep;
    clearFontVars(note);
    return;
  }
  note.dataset.fontStep = String(next);
  applyFontVars(note, defaultFontMetrics(next));
}

function applyEditorDataset() {
  if (typeof document === "undefined") {
    return;
  }
  document.documentElement.toggleAttribute("data-mdhl", prefs.markdownHighlight);
  document.documentElement.dataset.mdhlScheme = prefs.markdownScheme;
}

export type FieldRow = { line: number; top: number; height: number };

/**
 * The rows the field shows, top to bottom: each row's source line (folded lines are skipped) and
 * its offset from the textarea's content top, in px, before scrolling.
 */
export function fieldRows(area: HTMLTextAreaElement): FieldRow[] {
  const style = getComputedStyle(area);
  const lineHeight = linePitch(style);
  const state = foldState.get(area);
  const lines =
    state && state.folds.size > 0
      ? state.view.numbers.map((number) => number - 1)
      : contiguous(0, lineCount(readNative(area)));
  const heights = rowHeights(area, lines.length, lineHeight);
  let top = Number.parseFloat(style.paddingTop) || 0;
  return lines.map((line, index) => {
    const height = heights[index] ?? lineHeight;
    const row = { line, top, height };
    top += height;
    return row;
  });
}

/** The field's full text, folded parts included. */
export function fieldSourceText(area: HTMLTextAreaElement): string {
  return sourceText(area);
}

export function denseLines(rows: number[][] | undefined): number[][] {
  if (!Array.isArray(rows)) {
    return [];
  }
  return Array.from({ length: rows.length }, (_, index) => {
    const row = rows[index];
    return Array.isArray(row) ? row.filter((line) => Number.isInteger(line) && line >= 0) : [];
  });
}

applyEditorDataset();

function syncEditorScroll(area: HTMLTextAreaElement) {
  const field = area.closest(".md-field");
  if (!(field instanceof HTMLElement)) {
    return;
  }
  const highlight = field.querySelector<HTMLElement>(".md-hl");
  const shift = field.querySelector<HTMLElement>(".md-overflow-shift");
  if (highlight) {
    highlight.scrollTop = area.scrollTop;
    highlight.scrollLeft = area.scrollLeft;
  }
  if (shift) {
    shift.style.transform = `translateY(${-area.scrollTop}px)`;
  }
  const bars = field.querySelector<HTMLElement>(":scope > .md-surface > .md-mark-bars");
  if (bars) {
    bars.style.transform = `translateY(${-area.scrollTop}px)`;
  }
  const caretLine = field.querySelector<HTMLElement>(":scope > .md-surface > .md-caret-layer > .md-caret-line");
  if (caretLine) {
    caretLine.style.transform = `translateY(${-area.scrollTop}px)`;
  }
  for (const gutter of field.querySelectorAll<HTMLElement>(":scope > .md-gutter, :scope > .md-folds")) {
    gutter.scrollTop = area.scrollTop;
  }
}
