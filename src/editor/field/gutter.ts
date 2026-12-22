/** Line numbers beside the text, counted over all blocks of a memo. */

import { contiguous, foldState, lineCount, linePitch, markState, readNative, rowHeights } from "./state.ts";

export function sourceLineCount(area: HTMLTextAreaElement): number {
  const state = foldState.get(area);
  const text = state && state.folds.size > 0 ? state.source : readNative(area);
  return lineCount(text);
}

export function gutterNumbers(area: HTMLTextAreaElement, start: number): number[] {
  const state = foldState.get(area);
  if (!state || state.folds.size === 0) {
    return contiguous(start, lineCount(readNative(area)));
  }
  return state.view.numbers.map((number) => start + number - 1);
}

export function primaryGutter(field: HTMLElement): HTMLElement | null {
  return field.querySelector<HTMLElement>(":scope > .md-gutter:not(.md-gutter-code)");
}

export function clearGutter(gutter: HTMLElement) {
  gutter.textContent = "";
  gutter.classList.remove("has-mark");
  gutter.style.removeProperty("--gutter-cols");
  delete gutter.dataset.lines;
  delete gutter.dataset.sources;
}

function gutterBody(gutter: HTMLElement): HTMLElement {
  const existing = gutter.querySelector<HTMLElement>(":scope > .md-gutter-body");
  if (existing) {
    return existing;
  }
  const body = document.createElement("div");
  body.className = "md-gutter-body";
  gutter.replaceChildren(body);
  return body;
}

export function paintNumbers(
  gutter: HTMLElement,
  area: HTMLTextAreaElement,
  numbers: number[],
  cols: number,
  origin: number,
  showBalls = true,
) {
  gutter.style.setProperty("--gutter-cols", String(cols));
  gutter.classList.remove("has-mark");
  const sources = numbers.map((number) => number - origin);
  gutter.dataset.sources = sources.join(",");
  const marked = area.closest("#card, .stack-note")?.hasAttribute("data-coder")
    ? markState.get(area)?.lines
    : undefined;
  const markKey = showBalls && marked && marked.size > 0 ? [...marked].sort((a, b) => a - b).join(",") : "";
  const lineHeight = linePitch(getComputedStyle(area));
  const heights = rowHeights(area, numbers.length, lineHeight);
  const wrapped = area.closest(".md-field")?.hasAttribute("data-wrap") ?? false;
  const key = `${numbers.join("\n")}|${origin}|${markKey}|${lineHeight}|${wrapped ? heights.join(",") : ""}`;
  if (gutter.dataset.lines === key) {
    return;
  }
  gutter.dataset.lines = key;
  const body = gutterBody(gutter);
  if (!wrapped) {
    body.textContent = numbers.join("\n");
    if (!showBalls || !marked) {
      return;
    }
    sources.forEach((line, index) => {
      if (!marked.has(line)) {
        return;
      }
      const ball = document.createElement("span");
      ball.className = "md-line-ball";
      ball.style.top = `${index * lineHeight + (lineHeight - 4) / 2}px`;
      body.append(ball);
    });
    return;
  }
  body.replaceChildren();
  let top = 0;
  numbers.forEach((number, index) => {
    const row = document.createElement("span");
    row.className = "md-gutter-n";
    row.style.height = `${heights[index] ?? lineHeight}px`;
    row.textContent = String(number);
    body.append(row);
    if (showBalls && marked?.has(sources[index] ?? -1)) {
      const ball = document.createElement("span");
      ball.className = "md-line-ball";
      ball.style.top = `${top + (lineHeight - 4) / 2}px`;
      body.append(ball);
    }
    top += heights[index] ?? lineHeight;
  });
}

export function codeGutter(field: HTMLElement, on: boolean): HTMLElement | null {
  const existing = field.querySelector<HTMLElement>(":scope > .md-gutter.md-gutter-code");
  if (!on) {
    existing?.remove();
    return null;
  }
  if (existing) {
    return existing;
  }
  const gutter = document.createElement("div");
  gutter.className = "md-gutter md-gutter-code";
  gutter.setAttribute("aria-hidden", "true");
  // Sits between the memo gutter and the fold column, so fold toggles stay next to the code.
  const surface = field.querySelector(":scope > .md-folds") ?? field.querySelector(":scope > .md-surface");
  if (surface) {
    field.insertBefore(gutter, surface);
  } else {
    field.append(gutter);
  }
  return gutter;
}

export function renumberGutters(scope: ParentNode, coderNote: boolean) {
  const areas = [...scope.querySelectorAll<HTMLTextAreaElement>("textarea")];
  if (!coderNote) {
    for (const area of areas) {
      const field = area.closest(".md-field");
      if (!(field instanceof HTMLElement)) {
        continue;
      }
      const gutter = primaryGutter(field);
      codeGutter(field, false);
      if (!gutter) {
        continue;
      }
      if (area.dataset.kind === "code") {
        const numbers = gutterNumbers(area, 1);
        paintNumbers(gutter, area, numbers, Math.max(2, String(sourceLineCount(area)).length), 1);
      } else {
        clearGutter(gutter);
      }
    }
    return;
  }
  let nextLine = 1;
  const rows = areas.map((area) => {
    const count = sourceLineCount(area);
    const start = nextLine;
    nextLine += count;
    return { area, start, count };
  });
  const cols = Math.max(2, String(Math.max(1, nextLine - 1)).length);
  for (const row of rows) {
    const field = row.area.closest(".md-field");
    if (!(field instanceof HTMLElement)) {
      continue;
    }
    const gutter = primaryGutter(field);
    if (!gutter || !field.hasAttribute("data-coder")) {
      if (gutter) {
        clearGutter(gutter);
      }
      codeGutter(field, false);
      continue;
    }
    paintNumbers(gutter, row.area, gutterNumbers(row.area, row.start), cols, row.start);
    if (row.area.dataset.kind === "code") {
      const local = codeGutter(field, true);
      if (local) {
        paintNumbers(local, row.area, gutterNumbers(row.area, 1), Math.max(2, String(row.count).length), 1, false);
      }
    } else {
      codeGutter(field, false);
    }
  }
}
