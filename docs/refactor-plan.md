# Refactor plan

Structure only. No UX, copy, or IPC changes in these steps. Each step moves one ownership boundary, stays buildable, and is checked with the same tests before the next one starts.

Page entries stay where the HTML files load them: `src/main.ts`, `src/settings.ts`, `src/pin-tabs.ts`, `src/styles.css`, `src/settings.css`, `src/pin-tabs.css`.

## What is already in good shape

- Tauri v2 layout matches the project rules: `main.rs` only calls `memose_lib::run()`, commands are registered in `generate_handler!`, and `AppError` is a `thiserror` enum that serializes across IPC.
- Rust is already split by job (`notes/`, `window_ctl/geom.rs`, `commands.rs`, `media.rs`, `tray.rs`). `Db` uses short mutex scopes and poison recovery.
- Frontend behavior already lives in modules, not one script. Markdown transforms, shortcuts, and theme math are pure enough for `node --test`.
- `unwrap` / `expect` in `notes/db.rs` are inside `#[cfg(test)]`. Production window code does not panic that way.

Do not add a UI framework. HTML stays the component tree.

## Problems, in the order they should be fixed

| Problem | Where | Why it matters |
| --- | --- | --- |
| Flat frontend tree | `src/*.ts` beside the page entries | The next file split has nowhere to land, and a new module looks the same as an app entry. |
| IPC test assumes that flat tree | `tests/frontend.test.ts` listed only `src/*.ts` | A file moved into a folder would drop its `invoke()` calls out of the contract check. Fixed in step 1. |
| God files | `window_ctl/mod.rs`, `styles.css`, `notes/db.rs`, `notes/sync.rs`, `media.rs` | A change to drag, sync, or the editor requires reading an unrelated half of the file. `main.ts` and `stack.ts` were split in steps 5 and 6. |
| Two block renderers | `renderBlocks` in `src/app/controllers/editor-controller.ts`, `renderSectionBlocks` in `src/stack/editor.ts` | Same media-row idea, different details (composer placeholder, host state vs section state). Merge only after a line-by-line diff, in its own step. |
| One stylesheet, no sections | `src/styles.css` | Safe to split only by cutting rules into files that `styles.css` imports in today's order. |

`commands.rs` stayed whole at 760 lines, as the IPC surface. Voice and model prompts then took it to about 1,900 lines, so step 12 split it.

## Rules for every remaining step

1. Move or extract. Do not change what the user sees, what SQLite stores, or which command names exist.
2. One boundary per step. Stop while `npm run test:ts` passes. Rust steps also run `npm run lint:rust` and `npm run test:rust`.
3. Re-export the old public path when Rust callers use a module (`window_ctl::open_pinned` stays). Frontend callers update their imports in the same step.
4. Keep a function's error handling when it moves.
5. No new types, traits, or barrels unless a move does not compile without a parameter the code already had.
6. Do not merge the two block renderers in the same step as a file move.

## Steps

### 1. Editor folder — done

Moved, names unchanged:

- `src/editor/markdown-edit.ts`
- `src/editor/editor-blocks.ts`
- `src/editor/editor-field.ts`
- `src/editor/textarea.ts`
- `src/editor/history.ts`
- `src/editor/md-highlight.ts`

The IPC contract test now walks every `.ts` file under `src/`.

### 2. Media folder — done

Moved, names unchanged: `src/media/media-dnd.ts`, `src/media/media-elements.ts`, `src/media/files.ts`. `media-elements.ts` still calls `invoke`, and the IPC test walks every `.ts` file under `src/`.

### 3. Look and audience folder — done

Moved, names unchanged: `src/look/look.ts`, `src/look/memo-chrome.ts`, `src/look/hue-pop.ts`, `src/look/audience-ui.ts`, `src/look/visibility.ts`, `src/look/sync-status.ts`. Call sites and `tests/frontend.test.ts` import those paths.

Leave `shortcuts.ts`, `types.ts`, `platform.ts`, `dom.ts`, and `time.ts` at `src/` until a later reader actually gets lost. They are small and shared by every page.

### 4. Stylesheet, same cascade — done

Done. Contiguous slices, imported from `src/styles.css` in the original order. Later `.stack-note` rules were not gathered into one file. The recent list stays in `styles.css`.

Imported in this order:

- `src/styles/shell.css` — tokens, page chrome, collapsed card, resize, stack, through `.lifting`
- `src/styles/header.css` — the `header` rule through the hue controls
- `src/styles/controls.css` — `.icon-button` through the block textarea sizes
- `src/styles/field.css` — `.media-row` through the base `.md-hl` rule
- `src/styles/highlight.css` — `html[data-mdhl]` through the coder wrap rules
- `src/styles/media.css` — `.media` through the media context menu
- `src/styles/preview.css` — spelling errors, the shared textarea and preview type, the drop outline, and the lightbox

`styles.css` continues at `#memo-list`. The selection check reads `src/styles.css` and the slices it imports, in that order.

### 5. `stack.ts` — done

The first cut left this file in place. Window height, section rendering, and chrome drag shared module-level `let`s, and TypeScript cannot assign an imported `let`, so moving the functions alone would have cycled.

The architecture pass closed that with one stack context in `src/stack/`. `src/stack/index.ts` creates it and mounts layout, guest editing, guest look, guest audience, section loading, and window chrome. `main.ts` calls `createStackController`. Guest block rendering stays in `src/stack/editor.ts`, separate from the host editor.

### 6. `main.ts` — done

The first cut left this file in place for the same reason: recent list, look, audience, and draft persist wrote the same module-level `let`s.

The architecture pass moved those into `src/app/controllers/`. `src/main.ts` detects the mode, creates the context, mounts the controllers, and wires Tauri lifecycle events. Draft save is `scheduleDraft` in `src/app/controllers/session-controller.ts`. The recent cap is `fetchLimit` in `src/app/controllers/recent-controller.ts`.

### 7. `window_ctl`, leaves first

`geom.rs` is already the pattern: private module, re-export what `commands.rs` calls.

1. Preview stays. `open_media_preview` calls `schedule_resign`, which hides the composer or the pins.
2. Pin-window open, place, and organize. Done: `window_ctl/pin.rs` holds `toggle_pinned`, `open_pinned`, `close_pinned`, `organize_pinned`, `place_for_pin`, and the helpers they call. `window_ctl::` still re-exports those names. `pin_label`, `place_at`, and `save_pin_frame` stay in `mod.rs` because drag and settle write them. `place_in_free_space` is private to the pin module; nothing outside called it.
3. Composer present / hide / flush. Done: `window_ctl/composer.rs` holds `attach`, `show_composer`, `show_fresh_memo`, `hide_composer`, `hide_memos`, `submit_flush`, `dismiss_composer`, `show_from_tray`, and `TrayAnchor`. `window_ctl::` still re-exports those names. Resign stays in `mod.rs` because preview and pin windows call it; it calls `composer::hide_and_save`.
4. Drag, snap, and stack attach. Done: `window_ctl/drag.rs` holds those functions and the static maps (`dragging`, `stack_aims`, `following`, parks, hover). `window_ctl::` still re-exports `begin_corner_resize`, `begin_memo_drag`, `end_memo_drag`, `set_window_height`, `slide_into_view`, `slide_back`, `detach_guest`, `prepare_remove`, `set_pin_tab_hits`, and `watch_offscreen_hover`. `pin_label`, `place_at`, and `save_pin_frame` stay in `mod.rs` because pin open and drag both write them. `HoverStep` stays in the drag module; the hover test moved with it.

Check each cut with `npm run test:rust` and `npm run lint:rust`. Geometry tests already live on `geom.rs`.

### 8. `notes/db.rs` by `impl Db` blocks — done

Rust allows more than one `impl Db`. Keep `open`, `with`, schema, and `map_note` in `notes/db.rs`. Move one group per step, tests with the methods they call:

1. Space catalog. Done: `notes/db/spaces.rs` holds the catalog methods and `StoredSpace`. `Db::with` and `get_meta` stay in `db.rs`. Note writes still call `spaces::space_hue_value`.
2. Stack and pin frames. Done: `notes/db/stack.rs` holds collapse, stack links, pin flag, window frame, and `list_pinned`. `save_look` and `set_pinned_opacity` stay in `db.rs`. `map_note` and `LIST_PINNED` stay there too; the stack module calls them.
3. Sync row updates. Done: `notes/db/remote.rs` holds push completion, error/local marks, remote stubs, and conflict resolution. `RemoteLink` is re-exported from `db`. Settings, tokens, and media upload rows stay in `db.rs`.

The public `Db` methods stay on `Db`. `notes/mod.rs` re-exports do not change.

### 9. `notes/sync.rs` — done

Done: `notes/sync/parse.rs` holds the memo and space parsers, time parsing, request bodies, and `remote_change`. `RemoteChange` and `space_uid` stay reachable from `sync`. The worker (`start_worker`, `drain`) and the HTTP tests stay in `sync.rs`. Tests that call a parser import it from `super::parse`.

### 10. `media.rs` — done

Done: `media/clipboard.rs` holds `paste_clipboard` and the macOS and Windows paste implementations, plus TIFF-to-PNG conversion. `paste_clipboard` is re-exported from `media`. Path checks (`valid_name`, `resolve`) and markdown token rewrite stay in `media.rs`.

### 11. `window_ctl/drag.rs` by what a drag leads to — done

Done. Step 7 moved everything about dragging into one file, which had grown to 2,286 lines. `window_ctl/drag.rs` now holds the drag loop and re-exports the names that `window_ctl` and its other modules use. The rest is in `window_ctl/drag/`:

- `button.rs` — whether a mouse button is held, per platform
- `resize.rs` — edge and corner resize
- `settle.rs` — snapping, side heights, and `set_window_height`
- `stack.rs` — aiming at another memo and attaching to it
- `detach.rs` — `detach_guest`, following the cursor, and `prepare_remove`
- `tabs.rs` — the pinned tab bar as a drop target
- `slide.rs` — sliding an off-screen memo into view and back
- `hover.rs` — the hover watcher, with its test
- `screen_edges.rs` — the off-screen cue and monitor lookup

Each static map lives with the module that writes it most. Only visibility, imports, and `super::` paths changed.

### 12. `commands.rs` by area — done

Done. `commands.rs` only re-exports the modules in `commands/`:

- `notes.rs` — memo text, size, look and folds, and delete with Undo
- `media.rs` — files in the media folder and the preview window
- `windows.rs` — moving, sizing, stacking and hiding memo windows
- `pins.rs` — pinned memos, their tabs, and the tab bar
- `settings.rs` — app, editor, tab bar and shortcut settings
- `sync.rs` — the useMemos connection, spaces, who sees a memo, conflicts and retries
- `llm.rs` — model prompts and the model server settings
- `speech.rs` — recording, speech to text, and the speech settings

No item's text changed, and `lib.rs` did not change. The re-exports are globs because `generate_handler!` also looks up a hidden macro beside each command.

The rules of `llm_ask` and `speech_start`, such as which prompts to keep and what a recording needs first, are in `llm/chat.rs` and `Recognizer::check_start`, with tests.

### 13. Large files that remain

One file per step, in this order. Line counts are without the tests in the same file.

Done: `speech/mod.rs` keeps the settings keys, the recognizer settings, and the recording session. `speech/capture.rs` holds the microphone, `speech/polish.rs` the chat model pass and its checks, `speech/remote.rs` the speech server, and `speech/saved.rs` re-analysis of a saved recording. Tests moved with the code they test. The review of this code (#30) fixed five problems: a kept recording over 17 minutes was not saved, starting a recording blocked the windows until the microphone opened, a speech server answer without text could put JSON into a memo, the idle timer could drop the model as a recording started, and re-analysis did not check the server settings first.

Done: `notes/sync.rs` keeps the worker, the push and the pull. `notes/sync/api.rs` holds the useMemos calls, which do not touch the database, and `notes/sync/attachments.rs` the files of a memo. The review fixed seven of the nine bugs listed in `data_loss_tests.rs` (B3-1 to B3-7) and these: a file used in two memos was taken from one of them on the server, one failed upload held back the other files, files over about 10 seconds of transfer always failed, an audience chosen during a sync was lost, and a memo made offline-only during its first push stayed on the server.

Done: `src/ai/llm-edit.ts` opens and closes the prompt bubble. The parts of the bubble are in `src/ai/bubble/` and share `BubbleCtx` from `context.ts`: `diff.ts` the changes to review, `log.ts` the chat, `prompt.ts` sending, `footer.ts` the prompt box, `selection.ts` the AI tab beside selected text, and `settings.ts` the model settings of the window. The review fixed six problems: a second prompt about a selection used its old line numbers, a prompt that could not be sent was lost, a preset deleted typed text, "Run again" forgot the selection, closing the bubble while the microphone opened left it recording, and news about another memo scrolled the chat.

Done: `src/editor/editor-field.ts` builds and paints a field and keeps the editor settings. The rest is in `src/editor/field/`: `state.ts` what the parts share, `folding.ts`, `marks.ts`, `gutter.ts`, `lines.ts` the caret line and long lines, and `language.ts`. Folding and marks repaint through `paintEditorField`, which imports them, so these three files import each other; none of them does that while loading. Fixed after the move, in its own commit: deleting, cutting or copying across a fold, folding again after typing, and pasted zero-width spaces that were taken for folds.

Done: `notes/db.rs` keeps the notes, the settings keys and most tests. `db/schema.rs` has the tables and the changes older databases need, `db/row.rs` how a note is read from its row, and `db/files.rs` the server copies of files and the text of recordings.

Done: `llm.rs` keeps the calls to the model, the prompts and the presets. `llm/server.rs` has the server address and the privacy checks, and `llm/chat.rs` the prompts of a memo and their results.

## Other findings of the quality review

- [x] Settings says when a token or key is in `memose.db` because the keychain could not be used.
- [x] Run `npm run test:ui` in CI, on Linux only, as its own job. It stays out of `npm run check`.
- [ ] Sync: only the first 200 server memos are listed (B3-8). The app lists and searches 200 memos too, so older ones would not be seen even if they were synced. Decide first how a user reaches older memos.
- [x] Sync: a memo was created twice when the answer to the first create was lost (B3-9). After a failed create, the server's newest memos are searched for the copy first. A memo edited before the retry is not recognized.
- [x] Sync: a file that could not be uploaded was only logged. The memo now shows it, with a retry. Removing the last file of a memo removes it on the server, and a file added on another device is not removed there by an edit here.
- [x] Window code: the hold timer that `drag/stack.rs` and `drag/tabs.rs` each had, and the rule for which card the pointer is on, are in `drag/hold.rs`. It touches no window, so all platforms test it. Do the same with the next rule a polling loop needs.
- [ ] Recording: a microphone that gives only zeros for 1.5 seconds counts as blocked (`SILENT_DEVICE` in `speech/capture.rs`). Try it with a Bluetooth headset, which can take longer to wake up.
- [x] CSP: a release build allows neither `localhost` connections nor inline styles. Only the dev server needs them, so they are in `devCsp`. Checked by running the UI tests on the production build with the release policy.
- Keep a change under about 1,500 added lines. Split a larger feature into steps that each build.

## After this plan

UX fixes are a different pass. Use the heuristics skill then, on the running app, not while files are moving.

## Skills

Already in the repo and used for this work: `ponytail`, `rust-best-practices`, `tauri-v2`. `ux-heuristics` waits for the UX pass. `caveman` fights this plan: the steps need full names and file paths.

Worth adding under `.agents/skills/` before the next step:

| Skill | Use it when |
| --- | --- |
| `safe-refactor` | Every remaining step. One boundary, same proof before and after, no feature edits mixed in. |
| `verify-and-stop` | After a step is green. Stops the session from starting the next folder "while we're here." |
| `investigate-first` | A moved file fails a test and the cause is not an import path. |
| `surgical-patch` | The UX and bug pass after step 10. One behavior change, the callers of that function, nothing else. |
| `web-design-guidelines` | Together with `ux-heuristics` when that pass reviews contrast, focus, and labels. |

Do not add `vercel-react-best-practices`. This app is vanilla TypeScript.

## Status

- [x] 1. `src/editor/` and recursive IPC scan
- [x] 2. `src/media/`
- [x] 3. `src/look/`
- [x] 4. Stylesheet split, same cascade
- [x] 5. `src/stack/` — context plus layout, editor, look, audience, sections, and chrome
- [x] 6. `src/main.ts` composition root and `src/app/controllers/`
- [x] 7. `window_ctl` leaves (preview stays; pin, composer, and drag moved)
- [x] 8. `Db` impl groups
- [x] 9. Sync parsers
- [x] 10. Media clipboard
- [x] 11. `window_ctl/drag/`
- [x] 12. `commands/`
- [x] 13. Large files that remain
