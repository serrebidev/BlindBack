# Changelog

## 0.2.0

Backup that runs itself once configured, and network destinations that survive a dropped connection.

- Backup starts by itself on every launch once folders and a destination are set. Combined with "Start automatically at login", a configured BlindBack needs no attention after setup.
- New "Re-check every (minutes, 0 for off)" setting, 60 minutes by default. Each re-check is a full incremental sync: unchanged files are skipped, changes the watcher missed are copied, and a destination that was unreachable is retried.
- An unreachable destination no longer stops backup. BlindBack keeps watching, speaks one error, retries at each re-check, and speaks again only when the destination is reachable and the backup is up to date.
- The destination can be typed as well as browsed, so a network path (UNC share) works. A mapped network drive also works, which is how a Hetzner Storage Box is used: mount it in Windows Explorer over SMB/CIFS or WebDAV, then pick or type that path as the destination. BlindBack itself speaks no network protocol and sends nothing anywhere except the destination folder you choose.

## 0.1.0

First release.

- Immediate folder backup: pick one or more source folders and one destination, press Start backup, and changes copy as they happen.
- Each source gets its own subfolder of the destination; same-name sources get a numeric suffix.
- Deletes and renames in a source propagate to the backup at once.
- Window closes to the tray icon; watching continues from the tray menu.
- Fully keyboard and NVDA usable, with announcements only for real events.
- Plain JSON settings you can read and edit in Notepad.
- Destination inside a source folder is refused.
