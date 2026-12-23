/** Line marks: set with a double click in the gutter, and kept on their lines while the text changes. */

import { paintEditorField } from "../editor-field.ts";
import { remapLineMarks } from "../markdown-edit.ts";
import { foldState, linePitch, markState, notifyEditorView, rowHeights, sourceText } from "./state.ts";

export function syncMarks(area: HTMLTextAreaElement) {
  const state = markState.get(area);
  if (!state || state.lines.size === 0) {
    return;
  }
  const text = sourceText(area);
  if (text === state.text) {
    return;
  }
  const lines = remapLineMarks(state.text, text, state.lines);
  state.text = text;
  state.lines = lines;
  if (lines.size === 0) {
    markState.delete(area);
  }
  notifyEditorView(area);
}

export function readLineMarks(root: ParentNode, current: number[][] = []): number[][] {
  const marks = current.map((lines) => [...lines]);
  for (const area of root.querySelectorAll<HTMLTextAreaElement>("textarea")) {
    const index = Number(area.dataset.index);
    if (!Number.isInteger(index) || index < 0) {
      continue;
    }
    const lines = markState.get(area)?.lines;
    marks[index] = lines && lines.size > 0 ? [...lines].sort((a, b) => a - b) : [];
  }
  return marks;
}

export function writeLineMarks(root: ParentNode, marks: number[][] | undefined) {
  const saved = marks ?? [];
  for (const area of root.querySelectorAll<HTMLTextAreaElement>("textarea")) {
    const index = Number(area.dataset.index);
    const lines = Number.isInteger(index) ? (saved[index] ?? []) : [];
    if (lines.length === 0) {
      if (markState.delete(area)) {
        paintEditorField(area);
      }
      continue;
    }
    markState.set(area, { text: sourceText(area), lines: new Set(lines) });
    paintEditorField(area);
  }
}

function rememberLineMarks(area: HTMLTextAreaElement) {
  area.dispatchEvent(new CustomEvent("memose-undo", { bubbles: true }));
}

function gutterHit(area: HTMLTextAreaElement, event: MouseEvent): number | null {
  const note = area.closest("#card, .stack-note");
  if (!note?.hasAttribute("data-coder")) {
    return null;
  }
  const node =
    event.target instanceof Element ? event.target : event.target instanceof Node ? event.target.parentElement : null;
  const gutter = node?.closest(".md-gutter");
  if (!(gutter instanceof HTMLElement) || !area.closest(".md-field")?.contains(gutter)) {
    return null;
  }
  const sources = (gutter.dataset.sources ?? "")
    .split(",")
    .filter((part) => part !== "")
    .map(Number);
  const rows = [...gutter.querySelectorAll<HTMLElement>(".md-gutter-n")];
  const index =
    rows.length > 0
      ? rows.findIndex((row) => {
          const box = row.getBoundingClientRect();
          return event.clientY >= box.top && event.clientY < box.bottom;
        })
      : Math.floor(
          (event.clientY -
            gutter.getBoundingClientRect().top +
            gutter.scrollTop -
            (Number.parseFloat(getComputedStyle(gutter).paddingTop) || 0)) /
            linePitch(getComputedStyle(area)),
        );
  const line = sources[index];
  return Number.isInteger(line) ? line : null;
}

export function attachLineMarks(field: HTMLElement, area: HTMLTextAreaElement) {
  if (field.dataset.lineMarks === "1") {
    return;
  }
  field.dataset.lineMarks = "1";
  let pending = 0;
  field.addEventListener("click", (event) => {
    const line = gutterHit(area, event);
    const state = line == null ? undefined : markState.get(area);
    if (line == null || !state?.lines.has(line)) {
      return;
    }
    window.clearTimeout(pending);
    pending = window.setTimeout(() => {
      pending = 0;
      rememberLineMarks(area);
      state.lines.delete(line);
      if (state.lines.size === 0) {
        markState.delete(area);
      }
      paintEditorField(area);
      notifyEditorView(area);
    }, 220);
  });
  field.addEventListener("dblclick", (event) => {
    const line = gutterHit(area, event);
    if (line == null) {
      return;
    }
    window.clearTimeout(pending);
    pending = 0;
    event.preventDefault();
    rememberLineMarks(area);
    let state = markState.get(area);
    if (!state) {
      state = { text: sourceText(area), lines: new Set() };
      markState.set(area, state);
    }
    if (state.lines.has(line)) {
      state.lines.delete(line);
    } else {
      state.lines.add(line);
    }
    state.text = sourceText(area);
    if (state.lines.size === 0) {
      markState.delete(area);
    }
    paintEditorField(area);
    notifyEditorView(area);
  });
}

export function paintMarkBars(area: HTMLTextAreaElement, field: HTMLElement) {
  const surface = field.querySelector(":scope > .md-surface");
  const existing = surface?.querySelector<HTMLElement>(":scope > .md-mark-bars");
  const marks = markState.get(area);
  const note = area.closest("#card, .stack-note");
  if (!surface || !marks || marks.lines.size === 0 || !note?.hasAttribute("data-coder")) {
    existing?.remove();
    return;
  }
  const layer = existing ?? document.createElement("div");
  layer.className = "md-mark-bars";
  if (!existing) {
    surface.prepend(layer);
  }
  const folded = foldState.get(area);
  const sources =
    folded && folded.folds.size > 0
      ? folded.view.numbers.map((number) => number - 1)
      : Array.from({ length: sourceText(area).split("\n").length }, (_, index) => index);
  if (!sources.some((line) => marks.lines.has(line))) {
    existing?.remove();
    return;
  }
  const style = getComputedStyle(area);
  const padTop = Number.parseFloat(style.paddingTop) || 0;
  const lineHeight = linePitch(style);
  const codeGutter = field.querySelector<HTMLElement>(":scope > .md-gutter-code");
  // Code blocks stretch the bar under their own gutter and the fold column beside it.
  const folds = field.querySelector<HTMLElement>(":scope > .md-folds");
  const extend = codeGutter
    ? codeGutter.offsetWidth +
      (Number.parseFloat(getComputedStyle(codeGutter).marginLeft) || 0) +
      (folds?.offsetWidth ?? 0)
    : 0;
  const heights = rowHeights(area, sources.length, lineHeight);
  const key = `${sources.map((line) => (marks.lines.has(line) ? "1" : "0")).join("")}|${extend}|${heights.join(",")}`;
  if (layer.dataset.key === key && layer.childElementCount > 0) {
    return;
  }
  layer.dataset.key = key;
  layer.style.left = extend > 0 ? `${-extend}px` : "";
  layer.replaceChildren();
  let top = padTop;
  sources.forEach((line, index) => {
    const height = heights[index] ?? lineHeight;
    if (marks.lines.has(line)) {
      const bar = document.createElement("div");
      bar.className = "md-mark-bar";
      bar.style.top = `${top}px`;
      bar.style.height = `${height}px`;
      layer.append(bar);
    }
    top += height;
  });
  layer.style.transform = `translateY(${-area.scrollTop}px)`;
}
