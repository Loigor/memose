import { expect, test } from "@playwright/test";

import { editorText, invokedCmds, openPinned } from "./helpers";
import { emitEvent, getNotes, harnessSeedNotes, type NoteSeed } from "./tauri-harness";

function stackNotes(): { host: NoteSeed; guests: NoteSeed[] } {
  const host: NoteSeed = {
    id: "host-1",
    content: "# Host memo\nPinned body",
    pinned: true,
    updatedAt: Date.now(),
  };
  const guests: NoteSeed[] = [
    { id: "guest-1", content: "# Guest one", stackHost: "host-1", updatedAt: Date.now() - 10 },
    { id: "guest-2", content: "# Guest two", stackHost: "guest-1", updatedAt: Date.now() - 20 },
  ];
  return { host, guests };
}

test("pinned window loads host content from the pin query", async ({ page }) => {
  const { host, guests } = stackNotes();
  await openPinned(page, "host-1", { notes: [host, ...guests] });
  await expect.poll(() => editorText(page.locator("#blocks .md-lines, #blocks textarea").first())).toMatch(/Host memo/);
  await expect(page.locator("#note-title")).toContainText("Host memo");
});

test("stacked guests render under the host", async ({ page }) => {
  const { host, guests } = stackNotes();
  await openPinned(page, "host-1", { notes: [host, ...guests] });
  await expect(page.locator(".stack-note")).toHaveCount(2);
  await expect(page.locator(".stack-note[data-id='guest-1']")).toContainText("Guest one");
  await expect(page.locator(".stack-note[data-id='guest-2']")).toContainText("Guest two");
});

test("a refused offline-only change of a stacked memo shows who really sees it", async ({ page }) => {
  const { host, guests } = stackNotes();
  await openPinned(page, "host-1", {
    notes: [host, ...guests.map((guest) => ({ ...guest, visibility: "PUBLIC" }))],
    audienceError: "A file could not be fetched.",
  });
  const section = page.locator(".stack-note[data-id='guest-1']");
  await expect(section.locator(".visibility-label")).toHaveText("Public");
  await section.locator(".visibility-label").click();
  await section.locator(".audience-choice", { hasText: "Offline Private" }).click();
  await expect(section.locator(".note-sync")).toHaveAttribute("title", "A file could not be fetched.");
  await expect(section.locator(".visibility-label")).toHaveText("Public");
});

test("fold toggle collapses the host memo", async ({ page }) => {
  const { host, guests } = stackNotes();
  await openPinned(page, "host-1", { notes: [host, ...guests] });
  await page.locator("#fold-toggle").click();
  await expect.poll(async () => invokedCmds(page)).toContain("set_collapsed");
  await expect(page.locator("#fold-toggle")).toHaveAttribute("aria-pressed", "true");
  await page.mouse.move(0, 0);
  await page.locator("#fold-toggle").hover();
  await page.locator("#fold-toggle").click();
  await expect(page.locator("#fold-toggle")).toHaveAttribute("aria-pressed", "false");
  await expect(page.locator("html")).not.toHaveClass(/collapsed/);
});

test("joining a third guest auto-folds the stack", async ({ page }) => {
  const { host, guests } = stackNotes();
  await openPinned(page, "host-1", { notes: [host, ...guests] });
  await expect(page.locator(".stack-note")).toHaveCount(2);
  const third = { id: "guest-3", content: "# Guest three", stackHost: "guest-2", updatedAt: Date.now() - 30 };
  // The backend folds every memo of a large stack when one joins.
  await harnessSeedNotes(
    page,
    [host, ...guests, third].map((note) => ({ ...note, collapsed: true })),
  );
  await emitEvent(page, "stack-changed");
  await expect(page.locator(".stack-note")).toHaveCount(3);
  await expect(page.locator("html")).toHaveClass(/collapsed/);
});

test("undo in a large stack leaves the other memos open", async ({ page }) => {
  const { host, guests } = stackNotes();
  const third = { id: "guest-3", content: "# Guest three", stackHost: "guest-2", updatedAt: Date.now() - 30 };
  await openPinned(page, "host-1", { notes: [host, ...guests, third], settings: { confirmDelete: false } });
  await expect(page.locator(".stack-note")).toHaveCount(3);
  const guest = page.locator(".stack-note[data-id='guest-3']");
  await guest.locator(".memo-menu-toggle").click();
  await guest.locator(".delete-note").click();
  await expect(page.locator(".stack-note")).toHaveCount(2);
  await page.locator(".undo-toast button").click();
  await expect(page.locator(".stack-note")).toHaveCount(3);
  await expect(page.locator("html")).not.toHaveClass(/collapsed/);
  await expect(page.locator(".stack-note.is-bar")).toHaveCount(0);
});

test("theme and hue controls persist look on a pinned stack", async ({ page }) => {
  const { host, guests } = stackNotes();
  await openPinned(page, "host-1", { notes: [host, ...guests] });
  await page.locator("#memo-menu-toggle").click();
  await page.locator("#color-toggle").click();
  await expect(page.locator("#color-pop")).toBeVisible();
  await page.locator("#hue-slider").fill("200");
  await expect.poll(async () => invokedCmds(page)).toContain("save_look");
  await page.locator("#hue-add").click();
  await expect.poll(async () => invokedCmds(page)).toContain("save_hue_swatches");
  await expect(page.locator("#hue-slots .hue-slot").first()).not.toHaveCSS("background-color", "rgba(0, 0, 0, 0)");
});

test("deleting a stacked guest removes it from the chain", async ({ page }) => {
  const { host, guests } = stackNotes();
  await openPinned(page, "host-1", { notes: [host, ...guests] });
  const guest = page.locator(".stack-note[data-id='guest-2']");
  await guest.locator(".memo-menu-toggle").click();
  await guest.locator(".delete-note").click();
  await guest.locator(".delete-yes").click();
  await expect.poll(async () => invokedCmds(page)).toContain("delete_note");
  await expect(page.locator(".stack-note[data-id='guest-2']")).toHaveCount(0);
});

test("undo puts a deleted stacked memo back in its place", async ({ page }) => {
  const { host, guests } = stackNotes();
  await openPinned(page, "host-1", { notes: [host, ...guests], settings: { confirmDelete: false } });
  const order = () => page.locator(".stack-note").evaluateAll((all) => all.map((el) => (el as HTMLElement).dataset.id));
  await expect.poll(order).toEqual(guests.map((guest) => guest.id));
  const guest = page.locator(".stack-note[data-id='guest-1']");
  await guest.locator(".stack-blocks .md-lines").first().click();
  await page.keyboard.press("End");
  await page.keyboard.type(" typed last");
  await guest.locator(".memo-menu-toggle").click();
  await guest.locator(".delete-note").click();
  await expect.poll(order).toEqual(guests.slice(1).map((item) => item.id));
  await page.locator(".undo-toast button").click();
  await expect(page.locator(".undo-toast")).toBeHidden();
  await expect.poll(order).toEqual(guests.map((item) => item.id));
  await expect(guest.locator(".stack-blocks")).toContainText("typed last");
});

test("a deleted pinned memo leaves only Undo, which brings it back", async ({ page }) => {
  await openPinned(page, "pin-1", {
    windowLabel: "pin-pin-1",
    notes: [{ id: "pin-1", content: "# Pinned\nbody", pinned: true, updatedAt: Date.now() }],
    settings: { confirmDelete: false },
  });
  await expect(page.locator("#card .md-lines").first()).toContainText("body");
  await page.locator("#memo-menu-toggle").click();
  await page.locator("#delete-note").click();
  await expect(page.locator(".undo-toast")).toContainText("Memo deleted");
  await expect(page.locator("#card")).toBeHidden();
  await page.locator(".undo-toast button").click();
  await expect(page.locator("#card")).toBeVisible();
  await expect(page.locator(".undo-toast")).toBeHidden();
  await expect(page.locator("#card .md-lines").first()).toContainText("body");
  await expect.poll(async () => (await getNotes(page)).map((note) => note.id)).toEqual(["pin-1"]);
});

test("the memo that takes over a deleted memo's window offers Undo", async ({ page }) => {
  await openPinned(page, "below", {
    notes: [
      { id: "top", content: "top", pinned: true, updatedAt: Date.now() },
      { id: "below", content: "below", pinned: true, updatedAt: Date.now() },
    ],
    deletedAbove: { id: "top", child: "below" },
  });
  await page.locator(".undo-toast button").click();
  await expect.poll(async () => (await getNotes(page)).find((note) => note.id === "below")?.stackHost).toBe("top");
});

/** Changes a stacked memo the way a sync pull does: new text in the store, then the event. */
async function pullGuest(page: import("@playwright/test").Page, id: string, content: string) {
  const notes = (await getNotes(page)).map((note) => (note.id === id ? { ...note, content } : note));
  await harnessSeedNotes(page, notes as NoteSeed[]);
  await emitEvent(page, "notes-changed");
}

test("text pulled for a stacked memo is shown, and typing builds on it", async ({ page }) => {
  const { host, guests } = stackNotes();
  await openPinned(page, "host-1", { notes: [host, ...guests] });
  const guest = page.locator(".stack-note[data-id='guest-1']");
  const field = guest.locator(".stack-blocks .md-lines").first();
  await field.click();
  await page.keyboard.press("End");
  await pullGuest(page, "guest-1", "# Guest one\nfrom the server");
  await expect.poll(() => editorText(field)).toBe("# Guest one\nfrom the server");
  await expect(guest.locator(".note-title")).toHaveText("Guest one");
  // The cursor stays where it was, at the end of the first line, so typing goes on at once.
  await expect(field).toBeFocused();
  await page.keyboard.type(" plus mine");
  const stored = async () => (await getNotes(page)).find((note) => note.id === "guest-1")?.content;
  await expect.poll(stored).toBe("# Guest one plus mine\nfrom the server");
  await expect.poll(() => editorText(field)).toBe("# Guest one plus mine\nfrom the server");
});

test("a reload does not disturb text being typed in a stacked memo", async ({ page }) => {
  const { host, guests } = stackNotes();
  await openPinned(page, "host-1", { notes: [host, ...guests] });
  const field = page.locator(".stack-note[data-id='guest-1'] .stack-blocks .md-lines").first();
  const stored = async () => (await getNotes(page)).find((note) => note.id === "guest-1")?.content;
  await field.click();
  await page.keyboard.press("End");
  await page.keyboard.type(" typed");
  // A reload while the save is still waiting keeps the typed text, and the save goes through.
  await emitEvent(page, "notes-changed");
  await expect.poll(stored).toBe("# Guest one typed");
  await expect.poll(() => editorText(field)).toBe("# Guest one typed");
  // The store trims a new last line. Its echo must not take that line away.
  await page.keyboard.press("Enter");
  await expect.poll(async () => (await invocationsOf(page, "save_edit")).length).toBeGreaterThan(1);
  await emitEvent(page, "notes-changed");
  await page.waitForTimeout(100);
  await page.keyboard.type("next");
  await expect.poll(stored).toBe("# Guest one typed\nnext");
  // Emptied to be written again: the old text does not come back.
  await page.keyboard.press("ControlOrMeta+A");
  await page.keyboard.press("Backspace");
  await page.waitForTimeout(400);
  await emitEvent(page, "notes-changed");
  await page.waitForTimeout(100);
  expect(await editorText(field)).toBe("");
});

test("text pulled for a stacked memo in preview updates the preview", async ({ page }) => {
  const { host, guests } = stackNotes();
  await openPinned(page, "host-1", { notes: [host, ...guests] });
  const guest = page.locator(".stack-note[data-id='guest-1']");
  await guest.locator(".memo-menu-toggle").click();
  await guest.locator(".mode-toggle").click();
  await expect(guest.locator(".stack-preview h1")).toHaveText("Guest one");
  await pullGuest(page, "guest-1", "# Renamed");
  await expect(guest.locator(".stack-preview h1")).toHaveText("Renamed");
  await expect(guest.locator(".note-title")).toHaveText("Renamed");
});

test("a stacked memo in conflict shows both versions and takes the choice", async ({ page }) => {
  const { host, guests } = stackNotes();
  guests[0] = {
    ...guests[0],
    content: "# Guest one\nmine",
    syncState: "conflict",
    serverContent: "# Guest one\ntheirs",
  };
  await openPinned(page, "host-1", { notes: [host, ...guests] });
  const section = page.locator(".stack-note[data-id='guest-1']");
  await expect(section.locator(".conflict-side[data-side='local'] .conflict-line")).toHaveText(["mine"]);
  await expect(section.locator(".conflict-side[data-side='remote'] .conflict-line")).toHaveText(["theirs"]);
  await expect(page.locator(".conflict:visible")).toHaveCount(1);
  await section.locator(".conflict-remote").click();
  await expect(section.locator(".conflict")).toBeHidden();
  await expect(section.locator(".stack-blocks")).toContainText("theirs");
  await expect(section.locator(".stack-blocks")).not.toContainText("mine");
});

test("every open memo in a stack has its own title and menu", async ({ page }) => {
  const { host, guests } = stackNotes();
  await openPinned(page, "host-1", { notes: [host, ...guests] });
  await expect(page.locator(".note-title")).toHaveText(["Host memo", "Guest one", "Guest two"]);
  const guest = page.locator(".stack-note[data-id='guest-1']");
  await guest.locator(".memo-menu-toggle").click();
  await guest.locator(".theme-toggle").click();
  await expect(guest.locator(".theme-toggle")).toHaveText("Light theme");
  await guest.locator(".color-toggle").click();
  await expect(guest.locator(".color-pop")).toBeVisible();
  await page.locator("#memo-menu-toggle").click();
  await expect(guest.locator(".memo-menu")).toBeHidden();
  await expect(page.locator("#memo-menu")).toBeVisible();
});

test("a stacked coder memo keeps its own language", async ({ page }) => {
  const { host, guests } = stackNotes();
  guests[0] = { ...guests[0], content: "fn main() {\n    let x = 1;\n}", coder: true, codeLang: "rust" };
  await openPinned(page, "host-1", { notes: [host, ...guests] });
  const section = page.locator(".stack-note[data-id='guest-1']");
  await expect(section).toHaveAttribute("data-code-lang", "rust");
  await expect(section.locator(".tok-kw", { hasText: "let" })).toBeVisible();
  const format = section.locator(".format-toggle");
  if (!(await format.isVisible())) {
    await section.locator(".memo-menu-toggle").click();
  }
  await format.click();
  await expect(section.locator('.format-pop button[data-format="lang"]')).toContainText("Rust");
  await section.locator('.format-pop button[data-format="lang"]').click();
  await section.locator(".format-pop [data-lang-choice='python']").click();
  await expect(section).toHaveAttribute("data-code-lang", "python");
  await expect(section.locator(".tok-kw", { hasText: "let" })).toHaveCount(0);
  await expect.poll(async () => (await getNotes(page)).find((note) => note.id === "guest-1")?.codeLang).toBe("python");
  await expect(page.locator("#card")).not.toHaveAttribute("data-code-lang");
});

test("cmd/ctrl plus resizes only the stacked memo being edited", async ({ page }) => {
  const { host, guests } = stackNotes();
  await openPinned(page, "host-1", { notes: [host, ...guests] });
  const guest = page.locator(".stack-note[data-id='guest-1']");
  await guest.locator(".md-lines").first().click();
  await page.keyboard.press("ControlOrMeta+=");
  await page.keyboard.press("ControlOrMeta+=");
  await expect(guest.locator(".md-lines").first()).toHaveCSS("font-size", "18px");
  await expect(page.locator("#blocks .md-lines").first()).toHaveCSS("font-size", "16px");
  await expect(page.locator(".stack-note[data-id='guest-2'] .md-lines").first()).toHaveCSS("font-size", "16px");
  await expect.poll(async () => (await getNotes(page)).find((note) => note.id === "guest-1")?.fontStep).toBe(2);
});

function pinnedMemo(): NoteSeed {
  return { id: "solo-1", content: "# Solo memo\nSome body text here", pinned: true, updatedAt: Date.now() };
}

async function invocationsOf(page: import("@playwright/test").Page, cmd: string) {
  return page.evaluate(
    (name) => (window.__memoseHarness?.getInvocations() ?? []).filter((item) => item.cmd === name).map((i) => i.args),
    cmd,
  );
}

/** The window is not the active one, as for a pinned memo the user has not picked yet. */
async function unselect(page: import("@playwright/test").Page) {
  await page.evaluate(() => {
    document.hasFocus = () => false;
    window.dispatchEvent(new Event("blur"));
  });
}

test("dragging a top-bar button moves the memo and does not click it", async ({ page }) => {
  await openPinned(page, "solo-1", { notes: [pinnedMemo()] });
  const fold = page.locator("#fold-toggle");
  await expect(fold).toHaveAttribute("aria-pressed", "false");
  const box = (await fold.boundingBox())!;
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  await page.mouse.down();
  await page.mouse.move(box.x + box.width / 2 + 12, box.y + box.height / 2 + 6, { steps: 3 });
  await page.mouse.up();
  await expect.poll(async () => invokedCmds(page)).toContain("begin_memo_drag");
  expect(await invokedCmds(page)).not.toContain("set_collapsed");
  await expect(fold).toHaveAttribute("aria-pressed", "false");
});

test("a top-bar button pressed in place still clicks", async ({ page }) => {
  await openPinned(page, "solo-1", { notes: [pinnedMemo()] });
  await page.locator("#fold-toggle").click();
  await expect.poll(async () => invokedCmds(page)).toContain("set_collapsed");
  expect(await invokedCmds(page)).not.toContain("begin_memo_drag");
});

test("an unselected pinned memo moves when dragged by its text", async ({ page }) => {
  await openPinned(page, "solo-1", { notes: [pinnedMemo()] });
  const text = page.locator("#blocks .md-lines").first();
  await expect.poll(() => editorText(text)).toMatch(/Some body text/);
  await unselect(page);
  const box = (await text.boundingBox())!;
  await page.mouse.move(box.x + 40, box.y + box.height / 2);
  await page.mouse.down();
  await page.mouse.move(box.x + 90, box.y + box.height / 2 + 4, { steps: 4 });
  await page.mouse.up();
  await expect.poll(async () => invokedCmds(page)).toContain("begin_memo_drag");
  expect(await page.evaluate(() => window.getSelection()?.toString() ?? "")).toBe("");
});

test("a click on an unselected pinned memo puts the caret in its text", async ({ page }) => {
  await openPinned(page, "solo-1", { notes: [pinnedMemo()] });
  const text = page.locator("#blocks .md-lines").first();
  await expect.poll(() => editorText(text)).toMatch(/Some body text/);
  await unselect(page);
  const box = (await text.boundingBox())!;
  await page.mouse.click(box.x + 40, box.y + box.height - 6);
  expect(await invokedCmds(page)).not.toContain("begin_memo_drag");
  await expect.poll(() => page.evaluate(() => document.activeElement?.classList.contains("md-lines"))).toBe(true);
});

test("a pinned memo that is not being edited is 30 points more transparent", async ({ page }) => {
  await openPinned(page, "solo-1", { notes: [{ ...pinnedMemo(), opacity: 90 }] });
  const alpha = () =>
    page.locator("#card").evaluate((card) => {
      const probe = document.createElement("div");
      probe.style.color = getComputedStyle(card).backgroundColor;
      document.body.append(probe);
      const canvas = document.createElement("canvas").getContext("2d")!;
      canvas.fillStyle = getComputedStyle(probe).color;
      canvas.fillRect(0, 0, 1, 1);
      probe.remove();
      return Math.round((canvas.getImageData(0, 0, 1, 1).data[3] / 255) * 100);
    });
  await page.locator("#blocks .md-lines").first().click();
  await expect(page.locator("#card")).toHaveClass(/is-editing/);
  await expect.poll(alpha).toBe(90);
  await unselect(page);
  await expect(page.locator("#card")).not.toHaveClass(/is-editing/);
  await expect.poll(alpha).toBe(60);
});

test("resize bands hug the card edge and leave the outer gutter alone", async ({ page }) => {
  await openPinned(page, "solo-1", { notes: [pinnedMemo()] });
  const width = page.viewportSize()!.width;
  // Outer gutter, well above the card: no resize.
  await page.mouse.click(width / 2, 4);
  expect(await invocationsOf(page, "begin_corner_resize")).toEqual([]);
  // Just above the card's top edge: resize from the top.
  await page.mouse.move(width / 2, 20);
  await page.mouse.down();
  await page.mouse.up();
  await expect
    .poll(() => invocationsOf(page, "begin_corner_resize"))
    .toContainEqual(expect.objectContaining({ edge: "n" }));
  // The header just inside the card drags instead.
  await page.mouse.move(width / 2, 34);
  await page.mouse.down();
  await page.mouse.up();
  await expect.poll(async () => invokedCmds(page)).toContain("begin_memo_drag");
});

/** Counts the context menus that would open; call after the page's own handlers are in place. */
async function countMenus(page: import("@playwright/test").Page) {
  await page.evaluate(() => {
    const counter = window as unknown as { menus: number };
    counter.menus = 0;
    document.addEventListener("contextmenu", (event) => {
      if (!event.defaultPrevented) {
        counter.menus += 1;
      }
    });
  });
  return () => page.evaluate(() => (window as unknown as { menus: number }).menus);
}

test("the gesture key and a right-button drag resize the memo from the nearest side", async ({ page }) => {
  await openPinned(page, "solo-1", { notes: [pinnedMemo()] });
  const text = page.locator("#blocks .md-lines").first();
  await expect.poll(() => editorText(text)).toMatch(/Some body text/);
  const menus = await countMenus(page);
  const { width, height } = page.viewportSize()!;
  const press = async (x: number, y: number) => {
    await page.mouse.move(x, y);
    await page.mouse.down({ button: "right" });
    await page.mouse.up({ button: "right" });
  };
  const edges = async () => (await invocationsOf(page, "begin_corner_resize")).map((args) => args?.edge);

  // Without the key a right-click is a right-click.
  const box = (await text.boundingBox())!;
  await press(box.x + 40, box.y + box.height / 2);
  expect(await edges()).toEqual([]);
  expect(await menus()).toBe(1);

  await page.keyboard.down("Alt");
  await press(box.x + 40, box.y + 12);
  await expect.poll(edges).toEqual(["nw"]);
  await press(width - 50, height / 2);
  await expect.poll(edges).toEqual(["nw", "e"]);
  await press(width - 50, height - 60);
  await expect.poll(edges).toEqual(["nw", "e", "se"]);
  await press(width / 2, height - 60);
  await expect.poll(edges).toEqual(["nw", "e", "se", "s"]);
  await page.keyboard.up("Alt");

  expect(await invocationsOf(page, "begin_corner_resize")).toContainEqual(expect.objectContaining({ button: "right" }));
  expect(await invokedCmds(page)).not.toContain("begin_memo_drag");
  expect(await menus()).toBe(1);
});

test("a folded memo only resizes sideways with the gesture key", async ({ page }) => {
  await openPinned(page, "solo-1", { notes: [pinnedMemo()] });
  // Folded under the pointer it stays shut; entering a folded memo would open it for a look.
  await page.locator("#fold-toggle").click();
  await expect(page.locator("#fold-toggle")).toHaveAttribute("aria-pressed", "true");
  const box = (await page.locator("#card > header").boundingBox())!;
  await page.keyboard.down("Alt");
  await page.mouse.move(box.x + box.width / 2 + 20, box.y + box.height / 2);
  await page.mouse.down({ button: "right" });
  await page.mouse.up({ button: "right" });
  await page.keyboard.up("Alt");
  await expect
    .poll(() => invocationsOf(page, "begin_corner_resize"))
    .toEqual([expect.objectContaining({ edge: "e", button: "right" })]);
});

test("a save in another memo does not reload this pinned window", async ({ page }) => {
  await openPinned(page, "solo-1", {
    notes: [pinnedMemo(), { id: "other-1", content: "# Other", pinned: true, updatedAt: Date.now() }],
  });
  await expect.poll(() => editorText(page.locator("#blocks .md-lines").first())).toMatch(/Some body text/);
  const before = (await invocationsOf(page, "get_note")).length;
  await emitEvent(page, "notes-changed", "other-1");
  await page.waitForTimeout(150);
  expect((await invocationsOf(page, "get_note")).length).toBe(before);
  await emitEvent(page, "notes-changed", "solo-1");
  await expect.poll(async () => (await invocationsOf(page, "get_note")).length).toBeGreaterThan(before);
});

test("the reload after a save leaves the caret where the user moved it", async ({ page }) => {
  await openPinned(page, "solo-1", { notes: [pinnedMemo()] });
  const field = page.locator("#blocks .md-lines").first();
  await expect.poll(() => editorText(field)).toMatch(/Some body text/);
  await page.locator("#blocks .md-row").nth(1).click();
  await page.keyboard.press("End");
  await page.keyboard.type("!");
  await expect.poll(async () => (await getNotes(page)).find((note) => note.id === "solo-1")?.content).toMatch(/here!$/);
  // The save's echo arrives, and the user moves the caret before its reload lands.
  await page.evaluate(() => {
    window.__memoseHarness?.emit("notes-changed", "solo-1");
    const row = document.querySelectorAll("#blocks .md-row")[1]!;
    const text = document.createTreeWalker(row, NodeFilter.SHOW_TEXT).nextNode()!;
    getSelection()!.collapse(text, 0);
  });
  await page.waitForTimeout(150);
  await page.keyboard.type("Z");
  await expect.poll(() => editorText(field)).toBe("# Solo memo\nZSome body text here!");
});

test("a pinned window in a dark app never paints a light frame", async ({ page }) => {
  await page.addInitScript(() => {
    const seen: string[] = [];
    (globalThis as { __memoseAppTheme?: string; __themesSeen?: string[] }).__memoseAppTheme = "dark";
    (globalThis as { __themesSeen?: string[] }).__themesSeen = seen;
    new MutationObserver(() => {
      const theme = document.documentElement.dataset.theme;
      if (theme && seen.at(-1) !== theme) {
        seen.push(theme);
      }
    }).observe(document, { attributes: true, subtree: true, attributeFilter: ["data-theme"] });
  });
  await openPinned(page, "solo-1", { notes: [pinnedMemo()], theme: "dark" });
  await expect(page.locator("html")).not.toHaveClass(/memo-loading/);
  await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");
  expect(await page.evaluate(() => (globalThis as { __themesSeen?: string[] }).__themesSeen)).toEqual(["dark"]);
});

test("the hue slider shows the paper colours the memo takes, in its theme", async ({ page }) => {
  await openPinned(page, "solo-1", { theme: "dark", notes: [{ ...pinnedMemo(), hueDark: 150 }] });
  const slider = page.locator("#hue-slider");
  const track = () => slider.evaluate((el) => el.style.getPropertyValue("--track"));
  const rgb = (css: string) =>
    page.evaluate((value) => {
      const canvas = document.createElement("canvas").getContext("2d")!;
      canvas.fillStyle = value;
      canvas.fillRect(0, 0, 1, 1);
      return [...canvas.getImageData(0, 0, 1, 1).data].slice(0, 3).join(",");
    }, css);
  await page.locator("#memo-menu-toggle").click();
  await page.locator("#color-toggle").click();
  await expect(page.locator("#color-pop")).toBeVisible();
  // Dark: the track is drawn from dark papers, and the thumb is this memo's paper.
  expect(await track()).toContain("oklch(0.31 0.06");
  const thumb = await slider.evaluate((el) => el.style.getPropertyValue("--thumb"));
  const card = await page.locator("#card").evaluate((el) => getComputedStyle(el).getPropertyValue("--paper"));
  expect(await rgb(thumb)).toBe(await rgb(card));
  // Light: the track switches to the light papers.
  await expect(page.locator("#theme-toggle")).toHaveText("Light theme");
  await page.locator("#theme-toggle").click();
  await expect(page.locator("html")).toHaveAttribute("data-theme", "light");
  await expect(page.locator("#theme-toggle")).toHaveText("Dark theme");
  await expect.poll(track).toContain("100% 86%)");
});

test("the far end of the hue slider gives greys, then the default paper", async ({ page }) => {
  await openPinned(page, "solo-1", { theme: "dark", notes: [{ ...pinnedMemo(), hueDark: 150 }] });
  await page.locator("#memo-menu-toggle").click();
  await page.locator("#color-toggle").click();
  const slider = page.locator("#hue-slider");
  const max = Number(await slider.getAttribute("max"));
  const saved = async () => (await getNotes(page)).find((note) => note.id === "solo-1")?.hueDark;
  await slider.fill("367");
  await expect.poll(saved).toBe(360);
  await expect
    .poll(() => page.locator("#card").evaluate((el) => getComputedStyle(el).getPropertyValue("--paper")))
    .toMatch(/oklch\(0\.44 /);
  await slider.fill(String(max));
  await expect.poll(saved).toBeNull();
  await expect
    .poll(() => page.locator("#card").evaluate((el) => getComputedStyle(el).getPropertyValue("--paper").trim()))
    .toBe("#25282c");
  // Opened again, the thumb sits on the default at the far end.
  await expect(slider).toHaveValue(/^4[12]\d$/);
});
