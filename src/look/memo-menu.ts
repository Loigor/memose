/**
 * The ⋯ menu of a memo header: editor options, theme and color, and Delete.
 * Delete asks first unless the setting turns that off.
 */

let confirmDelete = true;

/** From settings: whether Delete asks "Confirm delete" before it removes a memo. */
export function setConfirmDelete(on: boolean) {
  confirmDelete = on;
}

function row(name: string, icon: string, label: string, state: string, after = ""): string {
  return `<button class="${name} menu-row" type="button" ${state}>
        <span class="menu-icon" aria-hidden="true">${icon}</span>
        <span class="menu-label">${label}</span>${after}
      </button>`;
}

const rule = `<div class="menu-rule" aria-hidden="true"></div>`;

/** Same markup as `#memo-menu` in index.html, without ids. `colorPop` opens under the Color row. */
export function memoMenuHtml(colorPop: string): string {
  return `<div class="memo-menu-anchor">
    <button class="memo-menu-toggle icon-button" type="button" aria-label="Memo menu" aria-expanded="false" title="Memo menu">
      ${dotsGlyph}
    </button>
    <div class="memo-menu" role="group" aria-label="Memo menu" hidden>
      ${row("mode-toggle", `<span class="preview-glyph"></span>`, "Preview", `aria-pressed="false"`, `<span class="menu-key"></span>`)}
      ${row("markdown-toggle", `<span class="markdown-glyph"></span>`, "Markdown toolbar", `aria-pressed="false"`)}
      ${row("coder-toggle", "{ }", "Coder editor", `aria-pressed="false"`)}
      <div class="format-anchor">
        ${row("format-toggle", formatGlyph, "Format", `aria-expanded="false"`)}
        <div class="format-pop" hidden>
          <button type="button" data-format="document">Format document</button>
          <button type="button" data-format="wrap" aria-pressed="false"><span class="format-check" aria-hidden="true"></span>Line wrap</button>
        </div>
      </div>
      ${rule}
      ${row("theme-toggle", `<svg class="theme-icon" viewBox="0 0 16 16" width="14" height="14"></svg>`, "Dark theme", "")}
      <div class="color-anchor">
        ${row("color-toggle", `<span class="color-glyph"></span>`, "Color", `aria-expanded="false"`)}
        ${colorPop}
      </div>
      ${rule}
      ${row("delete-note", trashGlyph, "Delete", "")}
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
const formatGlyph = `<svg viewBox="0 0 16 16" width="14" height="14"><path stroke="currentColor" stroke-width="1.4" d="M2 3.5h12M5 6.5h9M5 9.5h9M2 12.5h12" /></svg>`;
const trashGlyph = `<svg viewBox="0 0 16 16" width="14" height="14"><path fill="none" stroke="currentColor" stroke-width="1.3" d="M2.5 4.2h11M6 4V2.5h4V4M4 4.4l.6 9h6.8l.6-9M6.7 6.8v4.2M9.3 6.8v4.2" /></svg>`;

/** Names the Preview row after what a click does now, with its shortcut. */
export function paintPreviewRow(button: HTMLElement, previewing: boolean, shortcut: string) {
  button.setAttribute("aria-pressed", String(previewing));
  const label = button.querySelector(".menu-label");
  if (label) {
    label.textContent = previewing ? "Edit" : "Preview";
  }
  const key = button.querySelector(".menu-key");
  if (key) {
    key.textContent = shortcut;
  }
}

export interface MemoMenuOptions {
  /** False when there is nothing to delete, such as an empty new memo. */
  canDelete?: () => boolean;
  /** Removes the memo. A rejection leaves the menu open with an error. */
  remove: () => Promise<void>;
}

/** Wires opening, closing, and Delete for the ⋯ menu inside `root` (a memo header). */
export function wireMemoMenu(root: ParentNode, options: MemoMenuOptions) {
  const anchor = root.querySelector<HTMLElement>(".memo-menu-anchor");
  const toggle = anchor?.querySelector<HTMLButtonElement>(".memo-menu-toggle");
  const menu = anchor?.querySelector<HTMLElement>(".memo-menu");
  const deleteNote = menu?.querySelector<HTMLButtonElement>(".delete-note");
  const deleteLabel = deleteNote?.querySelector<HTMLElement>(".menu-label");
  const confirm = menu?.querySelector<HTMLElement>(".delete-confirm");
  const yes = menu?.querySelector<HTMLButtonElement>(".delete-yes");
  const no = menu?.querySelector<HTMLButtonElement>(".delete-no");
  if (!anchor || !toggle || !menu || !deleteNote || !deleteLabel || !confirm || !yes || !no) {
    return;
  }
  listenForOutsidePress();

  const reset = () => {
    deleteNote.hidden = false;
    deleteLabel.textContent = "Delete";
    deleteNote.disabled = false;
    confirm.hidden = true;
    yes.textContent = "Yes";
    yes.disabled = false;
    for (const part of menu.querySelectorAll<HTMLElement>(".format-pop, .format-langs, .color-pop")) {
      part.hidden = true;
    }
    for (const part of menu.querySelectorAll("[aria-expanded]")) {
      part.setAttribute("aria-expanded", "false");
    }
  };
  const close = () => {
    if (menu.hidden) {
      return false;
    }
    if (menu.contains(document.activeElement)) {
      toggle.focus();
    }
    menu.hidden = true;
    toggle.setAttribute("aria-expanded", "false");
    reset();
    return true;
  };
  closers.set(anchor, close);

  const run = (button: HTMLButtonElement, label: HTMLElement) => {
    button.disabled = true;
    label.textContent = "Deleting…";
    options
      .remove()
      .then(close)
      .catch((error: unknown) => {
        button.disabled = false;
        label.textContent = "Could not delete";
        console.error(error);
      });
  };

  toggle.addEventListener("click", () => {
    if (close()) {
      return;
    }
    reset();
    deleteNote.disabled = options.canDelete ? !options.canDelete() : false;
    menu.hidden = false;
    toggle.setAttribute("aria-expanded", "true");
    // The memo clips what is outside it, so a menu taller than the memo scrolls instead.
    const memo = anchor.closest("#card, .stack-note");
    if (memo) {
      const room = memo.getBoundingClientRect().bottom - menu.getBoundingClientRect().top - 8;
      menu.style.maxHeight = `${Math.max(80, Math.floor(room))}px`;
    }
  });
  // Pressing a row keeps the text cursor in the memo. The hue slider needs its own press.
  for (const part of [toggle, menu]) {
    part.addEventListener("mousedown", (event) => {
      if (!(event.target instanceof HTMLInputElement)) {
        event.preventDefault();
      }
    });
  }
  deleteNote.addEventListener("click", () => {
    if (!confirmDelete) {
      run(deleteNote, deleteLabel);
      return;
    }
    deleteNote.hidden = true;
    confirm.hidden = false;
    confirm.scrollIntoView({ block: "nearest" });
    no.focus();
  });
  no.addEventListener("click", close);
  yes.addEventListener("click", () => {
    run(yes, yes);
  });
}

/** Closes any open memo menu. Returns false when none was open. */
export function closeMemoMenus(): boolean {
  let closed = false;
  for (const [anchor, close] of closers) {
    if (!anchor.isConnected) {
      closers.delete(anchor);
      continue;
    }
    closed = close() || closed;
  }
  return closed;
}

/** Closes menus, by anchor, so one press outside closes every menu it is not in. */
const closers = new Map<HTMLElement, () => boolean>();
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
