# BlindBack

Accessible immediate folder backup for Windows, built for NVDA and keyboard use.

Pick one or more source folders and one destination folder. Press Start backup.
BlindBack copies each source into its own subfolder of the destination, then
keeps watching. Edits, new files, renames, and deletes in a source apply to
the backup as they happen. Close the window and BlindBack keeps watching from
the tray icon. Use Exit in the tray menu, or the Exit button, to quit.

No encryption, no history, no cloud. The destination holds the last state of
each source, nothing more.

## Build

Rust with the wxDragon crates requires libclang and MSVC on PATH. On this
machine, use the script that builds inside vcvars64 with a trimmed PATH:

    scripts\build-release.cmd

The release binary lands at `target\release\blindback.exe`.

## Settings

Settings live in `%APPDATA%\BlindBack\config.json` and are plain text. You can
read or edit them in Notepad. The destination must not sit inside a source
folder.

## Keyboard

- Tab: move through the controls
- Alt+A: add a folder
- Alt+R: remove the selected folder
- Alt+B: choose the destination
- Alt+S: start or pause backup
- Alt+H: help
- Alt+X: exit (from the Exit button mnemonic)
