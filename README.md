# BlindBack

A vibe-coded, screen-reader-friendly immediate folder backup for Windows, macOS, and Linux. Pick your folders, press Start, and every change is copied to your backup as it happens — no schedules, no syncing rituals, nothing to remember.

[![Join SerrebiProjects on Telegram](https://img.shields.io/badge/Telegram-SerrebiProjects-2CA5E0?style=for-the-badge&logo=telegram&logoColor=white)](https://t.me/SerrebiProjects)
[![License: MIT](https://img.shields.io/badge/License-MIT-green?style=for-the-badge)](LICENSE)

**Questions, bugs, or release news?** Join the [SerrebiProjects Telegram group](https://t.me/SerrebiProjects), the fastest place to get help.

More serrebi projects: [projects.serrebiradio.com](https://projects.serrebiradio.com)

## Features

- Copies each source folder into its own subfolder of one destination you choose.
- Keeps watching after the first copy, so edits, new files, and renames land in the backup immediately.
- Deletes in a source delete the backup copy at once. This is deliberate: the destination always holds the last state of each source, nothing more.
- Skips files that already match on later runs, so restarting or adding a folder costs almost nothing.
- Two sources with the same folder name get a numeric suffix instead of overwriting each other.
- Refuses a destination inside a source folder, because the backup would end up copying itself.
- Closing the window hides BlindBack to the tray and watching continues. The tray menu opens the window, pauses or resumes backup, and exits.
- Optionally starts automatically when you log in, and stays minimized in the tray if you tick that box too.
- Speaks only real events through NVDA: backup started, paused, first copy finished, and errors. No continuous status chatter while it works.
- Costs almost nothing in the background while nothing changes. Copying happens on a worker thread, so the window stays responsive during a large first copy.
- Native controls with a label before every control, logical Tab order, and Alt mnemonics on every button. Standard Windows folder dialogs for Add and Browse.
- Settings are one plain JSON file you can read and edit in Notepad.
- No encryption, no compression, no snapshots, no history, and no cloud. What you see in the destination is exactly what your sources held last.

## Help

Press **Alt+H** (or the Help button) for the keyboard commands. The list is short:

- Tab: move through the controls
- Alt+A: add a folder
- Alt+R: remove the selected folder
- Alt+B: choose the destination
- Alt+S: start or pause backup
- Alt+H: help
- Alt+X: exit
- Alt+L: start automatically at login (checkbox)
- Alt+M: start minimized to the tray (checkbox)

## Download and install

Grab the latest build from the [Releases page](https://git.serrebiradio.com/serrebi/BlindBack/releases) on Forgejo, or from [GitHub releases](https://github.com/serrebidev/BlindBack/releases). For a version-by-version history, see the [changelog](CHANGELOG.md).

**Windows portable**

1. Download `BlindBack-vX.Y.Z-windows.zip`.
2. Extract it anywhere and run `blindback.exe` — no installation required.

**macOS (Apple silicon) and Linux**

Download `BlindBack-vX.Y.Z-macos.zip` or `BlindBack-vX.Y.Z-linux.tar.gz` from the same release, extract it anywhere, and run `blindback` from the extracted folder.

Settings live in `%APPDATA%\BlindBack\config.json`. On macOS they are in `~/Library/Application Support/BlindBack/config.json`, and on Linux in `$XDG_CONFIG_HOME/blindback/config.json` or `~/.config/blindback/config.json`. They are plain text, so you can read or fix them in any editor.

## Privacy policy

This program will not transfer any information to other networked systems unless specifically requested by the user or the person installing or operating it.

BlindBack has no telemetry, analytics, accounts, or cloud anything, and it makes no network connections at all. It copies files only between the folders you pick, on this machine.

## Building

BlindBack is Rust with the wxDragon crates, so you need a C++ toolchain, cmake, ninja, and libclang for your platform.

**Windows (this machine):** the shell PATH here is too long for the wxWidgets CMake compile, so build inside vcvars64 with a trimmed PATH:

    scripts\build-release.cmd

That sets `LIBCLANG_PATH=C:\Program Files\LLVM\bin` for you. The release binary lands at `target\release\blindback.exe`. Tests run the same way:

    scripts\test.cmd

**macOS (Apple silicon):** install cmake, ninja, and pkg-config with Homebrew, point `LIBCLANG_PATH` at the Xcode command line tools lib directory, then `cargo build --release` produces `target/release/blindback`.

**Linux:** install a C++ toolchain, cmake, ninja, clang with libclang, pkg-config, and the GTK 3 development package. Debian also needs `libasound2-dev` and `libssl-dev`; Fedora names them `alsa-lib-devel` and `openssl-devel`. Then `cargo build --release`.

## Contributing

Pull requests are welcome. If BlindBack has been useful to you, open a PR with a fix or feature and I'll review it.

## License

BlindBack is under the [MIT license](LICENSE) — use it, change it, redistribute it, or package it for a distro repository, no permission needed.

## Community and support

Report bugs and request features in [Issues](https://github.com/serrebidev/BlindBack/issues). For questions, feedback, and release news, join the [SerrebiProjects Telegram group](https://t.me/SerrebiProjects).

## Credits

See [CREDITS.md](CREDITS.md) for where the ideas behind this project came from, and the third-party projects it builds on.
