# BlindBack Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A Rust + wxDragon tray app that immediately backs up chosen folders to one chosen destination.

**Architecture:** Pure engine module (copy/delete/rename/config, unit-tested), a notify-based watcher feeding an mpsc queue to one copy worker thread, and a wxDragon UI (BlindRadio patterns) polling worker reports on a timer. Window closes to tray.

**Tech Stack:** Rust 2024, wxdragon (crates.io), live-region (trypsynth), notify, serde/serde_json. All deps unpinned `*`.

**Spec:** docs/superpowers/specs/2026-12-09-blindback-design.md

## Global Constraints

- One subfolder per source in destination; same-name sources get numeric suffix.
- Deletes/renames propagate at once. Destination inside a source is refused.
- Copies go temp-file-then-rename. Skip unchanged = same size and modified time.
- No continuous UI churn; announce only start/pause/error/sync-done.
- Every control gets a StaticText label created before it. Standard folder dialogs.
- Explicit Exit only; window close hides to tray while watching.

## Review Focus

- Source file still being written when copied: settle delay + temp/rename; a failed copy reports an error instead of a silent partial file.
- Destination inside a source: refused at Add and at Start, with a plain sentence.
- Source deleted while watching: worker deletes backup copy, no error storm.
- Two sources with the same folder name: second maps to `Name (2)`.
- Config missing or corrupt on launch: start empty, never crash, say so in status.

---

### Task 1: Engine + config

**Files:**
- Create: `blindback/Cargo.toml`, `blindback/src/engine.rs`, `blindback/src/config.rs`, `blindback/src/main.rs` (stub `fn main() {}`)
- Test: unit tests in engine.rs/config.rs

**Interfaces:**
- Produces: `dest_root_for(dest, source, all_sources) -> PathBuf`; `sync_tree(source, dest_root, report) -> Result<SyncReport, String>`; `copy_file(src, dst)` temp+rename; `apply_change(kind, src_root, dst_root, path)`; `Config { destination: PathBuf, sources: Vec<PathBuf> }` with `load(path)`, `save(path)`; `config_path() -> PathBuf` (%APPDATA%\BlindBack\config.json).

- [ ] Tests: initial sync copies tree; second sync skips unchanged; edit copies new content; delete removes dest file; rename moves it; same-name suffix; dest-inside-source refused; config round-trip; corrupt config loads empty.
- [ ] Run: `cargo test engine config` (fails first: stubs).
- [ ] Implement engine + config.
- [ ] Run: `cargo test` passes.

### Task 2: Watcher + worker

**Files:**
- Create: `blindback/src/watch.rs`
- Modify: `blindback/src/main.rs`

**Interfaces:**
- Consumes: engine `apply_change`, `sync_tree`.
- Produces: `start(sources, dest, report_tx) -> WatchHandle` with `Pause` via channel/`stop()`. Reports: `Report::{Progress(String), Done(String), Error(String)}` over mpsc.

- [ ] notify recommended watcher, recursive per source; events coalesced by path in worker; 200 ms settle before copy; worker loop on std mpsc.
- [ ] Manual check in Task 4 smoke test (touch a file, backup updates).

### Task 3: UI + tray

**Files:**
- Modify: `blindback/src/main.rs`; create `blindback/src/ui.rs`, `blindback/src/tray.rs` only if main gets long (prefer ui.rs holding window+tray).

**Interfaces:**
- Consumes: Task 1 config/engine signatures, Task 2 `start`.
- Produces: window (source ListBox, Add/Remove, destination TextCtrl read-only + Browse, Start/Pause button, status StaticText, live-region label), tray icon with Open/Pause/Exit, Help dialog, close-hides-to-tray, poll timer (250 ms) draining reports.

- [ ] Build compiles with LIBCLANG_PATH set inside vcvars64.
- [ ] Keyboard-only walkthrough of every control; labels read correctly.

### Task 4: Verify

- [ ] `cargo test` all pass.
- [ ] `cargo build --release` succeeds.
- [ ] Smoke: launch exe, add a temp source + destination, Start, edit a file, confirm backup changes and deletion propagates, Exit from tray.
