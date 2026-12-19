# BlindBack design

Date: 2026-12-09. Status: approved approach (user said continue, 2026-12-09).

## Intent

BlindBack backs up folders the user chooses to one destination folder the
user chooses. Changes are backed up immediately as they happen. The process
must be fully usable with NVDA and keyboard only, and background cost must
be near zero when nothing changes. Encryption is not a goal.

## Goals

- Add/remove source folders; pick one destination folder.
- On Start: incremental full copy of each source to
  `destination\<source folder name>\...`, skipping files that already match.
- Then watch sources and copy each change as it happens.
- Deletes and renames in a source propagate to the backup at once.
- Window closes to a tray icon; watching continues. Tray menu: Open,
  Pause/Resume, Exit.
- Plain JSON config the user can read and edit in Notepad.
- Short screen-reader announcements for start, pause, errors, and copy
  completion. No continuous status churn.

## Non-goals

- No encryption, compression, snapshots, or history.
- No built-in cloud or network protocol. A destination on network
  storage mounted by the OS (mapped drive or UNC path) is in scope
  (added 0.2.0 for Hetzner Storage Box workflows).
- No deletion holding area (user chose propagate deletes).
- No service mode; tray app only.
- Scheduling (added 0.2.0): backup auto-starts on launch once
  configured, plus a configurable periodic incremental re-check
  (`resync_minutes`, default 60, 0 = off) that also retries an
  unreachable destination. No cron-style calendar scheduling.

## Constraints and user decisions

- Rust + wxDragon UI (user specified).
- Layout: one subfolder per source in the destination (user picked).
- Deletes: propagate at once (user picked).
- Background: tray app (user picked).
- Destination inside a source folder is refused (would loop).
- Two sources with the same folder name: second gets a numeric suffix.

## Approaches considered

1. `notify` crate watcher + single queued copy worker (picked).
   Windows change notifications cost nothing while idle. Debounce/settle
   delay lets an open file finish writing. One worker copies sequentially,
   which keeps disk sane.
2. Hand-written ReadDirectoryChangesW watcher. One less dependency, but
   overflow and rename-pair handling cost more than they save.
3. Periodic polling scan. Simplest, but constant disk reads fight the
   background performance goal and is not immediate.

## How it works

- Config in `%APPDATA%\BlindBack\config.json`: destination, source list,
  autostart-on-launch flag is out of scope for v1.
- Engine (no UI types): pure path mapping source->dest, incremental copy
  (size + modified time compare), temp-file-then-rename copy, delete,
  rename, tree walk. Unit-testable without a display.
- Watcher thread: `notify` recommended watcher, recursive on each source.
  Events are coalesced into paths and sent over an std mpsc channel.
- Worker thread: waits for paths, applies a short settle delay
  (200 ms, re-checked), then copies/deletes/renames as the event says.
  Rename events: treat as delete old + copy new (safe under notify
  semantics).
- UI thread: wxDragon event loop. Worker reports progress/errors through
  another mpsc channel; the UI polls it on a wx Timer at a low rate and
  updates the status line only when something happened. Errors are
  announced via trypsynth `live-region` (NVDA controller client) and shown
  in the status line.
- Tray: wx TaskBarIcon with a context menu. Close button hides the window
  instead of exiting; Exit is explicit from window or tray.

## Accessibility (standing app rules)

- Native wx controls only. A StaticText label before every control.
- Alt mnemonics on buttons. Logical tab order. Escape/Alt+F4 standard.
- Standard Windows folder dialogs for Add and Browse.
- Errors as plain sentences, no raw backtraces in the UI.
- A Help window listing keyboard commands.
- No live text churn: status changes only on real events, announcements
  only for start/pause/error/first-sync-done.

## Dependencies (all unpinned `*` per user rule)

- `wxdragon` from crates.io (trypsynth fork is behind at 0.9.21; see
  wxdragon-notes). default-features = false like BlindRadio, minus
  printing: keep only what a tray app needs.
- `live-region` from github.com/trypsynth/live-region (NVDA speech).
- `notify` - file watcher (no suitable crate under masonasons/cvs-health).
- `serde`, `serde_json` - config.
- std mpsc for channels; no crossbeam needed.

## Risks

- wxdragon-sys build needs libclang (LIBCLANG_PATH) and MSVC + ninja from
  vcvars64. Known-good setup exists on this machine (BlindRadio).
- Files locked/open during copy: temp+rename fails or retries once after
  the settle delay; error is reported, never silent.
- Symlinks/reparse points: copy the link target's content as a regular
  file/dir walk; do not follow junction loops (visited canonical set).
- Very large trees: initial copy is chunked per file; UI stays responsive
  because copying is on the worker thread.

## Notes

None blocking. Config location is the builder's call: %APPDATA%\BlindBack.
