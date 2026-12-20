//! Plain JSON config: destination folder plus the source folders.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// The remembered answer for a file whose backup copy has changed.
/// `Ask` decides in the preview each time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChangedFileAction {
	#[default]
	Ask,
	Overwrite,
	Rename,
	Skip,
}

impl ChangedFileAction {
	/// The settings list order: Ask, Overwrite, Rename, Skip.
	pub fn from_index(index: u32) -> ChangedFileAction {
		match index {
			1 => ChangedFileAction::Overwrite,
			2 => ChangedFileAction::Rename,
			3 => ChangedFileAction::Skip,
			_ => ChangedFileAction::Ask,
		}
	}

	pub fn index(self) -> u32 {
		match self {
			ChangedFileAction::Ask => 0,
			ChangedFileAction::Overwrite => 1,
			ChangedFileAction::Rename => 2,
			ChangedFileAction::Skip => 3,
		}
	}
}

/// The remembered answer for the deletions a preview lists.
/// `Ask` decides in the preview each time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PreviewDeletions {
	#[default]
	Ask,
	Delete,
	Keep,
}

impl PreviewDeletions {
	/// The settings list order: Ask, Delete, Keep.
	pub fn from_index(index: u32) -> PreviewDeletions {
		match index {
			1 => PreviewDeletions::Delete,
			2 => PreviewDeletions::Keep,
			_ => PreviewDeletions::Ask,
		}
	}

	pub fn index(self) -> u32 {
		match self {
			PreviewDeletions::Ask => 0,
			PreviewDeletions::Delete => 1,
			PreviewDeletions::Keep => 2,
		}
	}
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Config {
	#[serde(default)]
	pub destination: PathBuf,
	#[serde(default)]
	pub sources: Vec<PathBuf>,
	/// Start BlindBack automatically at login.
	#[serde(default)]
	pub autostart: bool,
	/// Start with the window hidden in the tray.
	#[serde(default)]
	pub start_minimized: bool,
	/// Minutes between full incremental re-checks. Catches changes the
	/// watcher missed and retries a destination that was unreachable,
	/// such as a network drive or Hetzner Storage Box mount that dropped.
	/// 0 turns periodic re-checks off; changes still copy as they happen.
	#[serde(default = "default_resync_minutes")]
	pub resync_minutes: u32,
	/// Show what a full sync would add, change, and delete, and wait
	/// for the user's go-ahead before it writes anything. Watching
	/// still copies changes as they happen either way.
	#[serde(default)]
	pub preview_before_sync: bool,
	/// The remembered answer for changed files; `Ask` decides in the
	/// preview. The preview's "use this for all" writes here.
	#[serde(default)]
	pub changed_file_action: ChangedFileAction,
	/// The remembered answer for preview deletions; `Ask` decides in
	/// the preview. There is no silent path: with the preview off,
	/// deletions mirror at once, as they always have.
	#[serde(default)]
	pub preview_deletions: PreviewDeletions,
	/// Login for a remote (`sftp://` / `ftp://`) destination.
	#[serde(default)]
	pub remote_user: String,
	/// Remote password, or the private-key passphrase when a key file is
	/// set. Stored as plain text, like everything else in this file.
	#[serde(default)]
	pub remote_password: String,
	/// Private key file for SSH key login; client certificate file for
	/// FTPS certificate login. Empty means password login.
	#[serde(default)]
	pub remote_key_file: PathBuf,
}

fn default_resync_minutes() -> u32 {
	60
}

impl Default for Config {
	fn default() -> Self {
		Config {
			destination: PathBuf::new(),
			sources: Vec::new(),
			autostart: false,
			start_minimized: false,
			resync_minutes: default_resync_minutes(),
			preview_before_sync: false,
			changed_file_action: ChangedFileAction::Ask,
			preview_deletions: PreviewDeletions::Ask,
			remote_user: String::new(),
			remote_password: String::new(),
			remote_key_file: PathBuf::new(),
		}
	}
}

impl Config {
	/// A missing or unreadable file is an empty config, never an error:
	/// first launch must open a usable window.
	pub fn load(path: &std::path::Path) -> Config {
		fs_read(path)
			.and_then(|text| serde_json::from_str(&text).ok())
			.unwrap_or_default()
	}

	pub fn save(&self, path: &std::path::Path) -> Result<(), String> {
		if let Some(parent) = path.parent() {
			std::fs::create_dir_all(parent)
				.map_err(|e| format!("Could not create the settings folder: {e}"))?;
		}
		let text = serde_json::to_string_pretty(self)
			.map_err(|e| format!("Could not write the settings: {e}"))?;
		std::fs::write(path, text)
			.map_err(|e| format!("Could not save the settings: {e}"))
	}
}

fn fs_read(path: &std::path::Path) -> Option<String> {
	std::fs::read_to_string(path).ok()
}

/// Per-OS config location:
/// Windows %APPDATA%\BlindBack, macOS ~/Library/Application Support/BlindBack,
/// Linux $XDG_CONFIG_HOME/blindback or ~/.config/blindback.
pub fn config_path() -> PathBuf {
	#[cfg(windows)]
	{
		if let Some(appdata) = std::env::var_os("APPDATA").filter(|v| !v.is_empty()) {
			return PathBuf::from(appdata).join("BlindBack").join("config.json");
		}
	}
	#[cfg(target_os = "macos")]
	{
		if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
			return PathBuf::from(home)
				.join("Library/Application Support/BlindBack/config.json");
		}
	}
	#[cfg(not(any(windows, target_os = "macos")))]
	{
		if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
			return PathBuf::from(xdg).join("blindback/config.json");
		}
		if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
			return PathBuf::from(home).join(".config/blindback/config.json");
		}
	}
	PathBuf::from("blindback-config.json")
}

#[cfg(test)]
mod tests {
	use super::*;

	fn temp_file(name: &str) -> PathBuf {
		std::env::temp_dir().join(format!("blindback-cfg-{}-{name}.json", std::process::id()))
	}

	#[test]
	fn round_trip() {
		let path = temp_file("roundtrip");
		let cfg = Config {
			destination: PathBuf::from("D:\\Backup"),
			sources: vec![PathBuf::from("C:\\Docs"), PathBuf::from("C:\\Pics")],
			autostart: true,
			start_minimized: true,
			resync_minutes: 30,
			preview_before_sync: true,
			changed_file_action: ChangedFileAction::Rename,
			preview_deletions: PreviewDeletions::Keep,
			remote_user: "u123".to_string(),
			remote_password: "secret".to_string(),
			remote_key_file: PathBuf::from("C:\\keys\\id_ed25519"),
		};
		cfg.save(&path).expect("save");
		assert_eq!(Config::load(&path), cfg);
		let _ = std::fs::remove_file(&path);
	}

	#[test]
	fn old_config_without_resync_gets_default() {
		let path = temp_file("old");
		std::fs::write(&path, r#"{"destination":"D:\\Backup","sources":[]}"#).expect("seed");
		assert_eq!(Config::load(&path).resync_minutes, 60);
		let _ = std::fs::remove_file(&path);
	}

	#[test]
	fn old_config_without_preview_gets_ask_defaults() {
		let path = temp_file("oldpreview");
		std::fs::write(&path, r#"{"destination":"D:\\Backup","sources":[]}"#).expect("seed");
		let cfg = Config::load(&path);
		assert!(!cfg.preview_before_sync);
		assert_eq!(cfg.changed_file_action, ChangedFileAction::Ask);
		assert_eq!(cfg.preview_deletions, PreviewDeletions::Ask);
		let _ = std::fs::remove_file(&path);
	}

	#[test]
	fn action_indexes_round_trip() {
		for action in [
			ChangedFileAction::Ask,
			ChangedFileAction::Overwrite,
			ChangedFileAction::Rename,
			ChangedFileAction::Skip,
		] {
			assert_eq!(ChangedFileAction::from_index(action.index()), action);
		}
		for choice in [
			PreviewDeletions::Ask,
			PreviewDeletions::Delete,
			PreviewDeletions::Keep,
		] {
			assert_eq!(PreviewDeletions::from_index(choice.index()), choice);
		}
	}

	#[test]
	fn missing_and_corrupt_load_empty() {
		assert_eq!(Config::load(&temp_file("absent")), Config::default());
		let path = temp_file("corrupt");
		std::fs::write(&path, "{not json").expect("seed");
		assert_eq!(Config::load(&path), Config::default());
		let _ = std::fs::remove_file(&path);
	}
}
