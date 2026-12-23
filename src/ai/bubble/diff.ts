import {
  applyToBlock,
  byteLength,
  diffLines,
  type DiffPart,
  formatKilobytes,
  hunksOf,
  isProtectedLine,
  locateBlock,
  splitLines,
  splitProtected,
} from "../../editor/line-diff";
import { type BubbleCtx, type ChatEntry, pickLines } from "./context";
import { button, el } from "./parts";
import { contentLimit } from "./settings";
import { invoke } from "@tauri-apps/api/core";

/** Proposed edits: the changes to review, and the record of what was decided. */
export function mountDiff(ctx: BubbleCtx) {
  const { ui, target } = ctx;

  const sourceNow = () => splitProtected(target.text(), isProtectedLine);

  /** A folded section in the chat. */
  function fold(label: string, content: HTMLElement, open = false): HTMLElement {
    const details = el("details", "ai-fold");
    details.open = open;
    details.append(el("summary", "", label), content);
    return details;
  }

  /** The model's reply as it came, for an edit. */
  function modelOutput(entry: ChatEntry, open = false): HTMLElement {
    return fold("Model output", el("div", "ai-answer ai-raw", entry.text), open);
  }

  /** A diff that shows what was decided. Changes in `accepted` are shown applied, the rest as kept. */
  function decidedDiff(parts: DiffPart[], accepted: ReadonlySet<number>): HTMLElement {
    const list = el("div", "ai-diff");
    for (const part of parts) {
      if (part.kind === "same") {
        const lines = part.lines;
        const shown = lines.length > 4 ? [lines[0], null, lines[lines.length - 1]] : lines;
        for (const line of shown) {
          list.append(
            line === null
              ? el("div", "ai-line ai-gap", `${lines.length - 2} unchanged lines`)
              : el("div", "ai-line", line === "" ? " " : line),
          );
        }
        continue;
      }
      const { hunk } = part;
      const item = el("div", "ai-hunk");
      item.dataset.decided = accepted.has(hunk.id) ? "accepted" : "rejected";
      if (accepted.has(hunk.id)) {
        // Both sides stay visible here, so the record shows what was replaced.
        item.dataset.shown = "both";
      }
      for (const line of hunk.removed) {
        item.append(el("div", "ai-line ai-removed", line === "" ? " " : line));
      }
      for (const line of hunk.added) {
        item.append(el("div", "ai-line ai-added", line === "" ? " " : line));
      }
      list.append(item);
    }
    return list;
  }

  /** A proposed edit after it was applied or dismissed: a line, then the changes folded. */
  function decidedBody(entry: ChatEntry): HTMLElement {
    const box = el("div", "ai-diff-box");
    const parts = diffLines(splitLines(entry.source), splitLines(entry.text));
    const all = hunksOf(parts);
    const taken = new Set(entry.status === "applied" ? (entry.accepted ?? all.map((hunk) => hunk.id)) : []);
    const count = all.filter((hunk) => taken.has(hunk.id)).length;
    const summary =
      entry.status === "applied"
        ? count === all.length
          ? `Applied ${count} ${count === 1 ? "change" : "changes"}.`
          : `Applied ${count} of ${all.length} changes.`
        : "Changes dismissed.";
    box.append(el("p", "ai-note", summary));
    if (all.length > 0) {
      box.append(
        fold(entry.status === "applied" ? "Show changes" : "Show proposed changes", decidedDiff(parts, taken)),
      );
    }
    box.append(modelOutput(entry));
    return box;
  }

  /**
   * Where the text a prompt was about sits in the memo now, or -1. New text written for an empty
   * memo goes after whatever the memo holds now.
   */
  function placeOf(lines: string[], before: string[], lineStart: number | null): number {
    if (before.length === 0) {
      return lineStart == null ? lines.length : -1;
    }
    return locateBlock(lines, before, lineStart ? lineStart - 1 : 0);
  }

  /** After an edit of the selected lines, the next prompt is about the new ones. */
  function followPicked(before: string, after: string) {
    const picked = ui.picked;
    if (!picked?.range) {
      return;
    }
    const was = splitLines(before);
    const now = splitLines(after);
    const { start, end } = picked.range;
    // Only the selection may have changed: what stands above and below it is the same.
    const below = was.length - 1 - end;
    const last = now.length - 1 - below;
    const same =
      was.slice(0, start).join("\n") === now.slice(0, start).join("\n") &&
      was.slice(end + 1).join("\n") === now.slice(last + 1).join("\n");
    if (same) {
      ui.picked = last >= start ? pickLines(after, { start, end: last }, undefined, picked.code) : null;
      ctx.api.paintFoot();
    }
  }

  function diffBody(entry: ChatEntry): HTMLElement {
    const box = el("div", "ai-diff-box");
    const before = splitLines(entry.source);
    const parts: DiffPart[] = diffLines(before, splitLines(entry.text));
    const all = hunksOf(parts);
    if (all.length === 0) {
      // The reply matched the memo, or was not a rewrite of it. Either way the words are shown.
      box.append(el("p", "ai-note", "The model suggested no changes. Its reply:"));
      box.append(el("div", "ai-answer", entry.text));
      return box;
    }
    let state = ui.decisions.get(entry.id);
    if (!state) {
      state = { accepted: new Set(), decided: new Set() };
      ui.decisions.set(entry.id, state);
    }
    const { accepted, decided } = state;

    const finish = () => {
      const current = sourceNow();
      const at = placeOf(current.lines, before, entry.lineStart);
      if (at < 0) {
        ui.notice = "The memo changed after this prompt was sent, so nothing was applied. Run the prompt again.";
        ui.decisions.delete(entry.id);
        ui.asEdit.delete(entry.id);
        if (entry.status === "edit") {
          void invoke("llm_mark", { noteId: entry.noteId, requestId: entry.id, status: "dismissed" });
        } else {
          ctx.api.paintLog(false);
        }
        return;
      }
      const status = accepted.size > 0 ? "applied" : "dismissed";
      if (accepted.size > 0) {
        const memo = target.text();
        const next = applyToBlock(current.lines, at, before.length, parts, accepted, current.kept);
        target.replace(next);
        followPicked(memo, next);
      }
      ui.decisions.delete(entry.id);
      ui.asEdit.delete(entry.id);
      if (entry.status === "edit") {
        void invoke("llm_mark", {
          noteId: entry.noteId,
          requestId: entry.id,
          status,
          accepted: [...accepted],
        });
      } else {
        ui.notice = status === "applied" ? "Changes applied." : "";
        ctx.api.paintLog(false);
      }
    };

    const bar = el("div", "ai-actions");
    const summary = el("span", "ai-summary");
    const left = all.length - decided.size;
    summary.textContent = `${left} ${left === 1 ? "change" : "changes"} to review`;
    bar.append(
      summary,
      button("ai-primary", decided.size === 0 ? "Accept all" : "Accept the rest", () => {
        for (const hunk of all) {
          if (!decided.has(hunk.id)) {
            accepted.add(hunk.id);
          }
        }
        finish();
      }),
      button("", accepted.size === 0 ? "Dismiss" : "Done", finish),
    );
    const list = el("div", "ai-diff");
    for (const part of parts) {
      if (part.kind === "same") {
        const lines = part.lines;
        const shown = lines.length > 4 ? [lines[0], null, lines[lines.length - 1]] : lines;
        for (const line of shown) {
          list.append(
            line === null
              ? el("div", "ai-line ai-gap", `${lines.length - 2} unchanged lines`)
              : el("div", "ai-line", line === "" ? " " : line),
          );
        }
        continue;
      }
      const { hunk } = part;
      const item = el("div", "ai-hunk");
      if (decided.has(hunk.id)) {
        item.dataset.decided = accepted.has(hunk.id) ? "accepted" : "rejected";
      }
      for (const line of hunk.removed) {
        item.append(el("div", "ai-line ai-removed", line === "" ? " " : line));
      }
      for (const line of hunk.added) {
        item.append(el("div", "ai-line ai-added", line === "" ? " " : line));
      }
      const decide = (take: boolean) => {
        decided.add(hunk.id);
        if (take) {
          accepted.add(hunk.id);
        } else {
          accepted.delete(hunk.id);
        }
        if (decided.size === all.length) {
          finish();
        } else {
          ctx.api.paintLog(false);
        }
      };
      const row = el("div", "ai-hunk-actions");
      row.append(
        button("ai-primary", "Accept", () => decide(true)),
        button("", "Keep original", () => decide(false)),
      );
      item.append(row);
      list.append(item);
    }
    box.append(list);
    // The decision comes after the changes, where reading them ends.
    box.append(bar);

    const now = sourceNow();
    const place = Math.max(0, placeOf(now.lines, before, entry.lineStart));
    const everything = new Set(all.map((hunk) => hunk.id));
    const size = byteLength(applyToBlock(now.lines, place, before.length, parts, everything, now.kept));
    if (contentLimit > 0 && size > contentLimit) {
      box.append(
        el(
          "p",
          "ai-warning",
          `With every change the memo is ${formatKilobytes(size)}. This server accepts ${formatKilobytes(contentLimit)}, so it would stay on this computer until shortened.`,
        ),
      );
    }
    box.append(modelOutput(entry));
    return box;
  }

  return { diffBody, decidedBody, sourceNow };
}
