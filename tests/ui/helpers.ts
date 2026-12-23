import type { Locator, Page } from "@playwright/test";

import { emitEvent, installHarness, waitForListener, type HarnessSeed } from "./tauri-harness";

export async function openComposer(page: Page, seed: HarnessSeed = {}): Promise<void> {
  await installHarness(page, { windowLabel: "main", ...seed });
  await page.goto("/");
  await waitForListener(page, "composer-focus");
  await emitEvent(page, "composer-focus", 1);
  await page.locator("#blocks .md-lines, #blocks textarea").first().waitFor();
}

export async function openPinned(page: Page, noteId: string, seed: HarnessSeed = {}): Promise<void> {
  await installHarness(page, { windowLabel: `pin-${noteId}`, ...seed });
  await page.goto(`/?pin=${encodeURIComponent(noteId)}`);
  await page.locator("#card").waitFor();
  await page.locator("html.pin-window").waitFor();
}

export async function openSettings(page: Page, seed: HarnessSeed = {}): Promise<void> {
  await installHarness(page, { windowLabel: "main", ...seed });
  await page.goto("/settings.html");
  await page.locator("#tab-visibility").waitFor();
}

export async function openPinTabs(page: Page, seed: HarnessSeed = {}): Promise<void> {
  await installHarness(page, { windowLabel: "pinned-tabs", ...seed });
  // The strip fills its window, so the unmoved pointer at 0,0 is over it, and headless Linux
  // Chromium reports that as a hover. Drop it, so that the strip starts closed. The pointer
  // then moves outside, so that a later hover enters the strip again.
  await page.addInitScript(() => {
    for (const type of ["mouseover", "mouseenter"] as const) {
      window.addEventListener(
        type,
        (event) => {
          if (event.clientX === 0 && event.clientY === 0) {
            event.stopImmediatePropagation();
          }
        },
        { capture: true },
      );
    }
  });
  await page.goto("/pin-tabs.html");
  await page.locator("#strip").waitFor();
  await page.mouse.move(-1, -1);
}

export function composerTextarea(page: Page) {
  return page.locator("#blocks .md-lines, #blocks textarea").first();
}

export async function editorText(locator: Locator): Promise<string> {
  return locator.evaluate((el: HTMLElement & { value?: unknown }) =>
    typeof el.value === "string" ? el.value : (el.textContent ?? ""),
  );
}

/** Opens the memo menu when the button is in it and the menu is closed. */
export async function revealEditorButton(page: Page, locator: Locator): Promise<void> {
  if (!(await locator.isVisible())) {
    await page.locator("#memo-menu-toggle").click();
  }
}

export async function openMarkdownMenu(page: Page): Promise<void> {
  const toggle = page.locator("#markdown-toggle");
  await revealEditorButton(page, toggle);
  if ((await toggle.getAttribute("aria-pressed")) !== "true") {
    await toggle.click();
  }
}

export async function invokedCmds(page: Page): Promise<string[]> {
  return page.evaluate(() => (window.__memoseHarness?.getInvocations() ?? []).map((item) => item.cmd));
}
