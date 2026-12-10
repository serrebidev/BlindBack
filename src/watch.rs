//! Background watching: one thread owns the notify watcher and the copy
//! work. The UI only sends a start snapshot in and receives short reports.
//! Idle cost is the OS change notification, so a quiet folder costs nothing.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, SyncSender, channel};
use std::time::Duration;

use notify::{EventKind, RecursiveMode, Watcher};

use crate::config::Config;
use crate::engine;

/// What the worker tells the UI. Kept tiny so the UI thread wakes rarely.
#[derive(Clone, Debug)]
pub enum Report {
	/// A sentence for the status line and the screen reader.
	Said(String),
	/// A failure, spoken at high priority.
	Error(String),
}

pub struct WatchHandle {
	stop: Option<std::sync::mpsc::Sender<()>>,
	join: Option<std::thread::JoinHandle<()>>,
}

impl WatchHandle {
	pub fn stop(&mut self) {
		if let Some(tx) = self.stop.take() {
			let _ = tx.send(());
		}
		if let Some(join) = self.join.take() {
			let _ = join.join();
		}
	}
}

impl Drop for WatchHandle {
	fn drop(&mut self) {
		self.stop();
	}
}

/// Starts the worker: full incremental sync first, then watching.
pub fn start(config: Config, report_tx: SyncSender<Report>) -> WatchHandle {
	let (stop_tx, stop_rx) = channel::<()>();
	let join = std::thread::spawn(move || run(config, report_tx, stop_rx));
	WatchHandle {
		stop: Some(stop_tx),
		join: Some(join),
	}
}

fn stopped(stop_rx: &Receiver<()>) -> bool {
	match stop_rx.try_recv() {
		Ok(()) | Err(std::sync::mpsc::TryRecvError::Disconnected) => true,
		Err(std::sync::mpsc::TryRecvError::Empty) => false,
	}
}

fn dest_for(config: &Config, source: &Path) -> PathBuf {
	engine::dest_root(&config.destination, source, &config.sources)
}

fn run(config: Config, report_tx: SyncSender<Report>, stop_rx: Receiver<()>) {
	// First pass: mirror everything that is missing or changed.
	let mut copied = 0usize;
	for source in &config.sources {
		if stopped(&stop_rx) {
			return;
		}
		match engine::sync_tree(source, &dest_for(&config, source)) {
			Ok(rep) => copied += rep.copied,
			Err(e) => {
				let _ = report_tx.send(Report::Error(e));
				return;
			}
		}
	}
	let _ = report_tx.send(Report::Said(format!(
		"Backup up to date. {copied} file(s) copied. Watching for changes."
	)));

	let (event_tx, event_rx) = channel::<notify::Result<notify::Event>>();
	let mut watcher = match notify::recommended_watcher(move |res| {
		let _ = event_tx.send(res);
	}) {
		Ok(w) => w,
		Err(e) => {
			let _ = report_tx.send(Report::Error(format!("Could not start watching: {e}")));
			return;
		}
	};
	for source in &config.sources {
		if let Err(e) = watcher.watch(source, RecursiveMode::Recursive) {
			let _ = report_tx.send(Report::Error(format!(
				"Could not watch {}: {e}",
				source.display()
			)));
			return;
		}
	}

	loop {
		if stopped(&stop_rx) {
			return;
		}
		// Block briefly for the first event, then let a burst settle so a
		// file still being written is copied once, complete.
		let first = match event_rx.recv_timeout(Duration::from_millis(250)) {
			Ok(r) => r,
			Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
			Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
		};
		let mut paths: Vec<PathBuf> = Vec::new();
		collect(first, &mut paths);
		std::thread::sleep(Duration::from_millis(200));
		while let Ok(next) = event_rx.try_recv() {
			collect(next, &mut paths);
		}
		paths.sort();
		paths.dedup();
		// A parent folder event already covers its children; applying the
		// parent path only creates the folder, so children still copy.
		let mut first_error: Option<String> = None;
		for path in &paths {
			if stopped(&stop_rx) {
				return;
			}
			let Some(source) = owner_source(&config, path) else {
				continue;
			};
			// A changed folder needs its contents checked, not just created.
			let root = dest_for(&config, source);
			let result = if path.is_dir() && path.exists() {
				engine::sync_tree(path, &root.join(path.strip_prefix(source).unwrap_or(Path::new(""))))
			} else {
				engine::sync_path(source, &root, path).map(|()| engine::SyncReport::default())
			};
			if let Err(e) = result
				&& first_error.is_none()
			{
				first_error = Some(e);
			}
		}
		if let Some(e) = first_error {
			let _ = report_tx.send(Report::Error(e));
		}
	}
}

fn collect(res: notify::Result<notify::Event>, paths: &mut Vec<PathBuf>) {
	let Ok(event) = res else {
		return;
	};
	if matches!(event.kind, EventKind::Access(_)) {
		return;
	}
	// Folder removals arrive for the folder and each child; sync_path on the
	// folder handles the tree, children then find nothing to delete.
	paths.extend(event.paths);
}

fn owner_source<'a>(config: &'a Config, path: &Path) -> Option<&'a Path> {
	config
		.sources
		.iter()
		.filter(|s| path.starts_with(s))
		.max_by_key(|s| s.components().count())
		.map(|s| s.as_path())
}
