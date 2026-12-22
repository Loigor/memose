import { isProtectedLine, locateBlock, splitLines } from "../../editor/line-diff";
import { needsPrivateConsent } from "../llm-privacy";
import { type BubbleCtx, type ChatEntry, type Picked, pickLines } from "./context";
import { type AiMode, settings } from "./settings";
import { invoke } from "@tauri-apps/api/core";

/** Sends a prompt, with the memo or the selected part of it. */
export function mountPrompt(ctx: BubbleCtx) {
  const { ui, target } = ctx;

  function sendAgain(entry: ChatEntry) {
    if (entry.lineStart == null) {
      send(entry.instruction, entry.mode, null);
      return;
    }
    const lines = splitLines(entry.source);
    const range = { start: entry.lineStart - 1, end: entry.lineStart + lines.length - 2 };
    send(entry.instruction, entry.mode, { text: entry.source, range, lines });
  }

  function send(instruction: string, mode: AiMode, scope: Picked | null, consented = false) {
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
            send(text, mode, scope, true);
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
    if (scope?.range) {
      const memo = target.text();
      const start = locateBlock(splitLines(memo), scope.lines, scope.range.start);
      if (start < 0) {
        ui.picked = null;
        ui.notice = "The selected lines have changed. Select them again.";
        ctx.api.paintLog(true);
        ctx.api.paintFoot();
        return;
      }
      const end = start + scope.lines.length - 1;
      if (scope === ui.picked) {
        ui.picked = pickLines(memo, { start, end }, scope.text, scope.code);
      }
      source = scope.lines.filter((line) => !isProtectedLine(line)).join("\n");
      context = whole;
      lineStart = start + 1;
      lineEnd = end + 1;
    } else if (scope) {
      // The place of the selection is unclear, so the whole memo is the source and the selection is a hint.
      request = `${text}\n\nThe request is about this part of the note:\n${scope.text}`;
    }
    // An empty memo is fine: the prompt then asks for new text. An empty selection is not.
    if (lineStart != null && source.trim() === "") {
      ui.notice = "The selected lines have no text to send.";
      ctx.api.paintLog(true);
      ctx.api.paintFoot();
      return;
    }
    // A preset leaves the text typed in the box alone.
    const typed = ui.draftInstruction.trim() === text;
    if (typed) {
      ui.draftInstruction = "";
    }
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
        // A prompt that was in the chat shows its own errors. This one was cleared from it.
        if (ui.seen.has(requestId)) {
          return;
        }
        ui.notice = error instanceof Error ? error.message : String(error);
        if (typed && ui.draftInstruction === "") {
          ui.draftInstruction = instruction;
        }
        if (ctx.api.isOpen()) {
          ctx.api.paintLog(true);
          ctx.api.paintFoot();
        }
      });
    ctx.api.paintFoot();
    void ctx.api.refresh(true);
  }

  return { send, sendAgain };
}
