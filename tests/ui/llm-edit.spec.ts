import { expect, test, type Page } from "@playwright/test";

import { composerTextarea, editorText, invokedCmds, openComposer, openPinned, openSettings } from "./helpers";
import { emitEvent, getInvocations } from "./tauri-harness";

const localModel = { llmEnabled: true, llmBaseUrl: "http://localhost:11434/v1", llmModel: "qwen2.5:7b" };

/** What each prompt sent to the model, oldest first. */
async function asked(page: Page) {
  return (await getInvocations(page)).filter((call) => call.cmd === "llm_ask").map((call) => call.args);
}

test("the AI button stays hidden until model prompts are on", async ({ page }) => {
  await openComposer(page, { draft: { content: "plain memo" } });
  await expect(page.locator("#memo-menu-toggle")).toBeVisible();
  await expect.poll(async () => invokedCmds(page)).toContain("get_ai_settings");
  await expect(page.locator("#ai-anchor")).toBeHidden();
});

test("an edit prompt shows a diff in the bubble and accept all applies it", async ({ page }) => {
  await openComposer(page, {
    draft: { content: "teh first line\nkept line\n![pic](memose-media/a.png)" },
    ai: { ...localModel, llmReply: "the first line\nkept line" },
  });
  await page.locator("#ai-anchor .ai-toggle").click();
  const bubble = page.locator("#card .ai-bubble");
  await expect(bubble).toBeVisible();
  await bubble.locator(".ai-chip", { hasText: "Clean up wording" }).click();
  await expect(bubble.locator(".ai-removed")).toHaveText("teh first line");
  await expect(bubble.locator(".ai-added")).toHaveText("the first line");
  await expect(bubble.locator(".ai-diff")).not.toContainText("memose-media");
  await bubble.locator("button", { hasText: "Accept all" }).click();
  const entry = bubble.locator(".ai-entry");
  await expect(entry).toContainText("Applied 1 change.");
  const changes = entry.locator("details.ai-fold", { hasText: "Show changes" });
  await expect(changes).not.toHaveAttribute("open", "");
  await changes.locator("summary").click();
  await expect(changes.locator(".ai-removed")).toHaveText("teh first line");
  await expect(changes.locator(".ai-added")).toHaveText("the first line");
  const output = entry.locator("details.ai-fold", { hasText: "Model output" });
  await output.locator("summary").click();
  await expect(output.locator(".ai-raw")).toHaveText("the first line\nkept line");
  await expect.poll(async () => editorText(composerTextarea(page))).toContain("the first line");
  await expect(page.locator("#blocks")).toContainText("kept line");
  await expect.poll(async () => invokedCmds(page)).toContain("llm_mark");
});

test("a question is answered in the bubble and leaves the memo alone", async ({ page }) => {
  await openComposer(page, {
    draft: { content: "- [ ] one\n- [ ] two" },
    ai: { ...localModel, llmReply: "There are 2 tasks.", llmKind: "answer" },
  });
  await page.locator("#ai-anchor .ai-toggle").click();
  const bubble = page.locator("#card .ai-bubble");
  await bubble.locator(".ai-input").fill("How many tasks are there?");
  await page.keyboard.press("Enter");
  await expect(bubble.locator(".ai-q-text")).toHaveText("How many tasks are there?");
  await expect(bubble.locator(".ai-answer")).toHaveText("There are 2 tasks.");
  await expect(bubble.locator(".ai-diff")).toHaveCount(0);
  await expect.poll(async () => editorText(composerTextarea(page))).not.toContain("There are 2 tasks.");
  await bubble.locator("button", { hasText: "Add to memo" }).click();
  await expect(page.locator("#blocks")).toContainText("There are 2 tasks.");
});

test("dismissing a proposed edit leaves the memo as it was", async ({ page }) => {
  await openComposer(page, {
    draft: { content: "one\ntwo" },
    ai: { ...localModel, llmReply: "ONE\ntwo" },
  });
  await page.locator("#ai-anchor .ai-toggle").click();
  const bubble = page.locator("#card .ai-bubble");
  await bubble.locator(".ai-mode").selectOption("edit");
  await bubble.locator(".ai-input").fill("Shout the first line");
  await page.keyboard.press("Enter");
  await expect(bubble.locator(".ai-added")).toHaveText("ONE");
  await bubble.locator("button", { hasText: "Dismiss" }).click();
  await expect(bubble.locator(".ai-entry")).toContainText("Changes dismissed.");
  await expect(bubble.locator("details.ai-fold", { hasText: "Show proposed changes" })).toHaveCount(1);
  await expect.poll(async () => editorText(composerTextarea(page))).toContain("one");
});

test("a running prompt spins the AI button and can be cancelled", async ({ page }) => {
  await openComposer(page, {
    draft: { content: "some text" },
    ai: { ...localModel, llmHold: true },
  });
  const toggle = page.locator("#ai-anchor .ai-toggle");
  await toggle.click();
  const bubble = page.locator("#card .ai-bubble");
  await bubble.locator(".ai-chip", { hasText: "Summarize" }).click();
  await expect(bubble.locator(".ai-working")).toContainText("Working");
  await expect(toggle).toHaveClass(/ai-busy/);
  await bubble.locator(".ai-close").click();
  await expect(bubble).toHaveCount(0);
  await expect(toggle).toHaveClass(/ai-busy/);
  await toggle.click();
  await bubble.locator(".ai-working button", { hasText: "Cancel" }).click();
  await expect(bubble.locator(".ai-entry")).toContainText("Cancelled.");
  await expect(toggle).not.toHaveClass(/ai-busy/);
});

test("the bubble fits inside a new memo window", async ({ page }) => {
  await openComposer(page, { draft: { content: "short" }, ai: localModel });
  await page.locator("#ai-anchor .ai-toggle").click();
  const box = await page.locator("#card .ai-bubble").boundingBox();
  const card = await page.locator("#card").boundingBox();
  expect(box && card && box.x >= card.x && box.x + box.width <= card.x + card.width).toBeTruthy();
  expect(box && card && box.y + box.height <= card.y + card.height).toBeTruthy();
  const header = await page.locator("#card > header").boundingBox();
  const pin = await page.locator("#pin-toggle").boundingBox();
  expect(header && pin && pin.x + pin.width <= header.x + header.width).toBeTruthy();
});

test("models tab lists the server's models and picks one", async ({ page }) => {
  await openSettings(page, { ai: { models: ["llama3.2:3b", "qwen2.5:7b"] } });
  await page.locator("#tab-models").click();
  await page.locator("#llm-base-url").fill("http://localhost:11434/v1");
  await page.locator("#llm-model").fill("mistral");
  await page.locator("#llm-refresh").click();
  await expect(page.locator("#settings-status")).toHaveText("Connected. 2 models found.");
  await expect(page.locator("#llm-model-hint")).toContainText("ollama pull mistral");
  await expect(page.locator("#llm-where")).toContainText("stays on this computer");
  await page.locator("#llm-model-choices button", { hasText: "qwen2.5:7b" }).click();
  await expect(page.locator("#llm-model")).toHaveValue("qwen2.5:7b");
  await expect(page.locator("#settings-status")).toHaveText("Model set to qwen2.5:7b.");
  await expect(page.locator("#llm-presets textarea").first()).toHaveAttribute("rows", "4");
  await page.locator("#llm-enabled").check();
  await expect(page.locator("#settings-status")).toHaveText("Model prompts are on.");
});

async function selectLineText(page: import("@playwright/test").Page, needle: string) {
  await page.evaluate((text) => {
    const walker = document.createTreeWalker(document.querySelector("#blocks")!, NodeFilter.SHOW_TEXT);
    for (let node = walker.nextNode(); node; node = walker.nextNode()) {
      const at = node.textContent?.indexOf(text) ?? -1;
      if (at >= 0) {
        const range = document.createRange();
        range.setStart(node, at);
        range.setEnd(node, at + text.length);
        const selection = window.getSelection();
        selection?.removeAllRanges();
        selection?.addRange(range);
        return;
      }
    }
    throw new Error(`text not found in the editor: ${text}`);
  }, needle);
}

test("escape and a click on the memo close the bubble before anything else", async ({ page }) => {
  await openComposer(page, { draft: { content: "some text" }, ai: localModel });
  const toggle = page.locator("#ai-anchor .ai-toggle");
  const bubble = page.locator("#card .ai-bubble");
  await toggle.click();
  await expect(bubble).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(bubble).toHaveCount(0);
  await expect(page.locator("#card")).toBeVisible();
  await expect.poll(async () => invokedCmds(page)).not.toContain("hide_composer");
  await toggle.click();
  await expect(bubble).toBeVisible();
  await page.locator("#blocks").click({ position: { x: 20, y: 10 } });
  await expect(bubble).toHaveCount(0);
});

test("selected text becomes the source and only its lines are changed", async ({ page }) => {
  await openComposer(page, {
    draft: { content: "first line\nteh second line\nthird line" },
    ai: { ...localModel, llmReply: "the second line" },
  });
  await composerTextarea(page).waitFor();
  await selectLineText(page, "teh second line");
  const float = page.locator("#card .ai-float");
  await expect(float).toBeVisible();
  await float.click();
  const bubble = page.locator("#card .ai-bubble");
  await expect(bubble.locator(".ai-scope-label")).toHaveText("Line 2");
  await bubble.locator(".ai-mode").selectOption("edit");
  await bubble.locator(".ai-input").fill("Fix the typo");
  await page.keyboard.press("Enter");
  await expect(bubble.locator(".ai-q .ai-tag").first()).toHaveText("Line 2");
  await expect(bubble.locator(".ai-removed")).toHaveText("teh second line");
  await bubble.locator("button", { hasText: "Accept all" }).click();
  await expect
    .poll(async () =>
      page.evaluate(
        () =>
          window.__memoseHarness
            ?.getInvocations()
            .filter((i) => i.cmd === "upsert_draft")
            .pop()?.args,
      ),
    )
    .toMatchObject({ content: "first line\nthe second line\nthird line" });
});

test("a second prompt about a selection is about its new lines", async ({ page }) => {
  await openComposer(page, {
    draft: { content: "first line\nteh second line\nthird line" },
    ai: { ...localModel, llmReply: "the second line\nand one more" },
  });
  await composerTextarea(page).waitFor();
  await selectLineText(page, "teh second line");
  await page.locator("#card .ai-float").click();
  const bubble = page.locator("#card .ai-bubble");
  await bubble.locator(".ai-mode").selectOption("edit");
  await bubble.locator(".ai-input").fill("Fix the typo");
  await page.keyboard.press("Enter");
  await bubble.locator("button", { hasText: "Accept all" }).click();
  await expect(bubble.locator(".ai-scope-label")).toHaveText("Lines 2–3");
  await bubble.locator(".ai-input").fill("Shorten it");
  await page.keyboard.press("Enter");
  await expect
    .poll(async () => (await asked(page)).at(-1))
    .toMatchObject({ text: "the second line\nand one more", lineStart: 2, lineEnd: 3 });
});

test("a prompt that could not be sent stays in the box, and a preset leaves typed text alone", async ({ page }) => {
  await openComposer(page, { draft: { content: "some text" }, ai: { ...localModel, llmRefuse: "turned off" } });
  await page.locator("#ai-anchor .ai-toggle").click();
  const bubble = page.locator("#card .ai-bubble");
  const input = bubble.locator(".ai-input");
  await input.fill("My long prompt");
  await page.keyboard.press("Enter");
  await expect(bubble.locator(".ai-notice")).toContainText("turned off");
  await expect(input).toHaveValue("My long prompt");
  await bubble.locator(".ai-chip").first().click();
  await expect.poll(async () => (await asked(page)).length).toBe(2);
  await expect(input).toHaveValue("My long prompt");
});

test("run again after an error is about the same lines", async ({ page }) => {
  await openComposer(page, {
    draft: { content: "alpha line\nbeta line\ngamma line" },
    ai: { ...localModel, llmFail: "server is busy" },
  });
  await composerTextarea(page).waitFor();
  await selectLineText(page, "beta line");
  await page.locator("#card .ai-float").click();
  const bubble = page.locator("#card .ai-bubble");
  await bubble.locator(".ai-input").fill("Improve");
  await page.keyboard.press("Enter");
  await expect(bubble.locator(".ai-error")).toHaveText("server is busy");
  await bubble.locator(".ai-scope-clear").click();
  await bubble.locator("button", { hasText: "Run again" }).click();
  await expect.poll(async () => (await asked(page)).length).toBe(2);
  expect((await asked(page))[1]).toMatchObject({ text: "beta line", lineStart: 2, lineEnd: 2 });
});

test("news about another memo leaves the place in the chat alone", async ({ page }) => {
  await page.setViewportSize({ width: 408, height: 476 });
  await openComposer(page, {
    draft: { content: "some text" },
    ai: { ...localModel, llmReply: Array.from({ length: 60 }, (_, i) => `answer ${i}`).join("\n"), llmKind: "answer" },
  });
  await page.locator("#ai-anchor .ai-toggle").click();
  const bubble = page.locator("#card .ai-bubble");
  await bubble.locator(".ai-input").fill("Tell me");
  await page.keyboard.press("Enter");
  await expect(bubble.locator(".ai-answer")).toBeVisible();
  const log = bubble.locator(".ai-log");
  await expect.poll(() => log.evaluate((el) => el.scrollTop)).toBeGreaterThan(0);
  await log.evaluate((el) => {
    el.scrollTop = 0;
    el.querySelector(".ai-answer")?.setAttribute("data-kept", "");
  });
  await page.waitForTimeout(100);
  await emitEvent(page, "llm-changed", "another-memo");
  await page.waitForTimeout(300);
  expect(await log.evaluate((el) => el.scrollTop)).toBe(0);
  await expect(log.locator("[data-kept]")).toHaveCount(1);
});

test("the selection can be removed to go back to the whole memo", async ({ page }) => {
  await openComposer(page, { draft: { content: "alpha line\nbeta line" }, ai: localModel });
  await composerTextarea(page).waitFor();
  await selectLineText(page, "beta line");
  await page.locator("#card .ai-float").click();
  const bubble = page.locator("#card .ai-bubble");
  await expect(bubble.locator(".ai-scope")).toBeVisible();
  await bubble.locator(".ai-scope-clear").click();
  await expect(bubble.locator(".ai-scope")).toHaveCount(0);
  await expect(bubble.locator(".ai-input")).toHaveAttribute("placeholder", /this memo/);
});

test("an offline-only memo asks before its text goes to a remote model", async ({ page }) => {
  await openComposer(page, {
    draft: { content: "private words", visibility: "OFFLINE_PRIVATE" },
    settings: { visibility: "OFFLINE_PRIVATE" },
    ai: {
      llmEnabled: true,
      llmBaseUrl: "https://api.example.com/v1",
      llmModel: "big-model",
      llmReply: "ok",
      llmKind: "answer",
    },
  });
  await page.locator("#ai-anchor .ai-toggle").click();
  const bubble = page.locator("#card .ai-bubble");
  await bubble.locator(".ai-chip", { hasText: "Summarize" }).click();
  await expect(bubble.locator(".ai-foot")).toContainText("Send its text to api.example.com?");
  expect(await invokedCmds(page)).not.toContain("llm_ask");
  await bubble.locator(".ai-foot button", { hasText: "Cancel" }).click();
  await bubble.locator(".ai-input").fill("Another prompt");
  await page.keyboard.press("Enter");
  await expect(bubble.locator(".ai-foot")).toContainText("Send its text to api.example.com?");
  expect(await invokedCmds(page)).not.toContain("llm_ask");
  await bubble.locator(".ai-foot button", { hasText: "Send" }).click();
  await expect.poll(async () => invokedCmds(page)).toContain("llm_ask");
  await expect(bubble.locator(".ai-answer")).toHaveText("ok");
  const calls = await getInvocations(page);
  const saved = calls.findIndex(
    (call) => call.cmd === "save_ai_settings" && (call.args as { privateOkHost?: string }).privateOkHost !== undefined,
  );
  expect((calls[saved].args as { privateOkHost: string }).privateOkHost).toBe("https://api.example.com");
  expect(saved).toBeLessThan(calls.findIndex((call) => call.cmd === "llm_ask"));
});

test("an offline-only memo asks first and allows the exact server origin before sending", async ({ page }) => {
  await openComposer(page, {
    settings: { visibility: "OFFLINE_PRIVATE" },
    draft: { content: "offline secret", visibility: "OFFLINE_PRIVATE" },
    ai: {
      llmEnabled: true,
      llmBaseUrl: "http://models.example:8080/v1",
      llmModel: "m",
      llmReply: "ok",
      llmKind: "answer",
    },
  });
  await page.locator("#ai-anchor .ai-toggle").click();
  const bubble = page.locator("#card .ai-bubble");
  await expect(bubble.locator(".ai-where")).toHaveText("models.example (http)");
  await bubble.locator(".ai-input").fill("Summary?");
  await page.keyboard.press("Enter");
  await expect(bubble.locator(".ai-foot")).toContainText("kept on this computer only");
  await expect(bubble.locator(".ai-foot")).toContainText("not encrypted");
  expect(await invokedCmds(page)).not.toContain("llm_ask");
  await bubble.locator(".ai-foot button", { hasText: "Send" }).click();
  await expect(bubble.locator(".ai-answer")).toHaveText("ok");
  const calls = await getInvocations(page);
  const saved = calls.findIndex(
    (call) => call.cmd === "save_ai_settings" && (call.args as { privateOkHost?: string }).privateOkHost !== undefined,
  );
  const asked = calls.findIndex((call) => call.cmd === "llm_ask");
  expect((calls[saved].args as { privateOkHost: string }).privateOkHost).toBe("http://models.example:8080");
  expect(saved).toBeLessThan(asked);
  expect((calls[asked].args as { visibility: string }).visibility).toBe("OFFLINE_PRIVATE");
});

test("a saved key can be removed in settings", async ({ page }) => {
  await openSettings(page, { ai: { llmBaseUrl: "https://api.example.com/v1", hasLlmKey: true } });
  await page.locator("#tab-models").click();
  await expect(page.locator("#llm-key-hint")).toHaveText("A key is saved on this computer.");
  await page.locator("#llm-key-remove").click();
  await expect(page.locator("#settings-status")).toHaveText("Key removed.");
  await expect(page.locator("#llm-key-remove")).toBeHidden();
  await expect(page.locator("#llm-key-hint")).toContainText("No key saved");
});

test("a stacked memo has its own AI prompt that edits only that memo", async ({ page }) => {
  await page.setViewportSize({ width: 420, height: 900 });
  await openPinned(page, "host-1", {
    notes: [
      { id: "host-1", content: "# Host memo\nhost body", pinned: true, updatedAt: Date.now() },
      { id: "guest-1", content: "teh guest line", stackHost: "host-1", updatedAt: Date.now() - 10 },
    ],
    ai: { ...localModel, llmReply: "the guest line" },
  });
  const guest = page.locator(".stack-note[data-id='guest-1']");
  await expect(guest.locator(".ai-anchor")).toBeVisible();
  await guest.locator(".ai-toggle").click();
  const bubble = guest.locator(".ai-bubble");
  await expect(bubble).toBeVisible();
  await expect(page.locator("#card > .ai-bubble")).toHaveCount(0);
  await expect(bubble.locator(".ai-head-note")).toHaveText("teh guest line");
  await bubble.locator(".ai-chip", { hasText: "Clean up wording" }).click();
  await expect(bubble.locator(".ai-removed")).toHaveText("teh guest line");
  await bubble.locator("button", { hasText: "Accept all" }).click();
  await expect(guest.locator(".stack-blocks")).toContainText("the guest line");
  await expect(page.locator("#blocks")).toContainText("host body");
  await expect
    .poll(async () =>
      page.evaluate(
        () =>
          window.__memoseHarness
            ?.getInvocations()
            .filter((item) => item.cmd === "save_edit")
            .pop()?.args,
      ),
    )
    .toMatchObject({ id: "guest-1", content: "the guest line" });
});

test("a code block has an AI tab that works on that block only", async ({ page }) => {
  await openComposer(page, {
    draft: { content: "intro text\n```js\nvar a = 1\nvar b = 2\n```\noutro text" },
    ai: { ...localModel, llmReply: "const a = 1;\nconst b = 2;" },
  });
  const code = page.locator('#blocks textarea[data-kind="code"]');
  await code.hover();
  const float = page.locator("#card .ai-float");
  await expect(float).toBeVisible();
  await float.click();
  const bubble = page.locator("#card .ai-bubble");
  await expect(bubble.locator(".ai-scope-label")).toHaveText("Code block, lines 3–4");
  await bubble.locator(".ai-mode").selectOption("edit");
  await bubble.locator(".ai-input").fill("Use const and semicolons");
  await page.keyboard.press("Enter");
  await expect(bubble.locator(".ai-removed").first()).toHaveText("var a = 1");
  await bubble.locator("button", { hasText: "Accept all" }).click();
  await expect
    .poll(async () =>
      page.evaluate(
        () =>
          window.__memoseHarness
            ?.getInvocations()
            .filter((item) => item.cmd === "upsert_draft")
            .pop()?.args,
      ),
    )
    .toMatchObject({ content: "intro text\n```js\nconst a = 1;\nconst b = 2;\n```\noutro text" });
  const sent = await page.evaluate(
    () =>
      window.__memoseHarness
        ?.getInvocations()
        .filter((item) => item.cmd === "llm_ask")
        .pop()?.args,
  );
  expect(sent).toMatchObject({ text: "var a = 1\nvar b = 2", lineStart: 3, lineEnd: 4 });
});

test("a partly accepted edit records which changes were taken", async ({ page }) => {
  await openComposer(page, {
    draft: { content: "one\nkeep\ntwo" },
    ai: { ...localModel, llmReply: "ONE\nkeep\nTWO" },
  });
  await page.locator("#ai-anchor .ai-toggle").click();
  const bubble = page.locator("#card .ai-bubble");
  await bubble.locator(".ai-mode").selectOption("edit");
  await bubble.locator(".ai-input").fill("Shout");
  await page.keyboard.press("Enter");
  await bubble.locator(".ai-hunk").first().locator("button", { hasText: "Accept" }).click();
  await bubble.locator(".ai-hunk").nth(1).locator("button", { hasText: "Keep original" }).click();
  await expect(bubble.locator(".ai-entry")).toContainText("Applied 1 of 2 changes.");
  await bubble.locator("details.ai-fold summary", { hasText: "Show changes" }).click();
  const hunks = bubble.locator("details.ai-fold .ai-hunk");
  await expect(hunks.nth(0)).toHaveAttribute("data-decided", "accepted");
  await expect(hunks.nth(1)).toHaveAttribute("data-decided", "rejected");
  await expect.poll(async () => editorText(composerTextarea(page))).toContain("ONE");
});

test("an edit with no changes shows what the model replied", async ({ page }) => {
  await openComposer(page, {
    draft: { content: "same text" },
    ai: { ...localModel, llmReply: "same text" },
  });
  await page.locator("#ai-anchor .ai-toggle").click();
  const bubble = page.locator("#card .ai-bubble");
  await bubble.locator(".ai-mode").selectOption("edit");
  await bubble.locator(".ai-input").fill("Fix it");
  await page.keyboard.press("Enter");
  await expect(bubble.locator(".ai-entry")).toContainText("The model suggested no changes. Its reply:");
  await expect(bubble.locator(".ai-answer")).toHaveText("same text");
});

test("accept all sits under the changes and the chat follows each reply", async ({ page }) => {
  await page.setViewportSize({ width: 408, height: 476 });
  const lines = Array.from({ length: 14 }, (_, i) => `line ${i} teh`);
  await openComposer(page, {
    draft: { content: lines.join("\n") },
    ai: { ...localModel, llmReply: lines.map((line) => line.replace("teh", "the")).join("\n"), llmKind: "answer" },
  });
  await page.locator("#ai-anchor .ai-toggle").click();
  const bubble = page.locator("#card .ai-bubble");
  const log = bubble.locator(".ai-log");
  const atEnd = () => log.evaluate((el) => el.scrollHeight - el.scrollTop - el.clientHeight < 2);
  for (const question of ["first question", "second question"]) {
    await bubble.locator(".ai-input").fill(question);
    await page.keyboard.press("Enter");
    await expect(bubble.locator(".ai-entry").last().locator(".ai-q-text")).toHaveText(question);
  }
  await expect.poll(async () => log.evaluate((el) => el.scrollHeight > el.clientHeight)).toBe(true);
  await expect.poll(atEnd).toBe(true);
  await bubble.locator(".ai-mode").selectOption("edit");
  await bubble.locator(".ai-input").fill("Fix the typos");
  await page.keyboard.press("Enter");
  const last = bubble.locator(".ai-entry").last();
  await expect(last.locator(".ai-added").first()).toHaveText("line 0 the");
  await expect.poll(atEnd).toBe(true);
  const order = await last.evaluate((entry) => {
    const diff = entry.querySelector(".ai-diff");
    const accept = [...entry.querySelectorAll("button")].find((b) => b.textContent === "Accept all");
    return diff && accept ? diff.compareDocumentPosition(accept) & Node.DOCUMENT_POSITION_FOLLOWING : 0;
  });
  expect(order).toBeTruthy();
  await expect(last.locator("button", { hasText: "Accept all" })).toBeInViewport();
});
