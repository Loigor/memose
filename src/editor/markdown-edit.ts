import { rowClass } from "./line-style.ts";

export type Edit = { value: string; start: number; end: number };

const taskLine = /^(\s*)([-*+])\s+\[([ xX])\][ \t]*(.*)$/;
const listLine = /^(\s*)([-*+])[ \t]+(.*)$/;
const orderedListLine = /^(\s*)(\d+)([.)])[ \t]+(.*)$/;

function lineBounds(value: string, index: number): { lineStart: number; lineEnd: number } {
  const lineStart = index === 0 ? 0 : value.lastIndexOf("\n", index - 1) + 1;
  const breakAt = value.indexOf("\n", index);
  return { lineStart, lineEnd: breakAt === -1 ? value.length : breakAt };
}

function inFence(value: string, index: number): boolean {
  const fences = value.slice(0, index).match(/^```/gm);
  return (fences?.length ?? 0) % 2 === 1;
}

/** A line of running text: not a heading, list, quote, rule, table row, fence, or indented code. */
function paragraphLine(line: string): boolean {
  return line.trim().length > 0 && rowClass(line) === "md-row" && !/^(?:\s|\||```|~~~)/.test(line);
}

/**
 * Enter on a line of running text starts a new paragraph: a blank line, then the caret.
 * Shift+Enter (`paragraph` false), or Enter anywhere else, breaks the line in place.
 */
export function breakLine(value: string, start: number, end: number, paragraph: boolean): Edit {
  const { lineStart, lineEnd } = lineBounds(value, start);
  const opens =
    paragraph &&
    value.slice(lineStart, start).trim().length > 0 &&
    paragraphLine(value.slice(lineStart, lineEnd)) &&
    !inFence(value, start);
  const gap = opens ? "\n\n" : "\n";
  const at = start + gap.length;
  return { value: value.slice(0, start) + gap + value.slice(end), start: at, end: at };
}

/** Backspace on the empty line a paragraph Enter made takes the whole break back. */
export function joinParagraph(value: string, start: number, end: number): Edit | null {
  if (start !== end || start < 2 || value[start - 1] !== "\n" || value[start - 2] !== "\n") {
    return null;
  }
  if (start < value.length && value[start] !== "\n") {
    return null;
  }
  const { lineStart, lineEnd } = lineBounds(value, start - 2);
  if (!paragraphLine(value.slice(lineStart, lineEnd)) || inFence(value, start)) {
    return null;
  }
  const at = start - 2;
  return { value: value.slice(0, at) + value.slice(start), start: at, end: at };
}

export function wrapText(value: string, start: number, end: number, before: string, after: string): Edit {
  const selected = value.slice(start, end);
  const next = value.slice(0, start) + before + selected + after + value.slice(end);
  if (selected.length === 0) {
    const cursor = start + before.length;
    return { value: next, start: cursor, end: cursor };
  }
  return { value: next, start: start + before.length, end: end + before.length };
}

export function applyCode(value: string, start: number, end: number): Edit {
  const atLineStart = start === 0 || value[start - 1] === "\n";
  const before = atLineStart ? "```\n" : "\n```\n";
  return wrapText(value, start, end, before, "\n```");
}

export function completeOpenFence(value: string, caret: number): Edit | null {
  if (caret === 0 || value[caret - 1] !== "\n") {
    return null;
  }
  const prevEnd = caret - 1;
  const prevStart = prevEnd === 0 ? 0 : value.lastIndexOf("\n", prevEnd - 1) + 1;
  const opener = /^(```+)([^`]*)$/.exec(value.slice(prevStart, prevEnd));
  const ticks = opener?.[1];
  if (!ticks || inFence(value, prevStart)) {
    return null;
  }
  const lineBreak = value.indexOf("\n", caret);
  if (value.slice(caret, lineBreak === -1 ? value.length : lineBreak).length > 0) {
    return null;
  }
  const later = value.slice(lineBreak === -1 ? value.length : lineBreak + 1);
  for (const row of later.split("\n")) {
    const marks = /^(```+)(.*)$/.exec(row);
    if (marks?.[1] && marks[1].length >= ticks.length && marks[2].trim() === "") {
      return null;
    }
  }
  const next = `${value.slice(0, caret)}\n${ticks}${value.slice(caret)}`;
  return { value: next, start: caret, end: caret };
}

export function liftedCodeIndex(blocks: Block[], fromIndex: number): number {
  for (let i = Math.max(0, fromIndex); i < blocks.length; i += 1) {
    if (blocks[i]?.kind === "code") {
      return i;
    }
  }
  return -1;
}

const blockMarker = /^([ \t]*)(#{1,6}[ \t]+|>[ \t]*|(?:[-*+]|\d+[.)])[ \t]+(?:\[[ xX]\][ \t]*)?)?([\s\S]*)$/;

function withBlockPrefix(line: string, prefix: string, keep: (line: string) => boolean, keepIndent = true): string {
  if (keep(line)) {
    return line;
  }
  const match = blockMarker.exec(line);
  const indent = keepIndent ? (match?.[1] ?? "") : "";
  const body = match?.[2] ? (match[3] ?? "") : line.replace(/^[ \t]*/, "");
  return `${indent}${prefix}${body}`;
}

function rewriteLines(value: string, start: number, end: number, rewrite: (line: string) => string): Edit {
  const from = Math.min(start, end);
  const to = Math.max(start, end);
  if (inFence(value, from)) {
    return { value, start, end };
  }
  const lines = value.split("\n");
  let offset = 0;
  let nextStart = from;
  let nextEnd = to;
  let changed = false;
  for (let i = 0; i < lines.length; i += 1) {
    const line = lines[i] ?? "";
    const lineStart = offset;
    const lineEnd = lineStart + line.length;
    const overlaps = from === to ? from >= lineStart && from <= lineEnd : from < lineEnd && to > lineStart;
    if (overlaps) {
      const next = rewrite(line);
      if (next !== line) {
        changed = true;
        const delta = next.length - line.length;
        lines[i] = next;
        if (from >= lineStart) {
          nextStart += delta;
        }
        if (to >= lineStart) {
          nextEnd += delta;
        }
      }
    }
    offset = lineEnd + 1;
  }
  if (!changed) {
    return { value, start, end };
  }
  return { value: lines.join("\n"), start: nextStart, end: nextEnd };
}

export function applyTitle(value: string, start: number, end: number): Edit {
  return rewriteLines(value, start, end, (line) =>
    withBlockPrefix(line, "# ", (item) => /^#{1,6}[ \t]/.test(item), false),
  );
}

export function applyTask(value: string, start: number, end: number): Edit {
  return rewriteLines(value, start, end, (line) => withBlockPrefix(line, "- [ ] ", (item) => taskLine.test(item)));
}

export function applyList(value: string, start: number, end: number): Edit {
  return rewriteLines(value, start, end, (line) =>
    withBlockPrefix(line, "- ", (item) => listLine.test(item) && !taskLine.test(item)),
  );
}

export function applyOrdered(value: string, start: number, end: number): Edit {
  const next = rewriteLines(value, start, end, (line) =>
    withBlockPrefix(line, "1. ", (item) => orderedListLine.test(item)),
  );
  return renumberOrderedLists(next.value, next.start, next.end);
}

export function applyQuote(value: string, start: number, end: number): Edit {
  return rewriteLines(value, start, end, (line) => withBlockPrefix(line, "> ", (item) => item.startsWith(">"), false));
}

const fenceLine = /^\s*```/;

export function toggleTask(value: string, index: number, checked: boolean): string | null {
  const lines = value.split("\n");
  let seen = 0;
  let fenced = false;
  for (let i = 0; i < lines.length; i += 1) {
    const line = lines[i] ?? "";
    if (fenceLine.test(line)) {
      fenced = !fenced;
      continue;
    }
    if (fenced) {
      continue;
    }
    const match = /^(\s*[-*+]\s+)\[([ xX])\]/.exec(line);
    if (!match) {
      continue;
    }
    if (seen !== index) {
      seen += 1;
      continue;
    }
    const mark = checked ? "[x]" : "[ ]";
    if (match[0].endsWith(mark)) {
      return value;
    }
    lines[i] = `${match[1]}${mark}${line.slice(match[0].length)}`;
    return lines.join("\n");
  }
  return null;
}

export function taskListOnEnter(value: string, start: number, end: number): Edit | null {
  if (start !== end || inFence(value, start)) {
    return null;
  }
  const { lineStart, lineEnd } = lineBounds(value, start);
  const match = taskLine.exec(value.slice(lineStart, lineEnd));
  if (!match) {
    return listOnEnter(value, start, lineStart, lineEnd);
  }
  const indent = match[1] ?? "";
  const bullet = match[2] ?? "-";
  const body = (match[4] ?? "").trim();
  if (body.length === 0) {
    if (indent.length > 0) {
      const removeCount = indent.startsWith("\t") ? 1 : Math.min(4, indent.length);
      const nextIndent = indent.slice(removeCount);
      const replacement = `${nextIndent}${bullet} [ ] `;
      const next = value.slice(0, lineStart) + replacement + value.slice(lineEnd);
      const cursor = lineStart + replacement.length;
      return renumberOrderedLists(next, cursor, cursor);
    }
    return { value: value.slice(0, lineStart) + value.slice(lineEnd), start: lineStart, end: lineStart };
  }
  const insert = `\n${indent}${bullet} [ ] `;
  const next = value.slice(0, start) + insert + value.slice(end);
  const cursor = start + insert.length;
  return { value: next, start: cursor, end: cursor };
}

function indentCols(indent: string): number {
  return indent.replace(/\t/g, "    ").length;
}

export function renumberOrderedLists(value: string, start: number, end: number): Edit {
  const lines = value.split("\n");
  const counters = new Map<number, number>();
  let fenced = false;
  let offset = 0;
  let nextStart = start;
  let nextEnd = end;
  let changed = false;

  for (let i = 0; i < lines.length; i += 1) {
    const line = lines[i] ?? "";
    const lineStart = offset;
    offset += line.length + 1;

    if (fenceLine.test(line)) {
      fenced = !fenced;
      counters.clear();
      continue;
    }
    if (fenced) {
      continue;
    }
    if (line.trim().length === 0) {
      counters.clear();
      continue;
    }

    const isTask = taskLine.exec(line);
    const isList = !isTask ? listLine.exec(line) : null;
    const isOrdered = !isTask && !isList ? orderedListLine.exec(line) : null;

    if (!isTask && !isList && !isOrdered) {
      const lead = /^[ \t]+/.exec(line);
      const cols = lead ? indentCols(lead[0]) : 0;
      if (cols === 0) {
        counters.clear();
      } else {
        for (const key of [...counters.keys()]) {
          if (key >= cols) {
            counters.delete(key);
          }
        }
      }
      continue;
    }

    const indent = isTask?.[1] ?? isList?.[1] ?? isOrdered?.[1] ?? "";
    const cols = indentCols(indent);
    for (const key of [...counters.keys()]) {
      if (key > cols) {
        counters.delete(key);
      }
    }

    if (!isOrdered) {
      counters.delete(cols);
      continue;
    }

    const oldNumStr = isOrdered[2] ?? "1";
    const delim = isOrdered[3] ?? ".";
    const nextNum = (counters.get(cols) ?? 0) + 1;
    counters.set(cols, nextNum);
    const newNumStr = String(nextNum);

    if (oldNumStr !== newNumStr) {
      changed = true;
      const numStartInLine = indent.length;
      const numEndInLine = numStartInLine + oldNumStr.length;
      lines[i] = `${indent}${newNumStr}${delim}${line.slice(numEndInLine + delim.length)}`;
      const delta = newNumStr.length - oldNumStr.length;
      const absNumEnd = lineStart + numEndInLine;
      if (nextStart >= absNumEnd) {
        nextStart += delta;
      } else if (nextStart > lineStart + numStartInLine) {
        nextStart = Math.max(lineStart + numStartInLine, nextStart + delta);
      }
      if (nextEnd >= absNumEnd) {
        nextEnd += delta;
      } else if (nextEnd > lineStart + numStartInLine) {
        nextEnd = Math.max(nextStart, nextEnd + delta);
      }
    }
  }

  if (!changed) {
    return { value, start, end };
  }
  return { value: lines.join("\n"), start: nextStart, end: nextEnd };
}

function listOnEnter(value: string, start: number, lineStart: number, lineEnd: number): Edit | null {
  const line = value.slice(lineStart, lineEnd);
  if (taskLine.test(line)) {
    return null;
  }
  const match = listLine.exec(line);
  if (match) {
    const indent = match[1] ?? "";
    const bullet = match[2] ?? "*";
    const body = (match[3] ?? "").trim();
    if (start < lineStart + indent.length + bullet.length) {
      return null;
    }
    if (body.length === 0) {
      if (indent.length > 0) {
        const removeCount = indent.startsWith("\t") ? 1 : Math.min(4, indent.length);
        const nextIndent = indent.slice(removeCount);
        const replacement = `${nextIndent}${bullet} `;
        const next = value.slice(0, lineStart) + replacement + value.slice(lineEnd);
        const cursor = lineStart + replacement.length;
        return renumberOrderedLists(next, cursor, cursor);
      }
      return { value: value.slice(0, lineStart) + value.slice(lineEnd), start: lineStart, end: lineStart };
    }
    const insert = `\n${indent}${bullet} `;
    const next = value.slice(0, start) + insert + value.slice(start);
    const cursor = start + insert.length;
    return { value: next, start: cursor, end: cursor };
  }
  const ordered = orderedListLine.exec(line);
  if (!ordered) {
    return null;
  }
  const indent = ordered[1] ?? "";
  const numRaw = ordered[2] ?? "1";
  const delim = ordered[3] ?? ".";
  const body = (ordered[4] ?? "").trim();
  if (start < lineStart + indent.length + numRaw.length + delim.length) {
    return null;
  }
  if (body.length === 0) {
    if (indent.length > 0) {
      const removeCount = indent.startsWith("\t") ? 1 : Math.min(4, indent.length);
      const nextIndent = indent.slice(removeCount);
      const replacement = `${nextIndent}1${delim} `;
      const next = value.slice(0, lineStart) + replacement + value.slice(lineEnd);
      const cursor = lineStart + replacement.length;
      return renumberOrderedLists(next, cursor, cursor);
    }
    const stripped = value.slice(0, lineStart) + value.slice(lineEnd);
    return renumberOrderedLists(stripped, lineStart, lineStart);
  }
  const nextNum = Number.parseInt(numRaw, 10) + 1;
  const insert = `\n${indent}${nextNum}${delim} `;
  const next = value.slice(0, start) + insert + value.slice(start);
  const cursor = start + insert.length;
  return renumberOrderedLists(next, cursor, cursor);
}

export function tabOnMarkdown(value: string, start: number, end: number, shiftKey: boolean): Edit {
  const textIndentUnit = "\t";
  const listIndentUnit = "\t";
  if (start === end && !value.slice(start, end).includes("\n")) {
    const { lineStart, lineEnd } = lineBounds(value, start);
    const line = value.slice(lineStart, lineEnd);
    const isTask = taskLine.exec(line);
    const isList = !isTask ? listLine.exec(line) : null;
    const isOrdered = !isTask && !isList ? orderedListLine.exec(line) : null;

    if (isTask || isList || isOrdered) {
      const currentIndent = isTask?.[1] ?? isList?.[1] ?? isOrdered?.[1] ?? "";
      if (!shiftKey) {
        const nextLine = listIndentUnit + line;
        const next = value.slice(0, lineStart) + nextLine + value.slice(lineEnd);
        const cursor = start + listIndentUnit.length;
        return renumberOrderedLists(next, cursor, cursor);
      }
      if (currentIndent.length > 0) {
        const removeCount = currentIndent.startsWith("\t") ? 1 : Math.min(listIndentUnit.length, currentIndent.length);
        const nextLine = line.slice(removeCount);
        const next = value.slice(0, lineStart) + nextLine + value.slice(lineEnd);
        const cursor = Math.max(lineStart, start - removeCount);
        return renumberOrderedLists(next, cursor, cursor);
      }
      let prefixLen = 0;
      if (isTask) {
        const body = isTask[4] ?? "";
        prefixLen = line.length - body.length;
      } else if (isList) {
        const body = isList[3] ?? "";
        prefixLen = line.length - body.length;
      } else if (isOrdered) {
        const body = isOrdered[4] ?? "";
        prefixLen = line.length - body.length;
      }
      const nextLine = line.slice(prefixLen);
      const next = value.slice(0, lineStart) + nextLine + value.slice(lineEnd);
      const cursor = Math.max(lineStart, start - prefixLen);
      return renumberOrderedLists(next, cursor, cursor);
    }

    if (!shiftKey) {
      const next = value.slice(0, start) + textIndentUnit + value.slice(end);
      const cursor = start + textIndentUnit.length;
      return { value: next, start: cursor, end: cursor };
    }
    const leadMatch = /^[ \t]+/.exec(line);
    if (!leadMatch) {
      return { value, start, end };
    }
    const removeCount = leadMatch[0].startsWith("\t") ? 1 : Math.min(textIndentUnit.length, leadMatch[0].length);
    const nextLine = line.slice(removeCount);
    const next = value.slice(0, lineStart) + nextLine + value.slice(lineEnd);
    const cursor = Math.max(lineStart, start - removeCount);
    return { value: next, start: cursor, end: cursor };
  }

  const firstBounds = lineBounds(value, start);
  const effectiveEnd = end > start && value[end - 1] === "\n" ? end - 1 : end;
  const lastBounds = lineBounds(value, effectiveEnd);
  const blockSlice = value.slice(firstBounds.lineStart, lastBounds.lineEnd);
  const lines = blockSlice.split("\n");
  let firstDelta = 0;
  let totalDelta = 0;
  const updatedLines = lines.map((line, idx) => {
    const isTask = taskLine.exec(line);
    const isList = !isTask ? listLine.exec(line) : null;
    const isOrdered = !isTask && !isList ? orderedListLine.exec(line) : null;
    const unit = isTask || isList || isOrdered ? listIndentUnit : textIndentUnit;
    if (!shiftKey) {
      if (idx === 0) firstDelta = unit.length;
      totalDelta += unit.length;
      return unit + line;
    }
    const leadMatch = /^[ \t]+/.exec(line);
    if (leadMatch) {
      const removeCount = leadMatch[0].startsWith("\t") ? 1 : Math.min(unit.length, leadMatch[0].length);
      if (idx === 0) firstDelta = -removeCount;
      totalDelta -= removeCount;
      return line.slice(removeCount);
    }
    if (isTask || isList || isOrdered) {
      const body = isTask?.[4] ?? isList?.[3] ?? isOrdered?.[4] ?? "";
      const prefixLen = line.length - body.length;
      if (idx === 0) firstDelta = -prefixLen;
      totalDelta -= prefixLen;
      return line.slice(prefixLen);
    }
    return line;
  });

  const replaced = updatedLines.join("\n");
  const next = value.slice(0, firstBounds.lineStart) + replaced + value.slice(lastBounds.lineEnd);
  const nextStart = Math.max(firstBounds.lineStart, start + firstDelta);
  const nextEnd = Math.max(nextStart, end + totalDelta);
  return renumberOrderedLists(next, nextStart, nextEnd);
}

let indentWidth = 2;

export function setIndentWidth(width: number) {
  const next = Math.round(width);
  indentWidth = next >= 1 && next <= 8 ? next : 2;
}

export function indentWidthCols(): number {
  return indentWidth;
}

function indentUnit(): string {
  return " ".repeat(indentWidth);
}

export function copyIndentAfterBreak(value: string, caret: number): Edit | null {
  if (caret <= 0 || value[caret - 1] !== "\n") {
    return null;
  }
  const prevEnd = caret - 1;
  const prevStart = prevEnd === 0 ? 0 : value.lastIndexOf("\n", prevEnd - 1) + 1;
  const prev = value.slice(prevStart, prevEnd);
  const lead = /^[ \t]*/.exec(prev)?.[0] ?? "";
  const body = prev.slice(lead.length).trimEnd();
  const extra = /[{[(]$/.test(body) ? indentUnit() : "";
  const insert = lead + extra;
  if (!insert || value.startsWith(insert, caret)) {
    return null;
  }
  const next = value.slice(0, caret) + insert + value.slice(caret);
  const at = caret + insert.length;
  return { value: next, start: at, end: at };
}

export function indentCode(value: string, start: number, end: number, shift: boolean): Edit {
  const unit = indentUnit();
  const from = Math.min(start, end);
  const to = Math.max(start, end);
  if (from === to && !shift) {
    const next = value.slice(0, from) + unit + value.slice(to);
    const at = from + unit.length;
    return { value: next, start: at, end: at };
  }
  const first = lineBounds(value, from);
  const effectiveEnd = to > from && value[to - 1] === "\n" ? to - 1 : to;
  const last = lineBounds(value, effectiveEnd);
  const lines = value.slice(first.lineStart, last.lineEnd).split("\n");
  let firstDelta = 0;
  let total = 0;
  const updated = lines.map((line, index) => {
    if (!shift) {
      if (index === 0) {
        firstDelta = unit.length;
      }
      total += unit.length;
      return unit + line;
    }
    const lead = /^[ \t]+/.exec(line)?.[0] ?? "";
    const remove = lead.startsWith("\t") ? 1 : lead.startsWith(unit) ? unit.length : Math.min(unit.length, lead.length);
    if (index === 0) {
      firstDelta = -remove;
    }
    total -= remove;
    return line.slice(remove);
  });
  const next = value.slice(0, first.lineStart) + updated.join("\n") + value.slice(last.lineEnd);
  const nextStart = Math.max(first.lineStart, from + firstDelta);
  const nextEnd = Math.max(nextStart, to + total);
  return { value: next, start: nextStart, end: nextEnd };
}

// shortcut: splitting a marked line drops the marker, upgrade when a mark must stay on one half.
export function remapLineMarks(before: string, after: string, marks: ReadonlySet<number>): Set<number> {
  const next = new Set<number>();
  if (marks.size === 0 || before === after) {
    return before === after ? new Set(marks) : next;
  }
  const oldLines = before.split("\n");
  const newLines = after.split("\n");
  let prefix = 0;
  while (prefix < oldLines.length && prefix < newLines.length && oldLines[prefix] === newLines[prefix]) {
    prefix += 1;
  }
  let suffix = 0;
  while (
    suffix < oldLines.length - prefix &&
    suffix < newLines.length - prefix &&
    oldLines[oldLines.length - 1 - suffix] === newLines[newLines.length - 1 - suffix]
  ) {
    suffix += 1;
  }
  const delta = newLines.length - oldLines.length;
  const suffixStart = oldLines.length - suffix;
  const keep = (line: number) => {
    const text = newLines[line];
    if (text != null && text.trim() !== "") {
      next.add(line);
    }
  };
  for (const line of marks) {
    if (line < prefix) {
      keep(line);
      continue;
    }
    if (line >= suffixStart) {
      keep(line + delta);
      continue;
    }
    if (delta === 0) {
      keep(line);
      continue;
    }
    const text = oldLines[line] ?? "";
    if (text.trim() === "") {
      continue;
    }
    let found = -1;
    const middleEnd = newLines.length - suffix;
    for (let index = prefix; index < middleEnd; index += 1) {
      if (newLines[index] !== text) {
        continue;
      }
      if (found >= 0) {
        found = -1;
        break;
      }
      found = index;
    }
    if (found >= 0) {
      keep(found);
    }
  }
  return next;
}

export type TextBlock = { kind: "text"; text: string };
export type CodeBlock = { kind: "code"; lang: string; text: string };
export type MediaBlock = { kind: "media"; name: string; label?: string; width?: number; inline?: boolean };
export type Block = TextBlock | CodeBlock | MediaBlock;

export function isTypedBlock(block: Block): block is TextBlock | CodeBlock {
  return block.kind === "text" || block.kind === "code";
}

export function closedFenceIn(value: string): boolean {
  let ticks: string | null = null;
  for (const line of value.split("\n")) {
    if (ticks) {
      const close = /^(```+)(\s*)$/.exec(line);
      if (close && close[1].length >= ticks.length) {
        return true;
      }
      continue;
    }
    const open = /^(```+)([^`]*)$/.exec(line);
    if (open) {
      ticks = open[1];
    }
  }
  return false;
}

function splitFencedCode(text: string): Array<TextBlock | CodeBlock> {
  const lines = text.split("\n");
  const out: Array<TextBlock | CodeBlock> = [];
  let textLines: string[] = [];
  let open: { ticks: string; lang: string; body: string[] } | null = null;
  const flushText = () => {
    if (textLines.length === 0) {
      return;
    }
    out.push({ kind: "text", text: textLines.join("\n") });
    textLines = [];
  };
  for (const line of lines) {
    if (!open) {
      const match = /^(```+)([^`]*)$/.exec(line);
      if (match) {
        flushText();
        open = { ticks: match[1] ?? "```", lang: (match[2] ?? "").trim(), body: [] };
        continue;
      }
      textLines.push(line);
      continue;
    }
    const close = /^(```+)(\s*)$/.exec(line);
    if (close && close[1].length >= open.ticks.length) {
      out.push({ kind: "code", lang: open.lang, text: open.body.join("\n") });
      open = null;
      continue;
    }
    open.body.push(line);
  }
  if (open) {
    textLines.push(`${open.ticks}${open.lang}`, ...open.body);
  }
  flushText();
  return out;
}

export const mediaPrefix = "memose-media/";
export const mediaTokenRegex = /(!?)\[([^\]]*)\]\(memose-media\/([A-Za-z0-9._-]+\.[A-Za-z0-9]+)(?:#([^)]*))?\)/;
export const mediaTokenGlobal = /(!?)\[([^\]]*)\]\(memose-media\/([A-Za-z0-9._-]+\.[A-Za-z0-9]+)(?:#([^)]*))?\)/g;

export function isImage(name: string): boolean {
  return /\.(png|jpe?g|gif|webp|svg|bmp|ico|avif|heic|heif|tiff?)$/i.test(name);
}

export function isVideo(name: string): boolean {
  return /\.(mp4|webm|mov|m4v|mkv|ogv|avi)$/i.test(name);
}

export function isAudio(name: string): boolean {
  return /\.(mp3|wav|ogg|m4a|aac|flac|opus|weba|wma)$/i.test(name);
}

export function isPreviewableMedia(name: string): boolean {
  return isImage(name) || isVideo(name) || isAudio(name);
}

export function displayFileName(name: string, label?: string): string {
  const trimmed = label?.trim();
  if (trimmed) {
    return trimmed;
  }
  const match = name.match(/^[0-9a-f]{8}-(.+)$/i);
  return match ? match[1].replace(/_/g, " ") : name;
}

export function parseMediaMeta(rawLabel?: string, rawFrag?: string): { label?: string; width?: number } {
  let width: number | undefined;
  let cleanLabel = rawLabel?.trim();
  if (cleanLabel) {
    const pipeMatch = cleanLabel.match(/^(.*?)\|(\d{2,4})$/);
    if (pipeMatch) {
      cleanLabel = pipeMatch[1].trim();
      const parsedW = Number(pipeMatch[2]);
      if (parsedW >= 40 && parsedW <= 2000) {
        width = parsedW;
      }
    }
  }
  if (rawFrag) {
    const params = new URLSearchParams(rawFrag);
    const wParam = Number(params.get("w"));
    if (wParam >= 40 && wParam <= 2000) {
      width = Math.round(wParam);
    }
  }
  return { label: cleanLabel || undefined, width };
}

export function mediaMarkdown(name: string, label?: string, width?: number): string {
  const cleanLabel = (label ?? "")
    .replace(/[\r\n]/g, "")
    .replace(/\[/g, "(")
    .replace(/\]/g, ")")
    .trim();
  const frag = width && width >= 40 ? `#w=${Math.round(width)}` : "";
  if (isPreviewableMedia(name)) {
    return `![${cleanLabel}](${mediaPrefix}${name}${frag})`;
  }
  const shown = cleanLabel || displayFileName(name);
  return `[${shown}](${mediaPrefix}${name}${frag})`;
}

function isAtom(block: Block): boolean {
  return block.kind === "media" || block.kind === "code";
}

export function ensureTextSlots(items: Block[]): Block[] {
  const next: Block[] = [];
  for (const block of items) {
    if (isAtom(block) && (next.length === 0 || isAtom(next[next.length - 1]!))) {
      next.push({ kind: "text", text: "" });
    }
    const previous = next[next.length - 1];
    if (block.kind === "text" && previous?.kind === "text") {
      if (previous.text.length > 0 && block.text.length > 0) {
        previous.text = `${previous.text}\n${block.text}`;
      } else {
        previous.text = previous.text || block.text;
      }
      continue;
    }
    if (block.kind === "text") {
      next.push({ kind: "text", text: block.text });
    } else if (block.kind === "code") {
      next.push({ kind: "code", lang: block.lang, text: block.text });
    } else {
      next.push({
        kind: "media",
        name: block.name,
        label: block.label,
        width: block.width,
        inline: block.inline,
      });
    }
  }
  if (next.length === 0 || isAtom(next[next.length - 1]!)) {
    next.push({ kind: "text", text: "" });
  }
  if (next[0] && isAtom(next[0])) {
    next.unshift({ kind: "text", text: "" });
  }
  return next;
}

export function dropCodeBlock(blocks: Block[], index: number): { blocks: Block[]; index: number; offset: number } {
  let textOrdinal = -1;
  let offset = 0;
  for (let i = 0; i < index; i += 1) {
    const block = blocks[i];
    if (block?.kind === "text") {
      textOrdinal += 1;
      offset = block.text.length;
    }
  }
  const next = ensureTextSlots(blocks.filter((_, i) => i !== index));
  if (textOrdinal < 0) {
    const first = next.findIndex((block) => block.kind === "text");
    return { blocks: next, index: Math.max(0, first), offset: 0 };
  }
  let seen = -1;
  let focus = 0;
  for (let i = 0; i < next.length; i += 1) {
    if (next[i]?.kind !== "text") {
      continue;
    }
    seen += 1;
    if (seen === textOrdinal) {
      focus = i;
      break;
    }
  }
  const target = next[focus];
  const clamped = target?.kind === "text" ? Math.min(offset, target.text.length) : 0;
  return { blocks: next, index: focus, offset: clamped };
}

export function parseBlocks(content: string): Block[] {
  const next: Block[] = [];
  let lastIndex = 0;
  mediaTokenGlobal.lastIndex = 0;
  let match: RegExpExecArray | null;
  while ((match = mediaTokenGlobal.exec(content)) !== null) {
    const tokenStart = match.index;
    const tokenEnd = match.index + match[0].length;
    const charBefore = tokenStart > 0 ? content[tokenStart - 1] : "\n";
    const charAfter = tokenEnd < content.length ? content[tokenEnd] : "\n";
    const hasInlineNeighbor = charBefore !== "\n" || (charAfter !== "\n" && charAfter !== "\r");
    const meta = parseMediaMeta(match[2], match[4]);
    const fragInline = Boolean(match[4] && new URLSearchParams(match[4]).get("inline") === "1");
    const inline = hasInlineNeighbor || fragInline;

    if (tokenStart > lastIndex) {
      let before = content.slice(lastIndex, tokenStart);
      if (lastIndex > 0 && next[next.length - 1]?.kind === "media" && !(next[next.length - 1] as MediaBlock).inline) {
        before = before.replace(/^\r?\n/, "");
      }
      if (!inline) {
        before = before.replace(/\r?\n$/, "");
      }
      if (before.length > 0) {
        next.push(...splitFencedCode(before));
      }
    }
    next.push({
      kind: "media",
      name: match[3],
      label: meta.label,
      width: meta.width,
      inline,
    });
    lastIndex = tokenEnd;
  }
  if (lastIndex < content.length) {
    let after = content.slice(lastIndex);
    if (lastIndex > 0 && next[next.length - 1]?.kind === "media" && !(next[next.length - 1] as MediaBlock).inline) {
      after = after.replace(/^\r?\n/, "");
    }
    if (after.length > 0) {
      next.push(...splitFencedCode(after));
    }
  }
  return ensureTextSlots(next);
}

export function serializeBlocks(items: Block[]): string {
  return serializeWithStarts(items).text;
}

/**
 * Field and offset for a position in the memo text, for placing the caret there.
 * A position on a media line or inside a fence marker goes to the nearest text before it.
 */
export function caretAt(items: Block[], offset: number): { index: number; at: number } | null {
  const { starts } = serializeWithStarts(items);
  let best: { index: number; at: number } | null = null;
  items.forEach((block, index) => {
    const start = starts[index];
    if (start < 0 || !isTypedBlock(block)) {
      return;
    }
    if (offset >= start) {
      best = { index, at: Math.min(offset - start, block.text.length) };
    }
  });
  return best;
}

/** The memo text, and where each block's own text starts in it (-1 for a block that adds none). */
export function serializeWithStarts(items: Block[]): { text: string; starts: number[] } {
  const starts: number[] = [];
  let out = "";
  for (let i = 0; i < items.length; i += 1) {
    const block = items[i];
    starts[i] = -1;
    if (block.kind === "text") {
      if (block.text.length === 0) {
        starts[i] = out.length;
        continue;
      }
      const prev = items[i - 1];
      const prevIsInlineMedia = prev?.kind === "media" && Boolean(prev.inline);
      if (out.length > 0 && !prevIsInlineMedia && !out.endsWith("\n")) {
        out += "\n";
      }
      starts[i] = out.length;
      out += block.text;
    } else if (block.kind === "code") {
      if (out.length > 0 && !out.endsWith("\n")) {
        out += "\n";
      }
      starts[i] = out.length + 4 + block.lang.length;
      out += `\`\`\`${block.lang}\n${block.text}${block.text ? "\n" : ""}\`\`\``;
    } else {
      const md = mediaMarkdown(block.name, block.label, block.width);
      if (block.inline) {
        out += md;
      } else {
        if (out.length > 0 && !out.endsWith("\n")) {
          out += "\n";
        }
        out += md;
      }
    }
  }
  return { text: out, starts };
}

export function applyJsonFormat(value: string): Edit | null {
  const next = formatDocument(value);
  if (next == null || next === value) {
    return null;
  }
  return { value: next, start: 0, end: 0 };
}

export function formatDocument(text: string): string | null {
  const json = formatJsonDocument(text);
  if (json != null) {
    return json;
  }
  const indented = indentCLike(text);
  return indented === text ? null : indented;
}

type CodeScan = { quote: string | null; escape: boolean; block: boolean };

function indentCLike(text: string): string {
  const tab = "  ";
  const ended = text.endsWith("\n");
  const lines = text.replace(/\r\n/g, "\n").split("\n");
  if (ended && lines[lines.length - 1] === "") {
    lines.pop();
  }
  const scan: CodeScan = { quote: null, escape: false, block: false };
  let depth = 0;
  const out: string[] = [];
  for (const raw of lines) {
    const trimmed = raw.trim();
    const { leadingClose, delta } = scanCodeLine(trimmed, scan);
    depth = Math.max(0, depth - leadingClose);
    out.push(trimmed ? tab.repeat(depth) + trimmed : "");
    depth = Math.max(0, depth + delta + leadingClose);
  }
  const next = out.join("\n");
  return ended ? `${next}\n` : next;
}

function scanCodeLine(line: string, scan: CodeScan): { leadingClose: number; delta: number } {
  let leadingClose = 0;
  for (const char of line) {
    if (char === " " || char === "\t") {
      continue;
    }
    if (char === "}" || char === "]" || char === ")") {
      leadingClose += 1;
      continue;
    }
    break;
  }
  let delta = 0;
  for (let index = 0; index < line.length; index += 1) {
    const char = line[index];
    const next = line[index + 1];
    if (scan.block) {
      if (char === "*" && next === "/") {
        scan.block = false;
        index += 1;
      }
      continue;
    }
    if (scan.quote) {
      if (scan.escape) {
        scan.escape = false;
        continue;
      }
      if (char === "\\") {
        scan.escape = true;
        continue;
      }
      if (char === scan.quote) {
        scan.quote = null;
      }
      continue;
    }
    if (char === "/" && next === "/") {
      break;
    }
    if (char === "/" && next === "*") {
      scan.block = true;
      index += 1;
      continue;
    }
    if (char === "'" || char === '"' || char === "`") {
      scan.quote = char;
      continue;
    }
    if (char === "{" || char === "[" || char === "(") {
      delta += 1;
      continue;
    }
    if (char === "}" || char === "]" || char === ")") {
      delta -= 1;
    }
  }
  return { leadingClose, delta };
}

export function formatJsonDocument(text: string): string | null {
  const trimmed = text.trim();
  if (!trimmed) {
    return null;
  }
  try {
    const pretty = JSON.stringify(JSON.parse(trimmed), null, 2);
    return text.endsWith("\n") ? `${pretty}\n` : pretty;
  } catch {
    let changed = false;
    const next = text.replace(/```json[^\n]*\n([\s\S]*?)```/gi, (full, body: string) => {
      try {
        const pretty = JSON.stringify(JSON.parse(body), null, 2);
        changed = true;
        return `\`\`\`json\n${pretty}\n\`\`\``;
      } catch {
        return full;
      }
    });
    return changed ? next : null;
  }
}

/** A line without its heading, list, task, or quote mark, and without bold, code, and link marks. */
function plainTitle(line: string): string {
  const text = line
    .replace(/^#+\s*/, "")
    .replace(/^(?:(?:[-*+]|\d+[.)])\s+(?:\[[ xX]\]\s+)?|>\s*)+/, "")
    .replace(/\*\*(\S(?:.*?\S)?)\*\*/g, "$1")
    .replace(/`([^`]+)`/g, "$1")
    .replace(/\[([^\]]+)\]\([^)]*\)/g, "$1")
    .trim();
  return text || line;
}

export function noteTitle(content: string): string {
  const withoutMedia = content.replace(mediaTokenGlobal, "").trim();
  const textLine = withoutMedia
    .split("\n")
    .map((part) => part.trim())
    .find((part) => part.length > 0);
  if (textLine) {
    return plainTitle(textLine);
  }
  const match = content.match(mediaTokenRegex);
  if (match?.[3]) {
    const name = match[3];
    const meta = parseMediaMeta(match[2], match[4]);
    if (meta.label) {
      return meta.label;
    }
    if (isVideo(name)) {
      return "Video";
    }
    if (isAudio(name)) {
      return "Audio";
    }
    if (isImage(name)) {
      return "Image";
    }
    return displayFileName(name);
  }
  return "Note";
}
