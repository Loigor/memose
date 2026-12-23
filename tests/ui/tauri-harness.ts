import type { Page } from "@playwright/test";

export type NoteSeed = {
  id?: string;
  content?: string;
  createdAt?: number;
  updatedAt?: number;
  syncState?: string;
  remoteName?: string | null;
  lastError?: string | null;
  pinned?: boolean;
  winW?: number | null;
  winH?: number | null;
  opacity?: number;
  hueLight?: number | null;
  hueDark?: number | null;
  swatches?: number[];
  visibility?: string | null;
  space?: string | null;
  collapsed?: boolean;
  stackHost?: string | null;
  theme?: string | null;
  coder?: boolean | null;
  lineWrap?: boolean;
  folds?: number[][];
  marks?: number[][];
  codeLang?: string | null;
  fontStep?: number;
  serverContent?: string | null;
};

export type HarnessSettings = {
  baseUrl?: string;
  hasToken?: boolean;
  launchAtLogin?: boolean;
  visibility?: string;
  space?: string;
  snapMemos?: boolean;
  confirmDelete?: boolean;
  showInSwitcher?: boolean;
  pinnedAlwaysOnTop?: boolean;
  coderEditor?: boolean;
  markdownHighlight?: boolean;
  markdownScheme?: string;
  indentWidth?: number;
  memoFontSize?: number;
  codeFontSize?: number;
  pinTabBarEnabled?: boolean;
  pinTabScreen?: string;
  pinTabEdge?: string;
};

export type PinTabSeed = {
  id: string;
  name?: string;
  hue?: number;
  swatches?: number[];
  notes?: { id: string }[];
};

export type PinTabsSeed = {
  version?: number;
  activeId: string;
  tabs: PinTabSeed[];
};

export type HarnessSeed = {
  windowLabel?: string;
  /** How long Undo of a delete is offered. */
  undoMs?: number;
  /** One of `notes` that was deleted from above `child` just before this window opened. */
  deletedAbove?: { id: string; child: string };
  notes?: NoteSeed[];
  noteCount?: number;
  notePrefix?: string;
  listRecentLimit?: number;
  draft?: NoteSeed | null;
  settings?: HarnessSettings;
  /** Why no memo can be made offline-only. */
  audienceError?: string;
  /** The system keychain does not work, so saved tokens and keys stay in the database. */
  noKeychain?: boolean;
  shortcuts?: Record<string, string>;
  spaces?: { name: string; title: string }[];
  theme?: string;
  previewName?: string | null;
  pinTabs?: PinTabsSeed;
  hueSwatches?: number[];
  ai?: AiSeed;
  speech?: SpeechSeed;
};

export type SpeechSeed = {
  /** How long the microphone takes to open, in ms. */
  startDelay?: number;
  enabled?: boolean;
  source?: "local" | "server" | "off";
  installed?: boolean;
  supported?: boolean;
  keepAudio?: boolean;
  polishLevel?: number;
  polishReady?: boolean;
  /** What the mocked chat model makes of dictated text. Missing leaves it as heard. */
  polishReply?: string;
  /** Replies by the exact text sent, for tests with several passes. */
  /** Reply per dictated text; a "dictated|later" key answers a pass that saw the words said after it. */
  polishReplies?: Record<string, string>;
  /** How long the mocked chat model takes per pass, in ms. */
  polishDelayMs?: number;
  /** Makes every improvement pass fail with this text, as the backend does when it refuses a memo. */
  polishError?: string;
  /** Markdown line a kept recording ends with. */
  audio?: string;
  microphone?: "unknown" | "granted" | "denied" | "notNeeded";
  localModel?: "parakeet" | "canary";
  /** Recordings made in the app, by media name: what was heard and the text in the memo. */
  recordings?: Record<string, { heard?: string; text?: string }>;
  /** What re-analyzing any recording gives. */
  transcribe?: string;
};

export type AiSeed = {
  llmEnabled?: boolean;
  llmBaseUrl?: string;
  llmModel?: string;
  hasLlmKey?: boolean;
  /** Text the mocked model returns for every prompt. */
  llmReply?: string;
  /** What the mocked model decides for an "auto" prompt. */
  llmKind?: "edit" | "answer";
  /** Keeps every prompt running until it is cancelled. */
  llmHold?: boolean;
  /** Every prompt is refused with this before it reaches the chat. */
  llmRefuse?: string;
  /** Every prompt ends with this error in the chat. */
  llmFail?: string;
  models?: string[];
  memoContentLimit?: number;
};

export type Invocation = { cmd: string; args: unknown };

export type MemoseHarnessApi = {
  emit: (event: string, payload?: unknown) => number;
  hasListeners: (event: string) => boolean;
  seedNotes: (notes: NoteSeed[]) => void;
  getNotes: () => NoteSeed[];
  getInvocations: () => Invocation[];
  getSettings: () => Record<string, unknown>;
  setListRecentLimit: (limit: number) => void;
  resetInvocations: () => void;
};

declare global {
  interface Window {
    __memoseHarness?: MemoseHarnessApi;
  }
}

type BrowserSeed = HarnessSeed;

function installBrowserHarness(seed: BrowserSeed) {
  const apple = /Mac|iPhone|iPad/.test(navigator.platform);
  const command = apple ? "Super" : "Control";
  const nowMs = () => Date.now();
  const uuid = () => crypto.randomUUID();

  function makeNote(partial) {
    const now = nowMs();
    return {
      id: partial.id || uuid(),
      content: partial.content ?? "",
      createdAt: partial.createdAt ?? now,
      updatedAt: partial.updatedAt ?? now,
      syncState: partial.syncState ?? "local",
      remoteName: partial.remoteName ?? null,
      lastError: partial.lastError ?? null,
      pinned: Boolean(partial.pinned),
      winW: partial.winW ?? null,
      winH: partial.winH ?? null,
      opacity: partial.opacity ?? 100,
      hueLight: partial.hueLight ?? null,
      hueDark: partial.hueDark ?? null,
      swatches: Array.isArray(partial.swatches) ? partial.swatches.slice() : [],
      visibility: partial.visibility === undefined ? "PRIVATE" : partial.visibility,
      space: partial.space ?? "",
      collapsed: Boolean(partial.collapsed),
      stackHost: partial.stackHost ?? null,
      theme: partial.theme ?? null,
      coder: partial.coder ?? null,
      lineWrap: partial.lineWrap === true,
      folds: Array.isArray(partial.folds) ? partial.folds : [],
      marks: Array.isArray(partial.marks) ? partial.marks : [],
      codeLang: partial.codeLang ?? null,
      fontStep: partial.fontStep ?? 0,
      serverContent: partial.serverContent ?? null,
    };
  }

  const notes = [];
  if (Array.isArray(seed.notes)) {
    for (const item of seed.notes) {
      notes.push(makeNote(item));
    }
  }
  if (seed.noteCount) {
    const now = nowMs();
    const prefix = seed.notePrefix || "Memo";
    for (let i = 0; i < seed.noteCount; i += 1) {
      notes.push(
        makeNote({
          content: `${prefix} ${String(i).padStart(5, "0")} unique-${i}`,
          createdAt: now - i,
          updatedAt: now - i,
        }),
      );
    }
  }
  if (seed.draft) {
    notes.push(makeNote({ ...seed.draft, syncState: "draft" }));
  }

  const ai = {
    llmEnabled: Boolean(seed.ai?.llmEnabled),
    llmBaseUrl: seed.ai?.llmBaseUrl ?? "",
    llmModel: seed.ai?.llmModel ?? "",
    hasLlmKey: Boolean(seed.ai?.hasLlmKey),
    privateOkHost: "",
    presets: [
      { name: "Summarize", instruction: "Summarize the text.", mode: "ask" },
      { name: "Clean up wording", instruction: "Fix spelling.", mode: "edit" },
    ] as { name: string; instruction: string; mode: string }[],
  };
  type ChatSeedEntry = {
    id: string;
    noteId: string;
    title: string;
    instruction: string;
    mode: string;
    status: string;
    text: string;
    source: string;
    lineStart: number | null;
    lineEnd: number | null;
    selection: boolean;
    startedAt: number;
    finishedAt: number | null;
  };
  const speech = {
    enabled: Boolean(seed.speech?.enabled),
    source: seed.speech?.source ?? "local",
    baseUrl: "",
    hasKey: false,
    model: "",
    language: "",
    device: "",
    keepAudio: Boolean(seed.speech?.keepAudio),
    polishLevel: seed.speech?.polishLevel ?? 2,
    installed: Boolean(seed.speech?.installed),
    localModel: seed.speech?.localModel ?? "parakeet",
    /** Downloaded models. `installed` stands for the one in use. */
    downloaded: new Set<string>(seed.speech?.installed ? [seed.speech?.localModel ?? "parakeet"] : []),
    microphone: seed.speech?.microphone ?? "granted",
    recordings: new Map(
      Object.entries(seed.speech?.recordings ?? {}).map(([name, info]) => [
        name,
        { heard: info.heard ?? "", text: info.text ?? info.heard ?? "" },
      ]),
    ),
    session: null as { sessionId: string; noteId: string | null; purpose: string } | null,
    count: 0,
  };
  const chats = new Map<string, ChatSeedEntry[]>();
  const held = new Map<string, () => void>();

  const settings = {
    memoContentLimit: seed.ai?.memoContentLimit ?? 8192,
    uploadLimit: 0,
    baseUrl: seed.settings?.baseUrl ?? "",
    hasToken: Boolean(seed.settings?.hasToken),
    launchAtLogin: Boolean(seed.settings?.launchAtLogin),
    visibility: seed.settings?.visibility ?? "PRIVATE",
    space: seed.settings?.space ?? "",
    snapMemos: Boolean(seed.settings?.snapMemos),
    confirmDelete: seed.settings?.confirmDelete !== false,
    showInSwitcher: Boolean(seed.settings?.showInSwitcher),
    pinnedAlwaysOnTop: seed.settings?.pinnedAlwaysOnTop !== false,
    coderEditor: Boolean(seed.settings?.coderEditor),
    markdownHighlight: seed.settings?.markdownHighlight !== false,
    markdownScheme:
      seed.settings?.markdownScheme === "cool" || seed.settings?.markdownScheme === "mono"
        ? seed.settings.markdownScheme
        : "paper",
    indentWidth:
      seed.settings?.indentWidth != null && seed.settings.indentWidth >= 1 && seed.settings.indentWidth <= 8
        ? Math.round(seed.settings.indentWidth)
        : 2,
    memoFontSize: seed.settings?.memoFontSize ?? 16,
    codeFontSize: seed.settings?.codeFontSize ?? 13,
    pinTabBarEnabled: seed.settings?.pinTabBarEnabled !== false,
    pinTabScreen:
      seed.settings?.pinTabScreen === "all" || seed.settings?.pinTabScreen?.startsWith("display:")
        ? seed.settings.pinTabScreen
        : "cursor",
    pinTabEdge:
      seed.settings?.pinTabEdge === "bottom" ||
      seed.settings?.pinTabEdge === "left" ||
      seed.settings?.pinTabEdge === "right" ||
      seed.settings?.pinTabEdge === "float"
        ? seed.settings.pinTabEdge
        : "top",
  };
  const shortcuts = {
    newMemo: `${command}+Alt+N`,
    togglePinned: `${command}+Alt+P`,
    preview: `${command}+Enter`,
    hide: "Escape",
    randomHue: "Alt+Enter",
    gesture: "Alt",
    ...(seed.shortcuts || {}),
  };
  function clonePinTabs(value) {
    return JSON.parse(JSON.stringify(value));
  }

  function makePinTab(partial) {
    return {
      id: partial.id || uuid(),
      name: partial.name ?? "",
      hue: partial.hue ?? 48,
      swatches: Array.isArray(partial.swatches) ? partial.swatches.slice() : [],
      notes: Array.isArray(partial.notes) ? partial.notes.map((note) => ({ id: note.id })) : [],
    };
  }

  const state = {
    notes,
    settings,
    shortcuts,
    spaces: Array.isArray(seed.spaces) ? seed.spaces.slice() : [],
    theme: seed.theme === "dark" ? "dark" : "light",
    previewName: seed.previewName ?? null,
    listRecentLimit: seed.listRecentLimit ?? 200,
    invocations: [],
    token: seed.settings?.hasToken ? "saved-token" : "",
    pinTabs: seed.pinTabs
      ? {
          version: seed.pinTabs.version ?? 1,
          activeId: seed.pinTabs.activeId,
          tabs: seed.pinTabs.tabs.map((tab) => makePinTab(tab)),
        }
      : {
          version: 1,
          activeId: "tab-1",
          tabs: [makePinTab({ id: "tab-1", name: "Desk", hue: 48 })],
        },
    hueSwatches: Array.isArray(seed.hueSwatches) ? seed.hueSwatches.slice() : [],
    undoMs: seed.undoMs ?? 8000,
    deleted: [],
  };
  if (seed.deletedAbove) {
    const above = seed.deletedAbove;
    state.deleted.push({
      note: noteById(above.id),
      parent: null,
      child: above.child,
      until: Date.now() + state.undoMs,
    });
    state.notes = state.notes.filter((note) => note.id !== above.id);
  }

  const callbacks = new Map();
  const listeners = new Map();

  function registerCallback(callback, once) {
    const identifier = window.crypto.getRandomValues(new Uint32Array(1))[0];
    callbacks.set(identifier, (data) => {
      if (once) {
        callbacks.delete(identifier);
      }
      if (callback) {
        callback(data);
      }
    });
    return identifier;
  }

  function runCallback(id, data) {
    const callback = callbacks.get(id);
    if (callback) {
      callback(data);
    }
  }

  function emit(event, payload) {
    const ids = listeners.get(event) || [];
    for (const handler of ids) {
      runCallback(handler, { event, id: handler, payload });
    }
    return ids.length;
  }

  function cloneNote(note) {
    return { ...note, swatches: note.swatches.slice() };
  }

  function listRecent(limit) {
    const requested = Number(limit) || 200;
    const cap = state.listRecentLimit > 200 ? state.listRecentLimit : Math.max(1, Math.min(200, requested));
    return state.notes
      .filter((note) => note.syncState !== "draft")
      .sort((a, b) => b.updatedAt - a.updatedAt)
      .slice(0, cap)
      .map(cloneNote);
  }

  function noteById(id) {
    return state.notes.find((note) => note.id === id);
  }

  function guestOf(hostId) {
    return state.notes.find((note) => note.stackHost === hostId);
  }

  function chainAfter(hostId) {
    const chain = [];
    let current = hostId;
    for (let i = 0; i < 8; i += 1) {
      const guest = guestOf(current);
      if (!guest) {
        break;
      }
      if (guest.id === hostId || chain.some((note) => note.id === guest.id)) {
        break;
      }
      current = guest.id;
      chain.push(cloneNote(guest));
    }
    return chain;
  }

  function commitState() {
    return state.settings.baseUrl ? "pending" : "local";
  }

  function handleEventPlugin(cmd, args) {
    if (cmd === "plugin:event|listen") {
      const event = args.event;
      if (!listeners.has(event)) {
        listeners.set(event, []);
      }
      listeners.get(event).push(args.handler);
      return args.handler;
    }
    if (cmd === "plugin:event|unlisten") {
      const ids = listeners.get(args.event);
      if (ids) {
        const index = ids.indexOf(args.eventId ?? args.id);
        if (index !== -1) {
          ids.splice(index, 1);
        }
      }
      return null;
    }
    if (cmd === "plugin:event|emit") {
      emit(args.event, args.payload);
      return null;
    }
    return null;
  }

  function handleWindowPlugin(cmd) {
    const factor = window.devicePixelRatio || 1;
    if (cmd === "plugin:window|scale_factor") {
      return factor;
    }
    if (cmd === "plugin:window|inner_size" || cmd === "plugin:window|outer_size") {
      return { width: Math.round(window.innerWidth * factor), height: Math.round(window.innerHeight * factor) };
    }
    if (cmd === "plugin:window|inner_position" || cmd === "plugin:window|outer_position") {
      return { x: 40, y: 40 };
    }
    if (cmd.startsWith("plugin:window|is_")) {
      return cmd === "plugin:window|is_visible" || cmd === "plugin:window|is_always_on_top";
    }
    if (cmd === "plugin:window|title") {
      return "Memose";
    }
    if (cmd === "plugin:window|theme") {
      return state.theme;
    }
    return null;
  }

  async function handleCommand(cmd, args) {
    const a = args || {};
    switch (cmd) {
      case "upsert_draft": {
        const trimmed = String(a.content ?? "").trim();
        const existing = state.notes.find((note) => note.syncState === "draft");
        if (!trimmed) {
          state.notes = state.notes.filter((note) => note.syncState !== "draft");
          return null;
        }
        if (existing) {
          existing.content = trimmed;
          existing.updatedAt = nowMs();
          return cloneNote(existing);
        }
        const created = makeNote({ content: trimmed, syncState: "draft" });
        state.notes.push(created);
        return cloneNote(created);
      }
      case "load_draft": {
        const draft = state.notes.find((note) => note.syncState === "draft");
        return draft ? cloneNote(draft) : null;
      }
      case "finalize_composer":
      case "commit_note": {
        const trimmed = String(a.content ?? "").trim();
        const draft = state.notes.find((note) => note.syncState === "draft");
        if (!trimmed) {
          state.notes = state.notes.filter((note) => note.syncState !== "draft");
          emit("notes-changed");
          return null;
        }
        if (draft) {
          draft.content = trimmed;
          draft.syncState = commitState();
          draft.updatedAt = nowMs();
        } else {
          state.notes.push(makeNote({ content: trimmed, syncState: commitState() }));
        }
        emit("notes-changed");
        return null;
      }
      case "save_edit": {
        const note = noteById(a.id);
        const trimmed = String(a.content ?? "").trim();
        if (!note || !trimmed) {
          return null;
        }
        note.content = trimmed;
        note.updatedAt = nowMs();
        if (note.syncState === "synced") {
          note.syncState = "pending";
        }
        emit("notes-changed");
        return null;
      }
      case "list_recent":
        return listRecent(a.limit);
      case "get_settings": {
        const alwaysOnTop = state.settings.pinnedAlwaysOnTop !== false;
        return {
          ...state.settings,
          hasToken: Boolean(state.token),
          tokenInPlaintext: Boolean(seed.noKeychain && state.token),
          pinnedAlwaysOnTop: alwaysOnTop,
          showInSwitcher: Boolean(state.settings.showInSwitcher) || !alwaysOnTop,
        };
      }
      case "get_ai_settings": {
        const base = ai.llmBaseUrl;
        const host = base.replace(/^[a-z]+:\/\//, "").split(/[/:]/)[0] ?? "";
        const local = host === "localhost" || /^127\.\d+\.\d+\.\d+$/.test(host);
        const origin = /^https?:\/\/[^/]+/.exec(base)?.[0] ?? "";
        return {
          llmEnabled: ai.llmEnabled,
          llmBaseUrl: base,
          hasLlmKey: ai.hasLlmKey,
          llmKeyInPlaintext: Boolean(seed.noKeychain && ai.hasLlmKey),
          llmModel: ai.llmModel,
          llmHost: host,
          llmLocal: local,
          llmOrigin: origin,
          llmEncrypted: local || base.startsWith("https://"),
          privateOkHost: ai.privateOkHost,
          presets: ai.presets,
          defaultPresets: [{ name: "Summarize", instruction: "Summarize the text.", mode: "ask" }],
        };
      }
      case "save_ai_settings": {
        if (typeof a.llmEnabled === "boolean") {
          ai.llmEnabled = a.llmEnabled;
        }
        if (typeof a.llmBaseUrl === "string") {
          ai.llmBaseUrl = a.llmBaseUrl;
        }
        if (typeof a.llmKey === "string") {
          ai.hasLlmKey = a.llmKey !== "";
        }
        if (typeof a.llmModel === "string") {
          ai.llmModel = a.llmModel;
        }
        if (Array.isArray(a.presets)) {
          ai.presets = a.presets;
        }
        if (typeof a.privateOkHost === "string") {
          ai.privateOkHost = a.privateOkHost;
        }
        emit("ai-settings-changed");
        return null;
      }
      case "llm_models":
        return { models: seed.ai?.models ?? [], ollama: true };
      case "llm_ask": {
        if (seed.ai?.llmRefuse) {
          throw seed.ai.llmRefuse;
        }
        const noteId = String(a.noteId ?? "");
        const mode = String(a.mode ?? "auto");
        const kind = mode === "auto" ? (seed.ai?.llmKind ?? "edit") : mode === "ask" ? "answer" : "edit";
        const entry = {
          id: String(a.requestId ?? ""),
          noteId,
          title: String(a.title ?? ""),
          instruction: String(a.instruction ?? ""),
          mode,
          status: "running",
          text: "",
          source: String(a.text ?? ""),
          lineStart: typeof a.lineStart === "number" ? a.lineStart : null,
          lineEnd: typeof a.lineEnd === "number" ? a.lineEnd : null,
          selection: typeof a.context === "string",
          startedAt: Date.now(),
          finishedAt: null as number | null,
        };
        const log = chats.get(noteId) ?? [];
        chats.set(noteId, log);
        log.push(entry);
        emit("llm-changed", noteId);
        if (seed.ai?.llmHold) {
          await new Promise<void>((resolve) => {
            held.set(entry.id, resolve);
          });
        }
        if (entry.status === "running") {
          entry.status = seed.ai?.llmFail ? "error" : kind;
          entry.text = seed.ai?.llmFail ?? seed.ai?.llmReply ?? entry.source;
        }
        entry.finishedAt = Date.now();
        emit("llm-changed", noteId);
        return entry;
      }
      case "llm_cancel": {
        const id = String(a.requestId ?? "");
        for (const log of chats.values()) {
          for (const entry of log) {
            if (entry.id === id && entry.status === "running") {
              entry.status = "cancelled";
            }
          }
        }
        held.get(id)?.();
        held.delete(id);
        return null;
      }
      case "llm_chat":
        return chats.get(String(a.noteId ?? "")) ?? [];
      case "llm_jobs":
        return [...chats.values()].flat().filter((entry) => entry.status === "running");
      case "llm_mark": {
        const entry = (chats.get(String(a.noteId ?? "")) ?? []).find((item) => item.id === a.requestId);
        if (entry && entry.status === "edit") {
          entry.status = String(a.status);
          (entry as { accepted?: number[] }).accepted = Array.isArray(a.accepted) ? a.accepted : [];
        }
        emit("llm-changed", String(a.noteId ?? ""));
        return null;
      }
      case "llm_clear_chat": {
        const noteId = String(a.noteId ?? "");
        chats.set(
          noteId,
          (chats.get(noteId) ?? []).filter((entry) => entry.status === "running"),
        );
        emit("llm-changed", noteId);
        return null;
      }
      case "get_speech_settings": {
        const llmHost = ai.llmBaseUrl.replace(/^[a-z]+:\/\//, "").split(/[/:]/)[0] ?? "";
        const host = speech.baseUrl.replace(/^[a-z]+:\/\//, "").split(/[/:]/)[0] ?? "";
        return {
          enabled: speech.enabled,
          source: speech.source,
          baseUrl: speech.baseUrl,
          serverUrl: speech.baseUrl,
          serverHost: host,
          serverLocal: host === "localhost" || host.startsWith("127."),
          hasKey: speech.hasKey,
          keyInPlaintext: Boolean(seed.noKeychain && speech.hasKey),
          model: speech.model,
          language: speech.language,
          device: speech.device,
          keepAudio: speech.keepAudio,
          polishLevel: speech.polishLevel,
          polishReady: Boolean(seed.speech?.polishReady),
          polishHost: llmHost,
          polishLocal: llmHost === "localhost" || /^127\.\d+\.\d+\.\d+$/.test(llmHost),
          engine: (() => {
            const catalog = [
              {
                id: "parakeet",
                name: "Parakeet v3",
                summary: "Fast. Finds the language by itself.",
                bytes: 510_000_000,
                diskBytes: 670_000_000,
                memoryMb: 1270,
                speed: 23,
                loadSecs: 1.2,
                needsLanguage: false,
              },
              {
                id: "canary",
                name: "Canary 1B v2",
                summary: "More accurate, about half as fast.",
                bytes: 1_030_000_000,
                diskBytes: 1_030_000_000,
                memoryMb: 1770,
                speed: 12,
                loadSecs: 5.6,
                needsLanguage: true,
              },
            ];
            const models = catalog.map(({ bytes, ...item }) => ({
              ...item,
              installed: speech.downloaded.has(item.id),
              downloadBytes: speech.downloaded.has(item.id) ? 0 : bytes,
            }));
            const chosen = models.find((item) => item.id === speech.localModel) ?? models[0];
            return {
              supported: seed.speech?.supported !== false,
              installed: chosen.installed,
              model: chosen.id,
              downloadBytes: chosen.downloadBytes,
              diskBytes: models.filter((item) => item.installed).reduce((sum, item) => sum + item.diskBytes, 0),
              models,
            };
          })(),
          microphone: { access: speech.microphone, borrowed: false },
          recording: speech.session ? { recording: true, ...speech.session } : null,
        };
      }
      case "save_speech_settings": {
        if (typeof a.polishLevel === "number") {
          speech.polishLevel = a.polishLevel;
        }
        for (const name of ["enabled", "keepAudio"] as const) {
          if (typeof a[name] === "boolean") {
            speech[name] = a[name];
          }
        }
        if (typeof a.localModel === "string") {
          speech.localModel = a.localModel;
        }
        for (const name of ["source", "baseUrl", "model", "language", "device"] as const) {
          if (typeof a[name] === "string") {
            speech[name] = a[name];
          }
        }
        if (typeof a.key === "string") {
          speech.hasKey = a.key !== "";
        }
        emit("speech-settings-changed");
        return null;
      }
      case "speech_devices":
        return ["Desk Microphone", "Headset"];
      case "speech_download": {
        const model = String(a.model ?? speech.localModel);
        emit("speech-download", { received: 255_000_000, total: 510_000_000, stage: "model", error: null });
        speech.downloaded.add(model);
        emit("speech-settings-changed");
        return null;
      }
      case "speech_remove_model": {
        speech.downloaded.delete(String(a.model ?? speech.localModel));
        emit("speech-settings-changed");
        return null;
      }
      case "speech_start": {
        if (speech.session) {
          throw new Error("a recording is already running");
        }
        if (seed.speech?.startDelay) {
          const delay = seed.speech.startDelay;
          await new Promise((resolve) => setTimeout(resolve, delay));
        }
        speech.count += 1;
        speech.session = {
          sessionId: `speech-${speech.count}`,
          noteId: typeof a.noteId === "string" ? a.noteId : null,
          purpose: String(a.purpose ?? "memo"),
        };
        emit("speech-state", { recording: true, ...speech.session });
        return speech.session.sessionId;
      }
      case "speech_stop": {
        const ending = speech.session;
        if (ending) {
          speech.session = null;
          emit("speech-state", { recording: false, ...ending });
          const audio =
            ending.purpose === "memo" && speech.keepAudio
              ? ((seed.speech?.audio ?? null)?.replaceAll("{n}", ending.sessionId.replace("speech-", "")) ?? null)
              : null;
          const name = audio ? /\(memose-media\/([^)#]+)/.exec(audio)?.[1] : undefined;
          if (name) {
            speech.recordings.set(name, { heard: "heard words", text: "heard words" });
          }
          emit("speech-done", { ...ending, audio, error: null });
        }
        return null;
      }
      case "speech_request_microphone": {
        if (speech.microphone === "unknown") {
          speech.microphone = "granted";
        }
        emit("speech-settings-changed");
        return { access: speech.microphone, borrowed: false };
      }
      case "speech_open_privacy":
        return null;
      case "recordings_info": {
        const names = Array.isArray(a.names) ? (a.names as string[]) : [];
        return names.flatMap((name) => {
          const info = speech.recordings.get(name);
          return info ? [{ name, ...info }] : [];
        });
      }
      case "recording_set_text": {
        const name = String(a.name ?? "");
        const info = speech.recordings.get(name) ?? { heard: "", text: "" };
        speech.recordings.set(name, { ...info, text: String(a.text ?? "") });
        return null;
      }
      case "recording_transcribe":
        return seed.speech?.transcribe ?? "";
      case "speech_polish": {
        if (seed.speech?.polishError) {
          throw new Error(seed.speech.polishError);
        }
        if (seed.speech?.polishDelayMs) {
          await new Promise((resolve) => setTimeout(resolve, seed.speech?.polishDelayMs));
        }
        if (Number(a.level) <= 1) {
          return String(a.dictated ?? "");
        }
        const replies = seed.speech?.polishReplies;
        if (replies) {
          // "dictated|later" answers a pass that also saw what was said after the text.
          const later = String(a.later ?? "");
          const withLater = later ? replies[`${String(a.dictated ?? "")}|${later}`] : undefined;
          return withLater ?? replies[String(a.dictated ?? "")] ?? String(a.dictated ?? "");
        }
        return seed.speech?.polishReply ?? String(a.dictated ?? "");
      }
      case "save_settings": {
        if (typeof a.baseUrl === "string") {
          state.settings.baseUrl = a.baseUrl;
        }
        if (a.token === "") {
          state.token = "";
        } else if (typeof a.token === "string") {
          state.token = a.token;
        }
        if (typeof a.visibility === "string") {
          state.settings.visibility = a.visibility;
          state.settings.space = typeof a.space === "string" ? a.space : "";
        }
        state.settings.hasToken = Boolean(state.token);
        emit("settings-changed");
        return null;
      }
      case "list_memo_spaces":
        return state.settings.baseUrl && state.token ? state.spaces.slice() : [];
      case "set_note_audience": {
        const note = noteById(a.id);
        if (note && seed.audienceError && a.visibility === "OFFLINE_PRIVATE") {
          note.lastError = seed.audienceError;
          emit("notes-changed");
          throw seed.audienceError;
        }
        if (note) {
          note.visibility = a.visibility;
          note.space = a.visibility === "OFFLINE_PRIVATE" ? "" : a.space;
          if (a.visibility === "OFFLINE_PRIVATE") {
            note.syncState = note.syncState === "draft" ? "draft" : "local";
            note.remoteName = null;
            note.lastError = null;
          }
          emit("notes-changed");
        }
        return null;
      }
      case "delete_note": {
        const note = noteById(a.id);
        if (!note) {
          return null;
        }
        const guest = guestOf(note.id);
        const until = Date.now() + state.undoMs;
        state.deleted.push({ note, parent: note.stackHost, child: guest?.id ?? null, until });
        if (guest) {
          guest.stackHost = note.stackHost;
        }
        state.notes = state.notes.filter((item) => item !== note);
        emit("notes-changed");
        emit("stack-changed");
        const label = seed.windowLabel || "main";
        return { id: note.id, until, windowStays: !guest && label === `pin-${note.id}` };
      }
      case "restore_note": {
        const at = state.deleted.findIndex((item) => item.note.id === a.id);
        if (at < 0) {
          throw "it is too late to undo this delete";
        }
        const [{ note, parent, child }] = state.deleted.splice(at, 1);
        const below = parent ? guestOf(parent) : noteById(child);
        if (below) {
          below.stackHost = note.id;
        }
        note.stackHost = parent;
        if (note.syncState === "draft") {
          note.syncState = commitState();
        }
        state.notes.push(note);
        emit("notes-changed");
        emit("stack-changed");
        return cloneNote(note);
      }
      case "deleted_above": {
        const found = state.deleted.find((item) => item.child === a.id && !item.parent);
        return found ? { id: found.note.id, until: found.until, windowStays: false } : null;
      }
      case "get_shortcuts":
        return { ...state.shortcuts };
      case "save_shortcut": {
        state.shortcuts[a.id] = a.binding;
        emit("shortcuts-changed", { ...state.shortcuts });
        return { ...state.shortcuts };
      }
      case "mouse_chord":
        emit("mouse-chord", a);
        return null;
      case "clear_memos":
        state.settings.baseUrl = "";
        state.token = "";
        state.settings.hasToken = false;
        emit("settings-changed");
        return null;
      case "test_memos": {
        if (!state.settings.baseUrl) {
          throw new Error("server URL is not set");
        }
        if (!state.token) {
          throw new Error("access token is not set");
        }
        return "latest";
      }
      case "get_theme":
        return state.theme;
      case "list_hue_swatches":
        return state.hueSwatches.slice();
      case "save_hue_swatches": {
        const next = Array.isArray(a.swatches)
          ? a.swatches
              .map((hue: unknown) => Number(hue))
              .filter((hue: number) => hue >= 0 && hue <= 359)
              .slice(0, 6)
          : [];
        state.hueSwatches = next;
        emit("hue-swatches-changed", next.slice());
        return next.slice();
      }
      case "save_look": {
        const note = noteById(a.id);
        if (note) {
          note.opacity = a.opacity ?? note.opacity;
          note.hueLight = a.hueLight ?? null;
          note.hueDark = a.hueDark ?? null;
          note.swatches = Array.isArray(a.swatches) ? a.swatches.slice() : [];
          note.theme = a.theme ?? null;
          note.coder = a.coder === true ? true : a.coder === false ? false : null;
        }
        return null;
      }
      case "set_pinned_opacity":
        emit("pinned-opacity", a.opacity);
        return null;
      case "publish_note": {
        const trimmed = String(a.content ?? "");
        if (a.id) {
          const note = noteById(a.id);
          if (note) {
            note.content = trimmed;
            note.updatedAt = nowMs();
            if (note.syncState === "draft") {
              note.syncState = commitState();
            }
            return cloneNote(note);
          }
        }
        const draft = state.notes.find((note) => note.syncState === "draft");
        if (draft) {
          draft.content = trimmed;
          draft.syncState = commitState();
          draft.updatedAt = nowMs();
          return cloneNote(draft);
        }
        const created = makeNote({ content: trimmed, syncState: commitState() });
        state.notes.push(created);
        return cloneNote(created);
      }
      case "get_note": {
        const note = noteById(a.id);
        if (!note) {
          throw new Error("note not found");
        }
        if (note.syncState === "remote" && a.materialize !== false) {
          note.syncState = commitState();
        }
        return cloneNote(note);
      }
      case "conflict_content": {
        const note = noteById(a.id);
        return note?.syncState === "conflict" ? note.serverContent : null;
      }
      case "resolve_conflict": {
        const note = noteById(a.id);
        if (!note) {
          throw new Error("note not found");
        }
        if (a.choice === "remote" && note.serverContent != null) {
          note.content = note.serverContent;
        }
        note.syncState = "synced";
        note.lastError = null;
        emit("notes-changed");
        return cloneNote(note);
      }
      case "set_pinned": {
        const note = noteById(a.id);
        if (note) {
          note.pinned = Boolean(a.pinned);
        }
        emit("notes-changed");
        emit("pin-tabs-changed");
        return null;
      }
      case "list_pin_tabs":
        return clonePinTabs(state.pinTabs);
      case "add_pin_tab": {
        const tab = makePinTab({
          hue: ((state.pinTabs.tabs.at(-1)?.hue ?? 48) + 137) % 360,
        });
        state.pinTabs.tabs.push(tab);
        state.pinTabs.activeId = tab.id;
        emit("pin-tabs-changed");
        return clonePinTabs(state.pinTabs);
      }
      case "select_pin_tab": {
        if (!state.pinTabs.tabs.some((tab) => tab.id === a.id)) {
          throw new Error("pin tab not found");
        }
        state.pinTabs.activeId = a.id;
        emit("pin-tabs-changed");
        return clonePinTabs(state.pinTabs);
      }
      case "update_pin_tab": {
        const tab = state.pinTabs.tabs.find((item) => item.id === a.id);
        if (!tab) {
          throw new Error("pin tab not found");
        }
        if (a.name != null) {
          tab.name = String(a.name);
        }
        if (a.hue != null) {
          tab.hue = Number(a.hue);
        }
        if (Array.isArray(a.swatches)) {
          tab.swatches = a.swatches.slice();
        }
        return clonePinTabs(state.pinTabs);
      }
      case "remove_pin_tab": {
        const index = state.pinTabs.tabs.findIndex((tab) => tab.id === a.id);
        if (index < 0 || state.pinTabs.tabs.length === 1) {
          throw new Error("pin tab cannot be deleted");
        }
        const [removed] = state.pinTabs.tabs.splice(index, 1);
        const heir = state.pinTabs.tabs[Math.max(0, index - 1)];
        heir.notes.push(...removed.notes);
        if (state.pinTabs.activeId === a.id) {
          state.pinTabs.activeId = heir.id;
        }
        emit("pin-tabs-changed");
        return clonePinTabs(state.pinTabs);
      }
      case "move_pin_tab": {
        const from = state.pinTabs.tabs.findIndex((tab) => tab.id === a.id);
        if (from < 0) {
          throw new Error("pin tab not found");
        }
        const [moved] = state.pinTabs.tabs.splice(from, 1);
        state.pinTabs.tabs.splice(Number(a.index), 0, moved);
        emit("pin-tabs-changed");
        return clonePinTabs(state.pinTabs);
      }
      case "begin_strip_drag":
        return null;
      case "set_pin_strip_size":
      case "set_pin_tab_hits":
        return null;
      case "list_displays":
        return [{ id: "display:Main", label: "Main" }];
      case "set_pin_tab_place":
        state.settings.pinTabScreen = String(a.screen || "cursor");
        state.settings.pinTabEdge = String(a.edge || "top");
        return null;
      case "set_pin_tab_bar_enabled":
        state.settings.pinTabBarEnabled = Boolean(a.enabled);
        return null;
      case "pin_strip_edge":
        return state.settings.pinTabEdge || "top";
      case "hide_memos":
      case "hide_composer":
        return null;
      case "set_autostart":
        state.settings.launchAtLogin = Boolean(a.enabled);
        return a.enabled;
      case "set_confirm_delete":
        state.settings.confirmDelete = Boolean(a.enabled);
        emit("settings-changed", null);
        return null;
      case "set_snap_memos":
        state.settings.snapMemos = Boolean(a.enabled);
        emit("snap-changed", a.enabled);
        return null;
      case "set_show_in_switcher":
        state.settings.showInSwitcher = Boolean(a.enabled);
        return null;
      case "set_pinned_always_on_top":
        state.settings.pinnedAlwaysOnTop = Boolean(a.enabled);
        return null;
      case "set_coder_editor":
        state.settings.coderEditor = Boolean(a.enabled);
        emit("editor-prefs-changed", {
          coderEditor: state.settings.coderEditor,
          markdownHighlight: state.settings.markdownHighlight,
          markdownScheme: state.settings.markdownScheme,
          indentWidth: state.settings.indentWidth,
          memoFontSize: state.settings.memoFontSize,
          codeFontSize: state.settings.codeFontSize,
        });
        return null;
      case "set_font_sizes": {
        state.settings.memoFontSize = Number(a.memo);
        state.settings.codeFontSize = Number(a.code);
        emit("editor-prefs-changed", {
          coderEditor: state.settings.coderEditor,
          markdownHighlight: state.settings.markdownHighlight,
          markdownScheme: state.settings.markdownScheme,
          indentWidth: state.settings.indentWidth,
          memoFontSize: state.settings.memoFontSize,
          codeFontSize: state.settings.codeFontSize,
        });
        return null;
      }
      case "set_indent_width": {
        const width = Math.round(Number(a.width));
        state.settings.indentWidth = width >= 1 && width <= 8 ? width : 2;
        emit("editor-prefs-changed", {
          coderEditor: state.settings.coderEditor,
          markdownHighlight: state.settings.markdownHighlight,
          markdownScheme: state.settings.markdownScheme,
          indentWidth: state.settings.indentWidth,
          memoFontSize: state.settings.memoFontSize,
          codeFontSize: state.settings.codeFontSize,
        });
        return null;
      }
      case "set_markdown_highlight":
        state.settings.markdownHighlight = Boolean(a.enabled);
        emit("editor-prefs-changed", {
          coderEditor: state.settings.coderEditor,
          markdownHighlight: state.settings.markdownHighlight,
          markdownScheme: state.settings.markdownScheme,
          indentWidth: state.settings.indentWidth,
          memoFontSize: state.settings.memoFontSize,
          codeFontSize: state.settings.codeFontSize,
        });
        return null;
      case "set_markdown_scheme":
        state.settings.markdownScheme = a.scheme === "cool" || a.scheme === "mono" ? a.scheme : "paper";
        emit("editor-prefs-changed", {
          coderEditor: state.settings.coderEditor,
          markdownHighlight: state.settings.markdownHighlight,
          markdownScheme: state.settings.markdownScheme,
          indentWidth: state.settings.indentWidth,
          memoFontSize: state.settings.memoFontSize,
          codeFontSize: state.settings.codeFontSize,
        });
        return null;
      case "set_collapsed": {
        const note = noteById(a.id);
        if (note) {
          note.collapsed = Boolean(a.collapsed);
        }
        return null;
      }
      case "stack_chain":
        return chainAfter(a.hostId);
      case "set_window_height":
      case "apply_composer_size":
        return null;
      case "save_note_size": {
        const note = noteById(a.id);
        if (note) {
          note.winW = Number(a.width);
          note.winH = Number(a.height);
        }
        return null;
      }
      case "save_editor_view": {
        const note = noteById(a.id);
        if (note) {
          note.lineWrap = a.lineWrap === true;
          note.folds = Array.isArray(a.folds) ? a.folds : [];
          note.marks = Array.isArray(a.marks) ? a.marks : [];
          note.codeLang = typeof a.codeLang === "string" ? a.codeLang : null;
          note.fontStep = typeof a.fontStep === "number" ? a.fontStep : 0;
        }
        return null;
      }
      case "begin_memo_drag":
      case "end_memo_drag":
      case "slide_into_view":
      case "slide_back":
      case "begin_corner_resize":
        return null;
      case "detach_stack": {
        const note = noteById(a.guestId);
        if (note) {
          note.stackHost = null;
          note.pinned = true;
        }
        emit("stack-changed");
        emit("notes-changed");
        return null;
      }
      case "save_media":
        return `![${a.filename || "file.png"}](memose-media/12345678-${a.filename || "file.png"})`;
      case "save_media_file":
        return "![dropped.png](memose-media/12345678-dropped.png)";
      case "paste_clipboard_media":
        return [];
      case "reveal_media":
      case "open_media_file":
        return null;
      case "media_path":
        return `/tmp/memose-media/${a.name}`;
      case "current_media_preview":
        return state.previewName;
      case "open_media_preview":
        state.previewName = a.name;
        emit("show-media", a.name);
        return null;
      case "close_media_preview":
        state.previewName = null;
        return null;
      default:
        throw new Error(`unmocked tauri command: ${cmd}`);
    }
  }

  window.__TAURI_INTERNALS__ = {
    metadata: {
      currentWindow: { label: seed.windowLabel || "main" },
      currentWebview: { windowLabel: seed.windowLabel || "main", label: seed.windowLabel || "main" },
    },
    convertFileSrc(path) {
      return `asset://localhost/${encodeURIComponent(String(path))}`;
    },
    transformCallback: registerCallback,
    unregisterCallback(id) {
      callbacks.delete(id);
    },
    runCallback,
    callbacks,
    invoke: async (cmd, args) => {
      state.invocations.push({ cmd, args: args ?? null });
      if (String(cmd).startsWith("plugin:event|")) {
        return handleEventPlugin(cmd, args || {});
      }
      if (String(cmd).startsWith("plugin:window|")) {
        return handleWindowPlugin(cmd);
      }
      return handleCommand(cmd, args || {});
    },
  };
  window.__TAURI_EVENT_PLUGIN_INTERNALS__ = {
    unregisterListener(event, id) {
      callbacks.delete(id);
      const ids = listeners.get(event);
      if (!ids) {
        return;
      }
      const index = ids.indexOf(id);
      if (index !== -1) {
        ids.splice(index, 1);
      }
    },
  };

  window.__memoseHarness = {
    emit,
    hasListeners(event) {
      return (listeners.get(event) || []).length > 0;
    },
    seedNotes(next) {
      state.notes = next.map((item) => makeNote(item));
    },
    getNotes() {
      return state.notes.map(cloneNote);
    },
    getInvocations() {
      return state.invocations.slice();
    },
    getSettings() {
      return { ...state.settings, hasToken: Boolean(state.token) };
    },
    setListRecentLimit(limit) {
      state.listRecentLimit = limit;
    },
    resetInvocations() {
      state.invocations = [];
    },
  };
}

export async function installHarness(page: Page, seed: HarnessSeed = {}): Promise<void> {
  await page.addInitScript(installBrowserHarness, seed);
}

export async function emitEvent(page: Page, event: string, payload?: unknown): Promise<number> {
  return page.evaluate(([name, data]) => window.__memoseHarness?.emit(name, data) ?? 0, [event, payload] as const);
}

export async function waitForListener(page: Page, event: string): Promise<void> {
  await page.waitForFunction((name) => Boolean(window.__memoseHarness?.hasListeners(name)), event);
}

export async function getInvocations(page: Page): Promise<Invocation[]> {
  return page.evaluate(() => window.__memoseHarness?.getInvocations() ?? []);
}

export async function getNotes(page: Page): Promise<NoteSeed[]> {
  return page.evaluate(() => window.__memoseHarness?.getNotes() ?? []);
}

export async function harnessSeedNotes(page: Page, notes: NoteSeed[]): Promise<void> {
  await page.evaluate((items) => window.__memoseHarness?.seedNotes(items), notes);
}

export async function setListRecentLimit(page: Page, limit: number): Promise<void> {
  await page.evaluate((value) => window.__memoseHarness?.setListRecentLimit(value), limit);
}

export function sampleNotes(count: number, prefix = "Memo"): NoteSeed[] {
  const now = Date.now();
  return Array.from({ length: count }, (_, i) => ({
    id: `note-${String(i).padStart(4, "0")}`,
    content: `${prefix} ${String(i).padStart(5, "0")} unique-${i}`,
    createdAt: now - i * 1_000,
    updatedAt: now - i * 1_000,
    syncState: "local",
  }));
}
