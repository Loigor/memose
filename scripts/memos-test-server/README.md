# memos test server

A throwaway [memos](https://github.com/usememos/memos) server for testing Memose sync by hand or from the
opt-in live smoke test. It is for local testing only: do not point it at real data.

- Image: `ghcr.io/usememos/memos:26.11.3`, pinned by digest in `compose.yaml`.
- Listens on `127.0.0.1:5230` only (`MEMOS_TEST_PORT` changes the port).
- Data is in tmpfs and disappears when the container stops.
- `seed.sh` creates an admin user with a random password, a personal access token that expires after 1 day, and two
  private memos. It prints the URL and token on stdout and writes nothing to disk. Never commit the token.

## Start, seed, stop

```sh
eval "$(scripts/memos-test-server/start.sh)"   # docker compose up + seed; exports MEMOS_TEST_URL / MEMOS_TEST_TOKEN
scripts/memos-test-server/stop.sh               # docker compose down -v; all data is gone
```

To re-seed a running server (for example after a restart wiped it), run
`eval "$(scripts/memos-test-server/seed.sh)"`.

## Live smoke test

With the two variables exported:

```sh
cargo test --manifest-path src-tauri/Cargo.toml live_memos_ -- --ignored --nocapture
```

It runs Memose's own sync calls: API probe, server limits, list spaces, then create, list and delete one memo. Without
the variables it prints a skip message and passes. Normal `npm test` and CI do not run it.

## In the app

Settings → Sync: server URL `http://127.0.0.1:5230`, access token `$MEMOS_TEST_TOKEN`, then "Test connection". The
expected API flavor is `latest`.

## Without Docker

The image holds a static Linux binary at `/usr/local/memos/memos`. If you have the binary from the same image, this is
equivalent:

```sh
memos --addr 127.0.0.1 --port 5230 --data "$(mktemp -d)" --config-dir "$(mktemp -d)"
```
