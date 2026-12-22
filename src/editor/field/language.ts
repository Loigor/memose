/** The syntax language of a field, and the label that names it. */

import { type FoldSyntax, foldSyntaxFor } from "../code-fold.ts";
import { detectLanguage, resolvedLanguage } from "../code-highlight.ts";
import { sourceText } from "./state.ts";

export function paintLang(field: HTMLElement, area: HTMLTextAreaElement) {
  const tagged = (area.dataset.lang ?? "").trim().split(/\s+/)[0] ?? "";
  // Read-only code always names its language; untagged code reads as plain text.
  const label = tagged || (area.readOnly && area.dataset.kind === "code" ? "text" : "");
  if (label) {
    field.dataset.lang = label;
  } else {
    delete field.dataset.lang;
  }
  const surface = field.querySelector(":scope > .md-surface") ?? field;
  let badge = field.querySelector<HTMLElement>(":scope > .md-lang, :scope > .md-surface > .md-lang");
  if (!label) {
    badge?.remove();
    area.removeAttribute("aria-label");
    return;
  }
  if (!(badge instanceof HTMLElement)) {
    badge = document.createElement("div");
    badge.className = "md-lang";
    badge.setAttribute("aria-hidden", "true");
    surface.append(badge);
  }
  if (badge.textContent !== label) {
    badge.textContent = label;
  }
  area.setAttribute("aria-label", `${label} code`);
}

export function placeLangBadge(field: HTMLElement) {
  const badge = field.querySelector<HTMLElement>(":scope > .md-lang, :scope > .md-surface > .md-lang");
  if (!badge) {
    return;
  }
  const note = field.closest("#card, .stack-note");
  const codeGutter = field.querySelector(":scope > .md-gutter-code");
  // Read-only views keep the label on the border, clear of the per-line copy buttons.
  const nested = field.hasAttribute("data-readonly") || Boolean(note?.hasAttribute("data-coder") && codeGutter);
  badge.classList.toggle("is-side", nested);
  if (nested) {
    if (badge.parentElement !== field) {
      field.append(badge);
    }
    return;
  }
  const surface = field.querySelector(":scope > .md-surface");
  if (surface && badge.parentElement !== surface) {
    surface.append(badge);
  }
}

const detectedMemo = new Map<string, string>();

function detectMemo(text: string): string {
  const known = detectedMemo.get(text);
  if (known) {
    return known;
  }
  const lang = detectLanguage(text, { prose: true });
  if (detectedMemo.size > 32) {
    detectedMemo.clear();
  }
  detectedMemo.set(text, lang);
  return lang;
}

/**
 * Syntax language for a text area in a coder memo: the memo's chosen language, or the detected
 * one. Null means plain markdown highlighting. Fenced code blocks keep their own tag.
 */
export function memoLanguage(area: HTMLTextAreaElement): string | null {
  if (area.dataset.kind === "code") {
    return null;
  }
  const note = area.closest<HTMLElement>("#card, .stack-note");
  if (!note?.hasAttribute("data-coder")) {
    return null;
  }
  const lang = note.dataset.codeLang || detectMemo(sourceText(area));
  return lang === "markdown" ? null : lang;
}

/** What auto-detect picks for a memo's text (code blocks excluded), for the language menu. */
export function detectedMemoLanguage(scope: ParentNode): string {
  const text = [...scope.querySelectorAll<HTMLTextAreaElement>("textarea:not([data-kind='code'])")]
    .map((area) => sourceText(area))
    .join("\n");
  return detectMemo(text);
}

export function foldSyntax(area: HTMLTextAreaElement): FoldSyntax {
  if (area.dataset.kind !== "code") {
    const lang = memoLanguage(area);
    return lang && lang !== "text" ? foldSyntaxFor(lang) : foldSyntaxFor("", true);
  }
  // Untagged blocks fold with the same language the highlighter detected.
  return foldSyntaxFor(resolvedLanguage(sourceText(area), area.dataset.lang ?? ""));
}
