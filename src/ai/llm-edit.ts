/** The AI prompt bubble of a memo: prompts, answers, proposed edits, and running work. */

import { speechAvailable, stopSpeech, watchSpeech } from "./speech";
import { type ChatEntry, createBubbleContext, DRAFT_KEY, type LlmTarget } from "./bubble/context";
import { button, el, seconds } from "./bubble/parts";
import {
  chatWatchers,
  ensureListening,
  loadContentLimit,
  settings,
  settingsFlight,
  settingsWatchers,
} from "./bubble/settings";
import { mountDiff } from "./bubble/diff";
import { mountFooter } from "./bubble/footer";
import { mountLog } from "./bubble/log";
import { mountPrompt } from "./bubble/prompt";
import { mountSelection } from "./bubble/selection";
import { invoke } from "@tauri-apps/api/core";

export type { AiMode, AiPreset, AiSettings } from "./bubble/settings";
export type { ChatEntry, LlmTarget } from "./bubble/context";

/**
 * Wires the AI button inside `anchor` and the bubble it opens.
 * The button stays hidden until model prompts are turned on in settings.
 */
export function mountLlmBubble(anchor: HTMLElement, target: LlmTarget): { close(): void } {
  const toggle = anchor.querySelector<HTMLButtonElement>(".ai-toggle");

  if (!toggle) {
    return { close() {} };
  }

  const toggleEl = toggle;

  // Listeners outside the memo end with it. Stack sections come and go while the window stays.
  const life = new AbortController();

  const until = { signal: life.signal };

  const ctx = createBubbleContext(anchor, target, until);
  const { ui } = ctx;
  let jobsEl: HTMLElement | null = null;
  let noteEl: HTMLElement | null = null;
  let jobs: ChatEntry[] = [];
  let logWatch: ResizeObserver | null = null;
  let autoOpened = "";

  const noteKey = () => target.noteId() || DRAFT_KEY;

  const isOpen = () => ui.bubble !== null;

  const paintButton = () => {
    const key = noteKey();
    const busy = jobs.some((job) => job.noteId === key);
    const unread =
      !isOpen() &&
      ui.entries.some((entry) => entry.status !== "running" && entry.status !== "cancelled" && !ui.seen.has(entry.id));
    toggleEl.classList.toggle("ai-busy", busy);
    toggleEl.classList.toggle("ai-unread", unread);
    toggleEl.setAttribute("aria-expanded", String(isOpen()));
    toggleEl.title = busy ? "AI prompt (working…)" : unread ? "AI prompt (new answer)" : "AI prompt";
  };

  const paintAvailability = () => {
    const hidden = !settings?.llmEnabled;
    if (anchor.hidden !== hidden) {
      anchor.hidden = hidden;
      target.onAvailability?.();
    }
    if (hidden) {
      close();
    } else if (isOpen()) {
      ctx.api.paintFoot();
    }
  };

  /** `log` is false when only another memo's prompts changed. */
  async function refresh(scroll = false, log = true) {
    const key = noteKey();
    try {
      const [chat, running] = await Promise.all([
        invoke<ChatEntry[]>("llm_chat", { noteId: key }),
        invoke<ChatEntry[]>("llm_jobs"),
      ]);
      if (key !== noteKey()) {
        return;
      }
      ui.entries = chat;
      jobs = running;
    } catch {
      return;
    }
    const changed = ui.shownNote !== key;
    if (changed) {
      // A new memo gets its id with the first prompt. That is still the same memo.
      if (ui.shownNote !== DRAFT_KEY) {
        ui.picked = null;
      }
      ui.shownNote = key;
      ui.notice = "";
      if (ui.pendingConsent) {
        ui.pendingConsent = null;
        ctx.api.paintFoot();
      }
    }
    const running = ui.entries.some((entry) => entry.status === "running");
    if (running && !isOpen() && autoOpened !== key && !anchor.hidden) {
      autoOpened = key;
      open();
      return;
    }
    paintButton();
    if (isOpen()) {
      if (log || changed) {
        ctx.api.paintLog(scroll);
      }
      paintJobs();
      paintHead();
    }
  }

  const paintHead = () => {
    if (noteEl) {
      noteEl.textContent = target.title() || "New memo";
    }
  };

  const paintJobs = () => {
    if (!jobsEl) {
      return;
    }
    const key = noteKey();
    const others = jobs.filter((job) => job.noteId !== key);
    jobsEl.hidden = others.length === 0;
    jobsEl.replaceChildren();
    if (others.length === 0) {
      return;
    }
    jobsEl.append(el("p", "ai-jobs-title", "Also running"));
    for (const job of others) {
      const row = el("div", "ai-job");
      row.append(el("span", "ai-spinner"));
      const label = el("span", "ai-job-text", `${job.title || "Memo"}: ${job.instruction}`);
      label.title = job.instruction;
      row.append(label, el("span", "ai-time", seconds(job.startedAt, Date.now())));
      row.append(button("", "Cancel", () => void invoke("llm_cancel", { requestId: job.id })));
      jobsEl.append(row);
    }
  };

  function open() {
    if (ui.bubble || anchor.hidden) {
      return;
    }
    float.hidden = true;
    ui.bubble = el("section", "ai-bubble");
    ui.bubble.setAttribute("role", "dialog");
    ui.bubble.setAttribute("aria-label", "AI prompt");
    const header = target.host.querySelector<HTMLElement>(":scope > header");
    ui.bubble.style.setProperty("--ai-top", `${(header?.offsetHeight ?? 36) + 2}px`);
    for (const type of ["mousedown", "pointerdown", "dblclick", "wheel"] as const) {
      ui.bubble.addEventListener(type, (event) => {
        event.stopPropagation();
      });
    }
    const head = el("div", "ai-head");
    noteEl = el("span", "ai-head-note");
    head.append(
      el("span", "ai-head-title", "AI prompt"),
      noteEl,
      button("ai-head-button", "Clear", () => {
        ui.notice = "";
        ui.decisions.clear();
        ui.asEdit.clear();
        void invoke("llm_clear_chat", { noteId: noteKey() });
      }),
      button("ai-head-button ai-close", "×", close),
    );
    head.querySelector(".ai-close")?.setAttribute("aria-label", "Close AI prompt");
    jobsEl = el("div", "ai-jobs");
    ui.logEl = el("div", "ai-log");
    const log = ui.logEl;
    log.addEventListener("scroll", () => {
      ui.stuckToEnd = log.scrollHeight - log.scrollTop - log.clientHeight < 24;
    });
    // When the log gets smaller (the prompt box grows), the end stays in view.
    logWatch?.disconnect();
    logWatch = new ResizeObserver(() => {
      if (ui.stuckToEnd) {
        log.scrollTop = log.scrollHeight;
      }
    });
    logWatch.observe(log);
    ui.stuckToEnd = true;
    ui.footEl = el("div", "ai-foot");
    ui.bubble.append(head, jobsEl, ui.logEl, ui.footEl);
    target.host.append(ui.bubble);
    paintHead();
    paintJobs();
    ctx.api.paintLog(true);
    ctx.api.paintFoot();
    paintButton();
    void loadContentLimit();
    void refresh(true);
  }

  function close() {
    if (!ui.bubble) {
      return;
    }
    ui.bubble.remove();
    ui.bubble = null;
    ui.logEl = null;
    jobsEl = null;
    ui.footEl = null;
    noteEl = null;
    ui.menuEl = null;
    ui.presetWatch?.disconnect();
    ui.presetWatch = null;
    logWatch?.disconnect();
    logWatch = null;
    ui.pendingConsent = null;
    ui.picked = null;
    ui.inputEl = null;
    ui.micEl = null;
    if (ui.voiceSession) {
      ui.voiceSendAfter = null;
      stopSpeech();
    }
    paintButton();
  }

  const { float, stopFloat } = mountSelection(ctx);
  ctx.api = {
    isOpen,
    open,
    refresh,
    ...mountDiff(ctx),
    ...mountLog(ctx),
    ...mountPrompt(ctx),
    ...mountFooter(ctx),
  };

  // Escape closes the bubble before anything else in the memo reacts to it.
  window.addEventListener(
    "keydown",
    (event) => {
      if (event.key !== "Escape" || !isOpen()) {
        return;
      }
      event.preventDefault();
      event.stopImmediatePropagation();
      if (ui.menuEl) {
        ctx.api.closeMenu();
      } else {
        close();
      }
    },
    { capture: true, signal: life.signal },
  );

  // A click on the memo outside the bubble closes it.
  document.addEventListener(
    "mousedown",
    (event) => {
      const hit = event.target;
      if (!(hit instanceof Node)) {
        return;
      }
      if (ui.menuEl && !ui.menuEl.contains(hit) && !(hit instanceof Element && hit.closest(".ai-model, .ai-more"))) {
        ctx.api.closeMenu();
      }
      if (isOpen() && !ui.bubble?.contains(hit) && !anchor.contains(hit) && !float.contains(hit)) {
        close();
      }
    },
    { capture: true, signal: life.signal },
  );

  toggleEl.addEventListener("mousedown", (event) => {
    event.preventDefault();
  });

  toggleEl.addEventListener("click", () => {
    if (isOpen()) {
      close();
    } else {
      open();
    }
  });

  // The microphone button follows the recording settings while the bubble is open.
  const unwatchSpeech = watchSpeech(() => {
    if (ui.micEl) {
      ui.micEl.hidden = !speechAvailable("prompt");
    }
  });

  const onChat = (noteId: string) => {
    void refresh(false, noteId === noteKey());
  };

  settingsWatchers.add(paintAvailability);

  chatWatchers.add(onChat);

  // A stack section is mounted after the settings were read, so it paints from what is known.
  if (settings) {
    paintAvailability();
  }

  ensureListening();

  void settingsFlight?.then(() => refresh());

  // Follows the composer when it shows another memo, and keeps the running times moving.
  const timer = window.setInterval(() => {
    if (!target.host.isConnected) {
      destroy();
      return;
    }
    if (anchor.hidden) {
      return;
    }
    if (ui.shownNote !== noteKey()) {
      ui.entries = [];
      void refresh(true);
      return;
    }
    if (!isOpen()) {
      return;
    }
    paintHead();
    for (const time of ui.bubble?.querySelectorAll<HTMLElement>(".ai-working .ai-time") ?? []) {
      time.textContent = `Working… ${seconds(Number(time.dataset.started), Date.now())}`;
    }
    if (jobs.some((job) => job.noteId !== noteKey())) {
      paintJobs();
    }
  }, 1000);

  function destroy() {
    window.clearInterval(timer);
    life.abort();
    settingsWatchers.delete(paintAvailability);
    chatWatchers.delete(onChat);
    unwatchSpeech();
    stopFloat();
    close();
  }

  window.addEventListener("pagehide", destroy, until);

  return { close };
}
