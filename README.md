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

macOS (Apple silicon): install cmake, ninja, and pkg-config with Homebrew.
Point LIBCLANG_PATH at the Xcode command line tools lib directory. Then
`cargo build --release` produces `target/release/blindback`.

Linux: install a C++ toolchain, cmake, ninja, clang with libclang,
pkg-config, and the GTK 3 development package. Debian also needs
libasound2-dev and libssl-dev. Fedora names them alsa-lib-devel and
openssl-devel. Then `cargo build --release`.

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
