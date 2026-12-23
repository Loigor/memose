/** What the parts of an editor field share: the native textarea under the folds, its folds and marks, and row heights. */

import type { FoldSyntax, FoldView } from "../code-fold.ts";

export function codeSurface(area: HTMLTextAreaElement): boolean {
  return fieldUsesCoder(area);
}

/** Line pitch as the layout engine uses it: lengths snap to 1/64 px, so 18.85 lays out as 18.84375. */
export function linePitch(style: CSSStyleDeclaration): number {
  const value = Number.parseFloat(style.lineHeight);
  if (!Number.isFinite(value) || value <= 0) {
    return 18;
  }
  return Math.floor(value * 64) / 64;
}

export function rowHeights(area: HTMLTextAreaElement, count: number, lineHeight: number): number[] {
  const plain = Array.from({ length: count }, () => lineHeight);
  const field = area.closest(".md-field");
  if (!(field instanceof HTMLElement) || !field.hasAttribute("data-wrap")) {
    return plain;
  }
  const texts = field.querySelectorAll(".md-hl .md-line-text");
  if (texts.length !== count) {
    return plain;
  }
  return [...texts].map((text) => Math.max(1, text.getClientRects().length) * lineHeight);
}

export function fieldUsesCoder(area: HTMLTextAreaElement): boolean {
  if (area.dataset.kind === "code") {
    return true;
  }
  return Boolean(area.closest("#card, .stack-note")?.hasAttribute("data-coder"));
}

export function lineCount(value: string): number {
  return Math.max(1, value.split("\n").length);
}

export function protoDesc(name: "value" | "selectionStart" | "selectionEnd"): PropertyDescriptor | undefined {
  if (typeof HTMLTextAreaElement === "undefined") {
    return undefined;
  }
  return Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, name);
}

export function readNative(area: HTMLTextAreaElement): string {
  return protoDesc("value")?.get?.call(area) ?? "";
}

export function writeNative(area: HTMLTextAreaElement, text: string) {
  protoDesc("value")?.set?.call(area, text);
}

export type FoldState = {
  source: string;
  folds: Set<number>;
  holes: string[];
  view: FoldView;
  syntax: FoldSyntax;
};

export const foldState = new WeakMap<HTMLTextAreaElement, FoldState>();

type LineMarks = { text: string; lines: Set<number> };

export const markState = new WeakMap<HTMLTextAreaElement, LineMarks>();

export function contiguous(start: number, count: number): number[] {
  return Array.from({ length: count }, (_, index) => start + index);
}

export function nativeStart(area: HTMLTextAreaElement): number {
  return protoDesc("selectionStart")?.get?.call(area) ?? 0;
}

export function nativeEnd(area: HTMLTextAreaElement): number {
  return protoDesc("selectionEnd")?.get?.call(area) ?? nativeStart(area);
}

export function setNativeRange(area: HTMLTextAreaElement, start: number, end: number) {
  HTMLTextAreaElement.prototype.setSelectionRange.call(area, start, end);
}

export function notifyEditorView(area: HTMLTextAreaElement) {
  area.dispatchEvent(new CustomEvent("memose-editor-view", { bubbles: true }));
}

export function sourceText(area: HTMLTextAreaElement): string {
  const folded = foldState.get(area);
  if (folded && folded.folds.size > 0) {
    return folded.source;
  }
  return readNative(area);
}
