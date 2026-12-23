//! B3: sync conflict and data-loss tests.
//!
//! These run the real `drain` / `apply_remote_memo` / `push_local_choice` code against a small stateful
//! in-process memos server (`FakeMemos`) and an in-memory `Db`. No Docker, no network, no secrets.
//!
//! One bug is still open, B3-8. Its test describes the behaviour we *want* and is marked
//! `#[ignore = "KNOWN BUG ..."]`. Run them with `cargo test data_loss_ -- --ignored`. When a fix lands,
//! remove the `#[ignore]` so the test guards it. All other tests are guards and run in `cargo test`.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use serde_json::{json, Value};

use super::super::db::{Db, API_FLAVOR};
use super::super::model::{CONFLICT, ERROR, LOCAL, PENDING, REMOTE, SYNCED};
use super::purge::purge_deleted;
use super::ApiFlavor;
use super::{
    apply_remote_memo, drain, materialize_remote, push_local_choice, refresh_index, take_offline,
};

const TOKEN: &str = "memos_pat_test";

// ---------------------------------------------------------------------------------------------
// Fake memos server
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct Memo {
    uid: String,
    content: String,
    visibility: String,
    space: String,
    created: i64,
    updated: i64,
    attachments: Vec<(String, String, Vec<u8>)>, // (resource uid, filename, bytes)
}

#[derive(Clone, Debug)]
#[allow(dead_code)] // `path` shows up in failure output via Debug
struct Req {
    method: String,
    path: String,
    body: String,
}

struct Gate {
    method: &'static str,
    path_has: String,
    arrived: Sender<()>,
    release: Mutex<Receiver<()>>,
}

#[derive(Default)]
struct State {
    memos: Vec<Memo>,
    next: u32,
    log: Vec<Req>,
    /// Added to the real clock to get "server time".
    skew_ms: i64,
    /// Server timestamps are floored to this many ms (real memos stores whole seconds).
    resolution_ms: i64,
    gates: Vec<Arc<Gate>>,
    /// Apply the next request with this method, then close the socket without answering.
    drop_reply_for: Option<&'static str>,
    /// Answer every PATCH with this status instead of applying it.
    patch_status: Option<u16>,
    /// Answer every DELETE with this status instead of applying it.
    delete_status: Option<u16>,
    /// Refuse uploads of a file with this name.
    refuse_upload: Option<&'static str>,
}

#[derive(Clone)]
struct FakeMemos {
    state: Arc<Mutex<State>>,
    pub base: String,
}

fn real_now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

impl State {
    fn server_now(&self) -> i64 {
        let now = real_now_ms() + self.skew_ms;
        if self.resolution_ms > 1 {
            now - now % self.resolution_ms
        } else {
            now
        }
    }
}

impl FakeMemos {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let state = Arc::new(Mutex::new(State {
            resolution_ms: 1,
            ..State::default()
        }));
        let shared = state.clone();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { continue };
                let shared = shared.clone();
                thread::spawn(move || serve(stream, shared));
            }
        });
        Self { state, base }
    }

    fn with<T>(&self, f: impl FnOnce(&mut State) -> T) -> T {
        f(&mut self.state.lock().unwrap())
    }

    /// A memo that was written on another device.
    fn seed(&self, content: &str) -> String {
        self.with(|s| {
            s.next += 1;
            let uid = format!("m{}", s.next);
            let now = s.server_now();
            s.memos.push(Memo {
                uid: uid.clone(),
                content: content.into(),
                visibility: "PRIVATE".into(),
                space: String::new(),
                created: now,
                updated: now,
                attachments: Vec::new(),
            });
            format!("memos/{uid}")
        })
    }

    /// An edit made on another device.
    fn remote_edit(&self, name: &str, content: &str) {
        self.with(|s| {
            let now = s.server_now();
            let memo = s
                .memos
                .iter_mut()
                .find(|m| format!("memos/{}", m.uid) == name)
                .expect("memo to edit");
            memo.content = content.into();
            memo.updated = now;
        });
    }

    fn remote_delete(&self, name: &str) {
        self.with(|s| s.memos.retain(|m| format!("memos/{}", m.uid) != name));
    }

    fn attach(&self, name: &str, resource: &str, filename: &str, bytes: &[u8]) {
        self.with(|s| {
            let memo = s
                .memos
                .iter_mut()
                .find(|m| format!("memos/{}", m.uid) == name)
                .expect("memo to attach to");
            memo.attachments
                .push((resource.into(), filename.into(), bytes.to_vec()));
        });
    }

    fn content_of(&self, name: &str) -> Option<String> {
        self.with(|s| {
            s.memos
                .iter()
                .find(|m| format!("memos/{}", m.uid) == name)
                .map(|m| m.content.clone())
        })
    }

    /// Names of the files the memo has on the server.
    fn files_of(&self, name: &str) -> Vec<String> {
        self.with(|s| {
            s.memos
                .iter()
                .filter(|m| format!("memos/{}", m.uid) == name)
                .flat_map(|m| {
                    m.attachments
                        .iter()
                        .map(|(_, filename, _)| filename.clone())
                })
                .collect()
        })
    }

    fn all_contents(&self) -> Vec<String> {
        self.with(|s| s.memos.iter().map(|m| m.content.clone()).collect())
    }

    fn requests(&self, method: &str) -> Vec<Req> {
        self.with(|s| {
            s.log
                .iter()
                .filter(|r| r.method == method)
                .cloned()
                .collect()
        })
    }

    fn set_skew(&self, ms: i64) {
        self.with(|s| s.skew_ms = ms);
    }

    fn set_resolution(&self, ms: i64) {
        self.with(|s| s.resolution_ms = ms);
    }

    /// Hold the next matching request (after it is applied, before the reply) until released.
    fn gate(&self, method: &'static str, path_has: &str) -> GateHandle {
        let (arrived_tx, arrived_rx) = channel();
        let (release_tx, release_rx) = channel();
        self.with(|s| {
            s.gates.push(Arc::new(Gate {
                method,
                path_has: path_has.into(),
                arrived: arrived_tx,
                release: Mutex::new(release_rx),
            }))
        });
        GateHandle {
            arrived: arrived_rx,
            release: release_tx,
        }
    }
}

struct GateHandle {
    arrived: Receiver<()>,
    release: Sender<()>,
}

impl GateHandle {
    /// Async on purpose: the tests run on a single-threaded runtime, so blocking here would stall the
    /// very task that has to send the request.
    async fn wait_until_held(&self) {
        for _ in 0..2000 {
            if self.arrived.try_recv().is_ok() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("request never reached the gate");
    }
    fn release(&self) {
        let _ = self.release.send(());
    }
}

fn read_request(stream: &mut TcpStream) -> Option<(String, String, String)> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut buf = Vec::new();
    let mut tmp = [0_u8; 4096];
    loop {
        let n = stream.read(&mut tmp).ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&tmp[..n]);
        let text = String::from_utf8_lossy(&buf).into_owned();
        let Some(end) = text.find("\r\n\r\n") else {
            continue;
        };
        let len = text[..end]
            .lines()
            .find_map(|l| {
                let (k, v) = l.split_once(':')?;
                k.eq_ignore_ascii_case("content-length")
                    .then(|| v.trim().parse::<usize>().ok())
                    .flatten()
            })
            .unwrap_or(0);
        if buf.len() >= end + 4 + len {
            let first = text.lines().next()?.to_string();
            let mut parts = first.split_whitespace();
            let method = parts.next()?.to_string();
            let path = parts.next()?.to_string();
            let body = String::from_utf8_lossy(&buf[end + 4..end + 4 + len]).into_owned();
            return Some((method, path, body));
        }
    }
}

fn reply(stream: &mut TcpStream, status: u16, body: &[u8]) {
    let head = format!(
        "HTTP/1.1 {status} STATUS\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body);
}

fn memo_json(m: &Memo) -> Value {
    json!({
        "name": format!("memos/{}", m.uid),
        "content": m.content,
        "visibility": m.visibility,
        "space": if m.space.is_empty() { Value::Null } else { json!(m.space) },
        "state": "NORMAL",
        // Numbers above 1e10 are read as milliseconds, below as seconds (see parse_time).
        "createTime": m.created,
        "updateTime": m.updated,
        "attachments": m.attachments.iter().map(|(uid, filename, _)| json!({
            "name": format!("attachments/{uid}"), "filename": filename, "type": "image/png"
        })).collect::<Vec<_>>(),
    })
}

/// Sets the files of a memo. A file belongs to one memo, so it leaves the one it was in.
fn link_files(memos: &mut [Memo], uid: &str, names: &[String]) {
    let mut files = Vec::new();
    for memo in memos.iter_mut() {
        let (linked, rest) = std::mem::take(&mut memo.attachments)
            .into_iter()
            .partition(|(file, _, _)| names.contains(file));
        files.extend::<Vec<_>>(linked);
        memo.attachments = if memo.uid == uid { Vec::new() } else { rest };
    }
    if let Some(memo) = memos.iter_mut().find(|memo| memo.uid == uid) {
        memo.attachments = files;
    }
}

fn serve(mut stream: TcpStream, shared: Arc<Mutex<State>>) {
    let Some((method, path, body)) = read_request(&mut stream) else {
        return;
    };
    let (route, query) = path.split_once('?').unwrap_or((path.as_str(), ""));
    let mut gate = None;
    let mut drop_reply = false;
    let (status, payload): (u16, Vec<u8>) = {
        let mut s = shared.lock().unwrap();
        s.log.push(Req {
            method: method.clone(),
            path: path.clone(),
            body: body.clone(),
        });
        if let Some(pos) = s
            .gates
            .iter()
            .position(|g| g.method == method && path.contains(&g.path_has))
        {
            gate = Some(s.gates.remove(pos));
        }
        if s.drop_reply_for == Some(method.as_str()) {
            s.drop_reply_for = None;
            drop_reply = true;
        }
        let now = s.server_now();
        let uid_of = |r: &str| r.rsplit('/').next().unwrap_or("").to_string();
        match (method.as_str(), route) {
            ("POST", "/api/memos") => {
                let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
                s.next += 1;
                let memo = Memo {
                    uid: format!("m{}", s.next),
                    content: v["content"].as_str().unwrap_or("").into(),
                    visibility: v["visibility"].as_str().unwrap_or("PRIVATE").into(),
                    space: v["space"].as_str().unwrap_or("").into(),
                    created: now,
                    updated: now,
                    attachments: Vec::new(),
                };
                let out = memo_json(&memo);
                s.memos.push(memo);
                (200, out.to_string().into_bytes())
            }
            ("GET", "/api/memos") => {
                let param = |key: &str| {
                    query
                        .split('&')
                        .find_map(|kv| kv.strip_prefix(&format!("{key}=")))
                        .map(str::to_string)
                };
                let size: usize = param("pageSize").and_then(|v| v.parse().ok()).unwrap_or(50);
                let from: usize = param("pageToken").and_then(|v| v.parse().ok()).unwrap_or(0);
                let end = (from + size).min(s.memos.len());
                let items: Vec<Value> = s.memos[from.min(end)..end].iter().map(memo_json).collect();
                let next = if end < s.memos.len() {
                    end.to_string()
                } else {
                    String::new()
                };
                (
                    200,
                    json!({"memos": items, "nextPageToken": next})
                        .to_string()
                        .into_bytes(),
                )
            }
            ("GET", r) if r.starts_with("/api/memos/") => {
                match s.memos.iter().find(|m| m.uid == uid_of(r)) {
                    Some(m) => (200, memo_json(m).to_string().into_bytes()),
                    None => (404, b"{}".to_vec()),
                }
            }
            ("PATCH", r) if r.starts_with("/api/memos/") => {
                if let Some(code) = s.patch_status {
                    (code, b"{}".to_vec())
                } else {
                    let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
                    let uid = uid_of(r);
                    match s.memos.iter_mut().find(|m| m.uid == uid) {
                        Some(m) => {
                            if let Some(content) = v["content"].as_str() {
                                m.content = content.into();
                            }
                            if let Some(vis) = v["visibility"].as_str() {
                                m.visibility = vis.into();
                            }
                            if let Some(space) = v.get("space") {
                                m.space = space.as_str().unwrap_or("").into();
                            }
                            m.updated = now;
                            let mut out = memo_json(m);
                            if let Some(items) = v["attachments"].as_array() {
                                let names: Vec<String> = items
                                    .iter()
                                    .map(|item| uid_of(item["name"].as_str().unwrap_or("")))
                                    .collect();
                                link_files(&mut s.memos, &uid, &names);
                                out = json!({ "updateTime": now });
                            }
                            (200, out.to_string().into_bytes())
                        }
                        None => (404, b"{}".to_vec()),
                    }
                }
            }
            ("DELETE", r) if r.starts_with("/api/memos/") => {
                let uid = uid_of(r);
                let before = s.memos.len();
                if s.delete_status.is_none() {
                    s.memos.retain(|m| m.uid != uid);
                }
                let applied = if s.memos.len() < before { 200 } else { 404 };
                (s.delete_status.unwrap_or(applied), b"{}".to_vec())
            }
            ("POST", "/api/v1/attachments") => {
                let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
                let filename = v["filename"].as_str().unwrap_or("").to_string();
                let memo = uid_of(v["memo"].as_str().unwrap_or(""));
                if s.refuse_upload == Some(filename.as_str()) {
                    (413, b"{}".to_vec())
                } else {
                    s.next += 1;
                    let uid = format!("a{}", s.next);
                    if let Some(m) = s.memos.iter_mut().find(|m| m.uid == memo) {
                        m.attachments
                            .push((uid.clone(), filename, b"\x89PNG".to_vec()));
                    }
                    let out = json!({ "name": format!("attachments/{uid}") });
                    (200, out.to_string().into_bytes())
                }
            }
            ("GET", r) if r.starts_with("/file/attachments/") => {
                let uid = r
                    .trim_start_matches("/file/attachments/")
                    .split('/')
                    .next()
                    .unwrap_or("");
                let bytes = s
                    .memos
                    .iter()
                    .flat_map(|m| m.attachments.iter())
                    .find(|(a, _, _)| a == uid)
                    .map(|(_, _, bytes)| bytes.clone());
                match bytes {
                    Some(bytes) => (200, bytes),
                    None => (404, b"{}".to_vec()),
                }
            }
            _ => (404, b"{}".to_vec()),
        }
    };
    if let Some(gate) = gate {
        let _ = gate.arrived.send(());
        let _ = gate
            .release
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(10));
    }
    if drop_reply {
        return; // socket closes with no reply
    }
    reply(&mut stream, status, &payload);
}

// ---------------------------------------------------------------------------------------------
// Rig
// ---------------------------------------------------------------------------------------------

struct Rig {
    db: Db,
    http: reqwest::Client,
    media_dir: PathBuf,
    fake: FakeMemos,
}

impl Rig {
    fn new() -> Self {
        let fake = FakeMemos::start();
        let db = Db::open_memory().unwrap();
        db.set_base_url(&fake.base).unwrap();
        db.set_access_token(TOKEN).unwrap();
        db.set_meta(API_FLAVOR, ApiFlavor::Latest.as_str()).unwrap();
        // Tests that start in the same millisecond must not share a folder.
        let media_dir = std::env::temp_dir().join(format!("memose-b3-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&media_dir).unwrap();
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .pool_max_idle_per_host(0)
            .build()
            .unwrap();
        Self {
            db,
            http,
            media_dir,
            fake,
        }
    }

    /// One sync cycle: list the server first (like the app does every 20 s), then push.
    async fn cycle(&self) -> super::DrainReport {
        drain(self.db.clone(), &self.http, &self.media_dir, true)
            .await
            .expect("drain")
    }

    /// A cycle that skips the listing, as the app does when the last one was under 20 s ago.
    async fn push_only(&self) -> super::DrainReport {
        drain(self.db.clone(), &self.http, &self.media_dir, false)
            .await
            .expect("drain")
    }

    /// Write a note the way the editor does and push it, so it is SYNCED and linked.
    async fn synced_note(&self, content: &str) -> (String, String) {
        let note = self.db.publish_note(None, content).unwrap();
        assert_eq!(note.sync_state, PENDING, "new note should queue for sync");
        self.cycle().await;
        let note = self.db.get(&note.id).unwrap().unwrap();
        assert_eq!(note.sync_state, SYNCED);
        (note.id, note.remote_name.expect("remote name after push"))
    }

    /// Pull a memo that was created elsewhere into a local note, with its body.
    async fn pulled_note(&self, content: &str) -> (String, String) {
        let name = self.fake.seed(content);
        self.cycle().await;
        let stub = self.stub_for(&name);
        assert_eq!(stub.sync_state, REMOTE);
        let full = materialize_remote(&self.db, &self.http, &self.media_dir, &stub.id)
            .await
            .unwrap();
        assert_eq!(full.sync_state, SYNCED);
        (full.id, name)
    }

    fn stub_for(&self, name: &str) -> super::super::model::Note {
        self.db
            .list_recent(200)
            .unwrap()
            .into_iter()
            .find(|n| n.remote_name.as_deref() == Some(name))
            .unwrap_or_else(|| panic!("no local note for {name}"))
    }

    fn note(&self, id: &str) -> super::super::model::Note {
        self.db.get(id).unwrap().unwrap()
    }

    fn delete(&self, id: &str) {
        let place = self.db.place_of(id).unwrap();
        assert!(self.db.trash_note(id, &place).unwrap().is_some());
    }

    /// What a sync cycle does once the time for Undo is over.
    async fn purge(&self) -> bool {
        purge_deleted(&self.db, &self.http, real_now_ms())
            .await
            .expect("purge")
    }

    /// Puts a file in the media folder and returns the line a memo shows it with.
    fn file(&self, name: &str) -> String {
        std::fs::write(self.media_dir.join(name), b"\x89PNG").unwrap();
        format!("![{name}](memose-media/{name})")
    }

    async fn take_offline(&self, id: &str) -> Result<(), crate::error::AppError> {
        take_offline(&self.db, &self.http, &self.media_dir, id).await
    }

    fn edit(&self, id: &str, content: &str) {
        let (changed, _) = self.db.save_edit(id, content).unwrap();
        assert!(changed, "edit should change the note");
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.media_dir);
    }
}

// ---------------------------------------------------------------------------------------------
// Guards: behaviour that protects user text today
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn data_loss_new_note_is_pushed_and_linked() {
    let rig = Rig::new();
    let (id, name) = rig.synced_note("shopping list").await;
    assert_eq!(rig.fake.content_of(&name).as_deref(), Some("shopping list"));
    assert_eq!(rig.note(&id).content, "shopping list");
}

#[tokio::test]
async fn data_loss_clean_remote_edit_is_pulled_into_a_synced_note() {
    let rig = Rig::new();
    let (id, name) = rig.synced_note("v1").await;
    rig.fake.set_skew(60_000); // the other device's edit is clearly later
    rig.fake.remote_edit(&name, "v2 from phone");
    rig.cycle().await;
    let note = rig.note(&id);
    assert_eq!(note.content, "v2 from phone");
    assert_eq!(note.sync_state, SYNCED);
}

#[tokio::test]
async fn data_loss_local_and_remote_edit_become_a_conflict_and_neither_side_is_overwritten() {
    let rig = Rig::new();
    let (id, name) = rig.synced_note("base").await;
    rig.edit(&id, "base + laptop edit");
    rig.fake.set_skew(60_000);
    rig.fake.remote_edit(&name, "base + phone edit");

    let report = rig.cycle().await;

    let note = rig.note(&id);
    assert_eq!(
        note.sync_state, CONFLICT,
        "divergent edits must not auto-merge"
    );
    assert_eq!(note.content, "base + laptop edit", "local text kept");
    assert_eq!(
        rig.fake.content_of(&name).as_deref(),
        Some("base + phone edit"),
        "server text kept: nothing was pushed over it"
    );
    assert!(!report.pushed);
    assert!(rig.fake.requests("PATCH").is_empty());

    // The server copy is parked on the note, so "keep remote" can still restore it.
    rig.db.resolve_remote(&id).unwrap();
    assert_eq!(rig.note(&id).content, "base + phone edit");
    assert_eq!(rig.note(&id).sync_state, SYNCED);
}

#[tokio::test]
async fn data_loss_a_conflicted_note_is_not_pushed_by_later_cycles() {
    let rig = Rig::new();
    let (id, name) = rig.synced_note("base").await;
    rig.edit(&id, "mine");
    rig.fake.set_skew(60_000);
    rig.fake.remote_edit(&name, "theirs");
    rig.cycle().await;
    assert_eq!(rig.note(&id).sync_state, CONFLICT);
    for _ in 0..3 {
        rig.cycle().await;
        rig.push_only().await;
    }
    assert_eq!(rig.fake.content_of(&name).as_deref(), Some("theirs"));
    assert!(rig.fake.requests("PATCH").is_empty());
    assert_eq!(rig.note(&id).content, "mine");
}

#[tokio::test]
async fn data_loss_keep_local_overwrites_the_server_only_on_the_users_choice() {
    let rig = Rig::new();
    let (id, name) = rig.synced_note("base").await;
    rig.edit(&id, "mine");
    rig.fake.set_skew(60_000);
    rig.fake.remote_edit(&name, "theirs");
    rig.cycle().await;
    assert_eq!(rig.note(&id).sync_state, CONFLICT);

    let note = push_local_choice(&rig.db, &rig.http, &rig.media_dir, &id)
        .await
        .unwrap();
    assert_eq!(note.sync_state, SYNCED);
    assert_eq!(note.content, "mine");
    assert_eq!(rig.fake.content_of(&name).as_deref(), Some("mine"));
}

#[tokio::test]
async fn data_loss_edit_made_while_a_push_is_in_flight_is_kept_and_pushed_next() {
    let rig = Rig::new();
    let (id, name) = rig.synced_note("one").await;
    rig.edit(&id, "two");
    let gate = rig.fake.gate("PATCH", &name);

    let cycle = {
        let db = rig.db.clone();
        let http = rig.http.clone();
        let dir = rig.media_dir.clone();
        tokio::spawn(async move { drain(db, &http, &dir, false).await })
    };
    gate.wait_until_held().await;
    rig.edit(&id, "three"); // typed while "two" is on the wire
    gate.release();
    let report = cycle.await.unwrap().unwrap();

    assert!(report.retry, "the stale push must ask for another pass");
    let note = rig.note(&id);
    assert_eq!(note.content, "three");
    assert_ne!(
        note.sync_state, SYNCED,
        "must not be marked synced with unpushed text"
    );

    rig.push_only().await;
    assert_eq!(rig.fake.content_of(&name).as_deref(), Some("three"));
    assert_eq!(rig.note(&id).sync_state, SYNCED);
}

#[tokio::test]
async fn data_loss_first_push_edited_in_flight_does_not_create_a_second_memo() {
    let rig = Rig::new();
    let note = rig.db.publish_note(None, "draft one").unwrap();
    let gate = rig.fake.gate("POST", "/api/memos");
    let cycle = {
        let db = rig.db.clone();
        let http = rig.http.clone();
        let dir = rig.media_dir.clone();
        tokio::spawn(async move { drain(db, &http, &dir, false).await })
    };
    gate.wait_until_held().await;
    rig.edit(&note.id, "draft two");
    gate.release();
    cycle.await.unwrap().unwrap();
    rig.push_only().await;

    assert_eq!(rig.fake.all_contents(), vec!["draft two".to_string()]);
    assert_eq!(rig.note(&note.id).sync_state, SYNCED);
}

#[tokio::test]
async fn data_loss_offline_private_notes_never_reach_the_server() {
    let rig = Rig::new();
    let secret = rig.db.publish_note(None, "bank pin 4921").unwrap();
    rig.db
        .set_audience(&secret.id, "OFFLINE_PRIVATE", "")
        .unwrap();
    rig.db.publish_note(None, "public-ish note").unwrap();
    // edit after the audience change too
    rig.db
        .save_edit(&secret.id, "bank pin 4921, card 1234")
        .unwrap();

    rig.cycle().await;
    rig.cycle().await;

    for req in rig
        .fake
        .requests("POST")
        .iter()
        .chain(rig.fake.requests("PATCH").iter())
    {
        assert!(
            !req.body.contains("4921"),
            "offline-private text left the device: {}",
            req.body
        );
    }
    assert_eq!(rig.fake.all_contents(), vec!["public-ish note".to_string()]);
    let note = rig.note(&secret.id);
    assert_eq!(note.sync_state, LOCAL);
    assert_eq!(note.content, "bank pin 4921, card 1234");
}

#[tokio::test]
async fn data_loss_over_limit_note_stays_local_with_its_text_and_is_not_truncated_on_the_wire() {
    let rig = Rig::new();
    let long = "x".repeat(9000); // above the 8192 fallback limit
    let note = rig.db.publish_note(None, &long).unwrap();
    rig.cycle().await;
    let after = rig.note(&note.id);
    assert_eq!(after.sync_state, ERROR);
    assert_eq!(after.content, long, "the full text stays on the device");
    assert!(after.last_error.is_some());
    assert!(
        rig.fake.requests("POST").is_empty(),
        "nothing partial was sent"
    );
}

#[tokio::test]
async fn data_loss_server_error_keeps_the_note_and_a_later_cycle_delivers_it() {
    let rig = Rig::new();
    let (id, name) = rig.synced_note("v1").await;
    rig.edit(&id, "v2");
    rig.fake.with(|s| s.patch_status = Some(503));
    rig.push_only().await;
    let failed = rig.note(&id);
    assert_eq!(failed.sync_state, ERROR);
    assert_eq!(failed.content, "v2");
    assert_eq!(rig.fake.content_of(&name).as_deref(), Some("v1"));

    rig.fake.with(|s| s.patch_status = None);
    rig.push_only().await;
    assert_eq!(rig.note(&id).sync_state, SYNCED);
    assert_eq!(rig.fake.content_of(&name).as_deref(), Some("v2"));
}

#[tokio::test]
async fn data_loss_memo_deleted_on_the_server_keeps_the_local_text() {
    let rig = Rig::new();
    let (id, name) = rig.synced_note("precious").await;
    rig.fake.remote_delete(&name);
    rig.edit(&id, "precious, edited after the server copy vanished");
    rig.cycle().await;
    let note = rig.note(&id);
    assert_eq!(
        note.content,
        "precious, edited after the server copy vanished"
    );
    assert_eq!(
        note.sync_state, ERROR,
        "surfaced as an error, not silently dropped or marked synced"
    );
}

#[tokio::test]
async fn data_loss_new_remote_memo_arrives_as_a_stub_and_materializes_in_full() {
    let rig = Rig::new();
    let body = "Title line\n\nsecond paragraph with more text";
    let name = rig.fake.seed(body);
    rig.cycle().await;
    let stub = rig.stub_for(&name);
    assert_eq!(stub.sync_state, REMOTE);
    assert_eq!(stub.content, "Title line", "stub only holds a preview");
    let full = materialize_remote(&rig.db, &rig.http, &rig.media_dir, &stub.id)
        .await
        .unwrap();
    assert_eq!(full.sync_state, SYNCED);
    assert!(full.content.contains("second paragraph with more text"));
}

#[tokio::test]
async fn data_loss_pending_edit_with_no_server_change_is_pushed_not_dropped() {
    let rig = Rig::new();
    let (id, name) = rig.synced_note("alpha").await;
    rig.edit(&id, "alpha beta");
    rig.cycle().await;
    assert_eq!(rig.fake.content_of(&name).as_deref(), Some("alpha beta"));
    assert_eq!(rig.note(&id).sync_state, SYNCED);
}

// ---------------------------------------------------------------------------------------------
// Fixed bugs. B3-8 among them is still open.
// ---------------------------------------------------------------------------------------------

/// Pushing keeps blank lines and indentation, so code and Markdown look the same on other devices.
#[tokio::test]
async fn data_loss_push_preserves_blank_lines_and_indentation() {
    let rig = Rig::new();
    let text = "Notes\n\nfn main() {\n    println!(\"hi\");\n}\n\n- item\n    - nested";
    let (_, name) = rig.synced_note(text).await;
    assert_eq!(rig.fake.content_of(&name).as_deref(), Some(text));
}

/// An edit saved while a pull fetches files is not overwritten by the server's text.
#[tokio::test]
async fn data_loss_edit_during_a_pull_is_not_overwritten() {
    let rig = Rig::new();
    let (id, name) = rig.synced_note("base").await;
    rig.fake.set_skew(60_000);
    rig.fake.remote_edit(&name, "base, server edit");
    rig.fake.attach(&name, "a1", "pic.png", b"\x89PNG fake");
    let gate = rig.fake.gate("GET", "/file/attachments/a1");

    let memos = {
        let page = super::list_memos(&rig.http, &rig.fake.base, ApiFlavor::Latest, TOKEN, "")
            .await
            .unwrap();
        page.memos
    };
    let memo = memos.into_iter().next().unwrap();
    let pull = {
        let db = rig.db.clone();
        let http = rig.http.clone();
        let dir = rig.media_dir.clone();
        let base = rig.fake.base.clone();
        tokio::spawn(async move { apply_remote_memo(&http, &db, &dir, &base, TOKEN, memo).await })
    };
    gate.wait_until_held().await;
    rig.edit(&id, "base, typed on the laptop during the pull");
    gate.release();
    pull.await.unwrap().unwrap();

    let note = rig.note(&id);
    assert!(
        note.content.contains("typed on the laptop during the pull") || note.sync_state == CONFLICT,
        "local edit lost: state={} content={:?}",
        note.sync_state,
        note.content
    );
}

/// An edit typed while "Keep this" is being sent waits for a push of its own.
#[tokio::test]
async fn data_loss_edit_during_keep_local_is_not_marked_synced() {
    let rig = Rig::new();
    let (id, name) = rig.synced_note("base").await;
    rig.edit(&id, "mine");
    rig.fake.set_skew(60_000);
    rig.fake.remote_edit(&name, "theirs");
    rig.cycle().await;
    assert_eq!(rig.note(&id).sync_state, CONFLICT);

    let gate = rig.fake.gate("PATCH", &name);
    let keep = {
        let db = rig.db.clone();
        let http = rig.http.clone();
        let dir = rig.media_dir.clone();
        let id = id.clone();
        tokio::spawn(async move { push_local_choice(&db, &http, &dir, &id).await })
    };
    gate.wait_until_held().await;
    rig.edit(&id, "mine, plus one more sentence");
    gate.release();
    keep.await.unwrap().unwrap();

    let note = rig.note(&id);
    let server = rig.fake.content_of(&name).unwrap();
    assert!(
        note.sync_state != SYNCED || note.content == server,
        "note is SYNCED but local={:?} server={:?}",
        note.content,
        server
    );
}

/// A memo that was never opened has only its first line here, so its text is fetched before the server
/// copy is deleted.
#[tokio::test]
async fn data_loss_offline_private_on_an_unopened_stub_keeps_the_full_text() {
    let rig = Rig::new();
    let body = "Preview line\n\nthe rest of a long memo that only exists on the server";
    let name = rig.fake.seed(body);
    rig.cycle().await;
    let stub = rig.stub_for(&name);
    assert_eq!(stub.sync_state, REMOTE);

    rig.take_offline(&stub.id).await.unwrap();
    assert!(rig.fake.content_of(&name).is_none());

    let after = rig.note(&stub.id);
    assert!(
        after.content.contains("the rest of a long memo"),
        "full body is gone everywhere; local note holds only {:?} (state {})",
        after.content,
        after.sync_state
    );
}

/// A push looks at the server first, also in a pass that skipped the list.
#[tokio::test]
async fn data_loss_push_does_not_overwrite_a_newer_server_edit_it_has_not_seen() {
    let rig = Rig::new();
    let (id, name) = rig.synced_note("base").await;
    rig.fake.set_skew(60_000);
    rig.fake.remote_edit(&name, "base + phone edit");
    rig.edit(&id, "base + laptop edit");

    rig.push_only().await;

    let server = rig.fake.content_of(&name).unwrap();
    let note = rig.note(&id);
    assert!(
        server == "base + phone edit" || note.sync_state == CONFLICT,
        "phone edit overwritten: server={server:?} local state={}",
        note.sync_state
    );
}

/// The stored time is the server's own, so a clock that runs behind hides no edits.
#[tokio::test]
async fn data_loss_remote_edit_is_seen_even_if_the_server_clock_lags_the_client() {
    let rig = Rig::new();
    rig.fake.set_skew(-20_000); // server clock 20 s behind this machine
    let (id, name) = rig.synced_note("base").await;
    rig.fake.remote_edit(&name, "edited on the phone 5 s later"); // server stamp is ~20 s older than our push stamp
    rig.cycle().await;
    assert_eq!(
        rig.note(&id).content,
        "edited on the phone 5 s later",
        "the phone edit was never pulled"
    );
}

/// Servers keep whole seconds, so at the same time the text decides.
#[tokio::test]
async fn data_loss_two_server_edits_in_one_second_are_both_seen() {
    let rig = Rig::new();
    rig.fake.set_resolution(1000);
    rig.fake.set_skew(60_000);
    let (id, name) = rig.pulled_note("first").await;
    rig.fake.remote_edit(&name, "second");
    rig.cycle().await;
    assert_eq!(rig.note(&id).content, "second");
    rig.fake.remote_edit(&name, "third, same second");
    rig.cycle().await;
    assert_eq!(rig.note(&id).content, "third, same second");
}

/// BUG B3-8. `refresh_index` reads at most 4 pages of 50 memos and stops silently. Anyone with more than 200
/// memos never sees the rest, and nothing says so.
#[tokio::test]
#[ignore = "KNOWN BUG B3-8: refresh_index stops after 200 memos without telling the user"]
async fn data_loss_all_remote_memos_are_indexed_beyond_200() {
    let rig = Rig::new();
    for n in 0..230 {
        rig.fake.seed(&format!("memo number {n}"));
    }
    refresh_index(
        &rig.http,
        &rig.db,
        &rig.media_dir,
        &rig.fake.base,
        TOKEN,
        ApiFlavor::Latest,
    )
    .await
    .unwrap();
    // list_recent caps at 200, so count through the remote-name lookup instead.
    let mut linked = 0;
    for n in 1..=230 {
        if rig
            .db
            .remote_link(&format!("memos/m{n}"))
            .unwrap()
            .is_some()
        {
            linked += 1;
        }
    }
    assert_eq!(
        linked, 230,
        "only {linked} of 230 remote memos were indexed"
    );
}

/// B3-9. `create_memo` is not idempotent. If the server stores the memo but the reply is lost (timeout,
/// dropped connection), Memose recorded an error and the next cycle sent the same text again: two server
/// memos, and the first one came back as a second local note.
#[tokio::test]
async fn data_loss_lost_create_reply_does_not_duplicate_the_memo() {
    let rig = Rig::new();
    let note = rig.db.publish_note(None, "only once please").unwrap();
    rig.fake.with(|s| s.drop_reply_for = Some("POST"));
    rig.push_only().await;
    assert_eq!(rig.note(&note.id).sync_state, ERROR);
    rig.push_only().await;
    rig.cycle().await;

    let copies = rig
        .fake
        .all_contents()
        .into_iter()
        .filter(|c| c == "only once please")
        .count();
    assert_eq!(copies, 1, "server holds {copies} copies");
    assert_eq!(rig.note(&note.id).sync_state, SYNCED);
    assert_eq!(rig.db.list_recent(10).unwrap().len(), 1);
}

#[tokio::test]
async fn data_loss_a_lost_create_is_found_after_the_memo_was_listed() {
    let rig = Rig::new();
    let note = rig.db.publish_note(None, "only once please").unwrap();
    rig.fake.with(|s| s.drop_reply_for = Some("POST"));
    rig.push_only().await;
    // The list shows the copy as a memo of its own before the next push.
    rig.cycle().await;
    assert_eq!(rig.fake.all_contents(), ["only once please"]);
    let notes = rig.db.list_recent(10).unwrap();
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].id, note.id);
    assert_eq!(notes[0].sync_state, SYNCED);
}

#[tokio::test]
async fn data_loss_a_failed_create_does_not_take_over_another_memo() {
    let rig = Rig::new();
    let (linked, linked_name) = rig.synced_note("same words").await;
    let old = rig.fake.seed("same words");
    rig.fake.with(|s| {
        let uid = old.trim_start_matches("memos/").to_string();
        let memo = s.memos.iter_mut().find(|memo| memo.uid == uid).unwrap();
        memo.created -= 86_400_000;
    });
    let public = rig.fake.seed("same words");
    rig.fake
        .with(|s| s.memos.last_mut().unwrap().visibility = "PUBLIC".into());
    let note = rig.db.publish_note(None, "same words").unwrap();
    rig.db.mark_error(&note.id, "offline").unwrap();
    rig.push_only().await;
    let own = rig.note(&note.id).remote_name.unwrap();
    assert!(![&linked_name, &old, &public].contains(&&own), "{own}");
    assert_eq!(rig.note(&linked).remote_name.as_ref(), Some(&linked_name));
}

#[tokio::test]
async fn data_loss_removing_the_last_file_removes_it_on_the_server_and_undo_sends_it_again() {
    let rig = Rig::new();
    let text = format!("text\n{}", rig.file("12345678-a.png"));
    let (id, name) = rig.synced_note(&text).await;
    assert_eq!(rig.fake.files_of(&name), ["12345678-a.png"]);
    rig.edit(&id, "text");
    rig.push_only().await;
    assert!(rig.fake.files_of(&name).is_empty());
    rig.edit(&id, &text);
    rig.push_only().await;
    assert_eq!(rig.fake.files_of(&name), ["12345678-a.png"]);
    assert_eq!(rig.note(&id).content, text);
}

#[tokio::test]
async fn data_loss_a_file_the_memo_never_showed_is_not_removed_on_the_server() {
    let rig = Rig::new();
    let (id, name) = rig.synced_note("text").await;
    rig.fake.attach(&name, "phone1", "phone.png", b"\x89PNG");
    // Fetched, but the app was closed before the text got its line.
    rig.db
        .record_media_upload("12345678-p.png", "attachments/phone1", &name, "phone.png")
        .unwrap();
    rig.edit(&id, "text, edited");
    rig.push_only().await;
    assert_eq!(rig.fake.files_of(&name), ["phone.png"]);
    rig.edit(&id, &format!("text\n{}", rig.file("12345678-b.png")));
    rig.push_only().await;
    let mut files = rig.fake.files_of(&name);
    files.sort();
    assert_eq!(files, ["12345678-b.png", "phone.png"]);
}

#[tokio::test]
async fn data_loss_undo_of_a_delete_leaves_the_server_copy_alone() {
    let rig = Rig::new();
    let (id, name) = rig.synced_note("kept").await;
    rig.delete(&id);
    // Syncing while Undo is offered neither deletes the memo nor lists it again.
    assert!(!purge_deleted(&rig.db, &rig.http, real_now_ms() - 60_000)
        .await
        .unwrap());
    rig.cycle().await;
    assert!(rig.db.list_recent(10).unwrap().is_empty());
    assert!(rig.db.restore_note(&id).unwrap().is_some());
    rig.purge().await;
    rig.cycle().await;
    assert_eq!(rig.fake.content_of(&name).as_deref(), Some("kept"));
    assert!(rig.fake.requests("DELETE").is_empty());
    assert_eq!(rig.db.list_recent(10).unwrap().len(), 1);
    assert_eq!(rig.note(&id).sync_state, SYNCED);
}

#[tokio::test]
async fn data_loss_a_delete_reaches_the_server_after_the_undo_time() {
    let rig = Rig::new();
    let (id, name) = rig.synced_note("gone").await;
    rig.delete(&id);
    // A server error or a signed-out app does not lose the delete.
    rig.fake.with(|s| s.delete_status = Some(500));
    assert!(!rig.purge().await);
    rig.db.set_access_token("").unwrap();
    assert!(!rig.purge().await);
    rig.db.set_access_token(TOKEN).unwrap();
    rig.fake.with(|s| s.delete_status = None);
    rig.cycle().await;
    assert!(rig.db.list_recent(10).unwrap().is_empty());
    rig.purge().await;
    assert!(rig.fake.content_of(&name).is_none());
    assert!(rig.db.deleted_at(&id).unwrap().is_none());
    rig.cycle().await;
    assert!(rig.db.list_recent(10).unwrap().is_empty());
}

#[tokio::test]
async fn data_loss_a_delete_never_reaches_another_server() {
    let rig = Rig::new();
    let (id, _) = rig.synced_note("gone").await;
    rig.delete(&id);
    let other = FakeMemos::start();
    let same_name = other.seed("another memo");
    rig.db.set_base_url(&other.base).unwrap();
    rig.db.set_access_token(TOKEN).unwrap();
    rig.purge().await;
    assert!(other.requests("DELETE").is_empty());
    assert!(other.content_of(&same_name).is_some());
    assert!(rig.db.deleted_at(&id).unwrap().is_none());
}

#[tokio::test]
async fn data_loss_a_memo_the_server_refuses_to_delete_is_listed_again() {
    let rig = Rig::new();
    let (id, _) = rig.synced_note("shared").await;
    rig.delete(&id);
    rig.fake.with(|s| s.delete_status = Some(403));
    assert!(rig.purge().await);
    let note = rig.note(&id);
    assert_eq!(note.content, "shared");
    assert!(note.last_error.unwrap().contains("403"));
}

#[tokio::test]
async fn data_loss_a_memo_deleted_during_its_first_push_is_deleted_on_the_server_too() {
    let rig = Rig::new();
    let note = rig.db.publish_note(None, "new").unwrap();
    let gate = rig.fake.gate("POST", "/api/memos");
    let push = rig.push_only();
    let remove = async {
        gate.wait_until_held().await;
        rig.delete(&note.id);
        gate.release();
    };
    tokio::join!(push, remove);
    assert_eq!(rig.fake.all_contents(), ["new"]);
    rig.purge().await;
    assert!(rig.fake.all_contents().is_empty());
}

#[tokio::test]
async fn data_loss_text_flattened_by_an_older_version_is_not_pulled_over_the_memo() {
    let rig = Rig::new();
    let text = "Title\n\n    code";
    let (id, name) = rig.synced_note(text).await;
    rig.fake.set_skew(60_000);
    rig.fake.remote_edit(&name, "Title\ncode");
    rig.cycle().await;
    assert_eq!(rig.note(&id).content, text);
    rig.edit(&id, "Title\n\n    code\n    more");
    rig.cycle().await;
    assert_eq!(rig.note(&id).sync_state, SYNCED);
    assert_eq!(
        rig.fake.content_of(&name).as_deref(),
        Some("Title\n\n    code\n    more")
    );
}

#[tokio::test]
async fn data_loss_keep_local_does_not_replace_a_server_version_the_user_has_not_seen() {
    let rig = Rig::new();
    let (id, name) = rig.synced_note("base").await;
    rig.edit(&id, "mine");
    rig.fake.set_skew(60_000);
    rig.fake.remote_edit(&name, "theirs");
    rig.cycle().await;
    rig.fake.set_skew(120_000);
    rig.fake.remote_edit(&name, "theirs, and more");

    let keep = || push_local_choice(&rig.db, &rig.http, &rig.media_dir, &id);
    assert!(keep().await.is_err());
    assert_eq!(rig.note(&id).sync_state, CONFLICT);
    assert_eq!(
        rig.db.conflict_content(&id).unwrap().as_deref(),
        Some("theirs, and more")
    );
    assert_eq!(keep().await.unwrap().sync_state, SYNCED);
    assert_eq!(rig.fake.content_of(&name).as_deref(), Some("mine"));
}

#[tokio::test]
async fn data_loss_a_memo_made_offline_during_its_first_push_leaves_the_server() {
    let rig = Rig::new();
    let note = rig.db.publish_note(None, "secret").unwrap();
    let gate = rig.fake.gate("POST", "/api/memos");
    let push = rig.push_only();
    let hide = async {
        gate.wait_until_held().await;
        rig.take_offline(&note.id).await.unwrap();
        gate.release();
    };
    tokio::join!(push, hide);
    assert!(rig.fake.all_contents().is_empty());
    let note = rig.note(&note.id);
    assert_eq!(note.sync_state, LOCAL);
    assert_eq!(note.content, "secret");
    assert!(note.remote_name.is_none());
}

#[tokio::test]
async fn data_loss_an_audience_chosen_during_a_push_or_before_a_pull_is_kept() {
    let rig = Rig::new();
    let (id, name) = rig.synced_note("one").await;
    rig.edit(&id, "two");
    let gate = rig.fake.gate("PATCH", &name);
    let push = rig.push_only();
    let choose = async {
        gate.wait_until_held().await;
        rig.db.set_audience(&id, "PUBLIC", "").unwrap();
        gate.release();
    };
    let (report, ()) = tokio::join!(push, choose);
    assert!(report.retry);
    rig.push_only().await;
    let visibility = || rig.fake.with(|s| s.memos[0].visibility.clone());
    assert_eq!(visibility(), "PUBLIC");

    rig.db.set_audience(&id, "PROTECTED", "").unwrap();
    rig.fake.set_skew(60_000);
    rig.fake.remote_edit(&name, "three, from the phone");
    rig.cycle().await;
    assert_eq!(visibility(), "PROTECTED");
    let note = rig.note(&id);
    assert_eq!(note.content, "three, from the phone");
    assert_eq!(note.visibility.as_deref(), Some("PROTECTED"));
    assert_eq!(note.sync_state, SYNCED);
}

#[tokio::test]
async fn data_loss_offline_private_is_refused_while_something_is_only_on_the_server() {
    let rig = Rig::new();
    // A file that cannot be fetched.
    let name = rig.fake.seed("with a file");
    rig.fake.attach(&name, "a1", "pic.png", b"\x89PNG");
    rig.cycle().await;
    let id = rig.stub_for(&name).id;
    rig.fake
        .with(|s| s.memos[0].attachments[0].0 = "a/b".into());
    assert!(rig.take_offline(&id).await.is_err());
    assert_eq!(rig.fake.content_of(&name).as_deref(), Some("with a file"));
    rig.fake.with(|s| s.memos[0].attachments[0].0 = "a1".into());
    rig.take_offline(&id).await.unwrap();
    assert!(rig.note(&id).content.contains("](memose-media/"));

    // Two versions.
    let (id, name) = rig.synced_note("base").await;
    rig.edit(&id, "mine");
    rig.fake.set_skew(60_000);
    rig.fake.remote_edit(&name, "theirs");
    assert!(rig.take_offline(&id).await.is_err());
    assert_eq!(rig.note(&id).sync_state, CONFLICT);
    assert_eq!(rig.fake.content_of(&name).as_deref(), Some("theirs"));

    // Signed out, with only the first line here.
    let name = rig.fake.seed("first line\nsecond line");
    rig.cycle().await;
    let id = rig.stub_for(&name).id;
    rig.db.set_access_token("").unwrap();
    assert!(rig.take_offline(&id).await.is_err());
    assert_eq!(rig.note(&id).sync_state, REMOTE);
}

#[tokio::test]
async fn data_loss_files_stay_in_place_and_are_sent_once() {
    let rig = Rig::new();
    let text = format!("above\n{}\nbelow", rig.file("12345678-a.png"));
    let (id, name) = rig.synced_note(&text).await;
    rig.fake.set_skew(60_000);
    rig.cycle().await;
    rig.cycle().await;
    assert_eq!(rig.note(&id).content, text);
    rig.edit(&id, &format!("{text}, edited"));
    rig.cycle().await;
    rig.cycle().await;
    assert_eq!(rig.note(&id).content, format!("{text}, edited"));
    assert_eq!(rig.fake.files_of(&name), ["12345678-a.png"]);

    // An edit made elsewhere does not list the file twice.
    rig.fake.set_skew(120_000);
    rig.fake.remote_edit(&name, "above\nbelow, from the phone");
    rig.cycle().await;
    let content = rig.note(&id).content;
    assert!(content.contains("from the phone"));
    assert_eq!(content.matches("memose-media/").count(), 1, "{content}");
}

#[tokio::test]
async fn data_loss_typing_during_the_check_before_a_push_does_not_overwrite_the_server() {
    let rig = Rig::new();
    let (id, name) = rig.synced_note("base").await;
    rig.db.set_audience(&id, "PUBLIC", "").unwrap();
    rig.fake.set_skew(60_000);
    rig.fake.remote_edit(&name, "base, from the phone");
    rig.fake.attach(&name, "a1", "pic.png", b"\x89PNG");
    let gate = rig.fake.gate("GET", "/file/attachments/a1");
    let push = rig.push_only();
    let typing = async {
        gate.wait_until_held().await;
        rig.edit(&id, "base, typed here");
        gate.release();
    };
    let (report, ()) = tokio::join!(push, typing);
    assert!(report.retry);
    assert!(rig.fake.requests("PATCH").is_empty());

    rig.push_only().await;
    assert_eq!(rig.note(&id).sync_state, CONFLICT);
    assert_eq!(rig.note(&id).content, "base, typed here");
    assert_eq!(
        rig.fake.content_of(&name).as_deref(),
        Some("base, from the phone")
    );
}

#[tokio::test]
async fn data_loss_a_file_used_in_two_memos_stays_in_both() {
    let rig = Rig::new();
    let line = rig.file("12345678-a.png");
    let (first, first_name) = rig.synced_note(&format!("first\n{line}")).await;
    let (second, second_name) = rig.synced_note(&format!("second\n{line}")).await;
    for round in 0..2 {
        rig.edit(&first, &format!("first {round}\n{line}"));
        rig.cycle().await;
        rig.edit(&second, &format!("second {round}\n{line}"));
        rig.cycle().await;
    }
    assert_eq!(rig.fake.files_of(&first_name), ["12345678-a.png"]);
    assert_eq!(rig.fake.files_of(&second_name), ["12345678-a.png"]);
    assert_eq!(rig.note(&first).content, format!("first 1\n{line}"));
}

#[tokio::test]
async fn data_loss_a_refused_file_neither_holds_back_the_others_nor_unlinks_unknown_ones() {
    let rig = Rig::new();
    let (id, name) = rig.synced_note("files").await;
    // Added on another device, and not fetched here because the text did not change.
    rig.fake
        .attach(&name, "phone1", "phone.png", b"\x89PNG phone");
    rig.fake.with(|s| s.refuse_upload = Some("12345678-a.png"));
    let text = format!(
        "files\n{}\n{}",
        rig.file("12345678-a.png"),
        rig.file("12345678-b.png")
    );
    rig.edit(&id, &text);
    rig.push_only().await;
    let mut files = rig.fake.files_of(&name);
    files.sort();
    assert_eq!(files, ["12345678-b.png", "phone.png"]);

    // The text is there, and the memo says which file is not. It is not sent again on its own.
    let told = rig.note(&id);
    assert_eq!(told.sync_state, SYNCED);
    assert!(told.last_error.unwrap().contains("12345678-a.png"));
    let uploads = rig.fake.requests("POST").len();
    rig.push_only().await;
    assert_eq!(rig.fake.requests("POST").len(), uploads);

    rig.fake.with(|s| s.refuse_upload = None);
    rig.db.queue_retry(&id).unwrap();
    rig.push_only().await;
    assert_eq!(rig.fake.files_of(&name).len(), 3);
    assert_eq!(rig.note(&id).last_error, None);
}
