//! The copy engine: no UI, no watcher. Mirrors one source tree into its
//! destination subfolder, and applies single-path changes from the watcher.

use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};

/// What a full sync did, for the status line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SyncReport {
	pub copied: usize,
	pub skipped: usize,
	pub deleted: usize,
}

/// The folder name a source uses inside the destination.
pub fn root_name(source: &Path) -> String {
	source
		.file_name()
		.map(|n| n.to_string_lossy().into_owned())
		.filter(|n| !n.is_empty())
		.unwrap_or_else(|| "backup".to_string())
}

/// The destination subfolder for `source`.
/// Two sources sharing a folder name: the later one gets `Name (2)`, `(3)`...
pub fn dest_root(destination: &Path, source: &Path, sources: &[PathBuf]) -> PathBuf {
	let name = root_name(source);
	let mut seen = 0usize;
	for earlier in sources {
		if earlier == source {
			break;
		}
		if root_name(earlier) == name {
			seen += 1;
		}
	}
	if seen == 0 {
		destination.join(&name)
	} else {
		destination.join(format!("{name} ({})", seen + 1))
	}
}

/// True when `inner` is `outer` or sits under it. Canonical paths when both
/// exist; plain absolute components otherwise (a not-yet-created destination).
pub fn is_inside(inner: &Path, outer: &Path) -> bool {
	let inner = canonical_or_absolute(inner);
	let outer = canonical_or_absolute(outer);
	inner.starts_with(&outer)
}

fn strip_verbatim(path: PathBuf) -> PathBuf {
	// Windows canonical paths carry a verbatim prefix that a plain
	// absolute path does not; strip it so prefixes compare equal.
	let text = path.to_string_lossy();
	let stripped = text
		.strip_prefix(r"\\?\UNC\")
		.map(|rest| format!(r"\\{rest}"))
		.or_else(|| text.strip_prefix(r"\\?\").map(str::to_string));
	stripped.map(PathBuf::from).unwrap_or(path)
}

fn canonical_or_absolute(path: &Path) -> PathBuf {
	// Canonicalize the nearest existing ancestor and append the rest.
	// A not-yet-created destination can sit under a symlinked folder
	// (/var on macOS, /tmp on some Linux), and a plain lexical compare
	// against the canonical source would miss that.
	let mut existing = path.to_path_buf();
	let mut rest: Vec<std::ffi::OsString> = Vec::new();
	loop {
		if let Ok(real) = existing.canonicalize() {
			let mut out = strip_verbatim(real);
			for part in rest.iter().rev() {
				if part == ".." {
					out.pop();
				} else if part != "." {
					out.push(part);
				}
			}
			return out;
		}
		match existing.file_name() {
			Some(name) => {
				rest.push(name.to_os_string());
				existing.pop();
			}
			None => break,
		}
	}
	let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
	let mut out = PathBuf::new();
	for part in absolute.components() {
		match part {
			Component::CurDir => {}
			Component::ParentDir => {
				out.pop();
			}
			other => out.push(other.as_os_str()),
		}
	}
	out
}

/// Refuses a destination that would feed the backup back into a source.
pub fn check_layout(destination: &Path, sources: &[PathBuf]) -> Result<(), String> {
	if destination.as_os_str().is_empty() {
		return Err("Choose a destination folder first.".to_string());
	}
	for source in sources {
		if is_inside(destination, source) {
			return Err(format!(
				"The destination is inside {}, so the backup would copy itself. Choose a different destination.",
				source.display()
			));
		}
		if is_inside(source, destination) && destination != source {
			// A source inside the destination root but outside its own
			// subfolder is safe; only exact overlap loops.
			if is_inside(source, &dest_root(destination, source, sources)) {
				return Err(format!(
					"{} is inside its own backup folder. Move the source or the destination.",
					source.display()
				));
			}
		}
	}
	Ok(())
}

fn needs_copy(src: &Path, dst: &Path) -> bool {
	let (Ok(s), Ok(d)) = (std::fs::metadata(src), std::fs::metadata(dst)) else {
		return true;
	};
	if s.len() != d.len() {
		return true;
	}
	match (s.modified(), d.modified()) {
		(Ok(sm), Ok(dm)) => sm != dm,
		_ => true,
	}
}

/// Copies one file through a temporary sibling, then renames over the target.
/// The backup never holds a half-written file, and the copy keeps the
/// source timestamps so the next sync can skip it.
pub fn copy_file(src: &Path, dst: &Path) -> Result<(), String> {
	if let Some(parent) = dst.parent() {
		std::fs::create_dir_all(parent)
			.map_err(|e| format!("Could not create {}: {e}", parent.display()))?;
	}
	let tmp = dst.with_extension(format!(
		"{}.blindback-tmp",
		dst.extension().map(|e| e.to_string_lossy()).unwrap_or_default()
	));
	let tmp = if dst.extension().is_some() {
		tmp
	} else {
		let mut t = dst.as_os_str().to_owned();
		t.push(".blindback-tmp");
		PathBuf::from(t)
	};
	let copied = std::fs::copy(src, &tmp)
		.map_err(|e| format!("Could not copy {}: {e}", src.display()))?;
	let _ = copied;
	if let Ok(meta) = std::fs::metadata(src)
		&& let Ok(mtime) = meta.modified()
	{
		let times = std::fs::FileTimes::new().set_modified(mtime);
		let _ = std::fs::set_times(&tmp, times);
	}
	std::fs::rename(&tmp, dst).map_err(|e| {
		let _ = std::fs::remove_file(&tmp);
		format!("Could not save {}: {e}", dst.display())
	})
}

/// Deletes a backup file or folder tree. A missing path is not an error:
/// the watcher can report a path that was already handled.
pub fn remove_path(path: &Path) -> Result<(), String> {
	let meta = match std::fs::symlink_metadata(path) {
		Ok(m) => m,
		Err(_) => return Ok(()),
	};
	let result = if meta.is_dir() && !meta.file_type().is_symlink() {
		std::fs::remove_dir_all(path)
	} else {
		std::fs::remove_file(path)
	};
	result.map_err(|e| format!("Could not delete {}: {e}", path.display()))
}

/// Mirrors `source` into `dst_root`: copies new and changed files, then
/// deletes destination entries that no longer exist in the source.
pub fn sync_tree(source: &Path, dst_root: &Path) -> Result<SyncReport, String> {
	let mut report = SyncReport::default();
	std::fs::create_dir_all(dst_root)
		.map_err(|e| format!("Could not create {}: {e}", dst_root.display()))?;
	let mut keep: HashSet<PathBuf> = HashSet::new();
	let mut stack = vec![source.to_path_buf()];
	while let Some(dir) = stack.pop() {
		let entries = std::fs::read_dir(&dir)
			.map_err(|e| format!("Could not read {}: {e}", dir.display()))?;
		for entry in entries {
			let entry = entry.map_err(|e| format!("Could not read {}: {e}", dir.display()))?;
			let path = entry.path();
			let rel = path
				.strip_prefix(source)
				.map_err(|_| format!("{} is outside {}", path.display(), source.display()))?
				.to_path_buf();
			keep.insert(rel.clone());
			let target = dst_root.join(&rel);
			let kind = entry
				.file_type()
				.map_err(|e| format!("Could not read {}: {e}", path.display()))?;
			if kind.is_dir() {
				std::fs::create_dir_all(&target)
					.map_err(|e| format!("Could not create {}: {e}", target.display()))?;
				stack.push(path);
			} else if needs_copy(&path, &target) {
				copy_file(&path, &target)?;
				report.copied += 1;
			} else {
				report.skipped += 1;
			}
		}
	}
	prune_gone(dst_root, dst_root, source, &keep, &mut report)?;
	Ok(report)
}

fn prune_gone(
	root: &Path,
	dir: &Path,
	_source: &Path,
	keep: &HashSet<PathBuf>,
	report: &mut SyncReport,
) -> Result<(), String> {
	let Ok(entries) = std::fs::read_dir(dir) else {
		return Ok(());
	};
	for entry in entries.flatten() {
		let path = entry.path();
		let rel = match path.strip_prefix(root) {
			Ok(r) => r.to_path_buf(),
			Err(_) => continue,
		};
		let is_dir = entry
			.file_type()
			.map(|k| k.is_dir())
			.unwrap_or(false);
		if is_dir {
			prune_gone(root, &path, _source, keep, report)?;
			if !keep.contains(&rel)
				&& let Ok(mut rd) = std::fs::read_dir(&path)
				&& rd.next().is_none()
			{
				let _ = std::fs::remove_dir(&path);
				report.deleted += 1;
			}
		} else if !keep.contains(&rel) {
			remove_path(&path)?;
			report.deleted += 1;
		}
	}
	Ok(())
}

/// Applies one watched path: copies it (file or folder created) or deletes
/// its backup copy when the source path is gone.
pub fn sync_path(source_root: &Path, dst_root: &Path, path: &Path) -> Result<(), String> {
	let rel = match path.strip_prefix(source_root) {
		Ok(r) => r.to_path_buf(),
		Err(_) => return Ok(()),
	};
	let target = dst_root.join(&rel);
	match std::fs::symlink_metadata(path) {
		Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => {
			std::fs::create_dir_all(&target)
				.map_err(|e| format!("Could not create {}: {e}", target.display()))
		}
		Ok(_) => copy_file(path, &target),
		Err(_) => remove_path(&target),
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn scratch(name: &str) -> PathBuf {
		let dir = std::env::temp_dir().join(format!("blindback-test-{}-{name}", std::process::id()));
		let _ = std::fs::remove_dir_all(&dir);
		std::fs::create_dir_all(&dir).expect("scratch");
		dir
	}

	fn put(path: &Path, text: &str) {
		if let Some(parent) = path.parent() {
			std::fs::create_dir_all(parent).expect("parent");
		}
		std::fs::write(path, text).expect("write");
	}

	#[test]
	fn sync_copies_then_skips_then_recopies_after_edit() {
		let base = scratch("sync");
		let src = base.join("Docs");
		let dst = base.join("Backup").join("Docs");
		put(&src.join("a.txt"), "one");
		put(&src.join("sub").join("b.txt"), "two");
		let first = sync_tree(&src, &dst).expect("first sync");
		assert_eq!(first.copied, 2);
		assert_eq!(std::fs::read_to_string(dst.join("sub/b.txt")).unwrap(), "two");
		let second = sync_tree(&src, &dst).expect("second sync");
		assert_eq!(second.copied, 0, "unchanged files are skipped");
		assert_eq!(second.skipped, 2);
		put(&src.join("a.txt"), "one edited");
		let third = sync_tree(&src, &dst).expect("third sync");
		assert_eq!(third.copied, 1);
		assert_eq!(std::fs::read_to_string(dst.join("a.txt")).unwrap(), "one edited");
		let _ = std::fs::remove_dir_all(&base);
	}

	#[test]
	fn sync_path_covers_edit_delete_and_rename() {
		let base = scratch("path");
		let src = base.join("Docs");
		let dst = base.join("Backup").join("Docs");
		put(&src.join("a.txt"), "v1");
		sync_tree(&src, &dst).expect("seed");
		put(&src.join("a.txt"), "v2");
		sync_path(&src, &dst, &src.join("a.txt")).expect("edit");
		assert_eq!(std::fs::read_to_string(dst.join("a.txt")).unwrap(), "v2");
		std::fs::rename(src.join("a.txt"), src.join("b.txt")).expect("rename");
		sync_path(&src, &dst, &src.join("a.txt")).expect("old gone");
		sync_path(&src, &dst, &src.join("b.txt")).expect("new here");
		assert!(!dst.join("a.txt").exists());
		assert_eq!(std::fs::read_to_string(dst.join("b.txt")).unwrap(), "v2");
		std::fs::remove_file(src.join("b.txt")).expect("delete");
		sync_path(&src, &dst, &src.join("b.txt")).expect("delete applies");
		assert!(!dst.join("b.txt").exists());
		let _ = std::fs::remove_dir_all(&base);
	}

	#[test]
	fn same_name_sources_get_suffix_and_layout_is_checked() {
		let dest = PathBuf::from("Backup");
		let one = PathBuf::from("one").join("Docs");
		let two = PathBuf::from("two").join("Docs");
		let sources = vec![one.clone(), two.clone()];
		assert_eq!(dest_root(&dest, &one, &sources), dest.join("Docs"));
		assert_eq!(dest_root(&dest, &two, &sources), dest.join("Docs (2)"));
		let base = scratch("layout");
		let src = base.join("Docs");
		std::fs::create_dir_all(&src).expect("src");
		assert!(check_layout(&src.join("Backup"), &[src.clone()]).is_err());
		assert!(check_layout(&base.join("Elsewhere"), &[src]).is_ok());
		let _ = std::fs::remove_dir_all(&base);
	}
}
