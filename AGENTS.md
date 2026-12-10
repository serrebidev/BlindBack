# BlindBack agent notes

Rust + wxDragon tray backup app. Spec: docs/superpowers/specs/2026-12-09-blindback-design.md.
Plan: docs/superpowers/plans/2026-12-09-blindback.md.

Rules that bite:

- Deps stay unpinned (`*`). wxdragon from crates.io, not the trypsynth fork
  (behind at 0.9.21). live-region from github.com/trypsynth/live-region.
- Build on this machine only via scripts/build-release.cmd. Plain cargo hits
  "input line too long" in the wx CMake scratch compile because the shell
  PATH is huge. LIBCLANG_PATH=C:\Program Files\LLVM\bin is required.
- wxDragon handlers that consume an event must call skip(false); unhandled
  paths skip(true). Timers must be held in state or they die silently.
- Every control needs a StaticText label created before it (wxMSW naming).
- UI work stays off the copy path: watcher worker thread copies, UI polls
  reports on a timer and only speaks real events.
- Deletes propagate to the backup on purpose (user decision 2026-12-09).
  Destination inside a source is refused in engine::check_layout.
