/** Small DOM helpers and labels of the bubble. */

import type { AiMode } from "./settings";

export const modeNames: Record<AiMode, string> = { auto: "Auto", ask: "Ask", edit: "Edit" };

export function el<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  className: string,
  text?: string,
): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  node.className = className;
  if (text !== undefined) {
    node.textContent = text;
  }
  return node;
}

export function button(className: string, text: string, onClick: () => void): HTMLButtonElement {
  const node = el("button", className, text);
  node.type = "button";
  node.addEventListener("click", onClick);
  return node;
}

export function seconds(from: number, to: number): string {
  const total = Math.max(0, Math.round((to - from) / 1000));
  return total < 60 ? `${total} s` : `${Math.floor(total / 60)} min ${total % 60} s`;
}

export function scopeLabel(start: number | null, end: number | null, code = false): string {
  if (start == null || end == null) {
    return code ? "Code block" : "Selected text";
  }
  const lines = start === end ? `Line ${start}` : `Lines ${start}–${end}`;
  return code ? `Code block, ${lines.toLowerCase()}` : lines;
}
