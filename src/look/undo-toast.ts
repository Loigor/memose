/** The "Memo deleted · Undo" note at the edge of a memo window. */

/** What the backend says about a memo it just deleted. */
export type DeletedNote = {
  id: string;
  /** Until when Undo is offered, in milliseconds since the epoch. */
  until: number;
  /** The window the memo was deleted from is still open, only to offer Undo. */
  windowStays: boolean;
};

const FAILURE_MS = 5000;

let toast: HTMLElement | null = null;
let timer: ReturnType<typeof setTimeout> | undefined;

function mount(): HTMLElement {
  if (!toast) {
    toast = document.createElement("div");
    toast.className = "undo-toast";
    toast.setAttribute("role", "status");
    toast.hidden = true;
    const list = document.querySelector("#memo-list");
    if (list && !document.documentElement.classList.contains("pin-window")) {
      // In the composer it sits above the memo list, so the list and "More" stay in reach.
      const slot = document.createElement("div");
      slot.className = "undo-toast-slot";
      slot.append(toast);
      list.before(slot);
    } else {
      document.body.append(toast);
    }
    window.addEventListener("keydown", undoByKey, true);
  }
  return toast;
}

/** The undo shortcut takes the delete back when there is no text it could apply to. */
function undoByKey(event: KeyboardEvent) {
  const button = toast?.querySelector<HTMLButtonElement>("button:enabled");
  // The editor listens first: a step it undid is not also a delete to undo.
  if (!button || event.defaultPrevented || event.key.toLowerCase() !== "z" || event.shiftKey || event.altKey) {
    return;
  }
  if (!(event.metaKey || event.ctrlKey) || hasText(document.activeElement)) {
    return;
  }
  event.preventDefault();
  event.stopPropagation();
  button.click();
}

function hasText(field: Element | null): boolean {
  if (field instanceof HTMLInputElement || field instanceof HTMLTextAreaElement) {
    return field.value !== "";
  }
  return field instanceof HTMLElement && field.isContentEditable && (field.textContent ?? "").trim() !== "";
}

export function hideUndoToast() {
  clearTimeout(timer);
  if (toast) {
    toast.hidden = true;
    toast.replaceChildren();
  }
}

/** Offers Undo until the backend stops accepting it. A newer delete takes the place of an older one. */
export function showUndoToast(deleted: DeletedNote, undo: () => Promise<void>) {
  hideUndoToast();
  const left = deleted.until - Date.now();
  if (left <= 0) {
    return;
  }
  const box = mount();
  const text = document.createElement("span");
  text.textContent = "Memo deleted";
  const button = document.createElement("button");
  button.type = "button";
  button.textContent = "Undo";
  // The text cursor stays in the memo.
  button.addEventListener("mousedown", (event) => {
    event.preventDefault();
  });
  button.addEventListener("click", () => {
    clearTimeout(timer);
    button.disabled = true;
    undo()
      .then(() => {
        if (button.isConnected) {
          hideUndoToast();
        }
      })
      .catch((error: unknown) => {
        console.error(error);
        if (button.isConnected) {
          text.textContent = `Could not undo: ${String(error instanceof Error ? error.message : error)}`;
          button.remove();
          timer = setTimeout(hideUndoToast, FAILURE_MS);
        }
      });
  });
  box.hidden = false;
  box.append(text, button);
  timer = setTimeout(hideUndoToast, left);
}
