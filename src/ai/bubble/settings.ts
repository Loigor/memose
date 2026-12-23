/** The model settings and the server's memo size limit, shared by all bubbles of a window. */

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

export type AiMode = "auto" | "ask" | "edit";

export type AiPreset = {
  name: string;
  instruction: string;
  mode: AiMode;
};

export type AiSettings = {
  llmEnabled: boolean;
  llmBaseUrl: string;
  hasLlmKey: boolean;
  /** The keychain did not take the key, so it is in `memose.db`. */
  llmKeyInPlaintext: boolean;
  llmModel: string;
  llmHost: string;
  llmLocal: boolean;
  /** Scheme, host, and port of the model server. */
  llmOrigin: string;
  /** https, or a server on this computer. */
  llmEncrypted: boolean;
  /** Origin allowed to receive offline-only memos. */
  privateOkHost: string;
  presets: AiPreset[];
  defaultPresets: AiPreset[];
};

export let settings: AiSettings | null = null;
export let settingsFlight: Promise<AiSettings | null> | null = null;
export let contentLimit = 0;
export const settingsWatchers = new Set<() => void>();
export const chatWatchers = new Set<(noteId: string) => void>();
let listening = false;

async function loadSettings(): Promise<AiSettings | null> {
  try {
    settings = await invoke<AiSettings>("get_ai_settings");
    const general = await invoke<{ memoContentLimit?: number }>("get_settings");
    contentLimit = general.memoContentLimit ?? 0;
  } catch {
    settings = null;
  }
  for (const paint of settingsWatchers) {
    paint();
  }
  return settings;
}

/** The server limit can change while the app runs, so it is read again when a bubble opens. */
export async function loadContentLimit() {
  try {
    const general = await invoke<{ memoContentLimit?: number }>("get_settings");
    contentLimit = general.memoContentLimit ?? 0;
  } catch {
    // The last known limit stays.
  }
}

export function ensureListening() {
  if (listening) {
    return;
  }
  listening = true;
  void listen("ai-settings-changed", () => {
    settingsFlight = loadSettings();
  });
  void listen<string>("llm-changed", (event) => {
    for (const watcher of chatWatchers) {
      watcher(event.payload);
    }
  });
  settingsFlight = loadSettings();
}
