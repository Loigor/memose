/** The tint behind the caret's line, and the dots on lines wider than the field. */

import { lineCount, linePitch, nativeEnd, nativeStart, readNative, rowHeights } from "./state.ts";

let caretWatch = false;

/** WebKit only reports caret moves in a textarea through the document's selectionchange. */
export function watchCaretLines() {
  if (caretWatch || typeof document === "undefined") {
    return;
  }
  caretWatch = true;
  document.addEventListener("selectionchange", () => {
    const active = document.activeElement;
    if (active instanceof HTMLTextAreaElement && active.closest(".md-field")) {
      paintCaretLine(active);
    }
  });
}

/** IDE-style tint behind the line the caret sits on, while the coder field has focus. */
export function paintCaretLine(area: HTMLTextAreaElement) {
  const field = area.closest(".md-field");
  const surface = field?.querySelector<HTMLElement>(":scope > .md-surface");
  if (!(field instanceof HTMLElement) || !surface) {
    return;
  }
  let layer = surface.querySelector<HTMLElement>(":scope > .md-caret-layer");
  const at = nativeStart(area);
  const show =
    field.hasAttribute("data-coder") &&
    !area.readOnly &&
    !area.classList.contains("inline-line-slot") &&
    document.activeElement === area &&
    at === nativeEnd(area);
  if (!show) {
    if (layer) {
      layer.hidden = true;
    }
    return;
  }
  if (!layer) {
    layer = document.createElement("div");
    layer.className = "md-caret-layer";
    layer.setAttribute("aria-hidden", "true");
    layer.append(document.createElement("div"));
    surface.prepend(layer);
  }
  const bar = layer.firstElementChild as HTMLElement;
  bar.className = "md-caret-line";
  const native = readNative(area);
  let row = 0;
  for (let i = 0; i < at; i += 1) {
    if (native[i] === "\n") {
      row += 1;
    }
  }
  const style = getComputedStyle(area);
  const padTop = Number.parseFloat(style.paddingTop) || 0;
  const lineHeight = linePitch(style);
  const heights = rowHeights(area, lineCount(native), lineHeight);
  const top = padTop + heights.slice(0, row).reduce((sum, height) => sum + height, 0);
  bar.style.top = `${top}px`;
  bar.style.height = `${heights[row] ?? lineHeight}px`;
  bar.style.transform = `translateY(${-area.scrollTop}px)`;
  layer.hidden = false;
}

export function overflowLayer(surface: HTMLElement): HTMLElement {
  const existing = surface.querySelector<HTMLElement>(".md-overflow");
  if (existing) {
    return existing;
  }
  const marks = document.createElement("div");
  marks.className = "md-overflow";
  marks.setAttribute("aria-hidden", "true");
  const shift = document.createElement("div");
  shift.className = "md-overflow-shift";
  marks.append(shift);
  surface.append(marks);
  return marks;
}

function overflowShift(surface: HTMLElement): HTMLElement {
  const marks = overflowLayer(surface);
  const existing = marks.querySelector<HTMLElement>(".md-overflow-shift");
  if (existing) {
    return existing;
  }
  const shift = document.createElement("div");
  shift.className = "md-overflow-shift";
  marks.append(shift);
  return shift;
}

/**
 * Marks lines wider than the field (line wrap off) with a dot at the right edge. Widths come from
 * the overlay's own laid-out line spans, so tabs, fallback glyphs and the exact font all count;
 * the computed `font` shorthand is empty here (font-kerning: none), so a canvas guess was wrong.
 */
export function markLongLines(highlight: HTMLElement, coder: boolean) {
  const surface = highlight.parentElement;
  if (!(surface instanceof HTMLElement)) {
    return;
  }
  const shift = overflowShift(surface);
  const wrap = Boolean(highlight.closest(".md-field")?.hasAttribute("data-wrap"));
  const area = surface.querySelector("textarea");
  const texts = [...highlight.querySelectorAll<HTMLElement>(".md-line-text")];
  if (!coder || wrap || !(area instanceof HTMLTextAreaElement) || texts.length === 0) {
    for (const text of texts) {
      text.classList.remove("is-long");
    }
    shift.replaceChildren();
    shift.style.transform = "";
    return;
  }
  const style = getComputedStyle(highlight);
  const padLeft = Number.parseFloat(style.paddingLeft) || 0;
  const padRight = Number.parseFloat(style.paddingRight) || 0;
  const padTop = Number.parseFloat(style.paddingTop) || 0;
  const lineHeight = linePitch(style);
  const inner = highlight.clientWidth - padLeft - padRight;
  // Read every width before writing anything, so the browser lays out once.
  const long = texts.map((text) => text.getBoundingClientRect().width > inner + 1);
  const dots: HTMLElement[] = [];
  long.forEach((isLong, index) => {
    texts[index]?.classList.toggle("is-long", isLong);
    if (!isLong) {
      return;
    }
    const dot = document.createElement("span");
    dot.className = "md-overflow-dot";
    dot.style.top = `${padTop + (index + 0.5) * lineHeight}px`;
    dots.push(dot);
  });
  shift.replaceChildren(...dots);
  shift.style.transform = `translateY(${-highlight.scrollTop}px)`;
}
