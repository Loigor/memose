import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { listen } from "@tauri-apps/api/event";

import { requireEl } from "./dom.ts";
import { bindHuePop } from "./look/hue-pop.ts";
import { paintSurface, tabChip, tabFill, type ThemeName } from "./look/memo-chrome.ts";
import { loadHueSwatches, watchHueSwatches } from "./look/swatches.ts";
import { inTauri } from "./platform.ts";
import { defaultBinds, formatBind, modifierDown, type ShortcutBinds } from "./shortcuts.ts";
import type { PinTab, PinTabHit, PinTabs } from "./types.ts";

type Edge = "top" | "bottom" | "left" | "right";
/** `tabs` and `base` are `long` and `thick` for the tabs alone, without an open menu. */
type StripSize = { long: number; thick: number; tabs: number; base: number };

/**
 * Window thickness for what the strip shows, with room for the pill's shadow (pin-tabs.css has
 * the pill itself). `aim` leaves room for the tab that grows while a memo is held over it.
 */
const THICK = {
  row: { closed: 20, open: 38, aim: 62 },
  side: { closed: 20, open: 162, aim: 202 },
  /** Off the edges it is always open, with room for its shadow on both sides. */
  float: { closed: 168, open: 168, aim: 208 },
};
/** Room for the shadow at each end of the pill. */
const END = 6;
/** Room for the menu's shadow. */
const MENU_ROOM = 16;
/** Gap the menu keeps to the ends of the screen edge. */
const MENU_MARGIN = 8;
const NO_SIZE: StripSize = { long: 0, thick: 0, tabs: 0, base: 0 };
const MENU_FADE = 200;
const OPEN_MS = 140;
const CLOSE_MS = 400;
const COLLAPSE_WAIT = 1000;
/** Pointer travel that turns a press on a tab into a drag. */
const DRAG_START = 5;

const root = document.documentElement;
const stripEl = requireEl(document.querySelector<HTMLElement>("#strip"), "strip");
const rowEl = requireEl(document.querySelector<HTMLElement>("#row"), "row");
const gripEl = requireEl(document.querySelector<HTMLElement>("#grip"), "grip");
const tabsEl = requireEl(document.querySelector<HTMLElement>("#tabs"), "tabs");
const addEl = requireEl(document.querySelector<HTMLButtonElement>("#tab-add"), "tab-add");
const menuEl = requireEl(document.querySelector<HTMLElement>("#tab-menu"), "tab-menu");
const nameEl = requireEl(document.querySelector<HTMLInputElement>("#tab-name"), "tab-name");
const deleteEl = requireEl(document.querySelector<HTMLButtonElement>("#tab-delete"), "tab-delete");
const deleteNoteEl = requireEl(document.querySelector<HTMLElement>("#tab-delete-note"), "tab-delete-note");

let state: PinTabs = { version: 1, activeId: "", tabs: [] };
let theme: ThemeName = "light";
let stripEdge: Edge = "top";
/** Pulled off the edges. It is then drawn like a side strip, `stripEdge` being the side it is on. */
let floating = false;
/** Being moved by hand; Rust moves the window. */
let moving = false;
let swallowClick = false;
let gesture = defaultBinds().gesture;
/** Logical room from the middle of the strip to the ends of the screen edge. */
let room: [number, number] = [Infinity, Infinity];
/** Where the menu starts along the edge, from the middle of the strip. */
let menuAt = 0;
let hovering = false;
let menuTabId: string | null = null;
let menuOpenedAt = 0;
let shownActiveId = "";
let paintHue = () => {};
let collapseTimer: ReturnType<typeof setTimeout> | undefined;
let menuTimer: ReturnType<typeof setTimeout> | undefined;
let shrinkTimer: ReturnType<typeof setTimeout> | undefined;
let hitsTimer: ReturnType<typeof setTimeout> | undefined;
let sentSize = NO_SIZE;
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
    button.title = `${label}\nRight-click to rename, recolor, or delete. Drag to reorder.\n${formatBind(gesture)}-drag moves the whole bar.`;
    button.setAttribute("aria-label", label);
    button.setAttribute("aria-current", String(tab.id === state.activeId));
    button.style.setProperty("--fill", tabFill(theme, tab.hue));
    button.style.setProperty("--chip", tabChip(theme, tab.hue));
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
  const thick = floating ? THICK.float : side ? THICK.side : THICK.row;
  // The row shrinks and scrolls in a window that is too short; this is its full length.
  // Computed sizes keep the fraction that offsetWidth rounds away, and ignore transforms.
  const row = getComputedStyle(rowEl);
  const pill = side
    ? parseFloat(row.height) - tabsEl.clientHeight + tabsEl.scrollHeight
    : parseFloat(row.width) - tabsEl.clientWidth + tabsEl.scrollWidth;
  const tabs = Math.ceil(pill) + END * 2;
  const goal = { long: tabs, thick: thick.closed, tabs, base: thick.closed };
  if (menuOpen()) {
    const [along, away] = side ? [menuEl.offsetHeight, menuEl.offsetWidth] : [menuEl.offsetWidth, menuEl.offsetHeight];
    // The window is centred on the tabs, so it reaches as far on both sides.
    const reach = Math.max(Math.abs(menuAt), Math.abs(menuAt + along)) + MENU_ROOM;
    goal.long = Math.max(tabs, reach * 2);
    goal.thick = thick.open + away + MENU_ROOM;
  } else if (lastAim) {
    goal.thick = thick.aim;
  } else if (root.classList.contains("is-open")) {
    goal.thick = thick.open;
  }
  return goal;
}

function sendSize(size: StripSize) {
  const same = (Object.keys(size) as (keyof StripSize)[]).every((key) => size[key] === sentSize[key]);
  if (!inTauri() || same) {
    return;
  }
  sentSize = size;
  void invoke<[number, number] | null>("set_pin_strip_size", size).then((next) => {
    room = next ?? room;
    if (menuOpen()) {
      placeMenu();
      fitWindow();
    }
    reportHits();
  });
}

/** The window grows before the page does and shrinks after it, so it never cuts a transition. */
function fitWindow() {
  clearTimeout(shrinkTimer);
  const goal = goalSize();
  if (goal.thick >= sentSize.thick) {
    sendSize(goal);
    return;
  }
  sendSize({ ...goal, long: Math.max(goal.long, sentSize.long), thick: sentSize.thick });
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
  placeMenu();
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
function placeMenu() {
  const button = menuTabId === null ? undefined : buttons.get(menuTabId);
  if (!button) {
    return;
  }
  const strip = stripEl.getBoundingClientRect();
  const box = button.getBoundingClientRect();
  const side = sideStrip();
  const along = side ? menuEl.offsetHeight : menuEl.offsetWidth;
  // Beside its tab on a side strip, centred under it on a row, and never off the screen.
  const wanted = side
    ? box.top - (strip.top + strip.height / 2)
    : box.left + box.width / 2 - (strip.left + strip.width / 2) - along / 2;
  const last = room[1] - MENU_MARGIN - along;
  menuAt = Math.round(Math.max(MENU_MARGIN - room[0], Math.min(wanted, last)));
  menuEl.style.setProperty("--at", `${menuAt}px`);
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

/** `value` is an edge, or `float-left` / `float-right` for the side a floating strip looks like. */
function applyEdge(value: string) {
  const float = value.startsWith("float");
  const side = value.replace(/^float-?/, "");
  const next: Edge = side === "bottom" || side === "left" || side === "right" ? side : float ? "left" : "top";
  if (next === stripEdge && float === floating) {
    return;
  }
  const reshaped = float !== floating || !float;
  stripEdge = next;
  floating = float;
  clearTimeout(menuTimer);
  menuTabId = null;
  menuEl.hidden = true;
  menuEl.classList.remove("is-closing");
  // No transitions from the old layout, so the sizes measured below are final.
  root.classList.add("is-switching");
  root.classList.remove("is-hiding");
  root.classList.toggle("is-float", floating);
  root.classList.toggle("is-open", floating || moving);
  root.dataset.edge = next;
  if (reshaped) {
    // The old size is for another shape.
    sentSize = NO_SIZE;
  }
  fitWindow();
  root.classList.remove("is-switching");
  if (reshaped && moving && !matchMedia("(prefers-reduced-motion: reduce)").matches) {
    rowEl.animate(
      [
        { opacity: 0.3, transform: "scale(0.94)" },
        { opacity: 1, transform: "none" },
      ],
      { duration: 160, easing: "ease-out" },
    );
  }
  reportHitsSoon();
}

/** The bar is in the hand, or was just let go. */
function setMoving(on: boolean) {
  moving = on;
  root.classList.toggle("is-moving", on);
  if (on) {
    expand();
    return;
  }
  // Same size in a new place: ask again for the room around it.
  sentSize = NO_SIZE;
  fitWindow();
  scheduleCollapse();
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
    if (floating || moving || hovering || menuOpen() || lastAim || drag?.moved || !root.classList.contains("is-open")) {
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

/** The gesture that moves a memo moves the bar too; the grip of a floating bar needs no key. */
stripEl.addEventListener(
  "pointerdown",
  (event) => {
    swallowClick = false;
    if (event.button !== 0 || !(event.target instanceof Node) || menuEl.contains(event.target)) {
      return;
    }
    if (!modifierDown(gesture, event) && !gripEl.contains(event.target)) {
      return;
    }
    event.preventDefault();
    event.stopPropagation();
    // This press never selects a tab, also when the bar stays where it is.
    swallowClick = true;
    closeMenu();
    void invoke("begin_strip_drag").catch(() => {});
  },
  { capture: true },
);
for (const type of ["click", "dblclick"]) {
  stripEl.addEventListener(
    type,
    (event) => {
      // A click from the keyboard has no press before it.
      if (swallowClick && (event as MouseEvent).detail > 0) {
        event.preventDefault();
        event.stopPropagation();
      }
    },
    { capture: true },
  );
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
  // Control-click is a right-click on a Mac, but Control may be the gesture.
  if (id && !swallowClick) {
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
  void listen<boolean>("pin-strip-moving", (event) => {
    setMoving(event.payload);
  });
  const useBinds = (binds: ShortcutBinds) => {
    gesture = binds.gesture;
    paint();
  };
  void listen<ShortcutBinds>("shortcuts-changed", (event) => useBinds(event.payload));
  void invoke<ShortcutBinds>("get_shortcuts")
    .then(useBinds)
    .catch(() => {});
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
