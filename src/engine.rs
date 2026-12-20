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

/// What to do with one file whose backup copy has changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangedAction {
	Overwrite,
	/// Copy beside the old backup copy, keeping both.
	Rename,
	Skip,
}

/// What a full sync would do, computed without writing anything.
/// Paths are relative to the source root; each list is sorted.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChangeSet {
	pub added: Vec<PathBuf>,
	pub changed: Vec<PathBuf>,
	pub deleted: Vec<PathBuf>,
	/// Files already identical in the backup.
	pub unchanged: usize,
}

impl ChangeSet {
	pub fn is_empty(&self) -> bool {
		self.added.is_empty() && self.changed.is_empty() && self.deleted.is_empty()
	}
}

/// The user's decisions for one planned sync. The defaults are the
/// mirror behaviour: overwrite changed files, apply deletions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decisions {
	/// Action for each changed file; a file with no entry is overwritten.
	pub changed: Vec<(PathBuf, ChangedAction)>,
	/// True applies the plan's deletions; false keeps them in the backup.
	pub apply_deletions: bool,
}

impl Default for Decisions {
	fn default() -> Self {
		Decisions {
			changed: Vec::new(),
			apply_deletions: true,
		}
	}
}

impl Decisions {
	pub fn action_for(&self, rel: &Path) -> ChangedAction {
		self.changed
			.iter()
			.find(|(path, _)| path == rel)
			.map(|(_, action)| *action)
			.unwrap_or(ChangedAction::Overwrite)
	}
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

/// Computes what mirroring `source` into `dst_root` would do, without
/// writing anything: new files, changed files, and backup entries the
/// source no longer has.
pub fn plan_tree(source: &Path, dst_root: &Path) -> Result<ChangeSet, String> {
	let mut plan = ChangeSet::default();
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
			let kind = entry
				.file_type()
				.map_err(|e| format!("Could not read {}: {e}", path.display()))?;
			if kind.is_dir() {
				stack.push(path);
			} else {
				let target = dst_root.join(&rel);
				if std::fs::symlink_metadata(&target).is_err() {
					plan.added.push(rel);
				} else if needs_copy(&path, &target) {
					plan.changed.push(rel);
				} else {
					plan.unchanged += 1;
				}
			}
		}
	}
	if dst_root.exists() {
		collect_deleted(dst_root, dst_root, &keep, &mut plan.deleted)?;
	}
	plan.added.sort();
	plan.changed.sort();
	plan.deleted.sort();
	Ok(plan)
}

fn collect_deleted(
	root: &Path,
	dir: &Path,
	keep: &HashSet<PathBuf>,
	deleted: &mut Vec<PathBuf>,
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
		if entry
			.file_type()
			.map(|k| k.is_dir())
			.unwrap_or(false)
		{
			collect_deleted(root, &path, keep, deleted)?;
		}
		if !keep.contains(&rel) {
			deleted.push(rel);
		}
	}
	Ok(())
}

/// The first free `name (2).ext`, `name (3).ext`, ... for `rel` inside
/// `dst_root`: where a renamed copy goes so both copies are kept. The
/// suffix matches the one `dest_root` gives same-name sources.
pub fn renamed_target(dst_root: &Path, rel: &Path) -> PathBuf {
	let parent = rel.parent().map(|p| p.to_path_buf()).unwrap_or_default();
	let stem = rel
		.file_stem()
		.map(|s| s.to_string_lossy().into_owned())
		.unwrap_or_default();
	let file_name = rel
		.file_name()
		.map(|n| n.to_string_lossy().into_owned())
		.unwrap_or_default();
	let extension = rel
		.extension()
		.map(|e| format!(".{}", e.to_string_lossy()))
		.unwrap_or_default();
	let mut n = 2;
	loop {
		let candidate = if stem.is_empty() {
			parent.join(format!("{file_name} ({n})"))
		} else {
			parent.join(format!("{stem} ({n}){extension}"))
		};
		if !dst_root.join(&candidate).exists() {
			return candidate;
		}
		n += 1;
	}
}

/// Applies a plan from [`plan_tree`] under the user's decisions.
pub fn apply_plan(
	source: &Path,
	dst_root: &Path,
	plan: &ChangeSet,
	decisions: &Decisions,
) -> Result<SyncReport, String> {
	let mut report = SyncReport {
		copied: 0,
		skipped: plan.unchanged,
		deleted: 0,
	};
	std::fs::create_dir_all(dst_root)
		.map_err(|e| format!("Could not create {}: {e}", dst_root.display()))?;
	create_source_dirs(source, dst_root)?;
	for rel in &plan.added {
		copy_file(&source.join(rel), &dst_root.join(rel))?;
		report.copied += 1;
	}
	for rel in &plan.changed {
		match decisions.action_for(rel) {
			ChangedAction::Overwrite => {
				copy_file(&source.join(rel), &dst_root.join(rel))?;
				report.copied += 1;
			}
			ChangedAction::Rename => {
				let target = renamed_target(dst_root, rel);
				copy_file(&source.join(rel), &dst_root.join(&target))?;
				report.copied += 1;
			}
			ChangedAction::Skip => {
				report.skipped += 1;
			}
		}
	}
	if decisions.apply_deletions {
		for rel in &plan.deleted {
			let target = dst_root.join(rel);
			if std::fs::symlink_metadata(&target).is_ok() {
				remove_path(&target)?;
				report.deleted += 1;
			}
		}
	}
	Ok(report)
}

/// Creates the backup copy of every source folder, including empty ones,
/// so a plan application mirrors the full tree shape.
fn create_source_dirs(source: &Path, dst_root: &Path) -> Result<(), String> {
	let mut stack = vec![source.to_path_buf()];
	while let Some(dir) = stack.pop() {
		let entries = std::fs::read_dir(&dir)
			.map_err(|e| format!("Could not read {}: {e}", dir.display()))?;
		for entry in entries {
			let entry = entry.map_err(|e| format!("Could not read {}: {e}", dir.display()))?;
			let kind = entry
				.file_type()
				.map_err(|e| format!("Could not read {}: {e}", entry.path().display()))?;
			if kind.is_dir() {
				let path = entry.path();
				let rel = path
					.strip_prefix(source)
					.map_err(|_| {
						format!("{} is outside {}", path.display(), source.display())
					})?;
				let target = dst_root.join(rel);
				std::fs::create_dir_all(&target)
					.map_err(|e| format!("Could not create {}: {e}", target.display()))?;
				stack.push(path);
			}
		}
	}
	Ok(())
}

/// Mirrors `source` into `dst_root`: copies new and changed files, then
/// deletes destination entries that no longer exist in the source.
pub fn sync_tree(source: &Path, dst_root: &Path) -> Result<SyncReport, String> {
	let plan = plan_tree(source, dst_root)?;
	apply_plan(source, dst_root, &plan, &Decisions::default())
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

	/// A synced tree, then one file added, one changed, one deleted.
	fn seeded_plan(name: &str) -> (PathBuf, PathBuf, PathBuf, ChangeSet) {
		let base = scratch(name);
		let src = base.join("Docs");
		let dst = base.join("Backup").join("Docs");
		put(&src.join("same.txt"), "same");
		put(&src.join("edit.txt"), "before");
		put(&src.join("sub").join("gone.txt"), "gone");
		sync_tree(&src, &dst).expect("seed sync");
		put(&src.join("new.txt"), "new");
		put(&src.join("edit.txt"), "after, edited");
		std::fs::remove_file(src.join("sub").join("gone.txt")).expect("delete source");
		let plan = plan_tree(&src, &dst).expect("plan");
		(base, src, dst, plan)
	}

	#[test]
	fn plan_classifies_added_changed_and_deleted() {
		let (base, _src, _dst, plan) = seeded_plan("classify");
		assert_eq!(plan.added, vec![PathBuf::from("new.txt")]);
		assert_eq!(plan.changed, vec![PathBuf::from("edit.txt")]);
		assert_eq!(
			plan.deleted,
			vec![PathBuf::from("sub").join("gone.txt")]
		);
		assert_eq!(plan.unchanged, 1);
		let _ = std::fs::remove_dir_all(&base);
	}

	#[test]
	fn plan_writes_nothing() {
		let (base, _src, dst, _plan) = seeded_plan("readonly");
		assert!(!dst.join("new.txt").exists(), "plan must not copy");
		assert_eq!(
			std::fs::read_to_string(dst.join("edit.txt")).unwrap(),
			"before",
			"plan must not overwrite"
		);
		assert!(
			dst.join("sub").join("gone.txt").exists(),
			"plan must not delete"
		);
		let _ = std::fs::remove_dir_all(&base);
	}

	#[test]
	fn apply_rename_keeps_both_and_deletions_follow_the_decision() {
		let (base, src, dst, plan) = seeded_plan("apply");
		let decisions = Decisions {
			changed: vec![(PathBuf::from("edit.txt"), ChangedAction::Rename)],
			apply_deletions: false,
		};
		let report = apply_plan(&src, &dst, &plan, &decisions).expect("apply");
		assert_eq!(report.copied, 2, "the added file and the renamed copy");
		assert_eq!(report.deleted, 0, "deletions were kept");
		assert_eq!(std::fs::read_to_string(dst.join("edit.txt")).unwrap(), "before");
		assert_eq!(
			std::fs::read_to_string(dst.join("edit (2).txt")).unwrap(),
			"after, edited"
		);
		assert!(dst.join("sub").join("gone.txt").exists(), "kept deletion stays");
		let plan = plan_tree(&src, &dst).expect("replan");
		let report = apply_plan(&src, &dst, &plan, &Decisions::default()).expect("apply mirror");
		assert_eq!(report.deleted, 2, "the kept deletion and the renamed copy");
		assert!(!dst.join("sub").join("gone.txt").exists());
		assert_eq!(
			std::fs::read_to_string(dst.join("edit.txt")).unwrap(),
			"after, edited"
		);
		let _ = std::fs::remove_dir_all(&base);
	}

	#[test]
	fn apply_skip_and_overwrite_per_file() {
		let (base, src, dst, plan) = seeded_plan("skip");
		let decisions = Decisions {
			changed: vec![(PathBuf::from("edit.txt"), ChangedAction::Skip)],
			apply_deletions: true,
		};
		let report = apply_plan(&src, &dst, &plan, &decisions).expect("apply");
		assert_eq!(report.copied, 1, "only the added file copies");
		assert_eq!(report.skipped, 2, "unchanged plus the skipped change");
		assert_eq!(std::fs::read_to_string(dst.join("edit.txt")).unwrap(), "before");
		let plan = plan_tree(&src, &dst).expect("replan");
		let decisions = Decisions {
			changed: vec![(PathBuf::from("edit.txt"), ChangedAction::Overwrite)],
			apply_deletions: true,
		};
		apply_plan(&src, &dst, &plan, &decisions).expect("apply overwrite");
		assert_eq!(
			std::fs::read_to_string(dst.join("edit.txt")).unwrap(),
			"after, edited"
		);
		let _ = std::fs::remove_dir_all(&base);
	}

	#[test]
	fn rename_target_takes_the_first_free_suffix() {
		let base = scratch("rename");
		let dst = base.join("Backup");
		put(&dst.join("a.txt"), "1");
		assert_eq!(
			renamed_target(&dst, Path::new("a.txt")),
			PathBuf::from("a (2).txt")
		);
		put(&dst.join("a (2).txt"), "2");
		assert_eq!(
			renamed_target(&dst, Path::new("a.txt")),
			PathBuf::from("a (3).txt")
		);
		assert_eq!(
			renamed_target(&dst, Path::new("sub").join("a.txt").as_path()),
			PathBuf::from("sub").join("a (2).txt")
		);
		put(&dst.join("noext"), "1");
		assert_eq!(
			renamed_target(&dst, Path::new("noext")),
			PathBuf::from("noext (2)")
		);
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
