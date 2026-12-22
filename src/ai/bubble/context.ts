/** What the parts of one bubble share. */

import { splitLines, type LineRange } from "../../editor/line-diff";
import type { AiMode } from "./settings";

export type ChatEntry = {
  id: string;
  noteId: string;
  title: string;
  instruction: string;
  mode: AiMode;
  status: "running" | "answer" | "edit" | "applied" | "dismissed" | "error" | "cancelled";
  text: string;
  source: string;
  lineStart: number | null;
  lineEnd: number | null;
  selection: boolean;
  startedAt: number;
  finishedAt: number | null;
  /** Ids of the changes taken from a proposed edit, once it is applied. */
  accepted?: number[];
};

/** The memo a bubble belongs to. */
export type LlmTarget = {
  /** Positioned box the bubble floats in, with the memo header as its first child. */
  host: HTMLElement;
  /** Id of the memo shown now. Empty for a memo that is not saved yet. */
  noteId(): string | null;
  /** Saves a new memo if needed and returns its id, so its chat is not shared with other new memos. */
  ensureNoteId(): Promise<string | null>;
  title(): string;
  text(): string;
  /** Replaces the memo text as one undo step. */
  replace(next: string): void;
  visibility(): string | null;
  /** Editor and preview boxes. Text selected inside them can be sent as the source of a prompt. */
  selectionRoots(): HTMLElement[];
  /** Called when the AI button appears or disappears, so the header can be laid out again. */
  onAvailability?(): void;
};

export const DRAFT_KEY = "draft";

export type Picked = {
  text: string;
  /** The source is one code block, picked with the tab on the block. */
  code?: boolean;
  /** Memo lines of the selection, or null when its place in the memo is not clear. */
  range: LineRange | null;
  /** The whole lines in `range` when they were picked. The memo can change before the prompt is sent. */
  lines: string[];
};

export type Decisions = {
  accepted: Set<number>;
  decided: Set<number>;
};

/** What more than one part reads or changes. Elements are null while the bubble is closed. */
export type BubbleState = {
  bubble: HTMLElement | null;
  logEl: HTMLElement | null;
  footEl: HTMLElement | null;
  menuEl: HTMLElement | null;
  inputEl: HTMLTextAreaElement | null;
  micEl: HTMLButtonElement | null;
  presetWatch: ResizeObserver | null;
  /** Memo the entries belong to. */
  shownNote: string;
  entries: ChatEntry[];
  notice: string;
  /** The log follows new content until the user scrolls up to read. */
  stuckToEnd: boolean;
  seen: Set<string>;
  asEdit: Set<string>;
  decisions: Map<string, Decisions>;
  pendingConsent: (() => void) | null;
  draftInstruction: string;
  draftMode: AiMode;
  picked: Picked | null;
  /** The spoken prompt being recorded, and the mode it is sent with once its last words arrive. */
  voiceSession: string | null;
  voiceSendAfter: AiMode | null;
};

export interface BubbleApi {
  isOpen(): boolean;
  open(): void;
  refresh(scroll?: boolean): Promise<void>;
  /** Sends a prompt about `scope`, or about the whole memo for null. */
  send(instruction: string, mode: AiMode, scope: Picked | null): void;
  /** Sends a prompt of the chat once more, about the same lines. */
  sendAgain(entry: ChatEntry): void;
  paintLog(scroll: boolean): void;
  paintFoot(): void;
  closeMenu(): void;
  /** The memo's lines a model may see. */
  sourceNow(): { lines: string[] };
  diffBody(entry: ChatEntry): HTMLElement;
  decidedBody(entry: ChatEntry): HTMLElement;
}

export type BubbleCtx = {
  anchor: HTMLElement;
  target: LlmTarget;
  /** Ends listeners outside the memo together with it. */
  until: { signal: AbortSignal };
  ui: BubbleState;
  api: BubbleApi;
};

/** The memo lines `range` covers, as a scope for a prompt. */
export function pickLines(memo: string, range: LineRange | null, text?: string, code?: boolean): Picked {
  const lines = range ? splitLines(memo).slice(range.start, range.end + 1) : [];
  return { text: text ?? lines.join("\n"), code, range, lines };
}

export function createBubbleContext(anchor: HTMLElement, target: LlmTarget, until: { signal: AbortSignal }): BubbleCtx {
  return {
    anchor,
    target,
    until,
    ui: {
      bubble: null,
      logEl: null,
      footEl: null,
      menuEl: null,
      inputEl: null,
      micEl: null,
      presetWatch: null,
      shownNote: "",
      entries: [],
      notice: "",
      stuckToEnd: true,
      seen: new Set(),
      asEdit: new Set(),
      decisions: new Map(),
      pendingConsent: null,
      draftInstruction: "",
      draftMode: "auto",
      picked: null,
      voiceSession: null,
      voiceSendAfter: null,
    },
    api: undefined!,
  };
}
