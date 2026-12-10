//! Plain JSON config: destination folder plus the source folders.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Config {
	#[serde(default)]
	pub destination: PathBuf,
	#[serde(default)]
	pub sources: Vec<PathBuf>,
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

/// %APPDATA%\BlindBack\config.json, falling back to the working folder.
pub fn config_path() -> PathBuf {
	match std::env::var_os("APPDATA") {
		Some(appdata) if !appdata.is_empty() => {
			PathBuf::from(appdata).join("BlindBack").join("config.json")
		}
		_ => PathBuf::from("blindback-config.json"),
	}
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
		};
		cfg.save(&path).expect("save");
		assert_eq!(Config::load(&path), cfg);
		let _ = std::fs::remove_file(&path);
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
