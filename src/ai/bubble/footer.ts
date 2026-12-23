import { joinDictation } from "../../editor/dictation-span";
import { consentQuestion } from "../llm-privacy";
import { speechAvailable, startSpeech, stopSpeech } from "../speech";
import type { BubbleCtx } from "./context";
import { button, el, modeNames, scopeLabel } from "./parts";
import { type AiMode, type AiPreset, settings } from "./settings";
import { invoke } from "@tauri-apps/api/core";

type ModelList = {
  models: string[];
  ollama: boolean;
};

/** The prompt box: presets, mode, model, and the microphone. */
export function mountFooter(ctx: BubbleCtx) {
  const { ui } = ctx;

  let voiceStarting = false;

  function paintFoot() {
    if (!ui.footEl) {
      return;
    }
    closeMenu();
    ui.footEl.replaceChildren();
    const current = settings;
    if (!current) {
      return;
    }
    if (!current.llmBaseUrl || !current.llmModel) {
      ui.footEl.append(el("p", "ai-note", "Set the model server and the model in Settings, under Models."));
      return;
    }
    if (ui.pendingConsent) {
      const confirm = ui.pendingConsent;
      ui.footEl.append(el("p", "ai-note", consentQuestion(current)));
      const actions = el("div", "ai-actions");
      actions.append(
        button("ai-primary", "Send", confirm),
        button("", "Cancel", () => {
          ui.pendingConsent = null;
          paintFoot();
        }),
      );
      ui.footEl.append(actions);
      return;
    }
    if (current.presets.length > 0) {
      ui.footEl.append(presetRow(current.presets));
    }
    const form = el("form", "ai-composer");
    if (ui.picked) {
      const scope = el("div", "ai-scope");
      const label = ui.picked.range
        ? scopeLabel(ui.picked.range.start + 1, ui.picked.range.end + 1, ui.picked.code)
        : scopeLabel(null, null, ui.picked.code);
      const preview = ui.picked.text.replace(/\s+/g, " ").trim();
      scope.append(
        el("span", "ai-scope-label", label),
        el("span", "ai-scope-text", preview.length > 60 ? `${preview.slice(0, 60)}…` : preview),
        button("ai-scope-clear", "×", () => {
          ui.picked = null;
          paintFoot();
        }),
      );
      scope.title = "The prompt is about the selected text. Remove it to use the whole memo.";
      scope.querySelector(".ai-scope-clear")?.setAttribute("aria-label", "Use the whole memo");
      form.append(scope);
    }
    const input = el("textarea", "ai-input");
    input.rows = 2;
    input.placeholder = ui.picked?.code
      ? "Ask about this code, or ask for a change…"
      : ui.picked
        ? "Ask about the selection, or ask for a change…"
        : "Ask about this memo, or ask for a change…";
    input.setAttribute("aria-label", "Prompt");
    input.value = ui.draftInstruction;
    const fit = () => {
      input.style.height = "auto";
      input.style.height = `${Math.min(input.scrollHeight, 120)}px`;
    };
    input.addEventListener("input", () => {
      ui.draftInstruction = input.value;
      fit();
    });
    input.addEventListener("keydown", (event) => {
      if (event.key === "Escape") {
        return;
      }
      event.stopPropagation();
      if (event.key === "Enter" && !event.shiftKey && !event.isComposing) {
        event.preventDefault();
        form.requestSubmit();
      }
    });
    const bar = el("div", "ai-composer-bar");
    const mode = el("select", "ai-mode");
    mode.setAttribute("aria-label", "What the prompt is for");
    mode.title = "Auto decides from your prompt. Ask never changes the memo. Edit proposes changes to it.";
    for (const value of ["auto", "ask", "edit"] as const) {
      const option = el("option", "", modeNames[value]);
      option.value = value;
      mode.append(option);
    }
    mode.value = ui.draftMode;
    mode.addEventListener("change", () => {
      ui.draftMode = mode.value as AiMode;
    });
    const model = button("ai-model", current.llmModel, () => {
      if (ui.menuEl) {
        closeMenu();
        return;
      }
      const menu = openMenu(model, "left");
      menu.append(el("p", "ai-menu-note", "Loading models…"));
      void invoke<ModelList>("llm_models").then(
        (found) => {
          if (ui.menuEl !== menu) {
            return;
          }
          menu.replaceChildren();
          if (found.models.length === 0) {
            menu.append(el("p", "ai-menu-note", "The server lists no models."));
          }
          for (const id of found.models) {
            const item = button("", id, () => {
              closeMenu();
              void invoke("save_ai_settings", { llmModel: id });
            });
            item.setAttribute("aria-pressed", String(id === current.llmModel));
            menu.append(item);
          }
        },
        (error: unknown) => {
          if (ui.menuEl === menu) {
            menu.replaceChildren(el("p", "ai-menu-note", String(error)));
          }
        },
      );
    });
    model.title = current.llmLocal
      ? `${current.llmModel} on this computer. Click to change the model.`
      : current.llmEncrypted
        ? `${current.llmModel} at ${current.llmHost}. The memo text is sent there. Click to change the model.`
        : `${current.llmModel} at ${current.llmHost}. The memo text is sent there unencrypted (http). Click to change the model.`;
    const where = el(
      "span",
      "ai-where",
      current.llmLocal ? "local" : current.llmEncrypted ? current.llmHost : `${current.llmHost} (http)`,
    );
    const submit = el("button", "ai-send", "↑");
    submit.type = "submit";
    submit.title = "Send (Enter)";
    submit.setAttribute("aria-label", "Send");
    // A spoken prompt: the words land in the box, and nothing of the sound is kept.
    const mic = button("ai-mic", "", () => {
      if (ui.voiceSession) {
        stopSpeech();
        return;
      }
      if (voiceStarting) {
        return;
      }
      voiceStarting = true;
      paintMic();
      void startSpeech(
        "prompt",
        { noteId: null, visibility: null },
        {
          onChunk(text) {
            ui.draftInstruction = joinDictation(ui.draftInstruction, text);
            if (ui.inputEl) {
              ui.inputEl.value = ui.draftInstruction;
              ui.inputEl.dispatchEvent(new Event("input"));
            }
          },
          onLevel(level) {
            ui.micEl?.style.setProperty("--rec-level", level.toFixed(2));
          },
          onDone(done) {
            ui.voiceSession = null;
            const sendMode = ui.voiceSendAfter;
            ui.voiceSendAfter = null;
            if (done.error) {
              ui.notice = done.error;
              ctx.api.paintLog(true);
            }
            paintMic();
            if (sendMode && ui.draftInstruction.trim() !== "") {
              ctx.api.send(ui.draftInstruction, sendMode, ui.picked);
            }
          },
        },
      )
        .then(
          (id) => {
            ui.voiceSession = id;
            // The bubble was closed while the microphone opened, so nothing shows the recording.
            if (!ctx.api.isOpen()) {
              stopSpeech();
            }
          },
          (error: unknown) => {
            ui.notice = String(error);
            ctx.api.paintLog(true);
          },
        )
        .finally(() => {
          voiceStarting = false;
          paintMic();
        });
    });
    mic.append(el("span", "rec-glyph"));
    mic.hidden = !speechAvailable("prompt");
    ui.micEl = mic;
    ui.inputEl = input;
    paintMic();
    bar.append(mode, model, where, mic, submit);
    form.append(input, bar);
    form.addEventListener("submit", (event) => {
      event.preventDefault();
      if (ui.voiceSession) {
        // The last words are still being turned into text. The prompt is sent when they arrive.
        ui.voiceSendAfter = ui.draftMode;
        stopSpeech();
        return;
      }
      ctx.api.send(input.value, ui.draftMode, ui.picked);
    });
    form.addEventListener("mousedown", (event) => {
      if (event.target === form || event.target === bar) {
        event.preventDefault();
        input.focus();
      }
    });
    ui.footEl.append(form);
    requestAnimationFrame(() => {
      fit();
      input.focus();
    });
  }

  function paintMic() {
    if (!ui.micEl) {
      return;
    }
    const on = ui.voiceSession !== null || voiceStarting;
    ui.micEl.classList.toggle("rec-on", on);
    const label = on ? "Stop recording the prompt" : "Speak the prompt";
    ui.micEl.title = label;
    ui.micEl.setAttribute("aria-label", label);
    ui.micEl.setAttribute("aria-pressed", String(on));
    if (!on) {
      ui.micEl.style.removeProperty("--rec-level");
    }
  }

  function closeMenu() {
    ui.menuEl?.remove();
    ui.menuEl = null;
  }

  /** A small list that opens upward from `from`, inside the bubble. */
  function openMenu(from: HTMLElement, side: "left" | "right"): HTMLElement {
    closeMenu();
    const menu = el("div", "ai-menu");
    ui.menuEl = menu;
    if (ui.bubble) {
      const box = ui.bubble.getBoundingClientRect();
      const at = from.getBoundingClientRect();
      menu.style.bottom = `${box.bottom - at.top + 4}px`;
      if (side === "left") {
        menu.style.left = `${Math.max(8, at.left - box.left)}px`;
      } else {
        menu.style.right = `${Math.max(8, box.right - at.right)}px`;
      }
      menu.style.maxHeight = `${Math.max(60, at.top - box.top - 12)}px`;
      ui.bubble.append(menu);
    }
    return menu;
  }

  /** Presets on one row. Those that do not fit move behind a "More…" button. */
  function presetRow(presets: AiPreset[]): HTMLElement {
    const row = el("div", "ai-presets");
    const chips = presets.map((preset) => {
      const chip = button("ai-chip", preset.name, () => ctx.api.send(preset.instruction, preset.mode, ui.picked));
      chip.title = `${modeNames[preset.mode]}: ${preset.instruction}`;
      return chip;
    });
    let hiddenFrom = presets.length;
    const more = button("ai-chip ai-more", "More…", () => {
      if (ui.menuEl) {
        closeMenu();
        return;
      }
      const menu = openMenu(more, "right");
      for (const preset of presets.slice(hiddenFrom)) {
        const item = button("", preset.name, () => {
          closeMenu();
          ctx.api.send(preset.instruction, preset.mode, ui.picked);
        });
        item.title = preset.instruction;
        menu.append(item);
      }
    });
    row.append(...chips, more);
    const layout = () => {
      for (const chip of chips) {
        chip.hidden = false;
      }
      more.hidden = false;
      const gap = 4;
      const room = row.clientWidth;
      const widths = chips.map((chip) => chip.offsetWidth);
      const total = widths.reduce((sum, width) => sum + width + gap, -gap);
      if (room <= 0 || total <= room) {
        more.hidden = true;
        hiddenFrom = presets.length;
        return;
      }
      let used = more.offsetWidth;
      hiddenFrom = 0;
      for (let i = 0; i < chips.length; i += 1) {
        if (used + gap + widths[i] > room) {
          break;
        }
        used += gap + widths[i];
        hiddenFrom = i + 1;
      }
      chips.forEach((chip, index) => {
        chip.hidden = index >= hiddenFrom;
      });
    };
    ui.presetWatch?.disconnect();
    ui.presetWatch = new ResizeObserver(layout);
    ui.presetWatch.observe(row);
    requestAnimationFrame(layout);
    return row;
  }

  return { paintFoot, closeMenu };
}
