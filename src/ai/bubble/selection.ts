import { fieldSourceText } from "../../editor/editor-field";
import { locateBlock, resolveSelection, splitLines } from "../../editor/line-diff";
import { type BubbleCtx, pickLines } from "./context";
import { button } from "./parts";

/** The AI tab beside selected text and on code blocks. */
export function mountSelection(ctx: BubbleCtx) {
  const { ui, target, anchor } = ctx;

  /** The code block the pointer is over, when the tab stands for that block and not for a selection. */
  let hoverCode: HTMLTextAreaElement | null = null;

  const float = button("ai-float", "AI", () => {
    const found = selectedText();
    if (found) {
      ui.picked = pickLines(target.text(), resolveSelection(target.text(), found.text), found.text);
    } else if (hoverCode) {
      const code = fieldSourceText(hoverCode);
      const at = locateBlock(splitLines(target.text()), splitLines(code));
      const range = at < 0 ? null : { start: at, end: at + splitLines(code).length - 1 };
      ui.picked = pickLines(target.text(), range, code, true);
    } else {
      hideFloat();
      return;
    }
    hideFloat();
    if (ctx.api.isOpen()) {
      ctx.api.paintFoot();
    } else {
      ctx.api.open();
    }
  });

  float.hidden = true;

  for (const type of ["mousedown", "pointerdown"] as const) {
    float.addEventListener(type, (event) => {
      event.preventDefault();
      event.stopPropagation();
    });
  }

  target.host.append(float);

  let pointer = { x: 0, y: 0 };
  let floatTimer: number | undefined;

  function hideFloat() {
    float.hidden = true;
    hoverCode = null;
  }

  const describeFloat = (label: string) => {
    float.title = label;
    float.setAttribute("aria-label", label);
  };

  /** Puts the tab in the top right corner of a code block while the pointer is over it. */
  function hoverFloat(event: MouseEvent) {
    if (anchor.hidden || ctx.api.isOpen() || selectedText()) {
      return;
    }
    const hit = event.target;
    if (!(hit instanceof Element) || float.contains(hit)) {
      return;
    }
    const field = hit.closest(".md-field");
    const area = field?.querySelector<HTMLTextAreaElement>('textarea[data-kind="code"]') ?? null;
    const inside = area !== null && target.selectionRoots().some((root) => root.contains(area));
    if (!field || !area || !inside || area.value.trim() === "") {
      if (hoverCode) {
        hideFloat();
      }
      return;
    }
    if (hoverCode === area && !float.hidden) {
      return;
    }
    hoverCode = area;
    describeFloat("Ask the model about this code block");
    const host = target.host.getBoundingClientRect();
    const box = field.getBoundingClientRect();
    const header = target.host.querySelector<HTMLElement>(":scope > header");
    const top = (header?.offsetHeight ?? 36) + 2;
    float.hidden = false;
    // Left of the corner, where the preview keeps its copy button.
    const x = box.right - host.left - float.offsetWidth - 34;
    const y = box.top - host.top + 3;
    float.style.left = `${Math.max(4, Math.min(x, host.width - float.offsetWidth - 6))}px`;
    float.style.top = `${Math.max(top, Math.min(y, host.height - float.offsetHeight - 6))}px`;
  }

  function selectedText(): { text: string; rect: DOMRect | null } | null {
    const roots = target.selectionRoots();
    const active = document.activeElement;
    if (active instanceof HTMLTextAreaElement && roots.some((root) => root.contains(active))) {
      const start = active.selectionStart ?? 0;
      const end = active.selectionEnd ?? 0;
      const text = active.value.slice(Math.min(start, end), Math.max(start, end));
      return text.trim().length > 1 ? { text, rect: null } : null;
    }
    const selection = window.getSelection();
    if (!selection || selection.isCollapsed || selection.rangeCount === 0) {
      return null;
    }
    const range = selection.getRangeAt(0);
    const within = roots.some((root) => root.contains(range.commonAncestorContainer));
    const text = selection.toString();
    if (!within || text.trim().length <= 1) {
      return null;
    }
    const rects = range.getClientRects();
    return { text, rect: rects.length > 0 ? rects[rects.length - 1] : range.getBoundingClientRect() };
  }

  function placeFloat() {
    if (anchor.hidden || ctx.api.isOpen()) {
      hideFloat();
      return;
    }
    const found = selectedText();
    if (!found) {
      if (!hoverCode) {
        hideFloat();
      }
      return;
    }
    hoverCode = null;
    describeFloat("Ask the model about the selection");
    const host = target.host.getBoundingClientRect();
    const header = target.host.querySelector<HTMLElement>(":scope > header");
    const top = (header?.offsetHeight ?? 36) + 2;
    const x = (found.rect ? found.rect.right : pointer.x) - host.left + 6;
    const y = (found.rect ? found.rect.top : pointer.y - 12) - host.top - 2;
    float.hidden = false;
    float.style.left = `${Math.max(4, Math.min(x, host.width - float.offsetWidth - 6))}px`;
    float.style.top = `${Math.max(top, Math.min(y, host.height - float.offsetHeight - 6))}px`;
  }

  function scheduleFloat() {
    window.clearTimeout(floatTimer);
    floatTimer = window.setTimeout(placeFloat, 140);
  }

  document.addEventListener("selectionchange", scheduleFloat, ctx.until);

  document.addEventListener(
    "mouseup",
    (event) => {
      pointer = { x: event.clientX, y: event.clientY };
      scheduleFloat();
    },
    ctx.until,
  );

  document.addEventListener(
    "keyup",
    (event) => {
      if (event.shiftKey || event.key.startsWith("Arrow")) {
        scheduleFloat();
      }
    },
    ctx.until,
  );

  document.addEventListener("mouseover", hoverFloat, ctx.until);

  function stopFloat() {
    window.clearTimeout(floatTimer);
    float.remove();
  }

  return { float, stopFloat };
}
