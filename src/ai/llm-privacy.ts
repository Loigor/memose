/** Where memo text goes when a prompt runs, and when the user must allow it first. */

import { isOfflinePrivate } from "../look/visibility.ts";

export type ServerPlace = {
  llmHost: string;
  llmLocal: boolean;
  /** Scheme, host, and port, such as `https://api.openai.com`. */
  llmOrigin: string;
  /** https, or a server on this computer. */
  llmEncrypted: boolean;
  /** Origin the user allowed to receive offline-only memos. */
  privateOkHost: string;
};

/**
 * An offline-only memo needs the user's yes before it goes to a server on another computer.
 * The yes is tied to scheme, host, and port, so moving from https to http asks again.
 */
export function needsPrivateConsent(place: ServerPlace, visibility: string | null): boolean {
  if (visibility == null || !isOfflinePrivate(visibility) || place.llmLocal) {
    return false;
  }
  return place.llmOrigin === "" || place.privateOkHost !== place.llmOrigin;
}

/** The question asked before an offline-only memo is sent. */
export function consentQuestion(place: ServerPlace): string {
  const host = place.llmHost || "the model server";
  const plain = place.llmEncrypted
    ? ""
    : " The connection is not encrypted (http), so others on the network can read it.";
  return `This memo is kept on this computer only. Send its text to ${host}?${plain}`;
}

/** One line for settings: where memo text goes, and whether it is encrypted on the way. */
export function serverWhere(place: ServerPlace): string {
  if (!place.llmHost) {
    return "";
  }
  if (place.llmLocal) {
    return `Local: memo text stays on this computer (${place.llmHost}).`;
  }
  if (!place.llmEncrypted) {
    return `Memo text is sent unencrypted (http) to ${place.llmHost} when you run a prompt. Use https:// for a server on another computer. An API key is never sent over http.`;
  }
  return `Memo text is sent to ${place.llmHost} when you run a prompt.`;
}

/**
 * One line for settings when improving dictated text sends it to a model server on another computer.
 * Empty at Low, which sends nothing, and for a server on this computer.
 */
export function polishSent(
  settings: { polishReady: boolean; polishHost: string; polishLocal: boolean },
  level: number,
): string {
  if (!settings.polishReady || level <= 1 || settings.polishLocal || !settings.polishHost) {
    return "";
  }
  const around = level >= 4 ? " and the memo text around it" : "";
  return `Dictated text${around} is sent to ${settings.polishHost}, a model server on another computer.`;
}
