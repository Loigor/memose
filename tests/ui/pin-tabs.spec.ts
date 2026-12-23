import { expect, test, type Page } from "@playwright/test";

import { invokedCmds, openPinTabs } from "./helpers";
import { emitEvent, getInvocations, waitForListener } from "./tauri-harness";

const tabs = {
  version: 1,
  activeId: "tab-work",
  tabs: [
    { id: "tab-work", name: "Work", hue: 210, notes: [{ id: "note-1" }] },
    { id: "tab-home", name: "Home", hue: 40, notes: [] },
  ],
};

/** The last window size the page asked for. */
async function stripSize(page: Page): Promise<{ long: number; thick: number } | undefined> {
  const last = (await getInvocations(page)).filter((item) => item.cmd === "set_pin_strip_size").at(-1);
  return last?.args as { long: number; thick: number } | undefined;
}

test("closed strip shows a pill of tab colours", async ({ page }) => {
  await openPinTabs(page, { pinTabs: tabs });
  await expect(page.locator(".pin-tab")).toHaveCount(2);
  await expect(page.locator("#row")).toHaveCSS("height", "16px");
  await expect(page.locator(".pin-tab-label").first()).toHaveCSS("opacity", "0");
  await expect(page.locator(".pin-tab[aria-current='true']")).toHaveText("Work");
  await expect(page.locator("html")).not.toHaveClass(/is-open/);
});

test("the window is only as big as what the strip shows", async ({ page }) => {
  await openPinTabs(page, { pinTabs: tabs });
  await expect.poll(async () => (await stripSize(page))?.thick).toBe(20);
  const closed = (await stripSize(page))!;
  const pill = (await page.locator("#row").boundingBox())!;
  expect(closed.long).toBe(Math.ceil(pill.width) + 12);

  await page.locator("#strip").hover();
  await expect.poll(async () => await stripSize(page)).toMatchObject({ long: closed.long, thick: 38 });
  await page.locator(".pin-tab").first().click({ button: "right" });
  await expect.poll(async () => (await stripSize(page))?.thick).toBeGreaterThan(150);
  await page.keyboard.press("Escape");
  await expect.poll(async () => await stripSize(page)).toMatchObject({ long: closed.long, thick: 38 });
});

test("many tabs keep their names and scroll", async ({ page }) => {
  const many = Array.from({ length: 20 }, (_, i) => ({ id: `t${i}`, name: `Project ${i + 1}`, hue: 40, notes: [] }));
  await openPinTabs(page, { pinTabs: { version: 1, activeId: "t19", tabs: many } });
  await page.locator("#strip").hover();
  // The window asks for the full length; the screen decides how much it gets.
  await expect.poll(async () => (await stripSize(page))?.long).toBeGreaterThan(1200);
  await expect(page.locator(".pin-tab").last()).toBeInViewport({ ratio: 0.98 });
  await expect(page.locator("#tab-add")).toBeInViewport({ ratio: 0.98 });
});

for (const edge of ["left", "right"]) {
  test(`${edge} strip lists names on one line and fits its menu`, async ({ page }) => {
    await openPinTabs(page, { pinTabs: tabs, settings: { pinTabEdge: edge } });
    await expect(page.locator("html")).toHaveAttribute("data-edge", edge);
    await expect(page.locator("#row")).toHaveCSS("width", "16px");
    // Rows keep their height when the strip opens, so nothing moves under the pointer.
    const closed = (await stripSize(page))!.long;
    await page.locator(".pin-tab", { hasText: "Work" }).hover();
    await expect(page.locator("#row")).toHaveCSS("width", "156px");
    const tab = page.locator(".pin-tab", { hasText: "Work" });
    await expect(tab).toHaveCSS("writing-mode", "horizontal-tb");
    await expect(tab).toHaveCSS("height", "24px");
    expect((await stripSize(page))!.long).toBe(closed);
    await tab.click({ button: "right" });
    const menu = (await page.locator("#tab-menu").boundingBox())!;
    const thick = (await stripSize(page))!.thick;
    const viewport = page.viewportSize()!;
    const reach = edge === "left" ? menu.x + menu.width : viewport.width - menu.x;
    expect(reach).toBeLessThanOrEqual(thick);
  });
}

test("window-cursor over the strip expands it", async ({ page }) => {
  await openPinTabs(page, { pinTabs: tabs });
  await emitEvent(page, "window-cursor", [24, 6]);
  await expect(page.locator("html")).toHaveClass(/is-open/);
  await emitEvent(page, "window-cursor", null);
  await expect(page.locator("html")).not.toHaveClass(/is-hiding/);
  const left = Date.now();
  await expect(page.locator("html")).toHaveClass(/is-hiding/);
  expect(Date.now() - left).toBeGreaterThanOrEqual(900);
});

test("hover expands the strip and + adds a tab", async ({ page }) => {
  await openPinTabs(page, { pinTabs: tabs });
  await page.locator("#strip").hover();
  await expect(page.locator("html")).toHaveClass(/is-open/);
  await page.locator("#tab-add").click();
  await expect.poll(async () => invokedCmds(page)).toContain("add_pin_tab");
  await expect(page.locator(".pin-tab")).toHaveCount(3);
  await expect(page.locator(".pin-tab").nth(2)).toHaveText("Tab #3");
});

test("clicking a tab selects it", async ({ page }) => {
  await openPinTabs(page, { pinTabs: tabs });
  await page.locator(".pin-tab", { hasText: "Home" }).click();
  await expect.poll(async () => invokedCmds(page)).toContain("select_pin_tab");
  await expect(page.locator(".pin-tab[aria-current='true']")).toHaveText("Home");
});

test("double-click opens rename and hue picker", async ({ page }) => {
  await openPinTabs(page, { pinTabs: tabs });
  await page.locator(".pin-tab", { hasText: "Work" }).dblclick();
  await expect(page.locator("#tab-menu")).toBeVisible();
  await page.locator("#tab-name").fill("Desk");
  await expect.poll(async () => invokedCmds(page)).toContain("update_pin_tab");
  await page.locator(".hue-slider").fill("12");
  await expect.poll(async () => invokedCmds(page)).toContain("update_pin_tab");
});

test("right-click opens the options without selecting the tab", async ({ page }) => {
  await openPinTabs(page, { pinTabs: tabs });
  await page.locator(".pin-tab", { hasText: "Home" }).click({ button: "right" });
  await expect(page.locator("#tab-menu")).toBeVisible();
  await expect(page.locator("#tab-name")).toHaveValue("Home");
  await expect(page.locator("#tab-name")).toBeFocused();
  expect(await invokedCmds(page)).not.toContain("select_pin_tab");
  await page.keyboard.press("Escape");
  await expect(page.locator("#tab-menu")).toBeHidden();
});

test("a slow backend does not eat typed letters", async ({ page }) => {
  await openPinTabs(page, { pinTabs: tabs });
  await page.locator(".pin-tab", { hasText: "Work" }).click({ button: "right" });
  await page.evaluate(() => {
    const internals = (window as unknown as { __TAURI_INTERNALS__: { invoke: (...a: unknown[]) => Promise<unknown> } })
      .__TAURI_INTERNALS__;
    const invoke = internals.invoke;
    internals.invoke = async (...args) => {
      const answer = await invoke(...args);
      await new Promise((resolve) => setTimeout(resolve, 80));
      return answer;
    };
  });
  await page.locator("#tab-name").pressSequentially("Customer work", { delay: 40 });
  await page.waitForTimeout(250);
  await expect(page.locator("#tab-name")).toHaveValue("Customer work");
  await expect(page.locator(".pin-tab").first()).toHaveText("Customer work");
});

test("deleting a tab says where its memos go", async ({ page }) => {
  await openPinTabs(page, { pinTabs: tabs });
  await page.locator(".pin-tab", { hasText: "Work" }).click({ button: "right" });
  await expect(page.locator("#tab-delete")).toHaveText(/Delete tab\s*Memos move to Home/);
  await page.locator("#tab-delete").click();
  await expect(page.locator(".pin-tab")).toHaveCount(1);
  await expect(page.locator(".pin-tab[aria-current='true']")).toHaveText("Home");
  await expect(page.locator("#tab-menu")).toBeHidden();
  // The last tab stays.
  await page.locator(".pin-tab").click({ button: "right" });
  await expect(page.locator("#tab-delete")).toBeHidden();
});

for (const edge of ["top", "left"]) {
  test(`dragging a tab reorders the ${edge} strip and does not select it`, async ({ page }) => {
    const three = { ...tabs, tabs: [...tabs.tabs, { id: "tab-ideas", name: "Ideas", hue: 120, notes: [] }] };
    await openPinTabs(page, { pinTabs: three, settings: { pinTabEdge: edge } });
    await page.locator(".pin-tab", { hasText: "Ideas" }).hover();
    await expect(page.locator(edge === "top" ? ".pin-tab" : "#row").first()).toHaveCSS(
      edge === "top" ? "height" : "width",
      edge === "top" ? "24px" : "156px",
    );
    const ideas = (await page.locator(".pin-tab", { hasText: "Ideas" }).boundingBox())!;
    const work = (await page.locator(".pin-tab", { hasText: "Work" }).boundingBox())!;
    await page.mouse.move(ideas.x + ideas.width / 2, ideas.y + ideas.height / 2);
    await page.mouse.down();
    await page.mouse.move(work.x + 6, work.y + 6, { steps: 8 });
    await expect(page.locator(".is-dragged")).toHaveText("Ideas");
    await page.mouse.up();
    await expect(page.locator(".pin-tab")).toHaveText(["Ideas", "Work", "Home"]);
    const moves = (await getInvocations(page)).filter((item) => item.cmd === "move_pin_tab");
    expect(moves.map((item) => item.args)).toEqual([{ id: "tab-ideas", index: 0 }]);
    expect(await invokedCmds(page)).not.toContain("select_pin_tab");
    await expect(page.locator(".pin-tab[aria-current='true']")).toHaveText("Work");
  });
}

test("the gesture key drags the bar and never selects the tab under it", async ({ page }) => {
  await openPinTabs(page, { pinTabs: tabs });
  const home = page.locator(".pin-tab", { hasText: "Home" });
  await home.hover();
  await expect(home).toHaveCSS("height", "24px");
  await home.click({ modifiers: ["Alt"] });
  await expect.poll(async () => invokedCmds(page)).toContain("begin_strip_drag");
  expect(await invokedCmds(page)).not.toContain("select_pin_tab");
  await home.click();
  await expect.poll(async () => invokedCmds(page)).toContain("select_pin_tab");
});

test("the bar follows the gesture key from settings", async ({ page }) => {
  await openPinTabs(page, { pinTabs: tabs, shortcuts: { gesture: "Shift" } });
  const home = page.locator(".pin-tab", { hasText: "Home" });
  await expect(home).toHaveAttribute("title", /Shift|⇧/);
  await home.click({ modifiers: ["Shift"] });
  await expect.poll(async () => invokedCmds(page)).toContain("begin_strip_drag");
});

test("pulled off an edge the bar is a small window that stays open", async ({ page }) => {
  await openPinTabs(page, { pinTabs: tabs });
  await waitForListener(page, "pin-strip-moving");
  await expect(page.locator("#grip")).toBeHidden();
  await emitEvent(page, "pin-strip-moving", true);
  await emitEvent(page, "pin-strip-edge", "float-left");
  await expect(page.locator("#row")).toHaveCSS("width", "156px");
  await expect(page.locator("#grip")).toBeVisible();
  await expect.poll(async () => await stripSize(page)).toMatchObject({ thick: 168, base: 168 });
  await emitEvent(page, "pin-strip-moving", false);
  await emitEvent(page, "window-cursor", null);
  await page.waitForTimeout(1200);
  await expect(page.locator("html")).toHaveClass(/is-open/);

  // The grip drags without a key; a tab still selects.
  await page.locator("#grip").click();
  await expect.poll(async () => invokedCmds(page)).toContain("begin_strip_drag");
  await page.locator(".pin-tab", { hasText: "Home" }).click();
  await expect(page.locator(".pin-tab[aria-current='true']")).toHaveText("Home");

  // Attached to an edge it is a bar again, and closes when the pointer leaves.
  await emitEvent(page, "pin-strip-edge", "bottom");
  await expect(page.locator("#grip")).toBeHidden();
  await emitEvent(page, "window-cursor", null);
  await expect(page.locator("#row")).toHaveCSS("height", "16px");
});

for (const side of ["left", "right"]) {
  test(`a floating bar on the ${side} opens its menu inside its window`, async ({ page }) => {
    await openPinTabs(page, { pinTabs: tabs, settings: { pinTabEdge: "float" } });
    await waitForListener(page, "pin-strip-edge");
    await expect(page.locator("html")).toHaveClass(/is-float/);
    await emitEvent(page, "pin-strip-edge", `float-${side}`);
    await page.locator(".pin-tab", { hasText: "Home" }).click({ button: "right" });
    const menu = (await page.locator("#tab-menu").boundingBox())!;
    const row = (await page.locator("#row").boundingBox())!;
    const size = (await stripSize(page))!;
    const middle = page.viewportSize()!.height / 2;
    expect(size.long / 2).toBeGreaterThanOrEqual(Math.max(middle - menu.y, menu.y + menu.height - middle));
    if (side === "left") {
      expect(menu.x).toBeGreaterThan(row.x + row.width);
      expect(menu.x + menu.width).toBeLessThanOrEqual(size.thick);
    } else {
      expect(menu.x + menu.width).toBeLessThan(row.x);
      expect(page.viewportSize()!.width - menu.x).toBeLessThanOrEqual(size.thick);
    }
  });
}

test("saved tab hue uses the tab fill in presets", async ({ page }) => {
  await openPinTabs(page, { pinTabs: tabs });
  const tab = page.locator(".pin-tab", { hasText: "Work" });
  await tab.dblclick();
  await page.locator(".hue-add").click();
  await expect.poll(async () => invokedCmds(page)).toContain("save_hue_swatches");
  const slot = page.locator(".hue-slot").first();
  await expect(slot).toHaveAttribute("data-hue", "210");
  const fill = await slot.evaluate((el) => getComputedStyle(el).backgroundColor);
  await expect(tab).toHaveCSS("background-color", fill);
});

test("unnamed tabs show Tab #N", async ({ page }) => {
  await openPinTabs(page, {
    pinTabs: {
      version: 1,
      activeId: "tab-a",
      tabs: [
        { id: "tab-a", name: "", hue: 210, notes: [] },
        { id: "tab-b", name: "  ", hue: 40, notes: [] },
      ],
    },
  });
  await expect(page.locator(".pin-tab").nth(0)).toHaveText("Tab #1");
  await expect(page.locator(".pin-tab").nth(1)).toHaveText("Tab #2");
});

test("dark tabs use a deep fill under white text", async ({ page }) => {
  await openPinTabs(page, { pinTabs: tabs, theme: "dark" });
  const tab = page.locator(".pin-tab[aria-current='true']");
  await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");
  await page.locator("#tab-add").hover();
  await tab.evaluate((el) => Promise.all(el.getAnimations().map((animation) => animation.finished)));
  await expect(tab).toHaveCSS("color", "rgb(255, 255, 255)");
  // Dark enough that white text passes WCAG AA (4.5:1).
  const contrast = await tab.evaluate((el) => {
    const canvas = document.createElement("canvas").getContext("2d")!;
    canvas.fillStyle = getComputedStyle(el).backgroundColor;
    canvas.fillRect(0, 0, 1, 1);
    const [r, g, b] = [...canvas.getImageData(0, 0, 1, 1).data].map((c) => {
      const v = c / 255;
      return v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4;
    });
    return 1.05 / (0.2126 * r + 0.7152 * g + 0.0722 * b + 0.05);
  });
  expect(contrast).toBeGreaterThan(4.5);
});

for (const theme of ["light", "dark"]) {
  test(`only the selected tab is filled with its colour (${theme})`, async ({ page }) => {
    await openPinTabs(page, { pinTabs: tabs, theme });
    const work = page.locator(".pin-tab", { hasText: "Work" });
    const home = page.locator(".pin-tab", { hasText: "Home" });
    await page.locator("#tab-add").hover();
    await expect(work).toHaveCSS("box-shadow", /inset/);
    await expect(home).toHaveCSS("box-shadow", "none");
    await home.click();
    await page.locator("#tab-add").hover();
    await expect(home).toHaveCSS("box-shadow", /inset/);
    await expect(work).toHaveCSS("box-shadow", "none");
  });
}

test("hovered strip makes tab buttons opaque", async ({ page }) => {
  await openPinTabs(page, { pinTabs: tabs });
  await expect(page.locator(".pin-tab").nth(1)).toHaveCSS("opacity", "0.7");
  await page.locator("#strip").hover();
  await expect(page.locator(".pin-tab").nth(0)).toHaveCSS("opacity", "1");
  await expect(page.locator(".pin-tab").nth(1)).toHaveCSS("opacity", "1");
});

test("strip reports tab hit rects", async ({ page }) => {
  await openPinTabs(page, { pinTabs: tabs });
  await expect
    .poll(async () => {
      const last = (await getInvocations(page)).filter((item) => item.cmd === "set_pin_tab_hits").at(-1);
      return (last?.args as { hits?: { id: string; w: number; h: number }[] } | undefined)?.hits;
    })
    .toEqual(
      expect.arrayContaining([
        expect.objectContaining({ id: "tab-work", w: expect.any(Number), h: expect.any(Number) }),
        expect.objectContaining({ id: "tab-home", w: expect.any(Number), h: expect.any(Number) }),
      ]),
    );
});

test("a tab on a side strip grows inward under a held memo", async ({ page }) => {
  await openPinTabs(page, { pinTabs: tabs, settings: { pinTabEdge: "left" } });
  await expect(page.locator(".pin-tab", { hasText: "Work" })).toHaveCSS("width", "10px");
  await waitForListener(page, "pin-tab-aim");
  await emitEvent(page, "pin-tab-aim", ["tab-home", "hold"]);
  await expect(page.locator(".pin-tab", { hasText: "Home" })).toHaveCSS("width", "188px");
  await expect(page.locator(".pin-tab", { hasText: "Work" })).toHaveCSS("width", "148px");
});

test("pin-tab-aim marks the target tab", async ({ page }) => {
  await openPinTabs(page, { pinTabs: tabs });
  await waitForListener(page, "pin-tab-aim");
  await emitEvent(page, "pin-tab-aim", ["tab-home", "hold"]);
  const home = page.locator(".pin-tab", { hasText: "Home" });
  await expect(home).toHaveClass(/pin-tab-aim/);
  // The held-over tab grows to twice the others' height before the memo moves.
  await expect(page.locator("html")).toHaveClass(/is-aiming/);
  await expect.poll(async () => (await home.boundingBox())?.height).toBe(48);
  const other = page.locator(".pin-tab:not(.pin-tab-aim)").first();
  if ((await other.count()) > 0) {
    await expect.poll(async () => (await other.boundingBox())?.height).toBe(24);
  }
  await emitEvent(page, "pin-tab-aim", ["tab-home", "ready"]);
  await expect(page.locator(".pin-tab", { hasText: "Home" })).toHaveClass(/pin-tab-ready/);
  await emitEvent(page, "pin-tab-aim", ["tab-home", "off"]);
  await expect(page.locator(".pin-tab", { hasText: "Home" })).not.toHaveClass(/pin-tab-aim/);
  await expect(page.locator("html")).not.toHaveClass(/is-aiming/);
});
