/**
 * The banner of a memo that changed both here and in useMemos. It lists where the two
 * versions differ, so the user sees both texts before choosing one.
 */

import { diffLines, hunksOf, splitLines } from "../editor/line-diff";

export type ConflictChoice = "local" | "remote";

export interface ConflictOptions {
  /** This memo's text as it is in the editor now. */
  text(): string;
  serverText(id: string): Promise<string | null>;
  /** Applies the choice. A rejection keeps the banner open with the reason. */
  resolve(id: string, choice: ConflictChoice): Promise<void>;
}

export interface ConflictBanner {
  /** Shows the banner for this memo, or hides it for null. */
  show(id: string | null): void;
  /** Compares again after the memo text changed. */
  refresh(): void;
}

/** Same markup as `#conflict` in index.html, without ids so several can sit in one stack. */
export function conflictHtml(): string {
  return `<div class="conflict" hidden>
    <p>This memo changed here and in useMemos.</p>
    <div class="conflict-diff"></div>
    <p class="conflict-error" role="alert" hidden></p>
    <div class="conflict-actions">
      <button class="conflict-local" type="button" title="Keep this memo's text and replace the text on the server">Keep this</button>
      <button class="conflict-remote" type="button" title="Replace this memo's text with the text from the server">Use server</button>
<span class="conflict-count"></span>
    </div>
  </div>`;
}

function el(tag: string, className: string, text?: string): HTMLElement {
  const node = document.createElement(tag);
  node.className = className;
  if (text !== undefined) {
    node.textContent = text;
  }
  return node;
}

function side(choice: ConflictChoice, lines: string[]): HTMLElement {
  const box = el("div", "conflict-side");
  box.dataset.side = choice;
  box.append(el("span", "conflict-tag", choice === "local" ? "This memo" : "Server"));
  if (lines.length === 0) {
    box.append(el("div", "conflict-none", "Not in this version"));
  }
  for (const line of lines) {
    box.append(el("div", "conflict-line", line === "" ? " " : line));
  }
  return box;
}

/** Lists the differences and returns how many there are. */
function paintDiff(box: HTMLElement, local: string, server: string): number {
  const parts = diffLines(splitLines(local.trimEnd()), splitLines(server.trimEnd()));
  const rows: HTMLElement[] = [];
  const count = hunksOf(parts).length;
  if (count === 0) {
    rows.push(el("div", "conflict-gap", "Both versions have the same text."));
  } else {
    for (const part of parts) {
      if (part.kind === "same") {
        // The memo is right below, so longer unchanged parts only take room from the differences.
        if (part.lines.length > 2) {
          rows.push(el("div", "conflict-gap", `${part.lines.length} unchanged lines`));
        } else {
          rows.push(...part.lines.map((line) => el("div", "conflict-line", line === "" ? " " : line)));
        }
        continue;
      }
      const row = el("div", "conflict-hunk");
      row.append(side("local", part.hunk.removed), side("remote", part.hunk.added));
      rows.push(row);
    }
  }
  const top = box.scrollTop;
  box.replaceChildren(...rows);
  box.scrollTop = top;
  return count;
}

/** Wires a conflict banner: `root` is the `.conflict` element. */
export function mountConflictBanner(root: HTMLElement, options: ConflictOptions): ConflictBanner {
  const diff = root.querySelector<HTMLElement>(".conflict-diff");
  const count = root.querySelector<HTMLElement>(".conflict-count");
  const error = root.querySelector<HTMLElement>(".conflict-error");
  const buttons = [...root.querySelectorAll<HTMLButtonElement>(".conflict-actions button")];
  let shown: string | null = null;
  let server: string | null = null;
  let ticket = 0;
  let timer: ReturnType<typeof setTimeout> | undefined;

  const setError = (text: string) => {
    if (error) {
      error.textContent = text;
      error.hidden = text === "";
    }
  };

  const setCount = (text: string) => {
    if (count) {
      count.textContent = text;
    }
  };

  const paint = () => {
    if (shown !== null && server !== null && diff) {
      const found = paintDiff(diff, options.text(), server);
      setCount(found === 0 ? "" : found === 1 ? "1 difference" : `${found} differences`);
    }
  };

  const setBusy = (busy: boolean) => {
    for (const button of buttons) {
      button.disabled = busy;
    }
  };

  const show = (id: string | null) => {
    ticket += 1;
    const mine = ticket;
    if (id !== shown) {
      clearTimeout(timer);
      shown = id;
      server = null;
      diff?.replaceChildren();
      setCount("");
      setError("");
      setBusy(false);
    }
    root.hidden = id === null;
    if (id === null) {
      return;
    }
    paint();
    options.serverText(id).then(
      (text) => {
        if (mine !== ticket || text === null) {
          return;
        }
        server = text;
        paint();
      },
      (reason: unknown) => {
        if (mine === ticket) {
          setError(`Could not read the server version: ${String(reason)}`);
        }
      },
    );
  };

  const choose = (choice: ConflictChoice) => {
    const id = shown;
    if (id === null) {
      return;
    }
    setError("");
    setBusy(true);
    options.resolve(id, choice).then(
      () => {
        if (shown === id) {
          show(null);
        }
      },
      (reason: unknown) => {
        if (shown === id) {
          setBusy(false);
          setError(`Could not finish: ${String(reason)}`);
        }
      },
    );
  };

  root.querySelector(".conflict-local")?.addEventListener("click", () => {
    choose("local");
  });
  root.querySelector(".conflict-remote")?.addEventListener("click", () => {
    choose("remote");
  });

  return {
    show,
    refresh() {
      if (shown === null) {
        return;
      }
      clearTimeout(timer);
      timer = setTimeout(paint, 200);
    },
  };
}
