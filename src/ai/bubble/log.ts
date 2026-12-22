import type { BubbleCtx, ChatEntry } from "./context";
import { button, el, modeNames, scopeLabel, seconds } from "./parts";
import { invoke } from "@tauri-apps/api/core";

/** The chat of the memo: prompts, answers, and running work. */
export function mountLog(ctx: BubbleCtx) {
  const { ui, target } = ctx;

  function entryBody(entry: ChatEntry): HTMLElement {
    const body = el("div", "ai-a");
    if (entry.status === "running") {
      const row = el("div", "ai-working");
      const time = el("span", "ai-time", `Working… ${seconds(entry.startedAt, Date.now())}`);
      time.dataset.started = String(entry.startedAt);
      row.append(el("span", "ai-spinner"), time);
      row.append(button("", "Cancel", () => void invoke("llm_cancel", { requestId: entry.id })));
      body.append(row);
      return body;
    }
    if (entry.status === "edit" || ui.asEdit.has(entry.id)) {
      body.append(ctx.api.diffBody(entry));
      return body;
    }
    if (entry.status === "answer") {
      body.append(el("div", "ai-answer", entry.text));
      const actions = el("div", "ai-links");
      const copy = button("ai-link", "Copy", () => {
        void navigator.clipboard?.writeText(entry.text).then(() => {
          copy.textContent = "Copied";
        });
      });
      actions.append(
        copy,
        button("ai-link", "Add to memo", () => {
          const current = target.text().replace(/\s+$/, "");
          target.replace(current === "" ? entry.text : `${current}\n\n${entry.text}`);
          ui.notice = "Added to the end of the memo.";
          paintLog(false);
        }),
        button("ai-link", entry.lineStart ? "Replace selection…" : "Replace memo…", () => {
          ui.asEdit.add(entry.id);
          paintLog(false);
        }),
      );
      body.append(actions);
      return body;
    }
    if (entry.status === "error") {
      body.append(el("p", "ai-note ai-error", entry.text));
      body.append(button("", "Run again", () => ctx.api.send(entry.instruction, entry.mode)));
      return body;
    }
    if (entry.status === "applied" || entry.status === "dismissed") {
      body.append(ctx.api.decidedBody(entry));
      return body;
    }
    body.append(el("p", "ai-note", "Cancelled."));
    return body;
  }

  function paintLog(scroll: boolean) {
    if (!ui.logEl) {
      return;
    }
    const top = ui.logEl.scrollTop;
    ui.logEl.replaceChildren();
    if (ui.entries.length === 0) {
      ui.logEl.append(
        el(
          "p",
          "ai-empty",
          "Ask about this memo, ask for a change, or ask for new text. Answers stay here. Changes are shown for you to accept first.",
        ),
      );
    }
    for (const entry of ui.entries) {
      ui.seen.add(entry.id);
      const item = el("div", "ai-entry");
      item.dataset.status = entry.status;
      const question = el("div", "ai-q");
      question.append(el("span", "ai-q-text", entry.instruction));
      if (entry.selection) {
        question.append(el("span", "ai-tag", scopeLabel(entry.lineStart, entry.lineEnd)));
      }
      if (entry.mode !== "auto") {
        question.append(el("span", "ai-tag", modeNames[entry.mode]));
      }
      item.append(question, entryBody(entry));
      ui.logEl.append(item);
    }
    if (ui.notice) {
      ui.logEl.append(el("p", "ai-note ai-notice", ui.notice));
    }
    if (scroll || ui.stuckToEnd) {
      scrollToEnd();
    } else {
      ui.logEl.scrollTop = top;
    }
  }

  /**
   * Keeps the newest entry in view. The footer and the preset row settle a frame later and
   * shrink the log, so the end is set again once the layout is done.
   */
  function scrollToEnd() {
    ui.stuckToEnd = true;
    const log = ui.logEl;
    if (!log) {
      return;
    }
    log.scrollTop = log.scrollHeight;
    requestAnimationFrame(() => {
      if (ui.logEl === log && ui.stuckToEnd) {
        log.scrollTop = log.scrollHeight;
      }
    });
  }

  return { paintLog };
}
