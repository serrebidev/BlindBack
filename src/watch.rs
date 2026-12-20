//! Background watching: one thread owns the notify watcher and the copy
//! work. The UI only sends a start snapshot in and receives short reports.
//! Idle cost is the OS change notification, so a quiet folder costs nothing.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, SyncSender, channel};
use std::time::{Duration, Instant};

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
	/// A full sync planned changes and waits for the user's decision.
	/// The UI answers on `reply`: the decisions to apply, or `None` to
	/// copy nothing for this source.
	PlanReady {
		source_name: String,
		plan: engine::ChangeSet,
		reply: SyncSender<Option<engine::Decisions>>,
	},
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

/// One full incremental pass over every source. Returns the first error.
/// With the preview on, a local pass plans each source first and waits
/// for the UI's decision; nothing is written before the user answers.
/// Remote destinations have no preview and sync as before.
fn full_sync(
	config: &Config,
	report_tx: &SyncSender<Report>,
	stop_rx: &Receiver<()>,
) -> (usize, Option<String>) {
	match crate::remote::full_sync_remote(config) {
		Ok(Some(result)) => return result,
		Ok(None) => {}
		Err(e) => return (0, Some(e)),
	}
	let mut copied = 0usize;
	for source in &config.sources {
		let dst = dest_for(config, source);
		if !config.preview_before_sync {
			match engine::sync_tree(source, &dst) {
				Ok(rep) => copied += rep.copied,
				Err(e) => return (copied, Some(e)),
			}
			continue;
		}
		let plan = match engine::plan_tree(source, &dst) {
			Ok(plan) => plan,
			Err(e) => return (copied, Some(e)),
		};
		if plan.is_empty() {
			continue;
		}
		let (reply_tx, reply_rx) = std::sync::mpsc::sync_channel::<Option<engine::Decisions>>(1);
		let _ = report_tx.send(Report::PlanReady {
			source_name: engine::root_name(source),
			plan: plan.clone(),
			reply: reply_tx,
		});
		// Wait for the decision, still watching for a stop.
		let decision = loop {
			match reply_rx.recv_timeout(Duration::from_millis(250)) {
				Ok(decision) => break Some(decision),
				Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
					if stopped(stop_rx) {
						return (copied, None);
					}
				}
				Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break None,
			}
		};
		match decision {
			Some(Some(decisions)) => match engine::apply_plan(source, &dst, &plan, &decisions) {
				Ok(rep) => copied += rep.copied,
				Err(e) => return (copied, Some(e)),
			},
			_ => {
				let _ = report_tx.send(Report::Said(format!(
					"Backup preview cancelled for {}. Nothing was copied for it.",
					engine::root_name(source)
				)));
			}
		}
	}
	(copied, None)
}

fn run(config: Config, report_tx: SyncSender<Report>, stop_rx: Receiver<()>) {
	// First pass: mirror everything that is missing or changed. A failure
	// here (a network destination that is not up yet) must not end the
	// run: watching starts anyway and the periodic re-check retries.
	let (copied, first_error) = full_sync(&config, &report_tx, &stop_rx);
	// Speech only on reachability transitions, never on every retry.
	let mut unreachable = first_error.is_some();
	if let Some(e) = first_error {
		let _ = report_tx.send(Report::Error(format!(
			"{e} BlindBack will keep watching and retry at the next re-check."
		)));
	} else {
		let _ = report_tx.send(Report::Said(format!(
			"Backup up to date. {copied} file(s) copied. Watching for changes."
		)));
	}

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

	let interval = Duration::from_secs(u64::from(config.resync_minutes) * 60);
	let mut next_resync = Instant::now() + interval;
	loop {
		if stopped(&stop_rx) {
			return;
		}
		// Block briefly for the first event, then let a burst settle so a
		// file still being written is copied once, complete.
		let first = match event_rx.recv_timeout(Duration::from_millis(250)) {
			Ok(r) => r,
			Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
				// Periodic re-check: incremental, so unchanged files cost
				// a stat each. Retries a destination that was unreachable.
				if config.resync_minutes > 0 && Instant::now() >= next_resync {
					next_resync = Instant::now() + interval;
					let (copied, error) = full_sync(&config, &report_tx, &stop_rx);
					match (error, unreachable) {
						(Some(e), false) => {
							unreachable = true;
							let _ = report_tx.send(Report::Error(format!(
								"{e} BlindBack will keep watching and retry at the next re-check."
							)));
						}
						(None, true) => {
							unreachable = false;
							let _ = report_tx.send(Report::Said(format!(
								"Backup destination is reachable again. {copied} file(s) copied. Backup up to date."
							)));
						}
						_ => {}
					}
				}
				continue;
			}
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
		if crate::remote::is_remote(&config) {
			match crate::remote::apply_paths_remote(&config, &paths, &|path| {
				owner_source(&config, path).map(|s| s.to_path_buf())
			}) {
				Ok(Some(Some(e))) => {
					unreachable = true;
					let _ = report_tx.send(Report::Error(e));
				}
				Ok(Some(None)) => {}
				Ok(None) => {}
				Err(e) => {
					unreachable = true;
					let _ = report_tx.send(Report::Error(e));
				}
			}
			continue;
		}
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
			unreachable = true;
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
