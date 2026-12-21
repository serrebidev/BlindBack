# Changelog

## 0.5.1

- Fix the Linux tray icon so it can be opened from the keyboard (Enter and the context menu now work, as with Telegram and Discord).

## 0.5.0

The backup preview now covers remote destinations too.

- With "Preview changes before backup" on, a full backup to an SSH/SFTP or FTP destination first lists what would be added, changed, and deleted on the server, and waits for your go-ahead, exactly like a local destination. Nothing is uploaded or deleted until you answer, and cancelling the preview copies nothing for that folder. The plan uses the same test the remote sync itself uses, so what the preview lists is what the backup would do: SSH compares size and modified time, FTP compares size.
- Changed files on the server get the same decisions as local ones: overwrite the backup copy, rename so both copies are kept, or skip the file. Deletions on the server get their own decision too: delete them, or keep them in the backup. The "When a file has changed" and "When the preview lists deletions" settings remember your answers for remote folders as well.

## 0.4.0

An optional preview before a full backup, so nothing is copied or deleted unseen.

- New "Preview changes before backup" setting, off by default. With it on, a full backup (at start, and at each re-check) first lists what would be added, changed, and deleted in each folder, and waits for your go-ahead. Nothing is written until you answer, and cancelling the preview copies nothing for that folder. Watching still copies changes as they happen; only full backups pause for the preview. The preview covers local destinations; remote destinations back up as before.
- Changed files are decided one by one, like Windows Explorer: overwrite the backup copy, rename so both copies are kept (the new copy gets a name like "report (2).txt"), or skip the file. "Use this for all changed files" answers for the rest and is remembered, so you are asked once.
- Deletions get their own decision: delete them from the backup, or keep them in the backup. The new "When a file has changed" and "When the preview lists deletions" settings hold your remembered answers, so BlindBack asks only until you have told it once. With the preview off, deletes still mirror at once, as they always have.

## 0.3.1

- "Start automatically at login" works in the Microsoft Store copy. Windows ignored the entry that copy made, so BlindBack never started. If you turn BlindBack off in Windows Settings, Apps, Startup, turn it on again there.

## 0.3.0

Remote destinations over SSH and FTP, with key and password login.

- The destination can now be a remote address: `sftp://`, `ssh://`, or `scp://` for SSH/SFTP, and `ftp://` or `ftps://` for FTP. Type it in the destination field, such as `sftp://your-storagebox.de/backup` for a Hetzner Storage Box with SSH/SFTP or FTP turned on.
- New remote login fields: user name, password, and key or certificate file. SSH logs in with the password, or with the private key file; the password field then holds the key passphrase when the key has one. FTP logs in with user name and password, or over FTPS with a client certificate file.
- Remote backup follows the same rules as local: each source gets its own subfolder, only new and changed files copy (SSH compares size and modified time; FTP compares size), deletes propagate, backup starts by itself once configured, and the periodic re-check retries an unreachable server.
- Passwords are stored as plain text in the settings file, like every other setting. Keep that file private.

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
