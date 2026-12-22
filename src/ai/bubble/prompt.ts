import { isProtectedLine, splitLines } from "../../editor/line-diff";
import { needsPrivateConsent } from "../llm-privacy";
import type { BubbleCtx, ChatEntry } from "./context";
import { type AiMode, settings } from "./settings";
import { invoke } from "@tauri-apps/api/core";

/** Sends a prompt, with the memo or the selected part of it. */
export function mountPrompt(ctx: BubbleCtx) {
  const { ui, target } = ctx;

  function send(instruction: string, mode: AiMode, consented = false) {
    const current = settings;
    const text = instruction.trim();
    if (!current || text === "") {
      return;
    }
    const visibility = target.visibility();
    // Every path that sends text passes here. Only the Send button of the question below sets `consented`.
    if (needsPrivateConsent(current, visibility) && !consented) {
      const origin = current.llmOrigin;
      let confirmed = false;
      ui.pendingConsent = () => {
        if (confirmed) {
          return;
        }
        confirmed = true;
        // The backend checks the allowed origin too, so it is saved before the prompt goes out.
        void invoke("save_ai_settings", { privateOkHost: origin }).then(
          () => {
            current.privateOkHost = origin;
            send(text, mode, true);
          },
          (error: unknown) => {
            ui.pendingConsent = null;
            ui.notice = String(error);
            ctx.api.paintLog(true);
            ctx.api.paintFoot();
          },
        );
      };
      ctx.api.paintFoot();
      return;
    }
    ui.pendingConsent = null;
    ui.notice = "";
    const whole = ctx.api.sourceNow().lines.join("\n");
    let source = whole;
    let context: string | null = null;
    let request = text;
    let lineStart: number | null = null;
    let lineEnd: number | null = null;
    if (ui.picked?.range) {
      const { start, end } = ui.picked.range;
      const lines = splitLines(target.text())
        .slice(start, end + 1)
        .filter((line) => !isProtectedLine(line));
      source = lines.join("\n");
      context = whole;
      lineStart = start + 1;
      lineEnd = end + 1;
    } else if (ui.picked) {
      // The place of the selection is unclear, so the whole memo is the source and the selection is a hint.
      request = `${text}\n\nThe request is about this part of the note:\n${ui.picked.text}`;
    }
    // An empty memo is fine: the prompt then asks for new text. An empty selection is not.
    if (lineStart != null && source.trim() === "") {
      ui.notice = "The selected lines have no text to send.";
      ctx.api.paintLog(true);
      ctx.api.paintFoot();
      return;
    }
    ui.draftInstruction = "";
    const requestId = `${Date.now()}-${Math.random().toString(36).slice(2)}`;
    const title = target.title();
    void target
      .ensureNoteId()
      .then((noteId) => {
        if (!noteId) {
          throw new Error("Save the memo first.");
        }
        const sent = invoke<ChatEntry>("llm_ask", {
          requestId,
          noteId,
          title,
          instruction: request,
          mode,
          text: source,
          context,
          lineStart,
          lineEnd,
          visibility,
        });
        void ctx.api.refresh(true);
        return sent;
      })
      .catch((error: unknown) => {
        ui.notice = error instanceof Error ? error.message : String(error);
        if (ctx.api.isOpen()) {
          ctx.api.paintLog(true);
        }
      });
    ctx.api.paintFoot();
    void ctx.api.refresh(true);
  }

  return { send };
}
