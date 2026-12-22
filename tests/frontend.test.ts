import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import { moveBlockMedia } from "../src/editor/editor-blocks.ts";
import {
  backspaceEdit,
  inlinePieces,
  renderParts,
  rowClass,
  snapOffset,
  stepOffset,
} from "../src/editor/line-style.ts";
import { detectLanguage, highlightCode } from "../src/editor/code-highlight.ts";
import { clampFont, CODE_FONT, fontMetrics, MEMO_FONT, nextStep, stepRange, zoomKey } from "../src/editor/font-size.ts";
import {
  braceFolds,
  displayToSource,
  expandFolds,
  holesAfterEdit,
  foldView,
  foldsAfterEdit,
  foldSyntaxFor,
  sourceToDisplay,
} from "../src/editor/code-fold.ts";
import {
  applyHunks,
  applyToBlock,
  byteLength,
  diffLines,
  formatKilobytes,
  hunksOf,
  isProtectedLine,
  locateBlock,
  resolveSelection,
  splitProtected,
} from "../src/editor/line-diff.ts";
import {
  applyPolish,
  insertLine,
  joinDictation,
  locateSpan,
  recordingPlace,
  afterMediaLine,
  spanFromInsert,
  splitTail,
} from "../src/editor/dictation-span.ts";
import { acceptWords, findWords, locateWords, wordDiff } from "../src/editor/recording-words.ts";
import { highlightMarkdown } from "../src/editor/md-highlight.ts";
import { tagAtOffset } from "../src/editor/md-tags.ts";
import { uniqueFiles } from "../src/media/files.ts";
import { BlockHistory, cloneBlocks, remapBlockLines, restorePlace } from "../src/editor/history.ts";
import { withKeptScroll } from "../src/editor/textarea.ts";
import { defaultLook, lookFromNote, namedTheme } from "../src/look/look.ts";
import {
  applyCode,
  applyList,
  applyOrdered,
  applyQuote,
  applyTask,
  dropCodeBlock,
  applyTitle,
  completeOpenFence,
  liftedCodeIndex,
  displayFileName,
  ensureTextSlots,
  formatDocument,
  formatJsonDocument,
  isAudio,
  isImage,
  isPreviewableMedia,
  isVideo,
  mediaMarkdown,
  noteTitle,
  parseBlocks,
  parseMediaMeta,
  renumberOrderedLists,
  serializeBlocks,
  copyIndentAfterBreak,
  indentCode,
  remapLineMarks,
  setIndentWidth,
  tabOnMarkdown,
  taskListOnEnter,
  toggleTask,
  wrapText,
  breakLine,
  joinParagraph,
} from "../src/editor/markdown-edit.ts";
import {
  baseColors,
  huePopHtml,
  palette,
  GREY_BASE,
  GREYS,
  HUE_SLIDER_MAX,
  hueAtPosition,
  huePosition,
  MAX_HUE,
  nextRandomHue,
  okHue,
  paperAt,
  readHueSlider,
  stackHeaderHtml,
  TAB_HUE_SLIDER_MAX,
  tabChip,
  tabFill,
  themeGlyph,
  writeHueSlider,
} from "../src/look/memo-chrome.ts";
import { clampHueSwatches } from "../src/look/swatches.ts";
import { pointIn, pointOnScrollGutter, requireEl } from "../src/dom.ts";
import {
  defaultBinds,
  domMouseButton,
  eventToBind,
  eventToMouse,
  formatBind,
  isModifierKey,
  matchBind,
  matchMouse,
  modifierDown,
  mouseChordToBind,
} from "../src/shortcuts.ts";
import { syncIcon } from "../src/look/sync-status.ts";
import { gestureResizeDir } from "../src/stack/resize-dir.ts";
import { exactStamp, relativeTime, shortTime } from "../src/time.ts";
import { visibilityShort } from "../src/look/visibility.ts";
import {
  consentQuestion,
  needsPrivateConsent,
  polishSent,
  serverWhere,
  type ServerPlace,
} from "../src/ai/llm-privacy.ts";
import { savedSecret } from "../src/settings-secrets.ts";

function walkTs(dir: string): string[] {
  const found: string[] = [];
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      found.push(...walkTs(full));
    } else if (entry.name.endsWith(".ts")) {
      found.push(full);
    }
  }
  return found;
}

test("wrapText wraps selection and places cursor inside empty markers", () => {
  const wrapped = wrapText("hello world", 0, 5, "**", "**");
  assert.equal(wrapped.value, "**hello** world");
  assert.equal(wrapped.start, 2);
  assert.equal(wrapped.end, 7);

  const link = wrapText("docs", 0, 4, "[", "](url)");
  assert.equal(link.value, "[docs](url)");
  assert.equal(link.start, 1);
  assert.equal(link.end, 5);

  const empty = wrapText("hello", 5, 5, "*", "*");
  assert.equal(empty.value, "hello**");
  assert.equal(empty.start, 6);
  assert.equal(empty.end, 6);
});

test("dropCodeBlock removes an empty code block and keeps the join", () => {
  const between = parseBlocks("hello\n```\n\n```\nworld");
  const code = between.findIndex((block) => block.kind === "code");
  const dropped = dropCodeBlock(between, code);
  assert.equal(serializeBlocks(dropped.blocks), "hello\nworld");
  assert.equal(dropped.offset, "hello".length);
  assert.equal(dropped.blocks[dropped.index]?.kind, "text");

  const only = parseBlocks("```\n\n```\n");
  const lone = dropCodeBlock(
    only,
    only.findIndex((block) => block.kind === "code"),
  );
  assert.equal(serializeBlocks(lone.blocks), "");
  assert.equal(lone.offset, 0);

  const around = parseBlocks("a\n![x](memose-media/a.png)\nb\n```\n\n```\nc");
  const at = around.findIndex((block) => block.kind === "code");
  const kept = dropCodeBlock(around, at);
  const target = kept.blocks[kept.index];
  assert.equal(target?.kind, "text");
  if (target?.kind === "text") {
    assert.equal(target.text, "b\nc");
  }
  assert.equal(kept.offset, 1);
});

test("applyCode inserts a fenced code block and places the caret inside", () => {
  const empty = applyCode("", 0, 0);
  assert.equal(empty.value, "```\n\n```");
  assert.equal(empty.start, 4);
  assert.equal(empty.end, 4);

  const afterText = applyCode("hello", 5, 5);
  assert.equal(afterText.value, "hello\n```\n\n```");
  assert.equal(afterText.start, 10);

  const wrapped = applyCode("const x = 1;", 6, 7);
  assert.equal(wrapped.value, "const \n```\nx\n``` = 1;");
  assert.equal(wrapped.start, 11);
  assert.equal(wrapped.end, 12);

  const multi = applyCode("line 1\nline 2", 0, 13);
  assert.equal(multi.value, "```\nline 1\nline 2\n```");
  assert.equal(multi.start, 4);
  assert.equal(multi.end, 17);
});

test("completeOpenFence waits for the line break so the language can be typed", () => {
  assert.equal(completeOpenFence("```", 3), null);
  assert.equal(completeOpenFence("```json", 7), null);
  const json = completeOpenFence("```json\n", 8);
  assert.equal(json?.value, "```json\n\n```");
  assert.equal(json?.start, 8);
  const blocks = parseBlocks(json?.value ?? "");
  const code = blocks.find((block) => block.kind === "code");
  assert.equal(code?.kind, "code");
  if (code?.kind === "code") {
    assert.equal(code.lang, "json");
    assert.equal(code.text, "");
  }
  assert.equal(completeOpenFence("```\n```", 4), null);
  assert.equal(liftedCodeIndex(parseBlocks("hello\n```\n```"), 0), 1);
});

test("applyTitle prefixes a line with heading and leaves existing headings intact", () => {
  const h1 = applyTitle("Title", 0, 5);
  assert.equal(h1.value, "# Title");
  assert.equal(h1.start, 2);
  assert.equal(h1.end, 7);

  const unchanged = applyTitle(h1.value, h1.start, h1.end);
  assert.equal(unchanged.value, "# Title");
});

test("block buttons replace the current marker and keep list indent", () => {
  assert.equal(applyList("hello", 0, 5).value, "- hello");
  assert.equal(applyList("- [ ] milk", 0, 10).value, "- milk");
  assert.equal(applyTask("- item", 0, 6).value, "- [ ] item");
  assert.equal(applyTitle("  - item", 2, 8).value, "# item");
  assert.equal(applyQuote("note", 0, 4).value, "> note");
  assert.equal(applyList("  > note", 0, 8).value, "  - note");
  const numbered = applyOrdered("a\nb", 0, 3);
  assert.equal(numbered.value, "1. a\n2. b");
  assert.equal(applyList("```\ncode\n```", 4, 8).value, "```\ncode\n```");
});

test("block buttons adjust a multi-line selection once per original endpoint", () => {
  const task = applyTask("abc\ndef", 2, 5);
  assert.equal(task.value, "- [ ] abc\n- [ ] def");
  assert.equal(task.start, 8);
  assert.equal(task.end, 17);
});

test("applyTask and toggleTask manage markdown task lists and ignore code fences", () => {
  const converted = applyTask("first item", 0, 10);
  assert.equal(converted.value, "- [ ] first item");

  const idempotent = applyTask(converted.value, converted.start, converted.end);
  assert.equal(idempotent.value, "- [ ] first item");

  const doc = "```\n- [ ] ignored in fence\n```\n- [ ] real task\n- [x] done task";
  const checked = toggleTask(doc, 0, true);
  assert.equal(checked, "```\n- [ ] ignored in fence\n```\n- [x] real task\n- [x] done task");

  const unchecked = toggleTask(checked!, 1, false);
  assert.equal(unchecked, "```\n- [ ] ignored in fence\n```\n- [x] real task\n- [ ] done task");
  assert.equal(toggleTask(doc, 99, true), null);
});

test("taskListOnEnter continues lists, exits empty items, and renumbers ordered lists", () => {
  const contTask = taskListOnEnter("- [x] buy milk", 14, 14);
  assert.ok(contTask);
  assert.equal(contTask.value, "- [x] buy milk\n- [ ] ");

  const exitTask = taskListOnEnter("- [ ] ", 6, 6);
  assert.ok(exitTask);
  assert.equal(exitTask.value, "");

  const splitOrdered = taskListOnEnter("1. first\n2. second", 8, 8);
  assert.ok(splitOrdered);
  assert.equal(splitOrdered.value, "1. first\n2. \n3. second");

  const renumbered = renumberOrderedLists("1. a\n5. b\n9. c", 0, 0);
  assert.equal(renumbered.value, "1. a\n2. b\n3. c");
});

test("code enter keeps indent and a line mark follows the line", () => {
  assert.equal(copyIndentAfterBreak("{\n", 2)?.value, "{\n  ");
  const kept = '  "a": 1\n';
  assert.equal(copyIndentAfterBreak(kept, kept.length)?.value, '  "a": 1\n  ');
  assert.equal(copyIndentAfterBreak("a\n", 2), null);
  assert.equal(indentCode("hello", 5, 5, false).value, "hello  ");
  const before = "alpha\nbeta";
  const after = "\nalpha\nbeta";
  assert.deepEqual([...remapLineMarks(before, after, new Set([0]))], [1]);
  assert.equal(remapLineMarks("alpha\nbeta", "\nbeta", new Set([0])).size, 0);
  assert.deepEqual([...remapLineMarks("alpha\nbeta", "alpha!\nbeta", new Set([0]))], [0]);
  setIndentWidth(4);
  assert.equal(copyIndentAfterBreak("{\n", 2)?.value, "{\n    ");
  setIndentWidth(2);
});

test("tabOnMarkdown indents and outdents lists and plain text", () => {
  const indented = tabOnMarkdown("- [ ] item", 6, 6, false);
  assert.equal(indented.value, "\t- [ ] item");

  const outdented = tabOnMarkdown(indented.value, indented.start, indented.end, true);
  assert.equal(outdented.value, "- [ ] item");

  const strippedPrefix = tabOnMarkdown("- [ ] item", 6, 6, true);
  assert.equal(strippedPrefix.value, "item");

  const plain = tabOnMarkdown("hello", 0, 0, false);
  assert.equal(plain.value, "\thello");
});

test("parseBlocks lifts closed fences into code blocks", () => {
  const source = "hello\n```js\nconst x = 1\n```\nworld";
  const blocks = parseBlocks(source);
  const code = blocks.find((block) => block.kind === "code");
  assert.equal(code?.kind, "code");
  if (code?.kind === "code") {
    assert.equal(code.lang, "js");
    assert.equal(code.text, "const x = 1");
  }
  assert.equal(serializeBlocks(blocks), source);
  const open = parseBlocks("hello\n```\nstill open");
  assert.equal(
    open.some((block) => block.kind === "code"),
    false,
  );
});

test("media helpers parse, serialize, and extract titles accurately", () => {
  assert.equal(isImage("photo.webp"), true);
  assert.equal(isVideo("clip.mp4"), true);
  assert.equal(isAudio("voice.m4a"), true);
  assert.equal(isPreviewableMedia("Spec.pdf"), false);
  assert.equal(displayFileName("12345678-Project_Plan.pdf"), "Project Plan.pdf");

  const meta = parseMediaMeta("diagram.png|320", "w=480");
  assert.equal(meta.label, "diagram.png");
  assert.equal(meta.width, 480);

  const imgMd = mediaMarkdown("12345678-pic.png", "pic.png", 300);
  assert.equal(imgMd, "![pic.png](memose-media/12345678-pic.png#w=300)");

  const docMd = mediaMarkdown("12345678-Report_2026.pdf");
  assert.equal(docMd, "[Report 2026.pdf](memose-media/12345678-Report_2026.pdf)");

  const blocks = parseBlocks(`Hello\n${imgMd}\nWorld`);
  assert.equal(blocks.length, 3);
  assert.deepEqual(blocks[0], { kind: "text", text: "Hello" });
  assert.deepEqual(blocks[1], {
    kind: "media",
    name: "12345678-pic.png",
    label: "pic.png",
    width: 300,
    inline: false,
  });
  assert.deepEqual(blocks[2], { kind: "text", text: "World" });
  assert.equal(serializeBlocks(blocks), `Hello\n${imgMd}\nWorld`);

  const inlineContent = `![pic.png](memose-media/12345678-pic.png) side note`;
  const inlineBlocks = parseBlocks(inlineContent);
  assert.equal(inlineBlocks[1]?.kind, "media");
  if (inlineBlocks[1]?.kind === "media") {
    assert.equal(inlineBlocks[1].inline, true);
  }
  assert.equal(serializeBlocks(inlineBlocks), inlineContent);

  const ensured = ensureTextSlots([
    { kind: "media", name: "a.png" },
    { kind: "media", name: "b.png" },
  ]);
  assert.equal(ensured.length, 5);
  assert.equal(ensured[0]?.kind, "text");
  assert.equal(ensured[2]?.kind, "text");
  assert.equal(ensured[4]?.kind, "text");

  assert.equal(noteTitle("# Release 1.0\nBody"), "Release 1.0");
  assert.equal(noteTitle("![](memose-media/12345678-pic.png)\nActual title"), "Actual title");
  assert.equal(noteTitle("![chart.png|320](memose-media/12345678-pic.png)"), "chart.png");
  assert.equal(noteTitle("![](memose-media/12345678-pic.png)"), "Image");
  assert.equal(noteTitle("   "), "Note");
  assert.equal(noteTitle("- [ ] buy **oat** milk"), "buy oat milk");
  assert.equal(noteTitle("1. see [the plan](https://example.com)"), "see the plan");
  assert.equal(noteTitle("> quoted `code`"), "quoted code");
  assert.equal(noteTitle("a * b ** c"), "a * b ** c");
  assert.equal(noteTitle("---"), "---");
});

test("moveBlockMedia splits a text block at a line or inline caret", () => {
  const items = ensureTextSlots([
    { kind: "text", text: "Hello\nWorld" },
    { kind: "media", name: "a.png", label: "a.png", inline: false },
  ]);
  const from = items.findIndex((block) => block.kind === "media");
  const lineMoved = moveBlockMedia(items, from, { mode: "line", blockIndex: 0, lineIndex: 1, y: 0 });
  assert.equal(lineMoved[0]?.kind, "text");
  if (lineMoved[0]?.kind === "text") {
    assert.equal(lineMoved[0].text, "Hello");
  }
  assert.equal(lineMoved[1]?.kind, "media");
  if (lineMoved[1]?.kind === "media") {
    assert.equal(lineMoved[1].inline, false);
  }

  const inlineMoved = moveBlockMedia(items, from, {
    mode: "inline",
    blockIndex: 0,
    charOffset: 2,
    x: 0,
    top: 0,
    height: 16,
  });
  assert.equal(inlineMoved[0]?.kind, "text");
  if (inlineMoved[0]?.kind === "text") {
    assert.equal(inlineMoved[0].text, "He");
  }
  assert.equal(inlineMoved[1]?.kind, "media");
  if (inlineMoved[1]?.kind === "media") {
    assert.equal(inlineMoved[1].inline, true);
  }
});

test("shortcuts module formats and matches keyboard and mouse chords", () => {
  const defaults = defaultBinds();
  assert.ok(formatBind(defaults.newMemo).length > 0);
  assert.equal(isModifierKey("Shift", "Shift"), true);
  assert.equal(isModifierKey("Alt", "Alt"), true);
  assert.equal(isModifierKey("Alt", "a"), false);

  const keyEvent = {
    key: "n",
    code: "KeyN",
    altKey: true,
    ctrlKey: false,
    shiftKey: false,
    metaKey: false,
  } as KeyboardEvent;
  assert.equal(matchBind(keyEvent, "Alt+N, Alt+Mouse4"), true);
  assert.equal(matchBind(keyEvent, "Control+N"), false);
  assert.equal(eventToBind(keyEvent), "Alt+N");
  assert.equal(modifierDown("Alt", keyEvent), true);

  const mouseEvent = { button: 3, altKey: true, ctrlKey: false, shiftKey: false, metaKey: false };
  assert.equal(matchMouse(mouseEvent, "Alt+N, Alt+Mouse4"), true);
  assert.equal(matchMouse(mouseEvent, "Alt+Mouse5"), false);
  assert.equal(eventToMouse(mouseEvent as MouseEvent), "Alt+Mouse4");
  assert.equal(domMouseButton(0), null);
  assert.equal(domMouseButton(2), null);
  assert.equal(domMouseButton(1), 3);
  assert.equal(domMouseButton(3), 4);
  assert.equal(domMouseButton(4), 5);
  assert.equal(
    eventToMouse({ button: 1, altKey: false, ctrlKey: false, shiftKey: false, metaKey: false } as MouseEvent, {
      alt: true,
    }),
    "Alt+Mouse3",
  );
  assert.equal(mouseChordToBind(4, true, false, true, false), "Shift+Alt+Mouse4");
});

test("a gesture resize takes the edge or corner nearest the press", () => {
  const card = { left: 20, top: 20, right: 320, bottom: 620 };
  const at = (x: number, y: number, sidesOnly = false) => gestureResizeDir(x, y, card, sidesOnly);
  const rows = [60, 320, 580].map((y) => [60, 170, 280].map((x) => (x === 170 && y === 320 ? "" : at(x, y))));
  assert.deepEqual(rows, [
    ["nw", "n", "ne"],
    ["w", "", "e"],
    ["sw", "s", "se"],
  ]);
  // The middle has no edge of its own; it takes the corner it leans towards.
  assert.equal(at(150, 300), "nw");
  assert.equal(at(190, 340), "se");
  assert.equal(at(150, 30, true), "w");
  assert.equal(at(190, 30, true), "e");
});

test("settings window separates visibility, window, editor, shortcuts, and sync", () => {
  const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
  const html = fs.readFileSync(path.join(root, "settings.html"), "utf8");
  const tabs = [...html.matchAll(/data-tab="([^"]+)"[\s\S]*?>\s*([^<]+?)\s*<\/button>/g)].map((m) => ({
    id: m[1],
    label: m[2],
  }));
  assert.deepEqual(tabs, [
    { id: "visibility", label: "Visibility" },
    { id: "window", label: "Window" },
    { id: "editor", label: "Editor" },
    { id: "shortcuts", label: "Shortcuts" },
    { id: "sync", label: "Sync" },
    { id: "models", label: "Models" },
    { id: "recording", label: "Recording" },
  ]);
  assert.match(html, /id="tab-visibility"[\s\S]*?aria-selected="true"/);
  assert.match(html, /Default memo visibility/);
  assert.match(html, /Window snap/);
  assert.match(html, /id="snap-memos"/);
  assert.match(html, /id="pin-tab-screen"/);
  assert.match(html, /id="pin-tab-edge"/);
  assert.match(html, /id="pin-tab-bar-enabled"/);
  assert.match(html, /id="show-in-switcher"/);
  assert.match(html, /id="pinned-always-on-top"/);
  assert.match(html, /id="coder-editor"/);
  assert.match(html, /id="indent-width"/);
  assert.match(html, /How many spaces one indent step adds/);
  assert.match(html, /id="markdown-highlight"/);
  assert.match(html, /id="markdown-schemes"/);
  assert.match(html, /id="space-choices"/);
  assert.match(html, /id="new-space"/);
  assert.match(html, /id="create-space"/);
});

test("uniqueFiles drops duplicate file records by name, size, and timestamp", () => {
  const first = { name: "a.png", size: 10, lastModified: 1 } as File;
  const copy = { name: "a.png", size: 10, lastModified: 1 } as File;
  const other = { name: "b.png", size: 10, lastModified: 1 } as File;
  assert.deepEqual(uniqueFiles([first, copy, other]), [first, other]);
});

test("relativeTime and exactStamp format nearby and absolute timestamps", () => {
  const now = Date.parse("2026-10-19T18:00:00");
  assert.equal(relativeTime(now - 20_000, now), "just now");
  assert.equal(relativeTime(now - 60_000, now), "1 minute ago");
  assert.equal(relativeTime(now - 120_000, now), "2 minutes ago");
  assert.match(relativeTime(now - 3 * 60 * 60 * 1000, now), /^today at /);
  assert.match(relativeTime(now - 26 * 60 * 60 * 1000, now), /^yesterday at /);
  assert.equal(exactStamp(Date.parse("2026-10-19T08:05:09")), "2026-10-19 08:05:09");
});

test("visibilityShort labels private, space, and combined audience", () => {
  const spaces = [{ name: "team", title: "Team" }];
  assert.equal(visibilityShort("OFFLINE_PRIVATE", "", spaces), "Offline");
  assert.equal(visibilityShort("PRIVATE", "", spaces), "Private");
  assert.equal(visibilityShort("SPACE", "team", spaces), "Team");
  assert.equal(visibilityShort("PUBLIC", "team", spaces), "Public | Team");
});

test("look helpers normalize note color and theme", () => {
  assert.equal(namedTheme("dark"), "dark");
  assert.equal(namedTheme("nope"), null);
  assert.deepEqual(defaultLook(), {
    opacity: 100,
    hueLight: null,
    hueDark: null,
    swatches: [],
    theme: null,
    coder: null,
  });
  const look = lookFromNote({
    id: "n1",
    content: "",
    createdAt: 0,
    updatedAt: 0,
    syncState: "local",
    remoteName: null,
    lastError: null,
    pinned: false,
    opacity: 140,
    hueLight: 20,
    hueDark: 40,
    swatches: [10, 400, 11],
    theme: "dark",
  });
  assert.equal(look.opacity, 100);
  assert.deepEqual(look.swatches, [10, 11]);
  assert.equal(look.theme, "dark");
});

test("restorePlace no-ops without a saved caret", () => {
  assert.equal(
    restorePlace(
      {
        querySelector() {
          return null;
        },
      } as unknown as ParentNode,
      null,
    ),
    false,
  );
});

test("withKeptScroll restores scroller position after a collapse", () => {
  const scroller = { scrollTop: 180 };
  withKeptScroll([scroller as HTMLElement], () => {
    scroller.scrollTop = 0;
  });
  assert.equal(scroller.scrollTop, 180);
});

test("restorePlace can restore pane scroll without focusing", () => {
  const area = {
    value: "hello",
    dataset: { index: "0" },
    scrollTop: 0,
    scrollLeft: 0,
    focus() {
      this.focused = true;
    },
    setSelectionRange() {
      this.selected = true;
    },
    focused: false,
    selected: false,
  };
  const container = {
    scrollTop: 0,
    querySelector() {
      return area;
    },
  };
  assert.equal(
    restorePlace(
      container as unknown as ParentNode,
      { caret: { index: 0, start: 1, end: 1 }, scrollTop: 4, scrollLeft: 0, paneScroll: 90 },
      false,
    ),
    true,
  );
  assert.equal(area.focused, false);
  assert.equal(area.selected, false);
  assert.equal(area.scrollTop, 4);
  assert.equal(container.scrollTop, 90);
});

test("BlockHistory clones blocks and undoes to the previous snapshot", () => {
  const history = new BlockHistory();
  const first = [{ kind: "text" as const, text: "one" }];
  const second = [{ kind: "text" as const, text: "two" }];
  history.push(first, { index: 0, start: 0, end: 0 }, true);
  history.push(second, { index: 0, start: 3, end: 3 }, true);
  const undone = history.takeUndo(second, { index: 0, start: 3, end: 3 });
  assert.deepEqual(undone?.blocks, cloneBlocks(first));
  const redone = history.takeRedo(first, { index: 0, start: 0, end: 0 });
  assert.deepEqual(redone?.blocks, cloneBlocks(second));
});

test("BlockHistory keeps a line mark as its own undo step", () => {
  const history = new BlockHistory();
  const text = [{ kind: "text" as const, text: "alpha\nbeta" }];
  const caret = { index: 0, start: 0, end: 0 };
  history.push(text, caret, true, [[]]);
  history.push(text, caret, true, [[1]]);
  const undone = history.takeUndo(text, caret, [[1]]);
  assert.deepEqual(undone?.marks, [[]]);
  assert.deepEqual(undone?.blocks, cloneBlocks(text));
  const redone = history.takeRedo(text, caret, [[]]);
  assert.deepEqual(redone?.marks, [[1]]);
});

test("block line state follows an unchanged block when earlier blocks are inserted", () => {
  const before = [
    { kind: "text" as const, text: "intro" },
    { kind: "code" as const, lang: "", text: "const x = 1;" },
  ];
  const after = [
    { kind: "text" as const, text: "intro" },
    { kind: "code" as const, lang: "json", text: "" },
    { kind: "code" as const, lang: "", text: "const x = 1;" },
  ];
  assert.deepEqual(remapBlockLines(before, after, [[], [0]]), [[], [], [0]]);
});

test("syncIcon and platform helpers cover common states", () => {
  assert.equal(syncIcon("synced").label, "Synced");
  assert.equal(syncIcon("conflict").label, "Choose a version");
  assert.equal(syncIcon("unknown").label, "Local");
  assert.equal(syncIcon("local", "OFFLINE_PRIVATE").label, "Offline on this computer");
  assert.equal(syncIcon("synced", "OFFLINE_PRIVATE").label, "Offline on this computer");
  assert.equal(requireEl("ok", "field"), "ok");
  assert.throws(() => requireEl(null, "field"), /missing field/);
  const rect = { left: 10, right: 20, top: 5, bottom: 15 } as DOMRect;
  assert.equal(pointIn(rect, 10, 5), true);
  assert.equal(pointIn(rect, 9, 10), false);
  const scroller = {
    clientWidth: 190,
    clientHeight: 200,
    scrollWidth: 190,
    scrollHeight: 400,
    offsetWidth: 200,
    offsetHeight: 200,
    borderLeft: 0,
    borderRight: 0,
    borderTop: 0,
    borderBottom: 0,
    overflowX: "hidden",
    overflowY: "auto",
  };
  const box = { left: 0, top: 0, right: 200, bottom: 200 };
  assert.equal(pointOnScrollGutter(196, 80, box, scroller), true);
  assert.equal(pointOnScrollGutter(100, 80, box, scroller), false);
});

function readCascade(file: string): string {
  const css = fs.readFileSync(file, "utf8");
  const dir = path.dirname(file);
  let imported = "";
  const rest = css.replace(/@import\s+"([^"]+)";\n?/g, (_full, spec: string) => {
    imported += fs.readFileSync(path.resolve(dir, spec), "utf8");
    imported += "\n";
    return "";
  });
  return imported + rest;
}

test("overlay editor keeps selected textarea glyphs invisible", () => {
  const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
  const css = readCascade(path.join(root, "src/styles.css"));
  assert.match(css, /textarea::selection/);
  assert.doesNotMatch(css, /textarea::selection,[^}]*::-moz-selection/);
  assert.doesNotMatch(css, /\.md-field\.is-selecting/);
  assert.match(css, /-webkit-text-fill-color: transparent/);
  assert.match(css, /#blocks \.md-field\[data-coder\] textarea/);
  assert.match(css, /\.md-field\[data-coder\] \.md-hl \*/);
  assert.doesNotMatch(css, /\.md-line-text\s*\{[^}]*white-space:\s*nowrap/);
  assert.match(css, /--gutter-cols/);
  assert.match(css, /\.md-overflow-shift/);
  assert.match(css, /::-webkit-scrollbar/);
  assert.match(css, /scrollbar-width: thin/);
});

test("highlightCode colors a language and keeps every source character", () => {
  const source = '{\n  "a": 1,\n  "ok": true\n}';
  const html = highlightCode(source, "json");
  assert.match(html, /tok-key/);
  assert.match(html, /tok-num/);
  assert.match(html, /tok-lit/);
  assert.equal(
    html
      .replace(/<[^>]+>/g, "")
      .replace(/&lt;/g, "<")
      .replace(/&gt;/g, ">")
      .replace(/&amp;/g, "&"),
    source,
  );
  assert.match(highlightCode("const x = 1; // note", "js"), /tok-kw[\s\S]*const/);
  assert.match(highlightCode("const x = 1; // note", "javascript"), /tok-cmt/);
  assert.match(highlightCode("a < b & c", "js"), /a &lt; b &amp; c/);
});

const plainText = (html: string) =>
  html
    .replace(/<[^>]+>/g, "")
    .replace(/&lt;/g, "<")
    .replace(/&gt;/g, ">")
    .replace(/&amp;/g, "&");

const tokens = (html: string, cls: string) =>
  [...html.matchAll(new RegExp(`<span class="tok-${cls}">([^<]*)</span>`, "g"))].map((match) =>
    (match[1] ?? "").replace(/&lt;/g, "<").replace(/&gt;/g, ">").replace(/&amp;/g, "&"),
  );

test("highlightCode colors common languages and keeps every source character", () => {
  const samples: Record<string, string> = {
    ts: 'import { x } from "./y";\n@Component()\nexport class Foo extends Bar {\n  run(a: string): void {\n    const re = /ab+c/g;\n    return `hi\n${a}`; // done\n  }\n}',
    python:
      '@dataclass\nclass Foo(Base):\n    def go(self, x: int = 3):\n        """doc\n        more"""\n        print(f"x={x}")  # c',
    rust: "#[derive(Debug)]\nstruct P<'a> { s: &'a str }\nfn main() { println!(\"{}\", 'c'); }",
    go: "package main\nfunc (s *Srv) Run() error {\n\tx := `raw\nstr`\n\treturn nil\n}",
    bash: '#!/bin/bash\nNAME="x"\nif [ -f "$NAME" ]; then echo ${NAME} --force; fi # c',
    css: ".btn:hover {\n  color: #fff;\n  margin: -4px 1.5em !important;\n}",
    html: '<div class="a" hidden>Hi &amp; bye <!-- c --></div>',
    yaml: "name: app # c\nitems:\n  - key: value\n    ok: true",
    sql: "SELECT id, COUNT(*) FROM users WHERE name = 'x' -- c",
    diff: "@@ -1 +1 @@\n-old\n+new",
    toml: '[tool]\nname = "a"',
    c: "#include <stdio.h>\nint main(void) { return 0; }",
    "": "def go(x):\n    return {'a': 1}",
  };
  for (const [lang, source] of Object.entries(samples)) {
    assert.equal(plainText(highlightCode(source, lang)), source, `round-trip ${lang || "untagged"}`);
  }
  const ts = highlightCode(samples.ts ?? "", "ts");
  assert.deepEqual(tokens(ts, "type"), ["Foo", "Bar", "string"]);
  assert.deepEqual(tokens(ts, "fn"), ["run"]);
  assert.deepEqual(tokens(ts, "re"), ["/ab+c/g"]);
  assert.deepEqual(tokens(ts, "meta"), ["@Component"]);
  assert.deepEqual(tokens(ts, "str").slice(1), ["`hi", "${a}`"]);
  assert.deepEqual(tokens(highlightCode("a = b / c / d", "js"), "re"), []);
  const py = highlightCode(samples.python ?? "", "python");
  assert.deepEqual(tokens(py, "fn"), ["go", "print"]);
  assert.deepEqual(tokens(py, "lit"), ["self"]);
  assert.deepEqual(tokens(highlightCode(samples.rust ?? "", "rs"), "meta"), ["#[derive(Debug)]", "'a", "'a"]);
  assert.deepEqual(tokens(highlightCode(samples.bash ?? "", "sh"), "var"), ["NAME", "${NAME}"]);
  const css = highlightCode(samples.css ?? "", "css");
  assert.deepEqual(tokens(css, "attr"), ["color", "margin"]);
  assert.deepEqual(tokens(css, "num"), ["#fff", "-4px", "1.5em"]);
  assert.deepEqual(tokens(css, "meta"), [":hover"]);
  assert.deepEqual(tokens(highlightCode(samples.html ?? "", "html"), "attr"), ["class", "hidden"]);
  assert.deepEqual(tokens(highlightCode(samples.yaml ?? "", "yaml"), "key"), ["name", "items", "key", "ok"]);
  assert.deepEqual(tokens(highlightCode(samples.sql ?? "", "sql"), "kw"), ["SELECT", "FROM", "WHERE"]);
  const diff = highlightCode(samples.diff ?? "", "diff");
  assert.deepEqual([tokens(diff, "add"), tokens(diff, "del")], [["+new"], ["-old"]]);
  assert.match(highlightCode(samples[""] ?? "", ""), /tok-kw">def/);
});

test("detectLanguage guesses untagged code blocks", () => {
  assert.equal(detectLanguage('{"a": [1, 2]}'), "json");
  assert.equal(detectLanguage("def go():\n    pass"), "python");
  assert.equal(detectLanguage("const x = () => 1;"), "js");
  assert.equal(detectLanguage("interface A { b: string }"), "ts");
  assert.equal(detectLanguage("SELECT * FROM t;"), "sql");
  assert.equal(detectLanguage("package main\nfunc main() {}"), "go");
  assert.equal(detectLanguage("fn main() {\n    let mut x = 1;\n}"), "rust");
  assert.equal(detectLanguage("#!/bin/bash\necho hi"), "bash");
  assert.equal(detectLanguage("<div>hi</div>"), "html");
  assert.equal(detectLanguage("name: app\nport: 80"), "yaml");
  assert.equal(detectLanguage(".a {\n  color: red;\n}"), "css");
  assert.equal(detectLanguage("just some words"), "generic");
  // A whole coder memo: notes stay markdown, only strong signals pick a language.
  assert.equal(detectLanguage("Note: call Bob\nTodo: buy milk", { prose: true }), "markdown");
  assert.equal(detectLanguage("# Plan\n- ship it\n- `const x = 1`", { prose: true }), "markdown");
  assert.equal(detectLanguage("echo hi", { prose: true }), "markdown");
  assert.equal(detectLanguage("def go(x):\n    return x", { prose: true }), "python");
  assert.equal(detectLanguage('{"a": 1}', { prose: true }), "json");
});

test("braceFolds finds a json block and round-trips the hidden lines", () => {
  const source = '{\n  "b": {\n    "c": 1\n  }\n}';
  const ranges = braceFolds(source);
  assert.deepEqual(ranges, [
    { start: 0, end: 4 },
    { start: 1, end: 3 },
  ]);
  assert.deepEqual(braceFolds('{ "a": 1 }'), []);
  assert.deepEqual(braceFolds('{\n  "a": "{"\n}'), [{ start: 0, end: 2 }]);
  const folded = foldView(source, new Set([0]));
  assert.equal(folded.display, "{\u200b\n}");
  assert.deepEqual(folded.holes, ['\n  "b": {\n    "c": 1\n  }']);
  assert.deepEqual(folded.numbers, [1, 5]);
  assert.equal(expandFolds(folded.display, folded.holes), source);
  const edited = folded.display.replace("{", "{ ");
  assert.equal(expandFolds(edited, folded.holes).includes('"c": 1'), true);
  const moved = `x\n  "b": {\n    "c": 1\n  }\n}`;
  assert.equal(foldsAfterEdit(moved, folded.holes).size, 0);
  const withRest = '{\n  "a": 1\n}\nrest';
  const view = foldView(withRest, new Set([0]));
  assert.equal(view.display, "{\u200b\n}\nrest");
  assert.equal(displayToSource(view.display, view.holes, view.display.length), withRest.length);
  assert.equal(sourceToDisplay(view.display, view.holes, 1), 1);
  assert.equal(sourceToDisplay(view.display, view.holes, 4), 1);
});

test("an edit over a fold takes its hidden lines, and other folds keep theirs", () => {
  const holes = ["\n one", "\n two"];
  const before = "a{\u200b\n}\nb{\u200b\n}\nc";
  // Deleting the first block, typing over it, and typing between the two.
  assert.deepEqual(holesAfterEdit(before, "\nb{\u200b\n}\nc", 0, holes), ["\n two"]);
  assert.deepEqual(holesAfterEdit(before, "x\nb{\u200b\n}\nc", 1, holes), ["\n two"]);
  assert.deepEqual(holesAfterEdit(before, "a{\u200b\n}x\nb{\u200b\n}\nc", 5, holes), holes);
  // The same characters stand before and after the cut, so only the caret tells which fold went.
  assert.deepEqual(holesAfterEdit("{\u200b{\u200b", "{\u200b", 0, holes), ["\n two"]);
  assert.deepEqual(holesAfterEdit("{\u200b{\u200b", "{\u200b", 2, holes), ["\n one"]);
});

test("zero-width spaces of the text are not taken for folds", () => {
  const source = 'x\u200by {\n  "a": 1,\n  "b\u200b": 2\n}\nz\u200b';
  const view = foldView(source, new Set([0]));
  assert.equal(expandFolds(view.display, view.holes), source);
  assert.equal(displayToSource(view.display, view.holes, view.display.length), source.length);
  assert.deepEqual([...foldsAfterEdit(source, view.holes)], [0]);
  const pasted = view.display.replace("z", "p\u200bq z");
  const holes = holesAfterEdit(view.display, pasted, pasted.indexOf("q z") + 2, view.holes);
  assert.equal(expandFolds(pasted, holes), source.replace("z", "p\u200bq z"));
});

test("braceFolds detects IDE-style blocks around inline brackets and else branches", () => {
  const source = [
    "function f(a) {",
    "  const x = { a: 1 };",
    "  if (a) {",
    "    go();",
    "  } else {",
    "    stop();",
    "  }",
    "  call(",
    "    1,",
    "  );",
    "}",
  ].join("\n");
  assert.deepEqual(braceFolds(source), [
    { start: 0, end: 10 },
    { start: 2, end: 4 },
    { start: 4, end: 6 },
    { start: 7, end: 9 },
  ]);
  const view = foldView(source, new Set([2]));
  assert.equal(view.display.split("\n")[3], "  } else {");
  assert.deepEqual(view.markers.slice(0, 4), ["open", null, "shut", "open"]);
  assert.equal(expandFolds(view.display, view.holes), source);
  // a two-line pair has nothing to hide
  assert.deepEqual(braceFolds("if (a) {\n}"), []);
});

test("braceFolds ignores brackets in comments and strings per language", () => {
  const js = "const s = `\n{\n`;\nf({\n  a: 1, // }\n  /* ) */\n});";
  assert.deepEqual(braceFolds(js, foldSyntaxFor("ts")), [{ start: 3, end: 6 }]);
  const py = 'x = {\n  "a": 1,  # }\n}\n';
  assert.deepEqual(braceFolds(py, foldSyntaxFor("python")), [{ start: 0, end: 2 }]);
  const prose = "Don't glob src/*.ts {\n  item\n}";
  assert.deepEqual(braceFolds(prose, foldSyntaxFor("", true)), [{ start: 0, end: 2 }]);
});

test("highlightMarkdown colors markers without changing the source text", () => {
  const html = highlightMarkdown("# Title\nhello **bold** and `code`\n> quote\n- item\n<script>");
  assert.match(html, /md-line-text/);
  assert.match(html, /\n<span class="md-line">/);
  assert.match(html, /md-heading/);
  assert.match(html, /md-strong/);
  assert.match(html, /md-code/);
  assert.match(html, /md-quote/);
  assert.match(html, /md-marker/);
  assert.match(html, /&lt;script&gt;/);
  assert.equal(html.includes("<script>"), false);
  assert.match(highlightMarkdown("\tfoo"), /\tfoo/);
  const tagged = highlightMarkdown("pay #finance and `#code`");
  assert.match(tagged, /data-tag="#finance"/);
  assert.match(tagged, /md-code/);
  assert.equal(tagged.includes('data-tag="#code"'), false);
  assert.equal(highlightMarkdown("# Title #finance").includes("md-tag"), false);
  assert.equal(highlightMarkdown("```\n#finance\n```", { tags: true }).includes("md-tag"), false);
  assert.equal(highlightMarkdown("pay #finance", { tags: false }).includes("md-tag"), false);
  assert.equal(tagAtOffset("pay #finance now", 6), "#finance");
  assert.equal(tagAtOffset("a\n#finance", 2), "#finance");
  assert.equal(tagAtOffset("a\n#finance", 10), "#finance");
  assert.equal(tagAtOffset("# Title", 3), null);
  assert.equal(tagAtOffset("```\n#finance\n```", 6), null);
});

test("line rows keep the markdown and classify the prefix", () => {
  assert.equal(rowClass("# Title"), "md-row is-h1");
  assert.equal(rowClass("###### Small"), "md-row is-h6");
  assert.equal(rowClass("#Title"), "md-row");
  assert.equal(rowClass("#"), "md-row");
  assert.equal(rowClass("> quote"), "md-row is-quote");
  assert.equal(rowClass("- [ ] task"), "md-row is-task");
  assert.equal(rowClass("- [x] done"), "md-row is-task is-done");
  assert.equal(rowClass("- [X] done"), "md-row is-task is-done");
  assert.equal(rowClass("1. [ ] numbered"), "md-row is-task");
  assert.equal(rowClass("---"), "md-row is-hr");
  assert.equal(rowClass("* * *"), "md-row is-hr");
  assert.equal(rowClass("___"), "md-row is-hr");
  assert.equal(rowClass("--- extra"), "md-row");
  assert.equal(rowClass("- item"), "md-row is-ul");
  assert.equal(rowClass("  * nested"), "md-row is-ul");
  assert.equal(rowClass("2. item"), "md-row is-ol");
  assert.equal(rowClass("plain"), "md-row");
  const lines = Array.from({ length: 4000 }, (_, i) => (i % 7 === 0 ? `# item ${i}` : `- [ ] item ${i}`));
  const start = performance.now();
  let headings = 0;
  for (const line of lines) {
    if (rowClass(line) === "md-row is-h1") {
      headings += 1;
    }
  }
  assert.equal(headings, 572);
  assert.ok(performance.now() - start < 50);
});

test("inline marks keep the source characters", () => {
  const sample = "hello **bold** and *em* and __also__ and _word_ and `code` and [a](b) and ![x](y) snake_case **open";
  const pieces = inlinePieces(sample);
  assert.equal(pieces.map((piece) => piece.text).join(""), sample);
  assert.deepEqual(
    pieces.filter((piece) => piece.mark !== "plain").map((piece) => [piece.mark, piece.text]),
    [
      ["strong", "**bold**"],
      ["em", "*em*"],
      ["strong", "__also__"],
      ["em", "_word_"],
      ["code", "`code`"],
      ["link", "[a](b)"],
      ["link", "![x](y)"],
    ],
  );
  assert.equal(inlinePieces("**bold**").length, 1);
  assert.equal(inlinePieces("**bold**")[0]?.mark, "strong");
  assert.equal(
    inlinePieces("# Title")
      .map((piece) => piece.text)
      .join(""),
    "# Title",
  );
  assert.equal(inlinePieces("# Title")[0]?.mark, "plain");
  assert.deepEqual(inlinePieces("- [x] **milk**"), [
    { text: "- [x] ", mark: "marker" },
    { text: "**milk**", mark: "strong" },
  ]);
  assert.deepEqual(inlinePieces("- [x]"), [{ text: "- [x]", mark: "marker" }]);
  assert.deepEqual(inlinePieces("**see #ship**"), [
    {
      text: "**see #ship**",
      mark: "strong",
      inner: [
        { text: "**see ", mark: "plain" },
        { text: "#ship", mark: "tag" },
        { text: "**", mark: "plain" },
      ],
    },
  ]);
  assert.equal(
    inlinePieces("**see #ship**")
      .map((piece) => piece.text)
      .join(""),
    "**see #ship**",
  );
  assert.equal(
    inlinePieces("*see #ship*")[0]?.inner?.some((piece) => piece.mark === "tag"),
    true,
  );
  assert.deepEqual(inlinePieces("pay #finance now"), [
    { text: "pay ", mark: "plain" },
    { text: "#finance", mark: "tag" },
    { text: " now", mark: "plain" },
  ]);
  assert.ok(inlinePieces("# Title #finance").every((piece) => piece.mark === "plain"));
  assert.equal(inlinePieces("`#code`")[0]?.mark, "code");
  assert.equal(inlinePieces("item#finance")[0]?.mark, "plain");
  assert.deepEqual(inlinePieces("---"), [{ text: "---", mark: "plain" }]);
  assert.deepEqual(inlinePieces("* * *"), [{ text: "* * *", mark: "plain" }]);
  assert.deepEqual(
    inlinePieces("> quote").map((piece) => piece.text),
    ["> ", "quote"],
  );
  assert.equal(inlinePieces("*em*")[0]?.mark, "em");
  assert.deepEqual(
    renderParts("# Title").map((part) => [part.syntax === true, part.text]),
    [
      [true, "# "],
      [false, "Title"],
    ],
  );
  assert.deepEqual(
    renderParts("**bold**").map((part) => part.text),
    ["**", "bold", "**"],
  );
  assert.equal(renderParts("**bold**")[1]?.cls, "md-strong");
  assert.equal(
    renderParts("- [x] milk").some((part) => part.check && part.checked),
    true,
  );
  assert.equal(
    renderParts("- [x] milk")
      .filter((part) => part.syntax)
      .map((part) => part.text)
      .join(""),
    "- [x] ",
  );
  assert.equal(
    renderParts("hello **bold** #ship")
      .map((part) => part.text)
      .join(""),
    "hello **bold** #ship",
  );
  assert.equal(snapOffset("# Title", 0), 2);
  assert.equal(snapOffset("# Title\n# Next", 8), 10);
  assert.equal(stepOffset("hello **bold**", 8, -1), 5);
  assert.deepEqual(backspaceEdit("# Title", 2), { text: "Title", offset: 0 });
  assert.deepEqual(backspaceEdit("hello **bold**", 8), { text: "hello**bold**", offset: 5 });
  assert.deepEqual(backspaceEdit("hello\n# Title", 8), { text: "hello\nTitle", offset: 6 });
  assert.deepEqual(
    inlinePieces("2. item").map((piece) => piece.text),
    ["2. ", "item"],
  );
  const lines = Array.from({ length: 2000 }, (_, i) => `line ${i} plain`);
  const marked = performance.now();
  for (const line of lines) {
    inlinePieces(line);
  }
  assert.ok(performance.now() - marked < 50);
});

test("formatJsonDocument pretty-prints objects and json fences", () => {
  assert.equal(formatJsonDocument('{"a":1}'), '{\n  "a": 1\n}');
  assert.equal(formatJsonDocument("not json"), null);
  const fenced = formatJsonDocument('intro\n```json\n{"a":1}\n```\n');
  assert.match(fenced ?? "", /"a": 1/);
});

test("formatDocument indents javascript when json parse fails", () => {
  assert.equal(formatDocument("if (x) {\ny=1\n}"), "if (x) {\n  y=1\n}");
  assert.equal(formatDocument("if (x) {\n  y=1\n}"), null);
});

test("memo-chrome computes palettes and renders stack header template", () => {
  assert.match(paperAt("light", 48), /^hsl\(48 /);
  assert.match(paperAt("dark", 200), /^oklch\(0\.31 0\.06 /);
  // Tabs: deep in dark under white text, soft in light under dark text.
  assert.match(tabFill("dark", 210), /^oklch\(0\.46 /);
  assert.match(tabFill("light", 48), /^oklch\(0\.84 /);
  // The chip and dot are stronger than the fill in both themes, greys too.
  assert.match(tabChip("dark", 210), /^oklch\(0\.7 0\.14 /);
  assert.match(tabChip("light", 48), /^oklch\(0\.68 0\.15 /);
  assert.match(tabChip("dark", 360), /^oklch\(0\.76 0\.006 /);
  assert.match(tabChip("light", 363), /^oklch\(0\.55 0\.006 /);
  assert.equal(baseColors("light")["--paper"], "#fff4b8");
  assert.equal(baseColors("dark")["--paper"], "#25282c");
  const tinted = palette("dark", 180);
  assert.equal(tinted["--paper"], paperAt("dark", 180));
  assert.ok(tinted["--ink"].includes("180"));
  assert.ok(themeGlyph(true).includes("circle"));
  assert.ok(themeGlyph(false).includes("path"));
  assert.ok(stackHeaderHtml().includes('class="note-title"'));
  assert.ok(stackHeaderHtml().includes("Markdown toolbar"));
  assert.ok(huePopHtml().includes("hue-slider"));
  assert.ok(huePopHtml().includes("hue-slot"));
  assert.deepEqual(clampHueSwatches([48, 400, 48, 210, 12]), [48, 210, 12]);
});

test("hues keep their colour name and move evenly to the eye", () => {
  // A stored hue is an sRGB hue angle: red, green, and blue land on their OKLCH hues.
  assert.ok(Math.abs(okHue(0) - 29.2) < 0.5);
  assert.ok(Math.abs(okHue(120) - 142.5) < 0.5);
  assert.ok(Math.abs(okHue(240) - 264.1) < 0.5);
  // Slider positions cover the wheel and map back to the same look.
  for (let hue = 0; hue < 360; hue += 1) {
    const back = hueAtPosition(huePosition(hue));
    assert.ok(Math.abs(okHue(back) - okHue(hue)) < 3, `hue ${hue} came back as ${back}`);
  }
  assert.equal(hueAtPosition(0), 0);
  assert.equal(hueAtPosition(360), 0);
  // The sRGB greens 90–150 are one colour to the eye; they take a small part of the slider.
  assert.ok(huePosition(150) - huePosition(90) < 25);
  // Alt+Enter always lands far from the hue it leaves.
  let hue = 48;
  for (let i = 0; i < 500; i += 1) {
    const next = nextRandomHue(hue);
    const step = Math.abs(huePosition(next) - huePosition(hue));
    assert.ok(Math.min(step, 360 - step) > 100, `step ${hue} -> ${next}`);
    hue = next;
  }
});

test("shortTime keeps list times short", () => {
  const at = (day: number, hour: number, minute = 0) => new Date(2026, 5, day, hour, minute).getTime();
  const now = at(15, 14, 30);
  assert.equal(shortTime(now - 20_000, now), "now");
  assert.equal(shortTime(now + 60_000, now), "now");
  assert.equal(shortTime(now - 60_000, now), "1 min");
  assert.equal(shortTime(now - 59 * 60_000, now), "59 min");
  assert.equal(shortTime(at(15, 9, 5), now), "09:05");
  assert.equal(shortTime(at(14, 23, 59), now), "Yesterday");
  assert.equal(shortTime(at(14, 0), now), "Yesterday");
  assert.equal(shortTime(at(13, 23), now), "2 days");
  assert.equal(shortTime(at(9, 0), now), "6 days");
  // Locales order the parts differently.
  assert.match(shortTime(at(1, 12), now), /\b1\b/);
  assert.doesNotMatch(shortTime(at(1, 12), now), /2026|:/);
  assert.match(shortTime(new Date(2024, 11, 4).getTime(), now), /2024/);
});

test("release versions and Tauri IPC command contracts stay in sync without dangling handlers", () => {
  const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
  const pkg = JSON.parse(fs.readFileSync(path.join(root, "package.json"), "utf8")) as { version: string };
  const pkgLock = JSON.parse(fs.readFileSync(path.join(root, "package-lock.json"), "utf8")) as {
    version: string;
    packages?: Record<string, { version?: string }>;
  };
  const tauriConf = JSON.parse(fs.readFileSync(path.join(root, "src-tauri/tauri.conf.json"), "utf8")) as {
    version: string;
    bundle?: {
      macOS?: {
        signingIdentity?: string;
      };
    };
  };
  const cargoToml = fs.readFileSync(path.join(root, "src-tauri/Cargo.toml"), "utf8");
  const cargoVersion = cargoToml.match(/^version\s*=\s*"([^"]+)"/m)?.[1];
  const cargoLock = fs.readFileSync(path.join(root, "src-tauri/Cargo.lock"), "utf8");
  const cargoLockVersion = cargoLock.match(/name = "memose"\r?\nversion = "([^"]+)"/)?.[1];

  assert.match(pkg.version, /^\d+\.\d+\.\d+/);
  assert.ok(
    tauriConf.version === pkg.version || tauriConf.version === "../package.json",
    "tauri.conf.json version must match package.json or reference ../package.json",
  );
  assert.ok(
    Boolean(tauriConf.bundle?.macOS?.signingIdentity),
    "tauri.conf.json bundle.macOS.signingIdentity must be set so macOS app bundles are signed",
  );
  assert.equal(pkg.version, cargoVersion, "package.json and Cargo.toml versions must match");
  assert.equal(pkg.version, cargoLockVersion, "package.json and Cargo.lock versions must match");
  assert.equal(pkg.version, pkgLock.version, "package.json and package-lock.json root versions must match");
  assert.equal(
    pkg.version,
    pkgLock.packages?.[""]?.version,
    "package.json and package-lock.json workspace versions must match",
  );

  const releaseWorkflow = fs.readFileSync(path.join(root, ".github/workflows/release.yml"), "utf8");
  for (const target of [
    "aarch64-apple-darwin",
    "x86_64-apple-darwin",
    "x86_64-pc-windows-msvc",
    "x86_64-unknown-linux-gnu",
  ]) {
    assert.ok(releaseWorkflow.includes(target), `release.yml must build target ${target}`);
  }

  const libRs = fs.readFileSync(path.join(root, "src-tauri/src/lib.rs"), "utf8");
  const handlerBlock = libRs.match(/generate_handler!\[([\s\S]*?)\]/)?.[1] ?? "";
  const registered = [...handlerBlock.matchAll(/commands::([a-z0-9_]+)/g)].map((m) => m[1]).sort();

  const tsFiles = walkTs(path.join(root, "src"));
  const invokedSet = new Set<string>();
  for (const file of tsFiles) {
    const src = fs.readFileSync(file, "utf8");
    for (const match of src.matchAll(/\binvoke(?:<[^>]*>)?\(\s*"([a-z0-9_]+)"/g)) {
      invokedSet.add(match[1]);
    }
  }
  const invoked = [...invokedSet].sort();
  assert.deepEqual(
    registered,
    invoked,
    "Every registered Tauri command must be used by the frontend and every frontend invoke() must be registered",
  );
});

test("font sizes keep whole-pixel line heights and clamp per memo", () => {
  assert.deepEqual(fontMetrics(16, 13, 0), { memoFont: 16, memoLine: 22, codeFont: 13, codeLine: 19 });
  for (let step = -10; step <= 40; step += 1) {
    const metrics = fontMetrics(16, 13, step);
    assert.ok(Number.isInteger(metrics.memoLine) && Number.isInteger(metrics.codeLine), `step ${step}`);
    assert.ok(metrics.codeLine >= metrics.codeFont && metrics.memoLine >= metrics.memoFont);
  }
  // Both sizes move together and stop together at the limits.
  assert.deepEqual(stepRange(16, 13), { min: -5, max: 32 });
  assert.deepEqual(fontMetrics(16, 13, -20), fontMetrics(16, 13, -5));
  assert.equal(fontMetrics(16, 13, -5).codeFont, 8);
  assert.equal(fontMetrics(16, 13, 99).memoFont, 48);
  assert.equal(clampFont("20", MEMO_FONT), 20);
  assert.equal(clampFont(99, CODE_FONT), 13);
  assert.equal(clampFont("nope", MEMO_FONT), 16);
  assert.equal(nextStep(0, "bigger", 16, 13), 1);
  assert.equal(nextStep(-5, "smaller", 16, 13), -5);
  assert.equal(nextStep(32, "bigger", 16, 13), 32);
  assert.equal(nextStep(5, "reset", 16, 13), 0);
  // Pressing past the limit never piles up: one press back always shows a bigger size.
  let step = 0;
  for (let press = 0; press < 20; press += 1) {
    step = nextStep(step, "smaller", 16, 13);
  }
  assert.equal(step, -5);
  assert.ok(fontMetrics(16, 13, nextStep(step, "bigger", 16, 13)).codeFont > fontMetrics(16, 13, step).codeFont);
  // A step saved under other defaults counts from the size it shows now.
  assert.equal(nextStep(-12, "bigger", 16, 13), -4);
});

test("zoomKey reads cmd on macOS and ctrl elsewhere, across keyboard layouts", () => {
  const key = (k: string, code: string, mods: Partial<Record<"metaKey" | "ctrlKey" | "altKey", boolean>>) => ({
    key: k,
    code,
    metaKey: false,
    ctrlKey: false,
    altKey: false,
    ...mods,
  });
  assert.equal(zoomKey(key("=", "Equal", { metaKey: true }), true), "bigger");
  assert.equal(zoomKey(key("+", "Minus", { metaKey: true }), true), "bigger"); // Finnish/German "+" key
  assert.equal(zoomKey(key("+", "NumpadAdd", { ctrlKey: true }), false), "bigger");
  assert.equal(zoomKey(key("-", "Slash", { ctrlKey: true }), false), "smaller");
  assert.equal(zoomKey(key("0", "Digit0", { ctrlKey: true }), false), "reset");
  assert.equal(zoomKey(key("=", "Equal", { ctrlKey: true }), true), null); // ctrl is not the mac command key
  assert.equal(zoomKey(key("=", "Equal", { metaKey: true }), false), null);
  assert.equal(zoomKey(key("0", "Digit0", { metaKey: true, altKey: true }), true), null);
  assert.equal(zoomKey(key("a", "KeyA", { metaKey: true }), true), null);
});

test("line diff groups changes and applies only the accepted ones", () => {
  const before = ["title", "", "teh first line", "kept", "old tail"];
  const after = ["title", "", "the first line", "kept", "new tail", "extra"];
  const parts = diffLines(before, after);
  const hunks = hunksOf(parts);
  assert.equal(hunks.length, 2);
  assert.deepEqual(hunks[0], { id: 0, removed: ["teh first line"], added: ["the first line"] });
  assert.deepEqual(hunks[1], { id: 1, removed: ["old tail"], added: ["new tail", "extra"] });
  assert.equal(applyHunks(parts, new Set()), before.join("\n"));
  assert.equal(applyHunks(parts, new Set([0, 1])), after.join("\n"));
  assert.equal(
    applyHunks(parts, new Set([1])),
    ["title", "", "teh first line", "kept", "new tail", "extra"].join("\n"),
  );
  assert.deepEqual(hunksOf(diffLines(before, before)), []);
  assert.equal(hunksOf(diffLines([], ["a"])).length, 1);
});

test("model edits never see or move attachment and recording lines", () => {
  const memo = [
    '[memose-speech-1a2b]: # "audio=voice-1a2b.wav"',
    "spoken words here",
    "[memose-speech-end-1a2b]: #",
    "![voice-1a2b.wav](memose-media/voice-1a2b.wav)",
    "closing note",
    "[report.pdf](memose-media/12345678-report.pdf)",
  ].join("\n");
  assert.equal(isProtectedLine("![pic](memose-media/a.png#w=200)"), true);
  assert.equal(isProtectedLine("see ![pic](memose-media/a.png) inline"), false);
  const { lines, kept } = splitProtected(memo, isProtectedLine);
  assert.deepEqual(lines, ["spoken words here", "closing note"]);
  assert.equal(kept.length, 4);
  const parts = diffLines(lines, ["Spoken words here.", "closing note"]);
  assert.equal(applyHunks(parts, new Set(), kept), memo);
  assert.equal(applyHunks(parts, new Set([0]), kept), memo.replace("spoken words here", "Spoken words here."));
  const shorter = diffLines(lines, ["one line"]);
  const merged = applyHunks(shorter, new Set([0]), kept).split("\n");
  assert.equal(merged.filter(isProtectedLine).length, 4);
  assert.ok(merged.includes("one line"));
});

test("memo size is measured in bytes like the server does", () => {
  assert.equal(byteLength("ääkkönen"), 11);
  assert.equal(formatKilobytes(8192), "8 KB");
  assert.equal(formatKilobytes(9318), "9.1 KB");
});

test("a selection is found in the memo by its lines, with or without markdown marks", () => {
  const memo = [
    "# Trip plan",
    "- [ ] book **the** flights",
    "![a](memose-media/a.png)",
    "- [x] hotel",
    "",
    "Budget is 1200",
  ].join("\n");
  assert.deepEqual(resolveSelection(memo, "- [ ] book **the** flights\n- [x] hotel"), { start: 1, end: 3 });
  assert.deepEqual(resolveSelection(memo, "the flights\nhotel\nBudget"), { start: 1, end: 5 });
  assert.deepEqual(resolveSelection(memo, "1200"), { start: 5, end: 5 });
  assert.equal(resolveSelection(memo, "not in the memo"), null);
  assert.equal(resolveSelection("same\nsame", "same"), null);
  assert.equal(resolveSelection(memo, "  \n"), null);
});

test("an edit of selected lines replaces only those lines", () => {
  const { lines, kept } = splitProtected(
    ["intro", "teh one", "![a](memose-media/a.png)", "teh two", "outro"].join("\n"),
    isProtectedLine,
  );
  const block = ["teh one", "teh two"];
  const at = locateBlock(lines, block, 1);
  assert.equal(at, 1);
  const parts = diffLines(block, ["the one", "the two"]);
  const all = new Set(hunksOf(parts).map((hunk) => hunk.id));
  assert.equal(
    applyToBlock(lines, at, block.length, parts, all, kept),
    ["intro", "the one", "the two", "![a](memose-media/a.png)", "outro"].join("\n"),
  );
  assert.equal(locateBlock(["a", "b", "a", "b"], ["a", "b"], 3), 2);
  assert.equal(locateBlock(lines, ["gone"]), -1);
});

test("dictated text is found again in the memo while it grows", () => {
  const span = spanFromInsert("Intro. Outro.", "Intro. hello there Outro.");
  assert.deepEqual(span && { start: span.start, end: span.end }, { start: 7, end: 19 });
  assert.equal(spanFromInsert("same", "same"), null);
  assert.equal(spanFromInsert("longer text", "short"), null);
  assert.ok(span);
  assert.deepEqual(locateSpan(span, "Intro. hello there Outro."), { start: 7, end: 19 });
  assert.deepEqual(locateSpan(span, "New first line.\nIntro. hello there Outro."), { start: 23, end: 35 });
  assert.equal(locateSpan(span, "Intro. Outro."), null);
  const twice = { content: "ab ab", start: 3, end: 5 };
  assert.deepEqual(locateSpan(twice, "x ab ab"), { start: 2, end: 4 }, "the match nearest to the old place wins");
  assert.deepEqual(locateSpan(twice, "ab ab ab ab"), { start: 3, end: 5 });
});

test("new pieces of speech are joined with one space", () => {
  assert.equal(joinDictation("", " hello "), "hello");
  assert.equal(joinDictation("hello", "there"), "hello there");
  assert.equal(joinDictation("hello\n", "there"), "hello\nthere");
  assert.equal(joinDictation("hello", "   "), "hello");
});

test("only the tail of long dictation is reworded, from a sentence start", () => {
  assert.deepEqual(splitTail("short text"), { head: "", tail: "short text" });
  const long = `${"First sentence here. ".repeat(40)}Last one.`;
  const { head, tail } = splitTail(long, 100);
  assert.equal(head + tail, long);
  assert.ok(tail.length <= 100);
  assert.ok(tail.startsWith("First sentence") || tail.startsWith("Last one"));
  assert.ok(head.endsWith(". "));
});

test("a reworded tail keeps speech that arrived while the model worked", () => {
  assert.equal(applyPolish("teh cat sat", "", "teh cat sat", "The cat sat."), "The cat sat.");
  assert.equal(applyPolish("teh cat sat and purred", "", "teh cat sat", "The cat sat."), "The cat sat. and purred");
  assert.equal(applyPolish("Done. teh cat", "Done. ", "teh cat", "The cat."), "Done. The cat.");
  assert.equal(applyPolish("user rewrote it", "", "teh cat sat", "The cat sat."), null);
});

test("a recording goes under the text block its words went into, after earlier recordings", () => {
  const v1 = "![v1.wav](memose-media/a-v1.wav)";
  const memo = `Para one line\nsecond line\n\nOther para`;
  const start = "Para one line".length;
  const words = " and more";
  const withWords = `${memo.slice(0, start)}${words}${memo.slice(start)}`;
  const at = recordingPlace(withWords, start, start + words.length);
  assert.equal(at, withWords.indexOf("\n\nOther"));
  const once = insertLine(withWords, at, v1);
  assert.equal(once.text, `Para one line and more\nsecond line\n${v1}\n\nOther para`);
  const again = recordingPlace(once.text, 0, 4);
  assert.equal(again, once.end, "a second recording of the same block goes after the first");
  const own = "Intro\nspoken words\nOutro";
  assert.equal(recordingPlace(own, 6, 18), 18, "dictation on its own line takes its recording right under it");
  assert.equal(recordingPlace("one\n```js\ncode\n```", 0, 3), 3, "a fence ends the block");
  assert.equal(recordingPlace("last words", 5, 10), 10);
});

test("re-analysis replaces the recording's own words and shows a word diff", () => {
  const memo = "Same words here\n![r.wav](memose-media/r.wav)\nSame words here";
  const place = locateWords(memo, "Same words here", "r.wav");
  assert.deepEqual(place, { start: 0, end: 15 }, "the copy before the recording is the one it made");
  assert.equal(
    acceptWords(memo, "r.wav", "Same words here", "The same words."),
    "The same words.\n![r.wav](memose-media/r.wav)\nSame words here",
  );
  assert.equal(
    acceptWords("Text\n![r.wav](memose-media/r.wav)", "r.wav", "", "New words."),
    "Text\nNew words.\n![r.wav](memose-media/r.wav)",
    "words that are gone go right above the recording",
  );
  const rec = "![r.wav](memose-media/r.wav)";
  const edited = `Shopping list for the whole weekend.\n${rec}\nEnd`;
  const found = findWords(edited, "for the weekend", "r.wav");
  assert.equal(
    found && edited.slice(found.start, found.end),
    "for the whole weekend.",
    "edited words are found by the words they still share",
  );
  assert.equal(
    acceptWords(edited, "r.wav", "for the weekend", "for Saturday."),
    `Shopping list for Saturday.\n${rec}\nEnd`,
    "accepting replaces the edited words, not adds a copy",
  );
  const grouped = `Intro\n\nfirst words here\n![q.wav](memose-media/q.wav)\nsecond worde here\n${rec}`;
  const second = findWords(grouped, "second words here", "r.wav");
  assert.equal(second && grouped.slice(second.start, second.end), "second worde here");
  assert.equal(
    findWords(`Something else entirely\n${rec}`, "we ship friday", "r.wav"),
    null,
    "other text is left alone",
  );
  assert.equal(
    findWords(`we ship friday\n\nTitle\n${rec}`, "we ship friday", "r.wav")?.start,
    0,
    "exact words come first",
  );
  assert.equal(afterMediaLine(`Notes\n${rec}`, 6 + rec.length), true);
  assert.equal(afterMediaLine(`Notes\n${rec}\n`, 7 + rec.length), false);
  assert.equal(afterMediaLine("Notes", 5), false);
  const parts = wordDiff("we ship friday", "we ship on Thursday");
  const changed = parts.filter((part) => part.kind === "hunk");
  assert.equal(changed.length, 1);
  assert.equal(parts.map((part) => (part.kind === "same" ? part.lines.join("") : "")).join(""), "we ship ");
});

test("the hue slider ends in greys and then the default paper", () => {
  const slider = { value: "0", max: String(HUE_SLIDER_MAX) } as HTMLInputElement;
  const at = (position: number) => {
    slider.value = String(position);
    return readHueSlider(slider);
  };
  // The wheel, then one band per grey, then the default (no hue) at the far end.
  assert.equal(at(0), 0);
  assert.equal(at(GREY_BASE), GREY_BASE);
  assert.equal(at(HUE_SLIDER_MAX), null);
  const greys = new Set<number | null>();
  for (let position = GREY_BASE; position <= HUE_SLIDER_MAX; position += 1) {
    greys.add(at(position));
  }
  assert.deepEqual([...greys], [...Array.from({ length: GREYS }, (_, i) => GREY_BASE + i), null]);
  assert.equal(MAX_HUE, GREY_BASE + GREYS - 1);
  // Writing a value puts the thumb back where it reads the same: greys and the default
  // exactly, colours to the same look (a few sRGB greens are one colour to the eye).
  for (const value of [GREY_BASE, MAX_HUE, null]) {
    writeHueSlider(slider, value);
    assert.equal(readHueSlider(slider), value);
  }
  for (const value of [0, 120, 200, 359]) {
    writeHueSlider(slider, value);
    const back = readHueSlider(slider);
    assert.ok(back != null && Math.abs(huePosition(back) - huePosition(value)) % 359 < 2, `${value} -> ${back}`);
  }
  // A tab always has a colour: its slider stops after the greys.
  const tab = { value: "0", max: String(TAB_HUE_SLIDER_MAX) } as HTMLInputElement;
  tab.value = String(TAB_HUE_SLIDER_MAX);
  assert.equal(readHueSlider(tab), MAX_HUE);
  // Greys and the default are neutral; the default is the theme's own paper.
  assert.equal(paperAt("dark", null), "#25282c");
  assert.match(paperAt("dark", GREY_BASE), /^oklch\([0-9.]+ 0\.006 /);
  assert.equal(palette("dark", MAX_HUE)["--ink"], baseColors("dark")["--ink"]);
  // The slider markup uses the same bounds.
  const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
  assert.ok(fs.readFileSync(path.join(root, "index.html"), "utf8").includes(`max="${HUE_SLIDER_MAX}"`));
  assert.ok(fs.readFileSync(path.join(root, "pin-tabs.html"), "utf8").includes(`max="${TAB_HUE_SLIDER_MAX}"`));
});

test("enter starts a paragraph on running text and backspace takes it back", () => {
  // Enter on running text: a blank line, then the caret.
  assert.deepEqual(breakLine("one", 3, 3, true), { value: "one\n\n", start: 5, end: 5 });
  assert.deepEqual(breakLine("onetwo", 3, 3, true), { value: "one\n\ntwo", start: 5, end: 5 });
  // Shift+Enter, an empty line, and structured lines keep one break.
  assert.deepEqual(breakLine("one", 3, 3, false), { value: "one\n", start: 4, end: 4 });
  assert.deepEqual(breakLine("one\n", 4, 4, true), { value: "one\n\n", start: 5, end: 5 });
  for (const line of ["# Title", "> quote", "| a | b |", "```js", "    code", "---"]) {
    assert.equal(breakLine(line, line.length, line.length, true).value, `${line}\n`, line);
  }
  assert.equal(breakLine("```\nin code", 11, 11, true).value, "```\nin code\n");
  // A selection is replaced by the break.
  assert.deepEqual(breakLine("one two", 3, 4, true), { value: "one\n\ntwo", start: 5, end: 5 });

  // Backspace on the empty line an Enter left removes the whole break.
  assert.deepEqual(joinParagraph("one\n\n", 5, 5), { value: "one", start: 3, end: 3 });
  assert.deepEqual(joinParagraph("one\n\n\n\ntwo", 5, 5), { value: "one\n\ntwo", start: 3, end: 3 });
  // Text on the line, a heading above, or a selection: the usual one-character delete.
  assert.equal(joinParagraph("one\n\ntwo", 5, 5), null);
  assert.equal(joinParagraph("# One\n\n", 7, 7), null);
  assert.equal(joinParagraph("\n\n", 2, 2), null);
  assert.equal(joinParagraph("one\n\n", 4, 5), null);
});

const remotePlace: ServerPlace = {
  llmHost: "api.example.com",
  llmLocal: false,
  llmOrigin: "https://api.example.com",
  llmEncrypted: true,
  privateOkHost: "",
};

test("offline-only memos ask before going to a server on another computer", () => {
  assert.equal(needsPrivateConsent(remotePlace, "OFFLINE_PRIVATE"), true);
  assert.equal(needsPrivateConsent(remotePlace, "PRIVATE"), false);
  assert.equal(needsPrivateConsent(remotePlace, null), false);
  assert.equal(needsPrivateConsent({ ...remotePlace, llmLocal: true }, "OFFLINE_PRIVATE"), false);
  assert.equal(
    needsPrivateConsent({ ...remotePlace, privateOkHost: "https://api.example.com" }, "OFFLINE_PRIVATE"),
    false,
  );
});

test("allowing a model server is tied to its scheme, host, and port", () => {
  // Older versions stored only the host, which no longer counts.
  assert.equal(needsPrivateConsent({ ...remotePlace, privateOkHost: "api.example.com" }, "OFFLINE_PRIVATE"), true);
  const plain = { ...remotePlace, llmOrigin: "http://api.example.com", llmEncrypted: false };
  assert.equal(needsPrivateConsent({ ...plain, privateOkHost: "https://api.example.com" }, "OFFLINE_PRIVATE"), true);
  assert.equal(needsPrivateConsent({ ...remotePlace, llmOrigin: "" }, "OFFLINE_PRIVATE"), true);
});

test("plain http to another computer is called out", () => {
  const plain = { ...remotePlace, llmEncrypted: false };
  assert.match(consentQuestion(plain), /not encrypted/);
  assert.doesNotMatch(consentQuestion(remotePlace), /not encrypted/);
  assert.match(serverWhere(plain), /unencrypted/);
  assert.match(serverWhere(remotePlace), /^Memo text is sent to api\.example\.com/);
  assert.match(serverWhere({ ...remotePlace, llmLocal: true, llmHost: "localhost" }), /^Local:/);
  assert.equal(serverWhere({ ...remotePlace, llmHost: "" }), "");
});

test("settings say when a saved key is not in the keychain", () => {
  assert.equal(savedSecret("token", "this Mac", false), "A token is saved on this Mac.");
  assert.match(savedSecret("key", "this computer", true), /^A key is saved on this computer\. .*without encryption/);
});

test("settings say when improving dictation sends text to another computer", () => {
  const remote = { polishReady: true, polishHost: "api.example.com", polishLocal: false };
  assert.equal(polishSent(remote, 1), "");
  assert.match(polishSent(remote, 2), /^Dictated text is sent to api\.example\.com/);
  assert.doesNotMatch(polishSent(remote, 3), /around it/);
  assert.match(polishSent(remote, 4), /^Dictated text and the memo text around it is sent to api\.example\.com/);
  assert.equal(polishSent({ ...remote, polishLocal: true, polishHost: "localhost" }, 4), "");
  assert.equal(polishSent({ ...remote, polishReady: false }, 4), "");
  assert.equal(polishSent({ ...remote, polishHost: "" }, 4), "");
});
