# Architecture

Memose is a **Tauri v2** desktop app with a **vanilla TypeScript** frontend (no React or Vue) and a **Rust** backend. The UI is HTML, CSS, and DOM modules. The OS window, tray, SQLite, file I/O, and useMemos sync live in Rust.

## High-level shape

```
┌─────────────────────────────────────────────────────────┐
│  WebView (WKWebView / WebView2 / WebKitGTK)             │
│  index.html + src/main.ts   → composer / pinned memos   │
│  settings.html + src/settings.ts → settings window      │
│  invoke() / listen()  ──IPC──►  #[tauri::command]       │
└─────────────────────────────────────────────────────────┘
                          │
┌─────────────────────────────────────────────────────────┐
│  Rust crate memose_lib  (src-tauri/)                    │
│  windows, tray, shortcuts, SQLite, HTTP sync, media     │
└─────────────────────────────────────────────────────────┘
```

`npm run tauri dev` starts Vite on port 1420, then loads that URL into a native window. `npm run tauri build` runs `tsc && vite build` and ships `dist/` inside the native binary.

The frontend never talks to SQLite or HTTP. It calls `invoke("...")` and listens for events; Rust owns persistence, network, and window chrome.

## Frontend: HTML pages, not UI components

UI structure is **static HTML**. Behavior is **TypeScript modules** that query those IDs and mutate the DOM.

Vite is configured as a multi-page build (`vite.config.ts`) with two entries:

| Entry | Script | Role |
| --- | --- | --- |
| `index.html` | `src/main.ts` | Memo card: editor, recent list, pin window, media lightbox |
| `settings.html` | `src/settings.ts` | Settings: visibility, shortcuts, useMemos sync |

Markup for the note card, toolbar, audience popover, conflict banner, recent list, stack container, and resize handles lives in `index.html`. Settings tabs live in `settings.html`. Shared look is in `src/styles.css`. It imports `shell.css`, `header.css`, `controls.css`, `field.css`, `highlight.css`, `media.css`, and `preview.css` from `src/styles/` in that order, then the recent list. Settings use `src/settings.css`.

### TypeScript modules (`src/`)

These are helpers, not a component framework:

| Module | Role |
| --- | --- |
| `main.ts` | Composition root: mode detection, context/state creation, controller mounting, Tauri lifecycle wiring |
| `app/context.ts` / `app/state.ts` / `app/backend.ts` | Required DOM/runtime dependencies, explicitly owned feature state, typed Tauri IPC adapter |
| `app/controllers/editor-controller.ts` | Editor document, rendering, preview, history, toolbar, media host, editor-view persistence |
| `app/controllers/session-controller.ts` | Composer/pinned memo lifecycle, draft persistence, pin/delete/conflict workflows, window sizing |
| `app/controllers/recent-controller.ts` | Recent memo list, search, selection, and list pin actions |
| `app/controllers/audience-controller.ts` | Visibility/space selection, sync status, settings reload, audience persistence |
| `app/controllers/look-controller.ts` | Theme, hue, opacity, coder appearance, swatches, look persistence |
| `app/controllers/input-controller.ts` | Keyboard/mouse shortcuts, tags, paste/drop, drag gestures, global input routing |
| `settings.ts` | Settings window controller. `settings.css` follows the system's light or dark appearance |
| `stack/index.ts` | Stack composition root: one context, then section, look, audience, layout, and window-chrome controllers |
| `stack/context.ts` | Stack dependencies and the per-window state those controllers close over |
| `stack/editor.ts` | Guest memo document, rendering, history, preview, and edit persistence |
| `stack/look.ts` | Guest theme, hue, coder, and look persistence |
| `stack/audience.ts` | Guest visibility, space, and audience persistence |
| `stack/layout.ts` | Fold, peek, header chrome, and window height |
| `stack/sections.ts` | Guest section DOM and stack-chain loading |
| `stack/chrome.ts` | Drag, resize, snap, cursor, and native file drop |
| `stack/resize-dir.ts` | Which edge or corner a gesture resize moves |
| `editor/` (`markdown-edit.ts`, `editor-blocks.ts`, `editor-field.ts`, `code-view.ts`, `textarea.ts`, `history.ts`, `md-highlight.ts`) | Block editor, read-only code views in preview, markdown transforms, undo |
| `media/` (`media-dnd.ts`, `media-elements.ts`, `files.ts`) | Paste/drop, resize, lightbox, attachments |
| `look/` (`look.ts`, `memo-chrome.ts`, `hue-pop.ts`, `audience-ui.ts`, `visibility.ts`, `sync-status.ts`, `memo-menu.ts`, `conflict-banner.ts`, `undo-toast.ts`) | Hue, theme, audience, sync icon, the ⋯ memo menu, conflict comparison, Undo of a delete |
| `shortcuts.ts` | Shortcut matching (shared with settings) |
| `types.ts` | `Note` / `MemoSpace` shapes matching Rust `#[serde(rename_all = "camelCase")]` |

`main.ts` boots in three modes from the **same** `index.html`:

1. **Composer** (`main` window) — new draft + recent list
2. **Pinned memo** — extra windows labeled `pin-<note-id>`, with `globalThis.__memosePin` injected
3. **Media preview** — window label `media-preview`, lightbox only

That split is at the bottom of `main.ts`: the composition root routes lifecycle events to the mounted controllers for pinned, preview, or composer mode.

## Tauri glue

Rust crate layout:

- `src-tauri/src/main.rs` — tiny binary: `memose_lib::run()`
- `src-tauri/src/lib.rs` — the real app: plugins, setup, command registry
- `src-tauri/tauri.conf.json` — one hidden frameless `main` window, CSP, `asset:` protocol for `$APPDATA/media/**`
- `src-tauri/capabilities/default.json` — which windows (`main`, `settings`, `media-preview`, `pin-*`) may call which APIs

On setup (`lib.rs`):

1. macOS: accessory app (menu bar, no Dock)
2. Create `app_data_dir/media/` and open `memose.db`
3. Move a plaintext sync token or model key from `memose.db` into the OS keychain (`Db::migrate_secrets`)
4. Put `AppState` (DB, HTTP client, sync channel, window flags) into Tauri's managed state
5. Attach window events, tray, global shortcuts, mouse-side-button hook
6. Start the sync worker and kick off the first cycle

Frontend calls look like:

```ts
invoke("save_edit", { id, content })
listen("notes-changed", () => { ... })
```

Every command is registered in `tauri::generate_handler![...]` in `lib.rs`. Implementations live in `src-tauri/src/commands/`, one file per area, and `commands.rs` re-exports them. Most are thin wrappers that call `notes::Db`, `window_ctl`, `media`, or the sync worker, then `app.emit(...)` so other windows refresh.

Tests in `tests/frontend.test.ts` enforce a **1-to-1 IPC contract**: every registered command must be invoked from the frontend, and every `invoke("...")` must exist on the Rust side.

Engineering rules for this boundary (no blocking the async runtime, path validation, lock discipline) are in [`quality-pipeline.md`](quality-pipeline.md).

## Rust backend layout

| Module | Job |
| --- | --- |
| `commands/` | IPC surface: notes, media, windows, pins, settings, sync, model prompts, speech |
| `notes/` | SQLite + sync |
| `window_ctl/` | Composer, pin windows, snap, stack, drag/resize |
| `tray.rs` | Tray icon + menu |
| `shortcuts.rs` | Global hotkeys persisted in SQLite `meta` |
| `mouse_hook.rs` | Mouse4/Mouse5 (macOS/Windows; no-op on Linux) |
| `media.rs` | Save/reveal attachments, sniff types, path safety. Paste and TIFF conversion live in `media/clipboard.rs` |
| `secrets.rs` | Keychain access for the sync token and model key; read/save/migration logic is in `notes/db/secrets.rs` |
| `state.rs` | Process-wide `AppState` |
| `error.rs` | `AppError` for IPC |

`AppState` holds the shared `Db`, media directory, `reqwest` client, sync job sender, and UI flags (`shown`, `pinned_mode`, flush generation counters).

## SQLite (local source of truth)

Opened at `{app_data_dir}/memose.db` in `notes::Db::open`. The wrapper is `Arc<Mutex<Connection>>` (`rusqlite`, bundled SQLite).

Main tables, created idempotently:

- **`notes`** — content, timestamps, `sync_state`, `remote_name`, pin geometry, look, audience, stack host
- **`meta`** — key/value: `base_url`, `access_token`, theme, default visibility/space, shortcuts, snap flag, space catalog JSON
- **`deleted_notes`** — deleted memos that can still be undone, or whose server copy is not deleted yet
- **`media_uploads`** — maps local `memose-media/<name>` files to remote attachment names

Extra note columns are added with `ensure_column` (`PRAGMA table_info` then `ALTER TABLE ... ADD COLUMN`) so old databases upgrade in place.

### Note lifecycle (`sync_state`)

| State | Meaning |
| --- | --- |
| `draft` | Unsaved composer text; empty content deletes it |
| `local` | Saved, no server configured |
| `pending` | Queued to push |
| `synced` | Matches server |
| `remote` | Stub from the server index; body fetched on open (`materialize`) |
| `conflict` | Both sides changed; UI lists where the two versions differ, then Keep this / Use server |
| `error` | Last push failed (`last_error`) |

Composer flow: typing → `upsert_draft` → hide/flush → `finalize_composer` / `commit_note` → `pending` or `local` → sync worker.

Edits of an already-synced note set `base_content` (last known server body) and `sync_state = pending`.

### Delete and Undo

`delete_note` moves the whole row from `notes` to `deleted_notes` (`notes/db/deleted.rs`) with its place in a stack and pin tab, so nothing lists, pushes or stacks it any more. Undo is offered for `UNDO_MS` (8 seconds); `restore_note` puts the row back. A deleted draft comes back as a saved memo.

- **Composer and stacked memos:** the window shows Undo.
- **A pinned memo on its own:** its window stays, empty but for Undo, until the time is over.
- **The top memo of a stack:** the next memo takes over the window and asks `deleted_above` whether to show Undo.

The server copy is deleted by the sync worker at the start of a cycle, `PURGE_AFTER_MS` after the delete (`notes/sync/purge.rs`). Without a connection or a token the delete waits in the table, also across restarts, and the memo is not listed again meanwhile. A memo from another server than the current one is only removed here. If the server refuses (400, 403, 405), the memo is listed again with the reason.

## Sync (useMemos, offline-first)

The worker, the push and the pull are in `src-tauri/src/notes/sync.rs`. The useMemos calls live in `notes/sync/api.rs`, attachments in `notes/sync/attachments.rs`. JSON parsers and request bodies live in `notes/sync/parse.rs`. A background Tokio task owns an `mpsc` of `Job`s:

- `Cycle` — debounce 400ms, coalesce extras, then `run_cycle`
- `Materialize(id)` — fetch a `remote` stub's full body + attachments
- `KeepLocal(id)` — conflict: push local over server, unless the server has a version the user has not seen

`request_sync` is called on launch, after saves, and after settings changes.

A cycle first deletes the server copies of memos whose undo time is over, then runs `drain`:

1. No-op unless `meta.base_url` and `access_token` exist
2. Detect/store API flavor (`Latest` `/api/memos` vs `V1` `/api/v1/memos`)
3. About every 20s: list remote memos + spaces (`refresh_index` / `refresh_spaces`)
4. Push every `pending`/`error` note (`push_note`): read the server's version first and pull it or mark a conflict, then create or PATCH, then upload attachments
5. Emit `notes-changed` / `spaces-changed` if anything moved

**Pull vs conflict** (`remote_change`): if the server text differs from `base_content` and its timestamp is not older than the stored one, pull; if the user also edited, mark `CONFLICT` and keep both `content` and `remote_content`. The stored timestamp is always the server's. Servers keep whole seconds, so at the same time the text decides. The `conflict_content` command returns `remote_content` for the comparison.

**Edits during a request:** database writes after a request compare the memo with what was read before it. Text or an audience changed meanwhile stays, and the memo is pushed again. A memo made offline-only during its first push is deleted on the server.

**Offline-only** (`take_offline`): the full text and the files are fetched before the server copy is deleted. The change is refused, with the reason in `last_error`, when a part cannot be fetched or the memo is in conflict.

**Media split:** local markdown uses `memose-media/<name>`. Sync strips those tokens for the remote body (`media::content_for_remote`), uploads binaries, and re-merges them on pull. Blank lines and indentation are sent as they are. Builds up to 1.1.0 removed them, so `media::same_as_remote` does not take such a server copy for an edit. A file on the server belongs to one memo, so `media_uploads` has a row per file and memo. Files sit in `$APPDATA/media/` and are served through Tauri's `asset:` protocol.

The useMemos token, the model server key and the speech server key live in the OS keychain (service `app.memose`, accounts `memos-token`, `llm-api-key` and `speech-api-key`) through the `keyring` crate. They are cached in memory per session, and one caller at a time reads the keychain, so windows and the sync worker that start together cause one read. Where no keychain works (Linux without a Secret Service daemon, or a failed write), the value falls back to plaintext `meta.access_token` / `meta.llm_api_key` / `meta.speech_api_key` as in earlier builds, and a plaintext value always wins on read because it is the newest. Settings says so next to the saved token or key (`Db::secret_in_plaintext`, `src/settings-secrets.ts`). At every start `migrate_secrets` moves any plaintext value into the keychain, checks it by reading it back, deletes the SQLite copy and runs `VACUUM`. The connection uses `PRAGMA secure_delete`. Earlier builds copied the keychain token into SQLite and left the keychain entry behind. On the first start the migration deletes that entry if SQLite has no token, so a token the user signed out of cannot come back.

## Native shell: windows, tray, shortcuts

1. **One hidden `main` window** is declared in `tauri.conf.json` (frameless, transparent, always-on-top, off-screen). It is the composer, not a normal document window.
2. **Tray** (`tray.rs`): left-click shows the composer at the tray/cursor; menu has Show, Auto organize, Settings, Launch at login, Quit.
3. **Global shortcuts** (Tauri plugin): new memo / toggle pinned. Side buttons go through `mouse_hook.rs`.
4. **Pinned memos** are extra WebViews of the same `index.html?pin=<id>`, label `pin-<uuid>`, with an init script setting `__memosePin`. Geometry is stored on the note row (`win_x` / `win_y` / `win_w` / `win_h`).
5. **Settings** is a separate `settings.html` window.
6. **Window chrome** (move and resize from anywhere, edge snap, stack-on-drop, fold, corner resize) is native code in `window_ctl/`, driven by IPC from `stack/chrome.ts` / `main.ts`.
7. **macOS** stays an accessory app until a pin/settings window needs focus; hiding calls `[NSApp hide:]` so the previous app gets keyboard back.

Platform-specific rules for WebView, clipboard, DPI, and Wayland are in [`quality-pipeline.md`](quality-pipeline.md).

## Data flow for a typical memo

```
User types in #blocks
    → editor controller serializes blocks
    → invoke("upsert_draft" | "save_edit" | "commit_note")
    → commands/notes.rs → notes::Db (SQLite)
    → request_sync(app)
    → sync worker HTTP to useMemos
    → emit("notes-changed")
    → all open WebViews refresh recent list / pinned body
```

HTML is the component tree, `src/*.ts` is UI logic, `commands/` is the API, `notes/db.rs` is persistence, `notes/sync.rs` is the network, and `window_ctl` is the desktop shell. The frontend is a view layer over a Rust app that owns windows, files, and the database.
