import { expect, test } from "@playwright/test";

import { invokedCmds, openSettings } from "./helpers";
import { getInvocations } from "./tauri-harness";

test("settings tabs switch by click", async ({ page }) => {
  await openSettings(page);
  await expect(page.locator("#tab-visibility")).toHaveAttribute("aria-selected", "true");
  await expect(page.locator("#panel-visibility")).toBeVisible();
  await page.locator("#tab-shortcuts").click();
  await expect(page.locator("#tab-shortcuts")).toHaveAttribute("aria-selected", "true");
  await expect(page.locator("#panel-shortcuts")).toBeVisible();
  await expect(page.locator("#panel-visibility")).toBeHidden();
  await page.locator("#tab-sync").click();
  await expect(page.locator("#panel-sync")).toBeVisible();
});

test("settings tabs switch with arrow keys", async ({ page }) => {
  await openSettings(page);
  await page.locator("#tab-visibility").focus();
  await page.keyboard.press("ArrowRight");
  await expect(page.locator("#tab-window")).toHaveAttribute("aria-selected", "true");
  await expect(page.locator("#panel-window")).toBeVisible();
  await page.keyboard.press("ArrowLeft");
  await expect(page.locator("#tab-visibility")).toHaveAttribute("aria-selected", "true");
});

test("default visibility save and window snap toggle", async ({ page }) => {
  await openSettings(page);
  const visibilityButtons = page.locator("#visibility-choices button");
  await expect(visibilityButtons.first()).toHaveText("Offline Private");
  await page.locator("#visibility-choices button", { hasText: "Offline Private" }).click();
  await expect(page.locator("#settings-status")).toHaveText("Default memo visibility saved.");
  await expect.poll(async () => invokedCmds(page)).toContain("save_settings");
  await page.locator("#visibility-choices button", { hasText: "Public" }).click();
  await expect(page.locator("#settings-status")).toHaveText("Default memo visibility saved.");
  await page.locator("#tab-window").click();
  await page.locator("#show-in-switcher").check();
  await expect(page.locator("#settings-status")).toHaveText("Alt+Tab enabled. Pinned mode stays on.");
  await expect.poll(async () => invokedCmds(page)).toContain("set_show_in_switcher");
  await page.locator("#pinned-always-on-top").uncheck();
  await expect(page.locator("#show-in-switcher")).toBeChecked();
  await expect(page.locator("#show-in-switcher")).toBeDisabled();
  await expect(page.locator("#settings-status")).toHaveText(
    "Pinned memos no longer stay on top. Alt+Tab is on so you can still find them.",
  );
  await expect.poll(async () => invokedCmds(page)).toContain("set_pinned_always_on_top");
  await page.locator("#pinned-always-on-top").check();
  await expect(page.locator("#show-in-switcher")).toBeEnabled();
  await page.locator("#snap-memos").check();
  await expect(page.locator("#settings-status")).toHaveText("Window snap enabled.");
  await expect.poll(async () => invokedCmds(page)).toContain("set_snap_memos");
  await page.locator("#confirm-delete").uncheck();
  await expect(page.locator("#settings-status")).toHaveText("Delete no longer asks first.");
  await expect.poll(async () => invokedCmds(page)).toContain("set_confirm_delete");
  await page.locator("#tab-editor").click();
  await page.locator("#coder-editor").check();
  await expect(page.locator("#settings-status")).toHaveText("New memos use the coder editor.");
  await expect.poll(async () => invokedCmds(page)).toContain("set_coder_editor");
  await page.locator("#markdown-schemes button", { hasText: "Cool" }).click();
  await expect(page.locator("#settings-status")).toHaveText("Cool syntax colors.");
  await expect.poll(async () => invokedCmds(page)).toContain("set_markdown_scheme");
  await page.locator("#markdown-highlight").uncheck();
  await expect(page.locator("#settings-status")).toHaveText("Markdown syntax colors disabled.");
  await expect.poll(async () => invokedCmds(page)).toContain("set_markdown_highlight");
});

test("pinned tab bar display and edge are saved", async ({ page }) => {
  await openSettings(page);
  await page.locator("#tab-window").click();
  await expect(page.locator("#pin-tab-bar-enabled")).toBeChecked();
  await expect(page.locator("#pin-tab-screen")).toHaveValue("cursor");
  await expect(page.locator("#pin-tab-edge")).toHaveValue("top");
  await expect(page.locator("#pin-tab-screen option[value='display:Main']")).toHaveCount(1);
  await page.locator("#pin-tab-screen").selectOption("display:Main");
  await expect(page.locator("#settings-status")).toHaveText("Pinned tab bar updated.");
  await page.locator("#pin-tab-edge").selectOption("left");
  await expect(page.locator("#pin-tab-edge")).toHaveValue("left");
  await expect.poll(async () => invokedCmds(page)).toContain("set_pin_tab_place");
  await page.locator("#pin-tab-edge").selectOption("float");
  await expect(page.locator("#pin-tab-edge")).toHaveValue("float");
  await page.locator("#pin-tab-bar-enabled").uncheck();
  await expect(page.locator("#pin-tab-screen")).toBeDisabled();
  await expect(page.locator("#pin-tab-edge")).toBeDisabled();
  await expect(page.locator("#settings-status")).toHaveText(
    "Pinned tab bar hidden. Tabs are available from the tray menu.",
  );
  await expect.poll(async () => invokedCmds(page)).toContain("set_pin_tab_bar_enabled");
});

test("launch at login toggle calls set_autostart", async ({ page }) => {
  await openSettings(page);
  await page.locator("#tab-window").click();
  await page.locator("#autostart").check();
  await expect(page.locator("#settings-status")).toHaveText("Launch at login enabled.");
  await expect.poll(async () => invokedCmds(page)).toContain("set_autostart");
});

test("shortcut recorder adds a chord", async ({ page }) => {
  await openSettings(page);
  await page.locator("#tab-shortcuts").click();
  const row = page.locator(".shortcut", { hasText: "New memo" });
  await row.locator("button.add").click();
  await expect(row.locator("button.add")).toHaveText("Press shortcut");
  await page.keyboard.press("Shift+Control+KeyM");
  await expect.poll(async () => invokedCmds(page)).toContain("save_shortcut");
  await expect(page.locator("#settings-status")).toHaveText("Shortcut saved.");
});

test("gesture modifier save", async ({ page }) => {
  await openSettings(page);
  await page.locator("#tab-shortcuts").click();
  await page.locator("#gesture button", { hasText: /Control|Ctrl/ }).click();
  await expect.poll(async () => invokedCmds(page)).toContain("save_shortcut");
  await expect(page.locator("#settings-status")).toHaveText("Modifier saved.");
});

test("sync save, test connection, and disconnect", async ({ page }) => {
  await openSettings(page, {
    settings: { baseUrl: "", hasToken: false },
  });
  await page.locator("#tab-sync").click();
  await page.locator("#base-url").fill("https://memos.example.com");
  await page.locator("#token").fill("test-token");
  await page.locator("#save-settings").click();
  await expect(page.locator("#settings-status")).toHaveText("Saved.");
  await page.locator("#test-connection").click();
  await expect(page.locator("#settings-status")).toHaveText("Connected (latest).");
  await page.locator("#clear-memos").click();
  await expect(page.locator("#settings-status")).toHaveText("Disconnected.");
  const cmds = await invokedCmds(page);
  expect(cmds).toContain("save_settings");
  expect(cmds).toContain("test_memos");
  expect(cmds).toContain("clear_memos");
});

test("a token or key that the keychain did not take is called out", async ({ page }) => {
  const warning = /stored without encryption/;
  await openSettings(page, { noKeychain: true, ai: { hasLlmKey: true }, speech: { enabled: true, source: "server" } });
  await page.locator("#tab-sync").click();
  await expect(page.locator("#token-hint")).toHaveText("No token saved.");
  await page.locator("#base-url").fill("https://memos.example.com");
  await page.locator("#token").fill("test-token");
  await page.locator("#save-settings").click();
  await expect(page.locator("#token-hint")).toHaveText(warning);

  await page.locator("#tab-models").click();
  await expect(page.locator("#llm-key-hint")).toHaveText(warning);
  // The long text must not squeeze the button beside it onto two lines.
  expect((await page.locator("#llm-key-remove").boundingBox())?.height).toBeLessThan(26);

  await page.locator("#tab-recording").click();
  await page.locator("#speech-key").fill("sk-test");
  await page.locator("#speech-save").click();
  await expect(page.locator("#speech-key-hint")).toHaveText(warning);
});

test("a token in the keychain gets no warning", async ({ page }) => {
  await openSettings(page, { settings: { baseUrl: "https://memos.example.com", hasToken: true } });
  await page.locator("#tab-sync").click();
  await expect(page.locator("#token-hint")).toHaveText(/^A token is saved on this (Mac|PC|computer)\.$/);
});

test("default text sizes are saved and clamped", async ({ page }) => {
  await openSettings(page, { settings: { memoFontSize: 18, codeFontSize: 14 } });
  await page.locator("#tab-editor").click();
  await expect(page.locator("#memo-font-size")).toHaveValue("18");
  await expect(page.locator("#code-font-size")).toHaveValue("14");
  await page.locator("#memo-font-size").fill("20");
  await page.locator("#memo-font-size").dispatchEvent("change");
  await expect(page.locator("#settings-status")).toHaveText("Text is 20px, coder text is 14px.");
  await page.locator("#code-font-size").fill("99");
  await page.locator("#code-font-size").dispatchEvent("change");
  await expect(page.locator("#code-font-size")).toHaveValue("13");
  const saved = (await getInvocations(page)).filter((call) => call.cmd === "set_font_sizes").map((call) => call.args);
  expect(saved.at(-1)).toMatchObject({ memo: 20, code: 13 });
});

for (const colorScheme of ["light", "dark"] as const) {
  test(`settings are readable in the ${colorScheme} system appearance`, async ({ page }) => {
    await page.emulateMedia({ colorScheme, reducedMotion: "reduce" });
    await openSettings(page);
    const background = await page.evaluate(() => getComputedStyle(document.body).backgroundColor);
    expect(background).toBe(colorScheme === "dark" ? "rgb(29, 31, 35)" : "rgb(245, 242, 235)");
    for (const tab of await page.locator(".settings-tab").all()) {
      await tab.click();
      await expect(tab).toHaveAttribute("aria-selected", "true");
      const faint = () =>
        page.evaluate(() => {
          const parse = (color: string) => (color.match(/[\d.]+/g) ?? []).map(Number);
          const luminance = (rgb: number[]) => {
            const [r, g, b] = rgb.map((value) => {
              const part = value / 255;
              return part <= 0.04045 ? part / 12.92 : ((part + 0.055) / 1.055) ** 2.4;
            });
            return 0.2126 * r + 0.7152 * g + 0.0722 * b;
          };
          const behind = (el: Element | null): number[] => {
            for (let at = el; at; at = at.parentElement) {
              const [r, g, b, alpha = 1] = parse(getComputedStyle(at).backgroundColor);
              if (alpha === 1) {
                return [r, g, b];
              }
            }
            return [255, 255, 255];
          };
          const found: string[] = [];
          for (const el of document.querySelectorAll<HTMLElement>("body *")) {
            const own = [...el.childNodes].some((node) => node.nodeType === Node.TEXT_NODE && node.nodeValue?.trim());
            const field = el instanceof HTMLInputElement || el instanceof HTMLSelectElement;
            if ((!own && !field) || !el.checkVisibility() || el.closest(".is-disabled, :disabled")) {
              continue;
            }
            const text = luminance(parse(getComputedStyle(el).color).slice(0, 3));
            const paper = luminance(behind(el));
            const contrast = (Math.max(text, paper) + 0.05) / (Math.min(text, paper) + 0.05);
            if (contrast < 4.5) {
              found.push(`${el.tagName} "${el.textContent?.trim().slice(0, 30)}" ${contrast.toFixed(2)}`);
            }
          }
          return found;
        });
      // Colors fade when a tab is chosen.
      await expect.poll(faint).toEqual([]);
    }
  });
}
