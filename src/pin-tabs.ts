import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { listen } from "@tauri-apps/api/event";

import { requireEl } from "./dom.ts";
import { bindHuePop } from "./look/hue-pop.ts";
import { paintSurface, tabFill, type ThemeName } from "./look/memo-chrome.ts";
import { loadHueSwatches, watchHueSwatches } from "./look/swatches.ts";
import { inTauri } from "./platform.ts";
import type { PinTab, PinTabHit, PinTabs } from "./types.ts";

type Edge = "top" | "bottom" | "left" | "right";
type StripSize = { long: number; thick: number };

/**
 * Window thickness for what the strip shows, with room for the pill's shadow (pin-tabs.css has
 * the pill itself). `aim` leaves room for the tab that grows while a memo is held over it.
 */
const THICK = {
  row: { closed: 12, open: 36, aim: 58 },
  side: { closed: 12, open: 154, aim: 194 },
};
/** Room for the shadow at each end of the pill. */
const END = 6;
/** Room for the menu's shadow, and for the margin it keeps to the ends of the window. */
const MENU_ROOM = 16;
const MENU_FADE = 200;
const OPEN_MS = 140;
const CLOSE_MS = 400;
const COLLAPSE_WAIT = 1000;
/** Pointer travel that turns a press on a tab into a drag. */
const DRAG_START = 5;

const root = document.documentElement;
const stripEl = requireEl(document.querySelector<HTMLElement>("#strip"), "strip");
const rowEl = requireEl(document.querySelector<HTMLElement>("#row"), "row");
const tabsEl = requireEl(document.querySelector<HTMLElement>("#tabs"), "tabs");
const addEl = requireEl(document.querySelector<HTMLButtonElement>("#tab-add"), "tab-add");
const menuEl = requireEl(document.querySelector<HTMLElement>("#tab-menu"), "tab-menu");
const nameEl = requireEl(document.querySelector<HTMLInputElement>("#tab-name"), "tab-name");
const deleteEl = requireEl(document.querySelector<HTMLButtonElement>("#tab-delete"), "tab-delete");
const deleteNoteEl = requireEl(document.querySelector<HTMLElement>("#tab-delete-note"), "tab-delete-note");

let state: PinTabs = { version: 1, activeId: "", tabs: [] };
let theme: ThemeName = "light";
let stripEdge: Edge = "top";
let hovering = false;
let menuTabId: string | null = null;
let menuOpenedAt = 0;
let shownActiveId = "";
let paintHue = () => {};
let collapseTimer: ReturnType<typeof setTimeout> | undefined;
let menuTimer: ReturnType<typeof setTimeout> | undefined;
let shrinkTimer: ReturnType<typeof setTimeout> | undefined;
let hitsTimer: ReturnType<typeof setTimeout> | undefined;
let sentSize: StripSize = { long: 0, thick: 0 };
let lastAim: { id: string; mode: string } | null = null;
let drag: { button: HTMLElement; start: number; grab: number; moved: boolean } | null = null;
let justDragged = false;
/** Name and colour edits on their way to the backend. An answer to an older one is out of date. */
let edits = 0;
let openEdits = 0;

const buttons = new Map<string, HTMLButtonElement>();

function sideStrip(): boolean {
  return stripEdge === "left" || stripEdge === "right";
}

function menuOpen(): boolean {
  return menuTabId !== null;
}

function findTab(id: string | null | undefined): PinTab | undefined {
  return state.tabs.find((tab) => tab.id === id);
}

function currentTab(): PinTab | undefined {
  return findTab(menuTabId ?? state.activeId);
}

function tabLabel(tab: PinTab): string {
  const name = tab.name.trim();
  if (name) {
    return name;
  }
  const index = state.tabs.findIndex((item) => item.id === tab.id);
  return `Tab #${Math.max(0, index) + 1}`;
}

function persist(next: PinTabs) {
  state = next;
  paint();
}

function reload() {
  void load().catch(() => {});
}

async function load() {
  if (!inTauri()) {
    return;
  }
  const nextTheme = await invoke<string>("get_theme");
  theme = nextTheme === "dark" ? "dark" : "light";
  root.dataset.theme = theme;
  paintSurface(root, theme, null, 100);
  const next = await invoke<PinTabs>("list_pin_tabs");
  // What is being typed is newer than this list; the answer to the last edit follows.
  if (openEdits === 0) {
    persist(next);
  }
  await loadHueSwatches();
  paintHue();
}

function tabButton(id: string): HTMLButtonElement {
  const known = buttons.get(id);
  if (known) {
    return known;
  }
  const button = document.createElement("button");
  button.type = "button";
  button.className = "pin-tab";
  button.dataset.id = id;
  const label = document.createElement("span");
  label.className = "pin-tab-label";
  button.append(label);
  buttons.set(id, button);
  return button;
}

/** Buttons are kept between paints, so focus, a drag, and running transitions survive. */
function paint() {
  if (drag?.moved) {
    // The drop paints.
    return;
  }
  for (const [id, button] of buttons) {
    if (!findTab(id)) {
      button.remove();
      buttons.delete(id);
    }
  }
  state.tabs.forEach((tab, index) => {
    const button = tabButton(tab.id);
    const label = tabLabel(tab);
    if (button.firstElementChild) {
      button.firstElementChild.textContent = label;
    }
    button.title = `${label}\nRight-click to rename, recolor, or delete. Drag to reorder.`;
    button.setAttribute("aria-label", label);
    button.setAttribute("aria-current", String(tab.id === state.activeId));
    button.style.background = tabFill(theme, tab.hue);
    if (tabsEl.children[index] !== button) {
      tabsEl.insertBefore(button, tabsEl.children[index] ?? null);
    }
  });
  if (menuTabId !== null && !findTab(menuTabId)) {
    closeMenu();
  }
  paintMenu();
  applyAim();
  fitWindow();
  if (shownActiveId !== state.activeId) {
    shownActiveId = state.activeId;
    revealTab(buttons.get(state.activeId));
  }
  reportHitsSoon();
}

/** Scrolls the row, never the page, so a tab beyond its end comes into view. */
function revealTab(button: HTMLElement | undefined) {
  if (!button) {
    return;
  }
  const right = button.offsetLeft + button.offsetWidth;
  const bottom = button.offsetTop + button.offsetHeight;
  tabsEl.scrollLeft = Math.max(right - tabsEl.clientWidth, Math.min(tabsEl.scrollLeft, button.offsetLeft));
  tabsEl.scrollTop = Math.max(bottom - tabsEl.clientHeight, Math.min(tabsEl.scrollTop, button.offsetTop));
}

function paintMenu() {
  const tab = findTab(menuTabId);
  if (!tab) {
    return;
  }
  // The field is the newest copy of the name while someone types in it.
  if (document.activeElement !== nameEl) {
    nameEl.value = tab.name;
  }
  nameEl.placeholder = tabLabel(tab);
  // Rust moves the memos to the tab before, or after the first (Db::remove_pin_tab).
  const index = state.tabs.indexOf(tab);
  const heir = state.tabs[index - 1] ?? state.tabs[index + 1];
  deleteEl.hidden = !heir;
  deleteNoteEl.textContent = heir && tab.notes.length > 0 ? `Memos move to ${tabLabel(heir)}` : "";
  paintHue();
}

function applyAim() {
  for (const [id, button] of buttons) {
    const mode = lastAim?.id === id ? lastAim.mode : "off";
    button.classList.toggle("pin-tab-aim", mode === "hold" || mode === "ready");
    button.classList.toggle("pin-tab-ready", mode === "ready");
  }
}

function reportHits() {
  if (!inTauri()) {
    return;
  }
  // Tabs scrolled out of the row cannot take a memo.
  const view = tabsEl.getBoundingClientRect();
  const hits: PinTabHit[] = [...buttons]
    .map(([id, button]) => {
      const box = button.getBoundingClientRect();
      const x = Math.max(box.left, view.left);
      const y = Math.max(box.top, view.top);
      return { id, x, y, w: Math.min(box.right, view.right) - x, h: Math.min(box.bottom, view.bottom) - y };
    })
    .filter((hit) => hit.w > 0 && hit.h > 0);
  void invoke("set_pin_tab_hits", { hits });
}

/** Now, and once more when the opening transition is over. */
function reportHitsSoon() {
  reportHits();
  clearTimeout(hitsTimer);
  hitsTimer = setTimeout(reportHits, OPEN_MS + 40);
}

/** The window size for what is shown now. */
function goalSize(): StripSize {
  const side = sideStrip();
  const thick = side ? THICK.side : THICK.row;
  // The row shrinks and scrolls in a window that is too short; this is its full length.
  const pill = side
    ? rowEl.offsetHeight - tabsEl.clientHeight + tabsEl.scrollHeight
    : rowEl.offsetWidth - tabsEl.clientWidth + tabsEl.scrollWidth;
  const goal = { long: Math.ceil(pill) + END * 2, thick: thick.closed };
  if (menuOpen()) {
    const [along, away] = side ? [menuEl.offsetHeight, menuEl.offsetWidth] : [menuEl.offsetWidth, menuEl.offsetHeight];
    return { long: Math.max(goal.long, along + MENU_ROOM * 2), thick: thick.open + away + MENU_ROOM };
  }
  if (lastAim) {
    goal.thick = thick.aim;
  } else if (root.classList.contains("is-open")) {
    goal.thick = thick.open;
  }
  return goal;
}

function sendSize(size: StripSize) {
  if (!inTauri() || (size.long === sentSize.long && size.thick === sentSize.thick)) {
    return;
  }
  sentSize = size;
  void invoke("set_pin_strip_size", size).then(reportHits);
}

/** The window grows before the page does and shrinks after it, so it never cuts a transition. */
function fitWindow() {
  clearTimeout(shrinkTimer);
  const goal = goalSize();
  if (goal.thick >= sentSize.thick) {
    sendSize(goal);
    return;
  }
  sendSize({ long: Math.max(goal.long, sentSize.long), thick: sentSize.thick });
  shrinkTimer = setTimeout(() => sendSize(goalSize()), CLOSE_MS);
}

function openMenu(id: string) {
  const button = buttons.get(id);
  if (!button) {
    return;
  }
  clearTimeout(menuTimer);
  clearTimeout(collapseTimer);
  nameEl.blur();
  menuTabId = id;
  menuOpenedAt = performance.now();
  menuEl.classList.remove("is-closing");
  menuEl.hidden = false;
  root.classList.add("is-open");
  root.classList.remove("is-hiding");
  paintMenu();
  placeMenu(button);
  fitWindow();
  if (inTauri()) {
    // A right-click does not make this the active window; typing needs that.
    void getCurrentWindow()
      .setFocus()
      .catch(() => {});
  }
  nameEl.focus({ preventScroll: true });
  nameEl.select();
}

/** Measured from the middle, which stays put on screen while the window changes size. */
function placeMenu(button: HTMLButtonElement) {
  const strip = stripEl.getBoundingClientRect();
  const box = button.getBoundingClientRect();
  const offset = sideStrip()
    ? box.top + box.height / 2 - (strip.top + strip.height / 2)
    : box.left + box.width / 2 - (strip.left + strip.width / 2);
  menuEl.style.setProperty("--d", `${Math.round(offset)}px`);
  menuEl.style.setProperty("--menu-h", `${menuEl.offsetHeight}px`);
}

function closeMenu() {
  if (!menuOpen()) {
    return;
  }
  menuTabId = null;
  nameEl.blur();
  menuEl.classList.add("is-closing");
  clearTimeout(menuTimer);
  menuTimer = setTimeout(() => {
    menuEl.hidden = true;
    menuEl.classList.remove("is-closing");
  }, MENU_FADE);
  fitWindow();
  scheduleCollapse();
}

function applyEdge(value: string) {
  const next: Edge = value === "bottom" || value === "left" || value === "right" ? value : "top";
  if (next === stripEdge) {
    return;
  }
  stripEdge = next;
  // No transitions from the old layout, so the sizes measured below are final.
  root.classList.add("is-switching");
  root.dataset.edge = next;
  root.classList.remove("is-open", "is-hiding");
  clearTimeout(menuTimer);
  menuTabId = null;
  menuEl.hidden = true;
  menuEl.classList.remove("is-closing");
  // The old size is for the other direction.
  sentSize = { long: 0, thick: 0 };
  fitWindow();
  root.classList.remove("is-switching");
}

function expand() {
  clearTimeout(collapseTimer);
  root.classList.add("is-open");
  root.classList.remove("is-hiding");
  fitWindow();
  reportHitsSoon();
}

function scheduleCollapse() {
  clearTimeout(collapseTimer);
  collapseTimer = setTimeout(() => {
    if (hovering || menuOpen() || lastAim || drag?.moved || !root.classList.contains("is-open")) {
      return;
    }
    root.classList.add("is-hiding");
    root.classList.remove("is-open");
    fitWindow();
    collapseTimer = setTimeout(() => {
      root.classList.remove("is-hiding");
      reportHits();
    }, CLOSE_MS);
  }, COLLAPSE_WAIT);
}

function setHovering(on: boolean) {
  if (on && hovering && root.classList.contains("is-open")) {
    // Sent for every step of the pointer.
    return;
  }
  hovering = on;
  if (on) {
    expand();
  } else {
    scheduleCollapse();
  }
}

/** Shows an edit at once and saves it. Only the answer to the newest edit is painted. */
function saveTab(tab: PinTab, change: { name?: string; hue?: number }) {
  Object.assign(tab, change);
  paint();
  const ticket = ++edits;
  openEdits += 1;
  void invoke<PinTabs>("update_pin_tab", { id: tab.id, ...change })
    .finally(() => {
      openEdits -= 1;
    })
    .then((next) => {
      if (ticket === edits) {
        persist(next);
      }
    })
    .catch(reload);
}

function tabOf(target: EventTarget | null): HTMLElement | null {
  return target instanceof Element ? target.closest<HTMLElement>(".pin-tab") : null;
}

/** Pointer position along the row, in the coordinates of `offsetLeft` / `offsetTop`. */
function alongRow(event: PointerEvent): number {
  const box = tabsEl.getBoundingClientRect();
  return sideStrip() ? event.clientY - box.top + tabsEl.scrollTop : event.clientX - box.left + tabsEl.scrollLeft;
}

function span(el: HTMLElement): { from: number; size: number } {
  return sideStrip() ? { from: el.offsetTop, size: el.offsetHeight } : { from: el.offsetLeft, size: el.offsetWidth };
}

function moveDraggedTab(at: number) {
  if (!drag) {
    return;
  }
  const { button, grab } = drag;
  const from = at - grab;
  const middle = from + span(button).size / 2;
  for (;;) {
    const previous = button.previousElementSibling;
    const next = button.nextElementSibling;
    if (previous instanceof HTMLElement && middle < span(previous).from + span(previous).size / 2) {
      previous.before(button);
    } else if (next instanceof HTMLElement && middle > span(next).from + span(next).size / 2) {
      next.after(button);
    } else {
      break;
    }
  }
  const shift = Math.round(from - span(button).from);
  button.style.transform = sideStrip() ? `translateY(${shift}px)` : `translateX(${shift}px)`;
}

function endDrag(drop: boolean) {
  const ended = drag;
  drag = null;
  if (!ended?.moved) {
    return;
  }
  const { button } = ended;
  button.classList.remove("is-dragged");
  button.style.transform = "";
  // The click that follows the release belongs to the drag.
  justDragged = true;
  setTimeout(() => {
    justDragged = false;
  }, 0);
  const id = button.dataset.id ?? "";
  const index = [...tabsEl.children].indexOf(button);
  const from = state.tabs.findIndex((tab) => tab.id === id);
  if (drop && from >= 0 && index !== from) {
    const [tab] = state.tabs.splice(from, 1);
    state.tabs.splice(index, 0, tab);
    void invoke<PinTabs>("move_pin_tab", { id, index }).then(persist).catch(reload);
  }
  paint();
  scheduleCollapse();
}

tabsEl.addEventListener("pointerdown", (event) => {
  const button = tabOf(event.target);
  if (!button || event.button !== 0 || event.ctrlKey) {
    return;
  }
  const at = alongRow(event);
  drag = { button, start: at, grab: at - span(button).from, moved: false };
});

tabsEl.addEventListener("pointermove", (event) => {
  if (!drag) {
    return;
  }
  if ((event.buttons & 1) === 0) {
    endDrag(false);
    return;
  }
  const at = alongRow(event);
  if (!drag.moved) {
    if (state.tabs.length < 2 || Math.abs(at - drag.start) < DRAG_START) {
      return;
    }
    drag.moved = true;
    drag.button.classList.add("is-dragged");
    tabsEl.setPointerCapture(event.pointerId);
    closeMenu();
  }
  moveDraggedTab(at);
});

tabsEl.addEventListener("pointerup", () => endDrag(true));
tabsEl.addEventListener("pointercancel", () => endDrag(false));

tabsEl.addEventListener("click", (event) => {
  const id = tabOf(event.target)?.dataset.id;
  if (!id || justDragged || id === state.activeId) {
    return;
  }
  void invoke<PinTabs>("select_pin_tab", { id }).then(persist).catch(reload);
});

tabsEl.addEventListener("dblclick", (event) => {
  const id = tabOf(event.target)?.dataset.id;
  if (id) {
    event.preventDefault();
    openMenu(id);
  }
});

tabsEl.addEventListener(
  "wheel",
  (event) => {
    if (!sideStrip() && Math.abs(event.deltaY) > Math.abs(event.deltaX)) {
      tabsEl.scrollLeft += event.deltaY;
    }
  },
  { passive: true },
);
tabsEl.addEventListener("scroll", reportHitsSoon, { passive: true });

stripEl.addEventListener("contextmenu", (event) => {
  if (event.target === nameEl) {
    return;
  }
  event.preventDefault();
  const id = tabOf(event.target)?.dataset.id;
  if (id) {
    openMenu(id);
  }
});

addEl.addEventListener("click", () => {
  closeMenu();
  void invoke<PinTabs>("add_pin_tab").then(persist).catch(reload);
});

deleteEl.addEventListener("click", () => {
  const id = menuTabId;
  if (!id) {
    return;
  }
  closeMenu();
  void invoke<PinTabs>("remove_pin_tab", { id }).then(persist).catch(reload);
});

nameEl.addEventListener("input", () => {
  const tab = findTab(menuTabId);
  if (tab) {
    saveTab(tab, { name: nameEl.value });
  }
});

nameEl.addEventListener("keydown", (event) => {
  if (event.key === "Enter" && !event.isComposing) {
    event.preventDefault();
    closeMenu();
  }
});

document.addEventListener("keydown", (event) => {
  if (event.key === "Escape" && menuOpen()) {
    event.preventDefault();
    closeMenu();
  }
});

stripEl.addEventListener("mouseenter", () => setHovering(true));
stripEl.addEventListener("mouseleave", () => setHovering(false));

document.addEventListener("mousedown", (event) => {
  const target = event.target;
  if (!(target instanceof Node) || menuEl.contains(target) || tabOf(target)?.dataset.id === menuTabId) {
    return;
  }
  closeMenu();
});

window.addEventListener("blur", () => {
  if (!menuOpen()) {
    return;
  }
  // The first click of a double-click shows that tab's memos, which take the focus.
  if (performance.now() - menuOpenedAt < 600) {
    void getCurrentWindow()
      .setFocus()
      .catch(() => {});
    return;
  }
  closeMenu();
});

paintHue = bindHuePop(menuEl, {
  theme: () => theme,
  hue: () => currentTab()?.hue ?? 48,
  chip: tabFill,
  setHue(hue) {
    const tab = currentTab();
    if (tab) {
      saveTab(tab, { hue });
    }
  },
});

// WebKit can run this before the stylesheets apply; measure again once they do.
window.addEventListener("load", () => {
  shownActiveId = "";
  paint();
});

reload();
if (inTauri()) {
  watchHueSwatches();
  void listen("pin-tabs-changed", reload);
  void listen<string>("pin-strip-edge", (event) => {
    applyEdge(event.payload);
  });
  void invoke<string>("pin_strip_edge")
    .then(applyEdge)
    .catch(() => applyEdge("top"));
  void listen<[string, string]>("pin-tab-aim", (event) => {
    const [id, mode] = event.payload ?? [];
    const wasAiming = lastAim !== null;
    lastAim = id && mode && mode !== "off" ? { id, mode } : null;
    // A memo held over a tab: the strip opens and the tab grows until the memo moves there.
    root.classList.toggle("is-aiming", lastAim !== null);
    applyAim();
    if (lastAim) {
      expand();
    } else if (wasAiming) {
      fitWindow();
      scheduleCollapse();
      reportHitsSoon();
    }
  });
  void getCurrentWindow().listen<[number, number] | null>("window-cursor", (event) => {
    setHovering(event.payload !== null);
  });
}
