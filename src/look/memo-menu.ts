/**
 * The ⋯ menu of a memo header: memo actions that do not belong to the editor.
 * Today it holds Delete, which asks first unless the setting turns that off.
 */

let confirmDelete = true;

/** From settings: whether Delete asks "Confirm delete" before it removes a memo. */
export function setConfirmDelete(on: boolean) {
  confirmDelete = on;
}

export function memoMenuHtml(): string {
  return `<div class="memo-menu-anchor">
    <button class="memo-menu-toggle icon-button" type="button" aria-label="More actions" aria-haspopup="menu" aria-expanded="false" title="More actions">
      ${dotsGlyph}
    </button>
    <div class="memo-menu" role="menu" hidden>
      <button class="delete-note" type="button" role="menuitem">Delete</button>
      <div class="delete-confirm" role="alertdialog" aria-label="Confirm delete" hidden>
        <span>Confirm delete?</span>
        <span class="delete-confirm-actions">
          <button class="delete-no" type="button">No</button>
          <button class="delete-yes" type="button">Yes</button>
        </span>
      </div>
    </div>
  </div>`;
}

const dotsGlyph = `<svg class="dots-glyph" viewBox="0 0 16 16" width="14" height="14" aria-hidden="true">
  <circle cx="3" cy="8" r="1.4" /><circle cx="8" cy="8" r="1.4" /><circle cx="13" cy="8" r="1.4" />
</svg>`;

export interface MemoMenuOptions {
  /** False when there is nothing to delete, such as an empty new memo. */
  canDelete?: () => boolean;
  /** Removes the memo. A rejection leaves the menu open with an error. */
  remove: () => Promise<void>;
}

/** Wires the ⋯ menu inside `root` (a memo header). Returns a function that closes it. */
export function wireMemoMenu(root: ParentNode, options: MemoMenuOptions): () => void {
  const anchor = root.querySelector<HTMLElement>(".memo-menu-anchor");
  const toggle = anchor?.querySelector<HTMLButtonElement>(".memo-menu-toggle");
  const menu = anchor?.querySelector<HTMLElement>(".memo-menu");
  const deleteNote = menu?.querySelector<HTMLButtonElement>(".delete-note");
  const confirm = menu?.querySelector<HTMLElement>(".delete-confirm");
  const yes = menu?.querySelector<HTMLButtonElement>(".delete-yes");
  const no = menu?.querySelector<HTMLButtonElement>(".delete-no");
  if (!anchor || !toggle || !menu || !deleteNote || !confirm || !yes || !no) {
    return () => {};
  }
  listenForOutsidePress();

  const reset = () => {
    deleteNote.hidden = false;
    deleteNote.textContent = "Delete";
    deleteNote.disabled = false;
    confirm.hidden = true;
    yes.textContent = "Yes";
    yes.disabled = false;
  };
  const close = () => {
    menu.hidden = true;
    toggle.setAttribute("aria-expanded", "false");
    reset();
  };
  closers.set(anchor, close);

  const run = (label: HTMLButtonElement) => {
    label.disabled = true;
    label.textContent = "Deleting…";
    options
      .remove()
      .then(close)
      .catch((error: unknown) => {
        label.disabled = false;
        label.textContent = "Could not delete";
        console.error(error);
      });
  };

  toggle.addEventListener("click", () => {
    if (!menu.hidden) {
      close();
      return;
    }
    reset();
    deleteNote.disabled = options.canDelete ? !options.canDelete() : false;
    menu.hidden = false;
    toggle.setAttribute("aria-expanded", "true");
  });
  deleteNote.addEventListener("click", () => {
    if (!confirmDelete) {
      run(deleteNote);
      return;
    }
    deleteNote.hidden = true;
    confirm.hidden = false;
    no.focus();
  });
  no.addEventListener("click", close);
  yes.addEventListener("click", () => {
    run(yes);
  });
  menu.addEventListener("keydown", (event) => {
    if (event.key === "Escape") {
      event.stopPropagation();
      close();
      toggle.focus();
    }
  });
  return close;
}

/** Open menus, by anchor, so one press outside closes every menu it is not in. */
const closers = new Map<HTMLElement, () => void>();
let listening = false;

function listenForOutsidePress() {
  if (listening) {
    return;
  }
  listening = true;
  document.addEventListener("mousedown", (event) => {
    const target = event.target;
    for (const [anchor, close] of closers) {
      if (!anchor.isConnected) {
        closers.delete(anchor);
        continue;
      }
      if (target instanceof Node && anchor.contains(target)) {
        continue;
      }
      close();
    }
  });
}
