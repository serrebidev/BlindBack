//! The window and tray. Native wx controls only; every control gets a
//! StaticText label created just before it, which wxMSW reads as its name.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, SyncSender};
use std::time::{Duration, Instant};

use live_region::Priority;
use wxdragon::prelude::*;

use crate::config::{ChangedFileAction, Config, PreviewDeletions, config_path};
use crate::engine::{self, ChangeSet, ChangedAction, Decisions};
use crate::watch::{Report, WatchHandle};

const APP_NAME: &str = "BlindBack";
const POLL_MS: i32 = 250;
const ICON_SVG: &[u8] = include_bytes!("../assets/blindback.svg");
const HELP_TEXT: &str = "BlindBack copies the folders in the list to the destination folder, and keeps copying changes as they happen.\n\n\
Tab moves through the controls. Alt+A adds a folder. Alt+R removes the selected folder. \
Alt+B chooses the destination. Alt+S starts or pauses. Alt+H opens this help. Alt+X exits. \
Closing the window hides it to the tray; watching continues. Use Exit in the tray menu, or the Exit button, to quit. \
Alt+L starts BlindBack automatically at login. Alt+M makes it start minimized to the tray.\n\n\
Once folders and a destination are set, backup starts by itself every launch. \
The re-check minutes field sets how often BlindBack does a full incremental re-check: \
it catches anything the watcher missed and retries a destination that was unreachable. \
0 turns re-checks off; changes still copy as they happen. \
The destination can be a local folder, a mapped network drive, a network path you type, \
or a remote address: sftp://, ssh:// or scp:// for SSH/SFTP, and ftp:// or ftps:// for FTP, \
such as sftp://your-storagebox.de/backup for a Hetzner Storage Box. \
For a remote destination, fill the remote user name, then either the password, \
or the key or certificate file for key login (SSH private key, FTPS client certificate); \
with a key, the password field holds the key passphrase when it has one.\n\n\
Turn on 'Preview changes before backup' and a full backup (at start, and at each re-check) \
first shows what would be added, changed, and deleted, and waits for your go-ahead; \
watching still copies changes as they happen. For a changed file you can overwrite the backup copy, \
rename so both copies are kept, or skip it, and 'Use this for all changed files' remembers the answer \
in the 'When a file has changed' setting. Deletions in the preview can be deleted or kept in the backup, \
and the 'When the preview lists deletions' setting remembers that answer too. \
The preview covers local and remote destinations alike.\n\n\
A delete or rename in a source folder does the same in the backup.";

// --- Speech -------------------------------------------------------------
// Messages wait 500 ms after focus returns from a menu, so NVDA's focus
// reading does not cancel them (the BlindRadio speech pattern, trimmed).

const FOCUS_SETTLES: Duration = Duration::from_millis(500);

#[derive(Default)]
struct Hold {
	until: Option<Instant>,
	held: Vec<(String, Priority)>,
}

impl Hold {
	fn focus_returning(&mut self) {
		self.until = Some(Instant::now() + FOCUS_SETTLES);
	}
	fn keep(&mut self, text: &str, priority: Priority) -> bool {
		let now = Instant::now();
		if self.until.is_some_and(|until| now >= until) {
			self.focus_returning();
		}
		let wait = self.until.is_some() || !self.held.is_empty();
		if wait {
			self.held.push((text.to_owned(), priority));
		}
		wait
	}
	fn due(&mut self) -> Vec<(String, Priority)> {
		if self.until.is_some_and(|until| Instant::now() < until) {
			return Vec::new();
		}
		self.until = None;
		std::mem::take(&mut self.held)
	}
}

thread_local! {
	static HOLD: RefCell<Hold> = RefCell::default();
}

fn focus_returning() {
	HOLD.with_borrow_mut(|h| h.focus_returning());
}

// --- App -----------------------------------------------------------------

pub struct App {
	pub frame: Frame,
	sources: ListBox,
	add_button: Button,
	remove_button: Button,
	dest_edit: TextCtrl,
	browse_button: Button,
	resync_edit: TextCtrl,
	remote_user_edit: TextCtrl,
	remote_password_edit: TextCtrl,
	remote_key_edit: TextCtrl,
	start_button: Button,
	help_button: Button,
	exit_button: Button,
	autostart_box: CheckBox,
	minimized_box: CheckBox,
	preview_box: CheckBox,
	changed_choice: Choice,
	deletions_choice: Choice,
	status: StaticText,
	live: StaticText,
	timer: Timer<Frame>,
	pub tray: Option<Tray>,
	config: Config,
	config_file: PathBuf,
	report_rx: Receiver<Report>,
	report_tx: SyncSender<Report>,
	watch: Option<WatchHandle>,
	exiting: bool,
}

pub fn build(report_rx: Receiver<Report>, report_tx: SyncSender<Report>) -> App {
	let frame = Frame::builder()
		.with_title(APP_NAME)
		.with_size(Size::new(620, 740))
		.build();
	let panel = Panel::builder(&frame).build();

	let sources_label = StaticText::builder(&panel)
		.with_label("Folders to &back up")
		.build();
	let sources = ListBox::builder(&panel).build();
	let add = Button::builder(&panel).with_label("&Add folder...").build();
	let remove = Button::builder(&panel)
		.with_label("&Remove folder")
		.build();

	let dest_label = StaticText::builder(&panel)
		.with_label("&Destination folder, or remote address (sftp://, ftp://)")
		.build();
	let dest_edit = TextCtrl::builder(&panel).build();
	let browse = Button::builder(&panel)
		.with_label("&Browse...")
		.build();

	let start_button = Button::builder(&panel)
		.with_label("&Start backup")
		.build();
	let help = Button::builder(&panel).with_label("&Help").build();
	let exit = Button::builder(&panel).with_label("E&xit").build();
	let status = StaticText::builder(&panel)
		.with_label("Choose folders and a destination, then Start backup.")
		.build();
	let live = StaticText::builder(&panel).with_label("").build();
	live_region::set_live_region(&frame);

	let buttons = BoxSizer::builder(Orientation::Horizontal).build();
	buttons.add(&add, 0, SizerFlag::All, 5);
	buttons.add(&remove, 0, SizerFlag::All, 5);

	let dest_row = BoxSizer::builder(Orientation::Horizontal).build();
	dest_row.add(&dest_edit, 1, SizerFlag::Expand | SizerFlag::All, 5);
	dest_row.add(&browse, 0, SizerFlag::All, 5);

	let resync_label = StaticText::builder(&panel)
		.with_label("Re-check every (minutes, 0 for off)")
		.build();
	let resync_edit = TextCtrl::builder(&panel).build();
	let resync_row = BoxSizer::builder(Orientation::Horizontal).build();
	resync_row.add(&resync_edit, 0, SizerFlag::All, 5);

	let remote_user_label = StaticText::builder(&panel)
		.with_label("Remote &user name (SSH and FTP only)")
		.build();
	let remote_user_edit = TextCtrl::builder(&panel).build();
	let remote_password_label = StaticText::builder(&panel)
		.with_label("Remote pass&word (or key passphrase)")
		.build();
	let remote_password_edit = TextCtrl::builder(&panel).build();
	let remote_key_label = StaticText::builder(&panel)
		.with_label("&Key or certificate file (SSH key, FTPS certificate; blank for password login)")
		.build();
	let remote_key_edit = TextCtrl::builder(&panel).build();
	let remote_user_row = BoxSizer::builder(Orientation::Horizontal).build();
	remote_user_row.add(&remote_user_edit, 1, SizerFlag::Expand | SizerFlag::All, 5);
	let remote_password_row = BoxSizer::builder(Orientation::Horizontal).build();
	remote_password_row.add(&remote_password_edit, 1, SizerFlag::Expand | SizerFlag::All, 5);
	let remote_key_row = BoxSizer::builder(Orientation::Horizontal).build();
	remote_key_row.add(&remote_key_edit, 1, SizerFlag::Expand | SizerFlag::All, 5);

	let main_buttons = BoxSizer::builder(Orientation::Horizontal).build();
	main_buttons.add(&start_button, 0, SizerFlag::All, 5);
	main_buttons.add(&help, 0, SizerFlag::All, 5);
	main_buttons.add(&exit, 0, SizerFlag::All, 5);

	let autostart_box = CheckBox::builder(&panel)
		.with_label("Start automatically at &login")
		.build();
	let minimized_box = CheckBox::builder(&panel)
		.with_label("Start &minimized to the tray")
		.build();
	let startup_row = BoxSizer::builder(Orientation::Horizontal).build();
	startup_row.add(&autostart_box, 0, SizerFlag::All, 5);
	startup_row.add(&minimized_box, 0, SizerFlag::All, 5);

	let preview_box = CheckBox::builder(&panel)
		.with_label("Pre&view changes before backup")
		.build();
	let changed_label = StaticText::builder(&panel)
		.with_label("When a file has changed")
		.build();
	let changed_choice = Choice::builder(&panel).build();
	for item in ["Ask each time", "Overwrite", "Rename and keep both", "Skip"] {
		changed_choice.append(item);
	}
	let changed_row = BoxSizer::builder(Orientation::Horizontal).build();
	changed_row.add(&changed_choice, 0, SizerFlag::All, 5);
	let deletions_label = StaticText::builder(&panel)
		.with_label("When the preview lists deletions")
		.build();
	let deletions_choice = Choice::builder(&panel).build();
	for item in ["Ask each time", "Delete them", "Keep them in the backup"] {
		deletions_choice.append(item);
	}
	let deletions_row = BoxSizer::builder(Orientation::Horizontal).build();
	deletions_row.add(&deletions_choice, 0, SizerFlag::All, 5);

	let sizer = BoxSizer::builder(Orientation::Vertical).build();
	sizer.add(&sources_label, 0, SizerFlag::Left | SizerFlag::Right | SizerFlag::Top, 5);
	sizer.add(&sources, 1, SizerFlag::Expand | SizerFlag::All, 5);
	sizer.add_sizer(&buttons, 0, SizerFlag::Left | SizerFlag::Bottom, 5);
	sizer.add(&dest_label, 0, SizerFlag::Left | SizerFlag::Right | SizerFlag::Top, 5);
	sizer.add_sizer(&dest_row, 0, SizerFlag::Expand | SizerFlag::All, 5);
	sizer.add(&resync_label, 0, SizerFlag::Left | SizerFlag::Right | SizerFlag::Top, 5);
	sizer.add_sizer(&resync_row, 0, SizerFlag::Left | SizerFlag::Bottom, 5);
	sizer.add(&remote_user_label, 0, SizerFlag::Left | SizerFlag::Right | SizerFlag::Top, 5);
	sizer.add_sizer(&remote_user_row, 0, SizerFlag::Expand | SizerFlag::All, 5);
	sizer.add(&remote_password_label, 0, SizerFlag::Left | SizerFlag::Right | SizerFlag::Top, 5);
	sizer.add_sizer(&remote_password_row, 0, SizerFlag::Expand | SizerFlag::All, 5);
	sizer.add(&remote_key_label, 0, SizerFlag::Left | SizerFlag::Right | SizerFlag::Top, 5);
	sizer.add_sizer(&remote_key_row, 0, SizerFlag::Expand | SizerFlag::All, 5);
	sizer.add_sizer(&main_buttons, 0, SizerFlag::All, 5);
	sizer.add_sizer(&startup_row, 0, SizerFlag::All, 5);
	sizer.add(&preview_box, 0, SizerFlag::All, 5);
	sizer.add(&changed_label, 0, SizerFlag::Left | SizerFlag::Right | SizerFlag::Top, 5);
	sizer.add_sizer(&changed_row, 0, SizerFlag::Left | SizerFlag::Bottom, 5);
	sizer.add(&deletions_label, 0, SizerFlag::Left | SizerFlag::Right | SizerFlag::Top, 5);
	sizer.add_sizer(&deletions_row, 0, SizerFlag::Left | SizerFlag::Bottom, 5);
	sizer.add(&status, 0, SizerFlag::Expand | SizerFlag::All, 5);
	panel.set_sizer(sizer, true);
	frame.layout();
	panel.layout();

	let config_file = config_path();
	let config = Config::load(&config_file);
	autostart_box.set_value(config.autostart);
	minimized_box.set_value(config.start_minimized);
	preview_box.set_value(config.preview_before_sync);
	changed_choice.set_selection(config.changed_file_action.index());
	deletions_choice.set_selection(config.preview_deletions.index());
	resync_edit.set_value(&config.resync_minutes.to_string());
	remote_user_edit.set_value(&config.remote_user);
	remote_password_edit.set_value(&config.remote_password);
	remote_key_edit.set_value(&config.remote_key_file.display().to_string());
	let timer = Timer::new(&frame);

	let app = App {
		frame,
		sources,
		add_button: add,
		remove_button: remove,
		dest_edit,
		browse_button: browse,
		resync_edit,
		remote_user_edit,
		remote_password_edit,
		remote_key_edit,
		start_button,
		help_button: help,
		exit_button: exit,
		autostart_box,
		minimized_box,
		preview_box,
		changed_choice,
		deletions_choice,
		status,
		live,
		timer,
		tray: None,
		config,
		config_file,
		report_rx,
		report_tx,
		watch: None,
		exiting: false,
	};
	app.refresh_lists();
	app
}

impl App {
	fn watcher_running(&self) -> bool {
		self.watch.is_some()
	}

	/// First focus lands on the folder list, the control the app is about.
	pub fn sources_focus(&self) {
		self.sources.set_focus();
	}

	fn refresh_lists(&self) {
		self.sources.clear();
		for source in &self.config.sources {
			// '&' reads as a mnemonic escape in list text; show it doubled.
			self.sources.append(&source.display().to_string().replace('&', "&&"));
		}
		self.dest_edit
			.set_value(&self.config.destination.display().to_string());
		self.resync_edit
			.set_value(&self.config.resync_minutes.to_string());
		self.preview_box.set_value(self.config.preview_before_sync);
		self.changed_choice
			.set_selection(self.config.changed_file_action.index());
		self.deletions_choice
			.set_selection(self.config.preview_deletions.index());
	}

	/// Reads the typed destination, re-check minutes, and remote login
	/// into the config. Typing is the only way to give a network path or
	/// a remote URL the folder dialog cannot pick, such as a UNC share or
	/// `sftp://u123@your-storagebox.de/backup`.
	fn apply_edited_settings(&mut self) -> Result<(), String> {
		let minutes: u32 = self
			.resync_edit
			.get_value()
			.trim()
			.parse()
			.map_err(|_| "Re-check minutes must be a whole number, 0 or more.".to_string())?;
		let destination_text = self.dest_edit.get_value().trim().to_string();
		self.config.remote_user = self.remote_user_edit.get_value().trim().to_string();
		self.config.remote_password = self.remote_password_edit.get_value().to_string();
		self.config.remote_key_file =
			PathBuf::from(self.remote_key_edit.get_value().trim());
		crate::remote::check_destination(&self.config, &destination_text)?;
		self.config.destination = PathBuf::from(destination_text);
		self.config.resync_minutes = minutes;
		self.config.preview_before_sync = self.preview_box.get_value();
		if let Some(selection) = self.changed_choice.get_selection() {
			self.config.changed_file_action = ChangedFileAction::from_index(selection);
		}
		if let Some(selection) = self.deletions_choice.get_selection() {
			self.config.preview_deletions = PreviewDeletions::from_index(selection);
		}
		Ok(())
	}

	/// Once folders and a destination are configured, backup runs itself:
	/// every launch starts watching without anyone pressing Start.
	pub fn auto_start_if_configured(&mut self) {
		if self.config.sources.is_empty() || self.config.destination.as_os_str().is_empty() {
			return;
		}
		if let Err(e) = self.begin_watch() {
			self.say_status(&e, Priority::High);
		}
	}

	fn save(&self) {
		if let Err(e) = self.config.save(&self.config_file) {
			self.set_status(&e);
			self.say(&e, Priority::High);
		}
	}

	fn set_status(&self, text: &str) {
		self.status.set_label(text);
	}

	fn say(&self, text: &str, priority: Priority) {
		if !HOLD.with_borrow_mut(|h| h.keep(text, priority)) {
			live_region::announce_with_priority(self.live, text, priority);
		}
	}

	fn flush_speech(&self) {
		for (text, priority) in HOLD.with_borrow_mut(|h| h.due()) {
			live_region::announce_with_priority(self.live, &text, priority);
		}
	}

	fn say_status(&self, text: &str, priority: Priority) {
		self.set_status(text);
		self.say(text, priority);
	}

	/// After Add, Remove or Browse while watching: restart the worker with
	/// the new settings. The restart sync is incremental, so it is cheap.
	fn restart_if_running(&mut self) {
		if self.watch.is_some() {
			self.watch = None;
			match self.begin_watch() {
				Ok(()) => {}
				Err(e) => self.say_status(&e, Priority::High),
			}
		}
	}

	fn begin_watch(&mut self) -> Result<(), String> {
		if crate::remote::is_remote(&self.config) {
			crate::remote::parse(&self.config)?;
		} else {
			engine::check_layout(&self.config.destination, &self.config.sources)?;
		}
		let handle = crate::watch::start(self.config.clone(), self.report_tx.clone());
		self.watch = Some(handle);
		self.start_button.set_label("&Pause backup");
		self.set_status("Backup started. Copying folders, then watching for changes.");
		self.say("Backup started.", Priority::Low);
		if let Some(tray) = &self.tray {
			tray.rebuild(self);
		}
		Ok(())
	}

	fn toggle_watch(&mut self) {
		if self.watch.is_some() {
			self.watch = None;
			self.start_button.set_label("&Start backup");
			self.say_status("Backup paused.", Priority::Low);
			if let Some(tray) = &self.tray {
				tray.rebuild(self);
			}
			return;
		}
		if self.config.sources.is_empty() {
			self.say_status("Add at least one folder to back up.", Priority::High);
			return;
		}
		if let Err(e) = self.apply_edited_settings() {
			self.say_status(&e, Priority::High);
			return;
		}
		if self.config.destination.as_os_str().is_empty() {
			self.say_status("Choose a destination folder first.", Priority::High);
			return;
		}
		self.save();
		if let Err(e) = self.begin_watch() {
			self.say_status(&e, Priority::High);
		}
	}

	fn add_folder(&mut self, frame: Frame) {
		let Some(path) = choose_folder(&frame, "Choose a folder to back up") else {
			return;
		};
		let path = PathBuf::from(path);
		if self.config.sources.contains(&path) {
			self.say_status("That folder is already in the list.", Priority::High);
			return;
		}
		let mut trial = self.config.sources.clone();
		trial.push(path.clone());
		if !self.config.destination.as_os_str().is_empty()
			&& !crate::remote::is_remote(&self.config)
			&& let Err(e) = engine::check_layout(&self.config.destination, &trial)
		{
			self.say_status(&e, Priority::High);
			return;
		}
		self.config.sources.push(path.clone());
		self.refresh_lists();
		self.save();
		self.restart_if_running();
		self.say_status(&format!("Added {}.", path.display()), Priority::Low);
	}

	fn remove_folder(&mut self) {
		let Some(index) = self.sources.get_selection() else {
			self.say_status("Select a folder in the list first.", Priority::High);
			return;
		};
		let index = index as usize;
		if index >= self.config.sources.len() {
			return;
		}
		let gone = self.config.sources.remove(index);
		self.refresh_lists();
		self.save();
		self.restart_if_running();
		self.say_status(&format!("Removed {}.", gone.display()), Priority::Low);
	}

	fn browse_destination(&mut self, frame: Frame) {
		let Some(path) = choose_folder(&frame, "Choose the destination folder") else {
			return;
		};
		let path = PathBuf::from(path);
		if let Err(e) = engine::check_layout(&path, &self.config.sources) {
			self.say_status(&e, Priority::High);
			return;
		}
		self.config.destination = path.clone();
		self.refresh_lists();
		self.save();
		self.restart_if_running();
		self.say_status(&format!("Destination set to {}.", path.display()), Priority::Low);
	}

	/// Timer work: drain worker reports, say what was held for focus.
	fn poll(&mut self) {
		#[cfg(target_os = "linux")]
		if let Some(tray) = &self.tray {
			for command in tray.take_commands() {
				focus_returning();
				match command {
					crate::linux_tray::TrayCommand::Open => {
						self.frame.show(true);
						self.frame.raise();
						self.frame.set_focus();
					}
					crate::linux_tray::TrayCommand::Toggle => self.toggle_watch(),
					crate::linux_tray::TrayCommand::Exit => self.exit(),
				}
			}
		}
		self.flush_speech();
		while let Ok(report) = self.report_rx.try_recv() {
			match report {
				Report::Said(text) => self.say_status(&text, Priority::Low),
				Report::Error(text) => self.say_status(&text, Priority::High),
				Report::PlanReady {
					source_name,
					plan,
					reply,
				} => {
					let outcome = self.show_preview(&source_name, &plan);
					let _ = reply.send(outcome);
				}
			}
		}
	}

	/// Runs the preview for one source: shows what would change and
	/// collects the user's decisions. `None` cancels this source's
	/// backup; nothing is written either way until the worker applies
	/// the returned decisions.
	fn show_preview(&mut self, source_name: &str, plan: &ChangeSet) -> Option<Decisions> {
		self.say("Backup preview is waiting.", Priority::High);
		let mut decided: Vec<(PathBuf, ChangedAction)> = Vec::new();
		if let Some(action) = remembered_changed_action(self.config.changed_file_action) {
			for rel in &plan.changed {
				decided.push((rel.clone(), action));
			}
		}
		loop {
			match preview_dialog(&self.frame, source_name, plan, &decided) {
				PreviewChoice::Cancel => return None,
				PreviewChoice::DecideChanged => {
					self.decide_changed_files(&plan.changed, &mut decided);
				}
				PreviewChoice::BackUp => {
					// Anything still undecided (the setting asks, and
					// the user skipped Decide) is asked now, file by file.
					let undecided = plan
						.changed
						.iter()
						.any(|rel| !decided.iter().any(|(path, _)| path == rel));
					if undecided && !self.decide_changed_files(&plan.changed, &mut decided) {
						continue;
					}
					let apply_deletions = if plan.deleted.is_empty() {
						true
					} else {
						match self.config.preview_deletions {
							PreviewDeletions::Delete => true,
							PreviewDeletions::Keep => false,
							PreviewDeletions::Ask => {
								match self.ask_deletions(source_name, plan.deleted.len()) {
									Some(apply) => apply,
									None => continue,
								}
							}
						}
					};
					return Some(Decisions {
						changed: decided,
						apply_deletions,
					});
				}
			}
		}
	}

	/// Asks about each undecided changed file in turn. False means the
	/// user stopped part-way; decisions made so far are kept. "Use this
	/// for all" fills the rest and writes the setting, so the question
	/// is asked once and remembered.
	fn decide_changed_files(
		&mut self,
		changed: &[PathBuf],
		decided: &mut Vec<(PathBuf, ChangedAction)>,
	) -> bool {
		let mut last = ChangedAction::Overwrite;
		for rel in changed {
			if decided.iter().any(|(path, _)| path == rel) {
				continue;
			}
			let Some((action, all)) = changed_file_dialog(&self.frame, rel, last) else {
				return false;
			};
			last = action;
			decided.push((rel.clone(), action));
			if all {
				for other in changed {
					if !decided.iter().any(|(path, _)| path == other) {
						decided.push((other.clone(), action));
					}
				}
				self.config.changed_file_action = settings_changed_action(action);
				self.save();
				self.refresh_lists();
				return true;
			}
		}
		true
	}

	/// Asks whether the preview's deletions should happen. `None` backs
	/// out to the preview. A remembered answer is saved as the setting.
	fn ask_deletions(&mut self, source_name: &str, count: usize) -> Option<bool> {
		let (apply, remember) = deletions_dialog(&self.frame, source_name, count)?;
		if remember {
			self.config.preview_deletions = if apply {
				PreviewDeletions::Delete
			} else {
				PreviewDeletions::Keep
			};
			self.save();
			self.refresh_lists();
		}
		Some(apply)
	}

	/// True when the window should stay hidden in the tray at launch.
	pub fn wants_minimized(&self) -> bool {
		self.config.start_minimized
	}

	fn set_autostart(&mut self, on: bool) {
		self.config.autostart = on;
		match apply_autostart(&self.config) {
			Ok(()) => {
				self.save();
				self.say_status(
					if on {
						"BlindBack will start automatically at login."
					} else {
						"BlindBack will no longer start automatically at login."
					},
					Priority::Low,
				);
			}
			Err(e) => {
				self.config.autostart = !on;
				self.autostart_box.set_value(!on);
				self.say_status(&format!("Could not change automatic startup: {e}"), Priority::High);
			}
		}
	}

	fn set_start_minimized(&mut self, on: bool) {
		self.config.start_minimized = on;
		// The login entry carries --minimized, so refreshing it makes the
		// next login use the new choice.
		if self.config.autostart
			&& let Err(e) = apply_autostart(&self.config)
		{
			self.config.start_minimized = !on;
			self.minimized_box.set_value(!on);
			self.say_status(&format!("Could not change automatic startup: {e}"), Priority::High);
			return;
		}
		self.save();
		self.say_status(
			if on {
				"BlindBack will start minimized to the tray from now on."
			} else {
				"BlindBack will show its window at startup from now on."
			},
			Priority::Low,
		);
	}

	fn exit(&mut self) {
		self.exiting = true;
		self.watch = None;
		let _ = self.apply_edited_settings();
		self.save();
		if let Some(tray) = &self.tray {
			tray.remove();
		}
		let frame = self.frame;
		frame.close(true);
	}
}

// --- Preview -------------------------------------------------------------

/// The remembered setting as an engine action; `Ask` has none.
fn remembered_changed_action(setting: ChangedFileAction) -> Option<ChangedAction> {
	match setting {
		ChangedFileAction::Ask => None,
		ChangedFileAction::Overwrite => Some(ChangedAction::Overwrite),
		ChangedFileAction::Rename => Some(ChangedAction::Rename),
		ChangedFileAction::Skip => Some(ChangedAction::Skip),
	}
}

/// An engine action as the remembered setting.
fn settings_changed_action(action: ChangedAction) -> ChangedFileAction {
	match action {
		ChangedAction::Overwrite => ChangedFileAction::Overwrite,
		ChangedAction::Rename => ChangedFileAction::Rename,
		ChangedAction::Skip => ChangedFileAction::Skip,
	}
}

fn action_word(action: ChangedAction) -> &'static str {
	match action {
		ChangedAction::Overwrite => "overwrite",
		ChangedAction::Rename => "rename",
		ChangedAction::Skip => "skip",
	}
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PreviewChoice {
	BackUp,
	DecideChanged,
	Cancel,
}

/// The preview itself: a summary, then the added, changed, and deleted
/// lists. Browsing it says nothing; the one announcement happened when
/// the preview arrived. Focus opens on the summary.
fn preview_dialog(
	frame: &Frame,
	source_name: &str,
	plan: &ChangeSet,
	decided: &[(PathBuf, ChangedAction)],
) -> PreviewChoice {
	const ID_DECIDE: Id = ID_HIGHEST + 8001;
	let dialog = Dialog::builder(frame, "Backup preview")
		.with_size(540, 600)
		.with_style(DialogStyle::DefaultDialogStyle)
		.build();
	dialog.set_escape_id(ID_CANCEL);
	let root = BoxSizer::builder(Orientation::Vertical).build();
	let summary = StaticText::builder(&dialog)
		.with_label(&format!(
			"{} to add, {} changed, {} to delete in {}",
			plan.added.len(),
			plan.changed.len(),
			plan.deleted.len(),
			source_name
		))
		.build();
	root.add(&summary, 0, SizerFlag::All, 8);

	let added_label = StaticText::builder(&dialog)
		.with_label(&format!("Added ({})", plan.added.len()))
		.build();
	let added_list = ListBox::builder(&dialog)
		.with_size(Size::new(500, 90))
		.build();
	for rel in &plan.added {
		added_list.append(&rel.display().to_string().replace('&', "&&"));
	}
	root.add(&added_label, 0, SizerFlag::Left | SizerFlag::Right | SizerFlag::Top, 5);
	root.add(&added_list, 0, SizerFlag::Expand | SizerFlag::All, 5);

	let changed_label = StaticText::builder(&dialog)
		.with_label(&format!("Changed ({})", plan.changed.len()))
		.build();
	let changed_list = ListBox::builder(&dialog)
		.with_size(Size::new(500, 90))
		.build();
	for rel in &plan.changed {
		let mut text = rel.display().to_string().replace('&', "&&");
		if let Some((_, action)) = decided.iter().find(|(path, _)| path == rel) {
			text.push_str(&format!(" ({})", action_word(*action)));
		}
		changed_list.append(&text);
	}
	root.add(&changed_label, 0, SizerFlag::Left | SizerFlag::Right | SizerFlag::Top, 5);
	root.add(&changed_list, 0, SizerFlag::Expand | SizerFlag::All, 5);

	let deleted_label = StaticText::builder(&dialog)
		.with_label(&format!("Deleted ({})", plan.deleted.len()))
		.build();
	let deleted_list = ListBox::builder(&dialog)
		.with_size(Size::new(500, 90))
		.build();
	for rel in &plan.deleted {
		deleted_list.append(&rel.display().to_string().replace('&', "&&"));
	}
	root.add(&deleted_label, 0, SizerFlag::Left | SizerFlag::Right | SizerFlag::Top, 5);
	root.add(&deleted_list, 0, SizerFlag::Expand | SizerFlag::All, 5);

	let back_up = Button::builder(&dialog)
		.with_id(ID_OK)
		.with_label("&Back up now")
		.build();
	back_up.set_default();
	let decide = Button::builder(&dialog)
		.with_id(ID_DECIDE)
		.with_label("&Decide changed files")
		.build();
	decide.enable(!plan.changed.is_empty());
	let cancel = Button::builder(&dialog)
		.with_id(ID_CANCEL)
		.with_label("&Cancel backup")
		.build();
	let buttons = BoxSizer::builder(Orientation::Horizontal).build();
	buttons.add(&back_up, 0, SizerFlag::All, 5);
	buttons.add(&decide, 0, SizerFlag::All, 5);
	buttons.add(&cancel, 0, SizerFlag::All, 5);
	root.add_sizer(&buttons, 0, SizerFlag::All, 5);

	back_up.on_click(move |_| dialog.end_modal(ID_OK));
	decide.on_click(move |_| dialog.end_modal(ID_DECIDE));
	cancel.on_click(move |_| dialog.end_modal(ID_CANCEL));
	dialog.set_sizer_and_fit(root, true);
	dialog.centre();
	summary.set_focus();
	let result = dialog.show_modal();
	dialog.destroy();
	match result {
		ID_OK => PreviewChoice::BackUp,
		ID_DECIDE => PreviewChoice::DecideChanged,
		_ => PreviewChoice::Cancel,
	}
}

/// One changed file: overwrite the backup copy, rename so both copies
/// are kept, or skip it, with the apply-to-all choice that also writes
/// the setting. `None` stops deciding.
fn changed_file_dialog(
	frame: &Frame,
	rel: &PathBuf,
	preselect: ChangedAction,
) -> Option<(ChangedAction, bool)> {
	let dialog = Dialog::builder(frame, "Changed file")
		.with_style(DialogStyle::DefaultDialogStyle)
		.build();
	dialog.set_escape_id(ID_CANCEL);
	let root = BoxSizer::builder(Orientation::Vertical).build();
	let file_label = StaticText::builder(&dialog)
		.with_label(&format!("File: {}", rel.display()))
		.build();
	root.add(&file_label, 0, SizerFlag::All, 8);
	let choose_label = StaticText::builder(&dialog)
		.with_label("This file has changed since the last backup. Choose what to do:")
		.build();
	root.add(&choose_label, 0, SizerFlag::All, 8);
	let overwrite = RadioButton::builder(&dialog)
		.with_label("&Overwrite the backup copy")
		.first_in_group()
		.build();
	let rename = RadioButton::builder(&dialog)
		.with_label("&Rename: keep both copies")
		.build();
	let skip = RadioButton::builder(&dialog)
		.with_label("&Skip this file")
		.build();
	match preselect {
		ChangedAction::Overwrite => overwrite.set_value(true),
		ChangedAction::Rename => rename.set_value(true),
		ChangedAction::Skip => skip.set_value(true),
	}
	root.add(&overwrite, 0, SizerFlag::All, 5);
	root.add(&rename, 0, SizerFlag::All, 5);
	root.add(&skip, 0, SizerFlag::All, 5);
	let all_box = CheckBox::builder(&dialog)
		.with_label("&Use this for all changed files (and remember this choice)")
		.build();
	root.add(&all_box, 0, SizerFlag::All, 8);
	let ok = Button::builder(&dialog)
		.with_id(ID_OK)
		.with_label("&OK")
		.build();
	ok.set_default();
	let cancel = Button::builder(&dialog)
		.with_id(ID_CANCEL)
		.with_label("&Cancel")
		.build();
	let buttons = BoxSizer::builder(Orientation::Horizontal).build();
	buttons.add(&ok, 0, SizerFlag::All, 5);
	buttons.add(&cancel, 0, SizerFlag::All, 5);
	root.add_sizer(&buttons, 0, SizerFlag::All, 5);

	let outcome = Rc::new(RefCell::new(None));
	let result = outcome.clone();
	ok.on_click(move |_| {
		let action = if rename.get_value() {
			ChangedAction::Rename
		} else if skip.get_value() {
			ChangedAction::Skip
		} else {
			ChangedAction::Overwrite
		};
		*result.borrow_mut() = Some((action, all_box.get_value()));
		dialog.end_modal(ID_OK);
	});
	cancel.on_click(move |_| dialog.end_modal(ID_CANCEL));
	dialog.set_sizer_and_fit(root, true);
	dialog.centre();
	match preselect {
		ChangedAction::Overwrite => overwrite.set_focus(),
		ChangedAction::Rename => rename.set_focus(),
		ChangedAction::Skip => skip.set_focus(),
	}
	dialog.show_modal();
	dialog.destroy();
	outcome.take()
}

/// The deletions question: delete them from the backup, or keep them,
/// with the choice to remember the answer as the setting. `None` backs
/// out to the preview.
fn deletions_dialog(frame: &Frame, source_name: &str, count: usize) -> Option<(bool, bool)> {
	const ID_DELETE: Id = ID_HIGHEST + 8002;
	const ID_KEEP: Id = ID_HIGHEST + 8003;
	let dialog = Dialog::builder(frame, "Deletions in the preview")
		.with_style(DialogStyle::DefaultDialogStyle)
		.build();
	dialog.set_escape_id(ID_CANCEL);
	let root = BoxSizer::builder(Orientation::Vertical).build();
	let text = StaticText::builder(&dialog)
		.with_label(&format!(
			"The preview lists {count} deletion(s) in {source_name}. \
			Those files are gone from the source. \
			Deleting them from the backup cannot be undone."
		))
		.build();
	text.wrap(440);
	root.add(&text, 0, SizerFlag::Expand | SizerFlag::All, 8);
	let remember_box = CheckBox::builder(&dialog)
		.with_label("&Remember this choice")
		.build();
	root.add(&remember_box, 0, SizerFlag::All, 5);
	let delete_button = Button::builder(&dialog)
		.with_id(ID_DELETE)
		.with_label("&Delete them")
		.build();
	let keep_button = Button::builder(&dialog)
		.with_id(ID_KEEP)
		.with_label("&Keep them in the backup")
		.build();
	keep_button.set_default();
	let cancel = Button::builder(&dialog)
		.with_id(ID_CANCEL)
		.with_label("&Cancel")
		.build();
	let buttons = BoxSizer::builder(Orientation::Horizontal).build();
	buttons.add(&delete_button, 0, SizerFlag::All, 5);
	buttons.add(&keep_button, 0, SizerFlag::All, 5);
	buttons.add(&cancel, 0, SizerFlag::All, 5);
	root.add_sizer(&buttons, 0, SizerFlag::All, 5);

	let outcome = Rc::new(RefCell::new(None));
	let result = outcome.clone();
	delete_button.on_click(move |_| {
		*result.borrow_mut() = Some((true, remember_box.get_value()));
		dialog.end_modal(ID_DELETE);
	});
	let result = outcome.clone();
	keep_button.on_click(move |_| {
		*result.borrow_mut() = Some((false, remember_box.get_value()));
		dialog.end_modal(ID_KEEP);
	});
	cancel.on_click(move |_| dialog.end_modal(ID_CANCEL));
	dialog.set_sizer_and_fit(root, true);
	dialog.centre();
	keep_button.set_focus();
	dialog.show_modal();
	dialog.destroy();
	outcome.take()
}

/// Register or remove the start-at-login entry for this executable.
/// The entry launches with --minimized when start-to-tray is on.
fn apply_autostart(config: &Config) -> Result<(), String> {
	#[cfg(windows)]
	if crate::store::store_install() {
		// The settings file already says whether to start minimized.
		return crate::store::set_autostart(config.autostart);
	}
	let exe = std::env::current_exe().map_err(|e| e.to_string())?;
	let args: &[&str] = if config.start_minimized {
		&["--minimized"]
	} else {
		&[]
	};
	let auto = auto_launch::AutoLaunchBuilder::new()
		.set_app_name(APP_NAME)
		.set_app_path(exe.to_string_lossy().as_ref())
		.set_args(args)
		.build()
		.map_err(|e| e.to_string())?;
	if config.autostart {
		auto.enable()
	} else {
		auto.disable()
	}
	.map_err(|e| e.to_string())
}

fn choose_folder(frame: &Frame, title: &str) -> Option<String> {
	let dialog = DirDialog::builder(frame, title, "")
		.with_style(DirDialogStyle::Default.bits() | DirDialogStyle::MustExist.bits())
		.build();
	if dialog.show_modal() != ID_OK {
		return None;
	}
	dialog.get_path().filter(|p| !p.is_empty())
}

// --- Tray ----------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum TrayAction {
	Open,
	Toggle,
	Exit,
}

pub struct Tray {
	backend: Backend,
}

enum Backend {
	Wx {
		icon: TaskBarIcon,
		// Kept alive here; wx holds the pointer and replaces it on rebuild.
		#[allow(dead_code)]
		menu: RefCell<Menu>,
		ids: Rc<RefCell<Vec<(Id, TrayAction)>>>,
	},
	/// Linux: a StatusNotifierItem, because panels show wx's GtkStatusIcon
	/// to screen readers as a nameless icon with no action (see linux_tray.rs).
	#[cfg(target_os = "linux")]
	Sni {
		handle: ksni::blocking::Handle<crate::linux_tray::Inner>,
		commands: Receiver<crate::linux_tray::TrayCommand>,
	},
}

impl Tray {
	fn remove(&self) {
		match &self.backend {
			Backend::Wx { icon, .. } => {
				icon.remove_icon();
			}
			#[cfg(target_os = "linux")]
			Backend::Sni { handle, .. } => {
				let _ = handle.shutdown();
			}
		}
	}

	/// Linux tray requests queued since the last poll.
	#[cfg(target_os = "linux")]
	fn take_commands(&self) -> Vec<crate::linux_tray::TrayCommand> {
		match &self.backend {
			Backend::Sni { commands, .. } => commands.try_iter().collect(),
			Backend::Wx { .. } => Vec::new(),
		}
	}

	fn rebuild(&self, app: &App) {
		#[cfg(target_os = "linux")]
		if let Backend::Sni { handle, .. } = &self.backend {
			handle.update(|tray| tray.running = app.watcher_running());
			return;
		}
		let Backend::Wx { icon, menu, ids } = &self.backend else {
			return;
		};
		let mut ids = ids.borrow_mut();
		ids.clear();
		let new_menu = Menu::builder().build();
		let mut add_item = |label: &str, action: TrayAction, sep_before: bool| {
			if sep_before {
				new_menu.append_separator();
			}
			let id = ID_HIGHEST + 7000 + ids.len() as Id;
			ids.push((id, action));
			new_menu.append(id, label, "", ItemKind::Normal);
		};
		add_item("&Open BlindBack", TrayAction::Open, false);
		if app.watcher_running() {
			add_item("&Pause backup", TrayAction::Toggle, false);
		} else {
			add_item("&Start backup", TrayAction::Toggle, false);
		}
		add_item("E&xit", TrayAction::Exit, true);
		drop(ids);
		let mut new_menu = new_menu;
		icon.set_popup_menu(&mut new_menu);
		*menu.borrow_mut() = new_menu;
	}
}

fn raise(app: &Rc<RefCell<App>>) {
	let a = app.borrow();
	a.frame.show(true);
	a.frame.raise();
	a.frame.set_focus();
}

/// Linux first choice: a StatusNotifierItem (see linux_tray.rs).
/// wx's GtkStatusIcon is a nameless XEmbed plug to a screen reader
/// there, so Enter and the context menu cannot open it; when an
/// SNI host is running, it replaces the wx icon instead of doubling it.
#[cfg(target_os = "linux")]
fn install_sni(app: &Rc<RefCell<App>>) -> Option<Tray> {
	let running = app.borrow().watcher_running();
	let tray = crate::linux_tray::spawn(running)?;
	Some(Tray {
		backend: Backend::Sni {
			handle: tray.handle,
			commands: tray.commands,
		},
	})
}

pub fn install_tray(app: &Rc<RefCell<App>>) -> Option<Tray> {
	#[cfg(target_os = "linux")]
	if let Some(tray) = install_sni(app) {
		return Some(tray);
	}
	let bundle = BitmapBundle::from_svg_data(ICON_SVG, Size::new(16, 16))?;
	let icon = TaskBarIcon::builder()
		.with_icon_bundle(bundle)
		.with_tooltip(APP_NAME)
		.build();
	let ids: Rc<RefCell<Vec<(Id, TrayAction)>>> = Rc::new(RefCell::new(Vec::new()));

	#[cfg(target_os = "windows")]
	{
		let a = app.clone();
		icon.on_left_up(move |_| raise(&a));
		let a = app.clone();
		icon.on_left_double_click(move |_| raise(&a));
	}
	#[cfg(target_os = "linux")]
	{
		let a = app.clone();
		icon.on_left_down(move |_| raise(&a));
	}
	{
		let (a, ids) = (app.clone(), ids.clone());
		icon.on_menu(move |e| {
			focus_returning();
			let id = e.get_id();
			let action = ids
				.borrow()
				.iter()
				.find(|(known, _)| *known == id)
				.map(|(_, action)| *action);
			let Some(action) = action else { return };
			match action {
				TrayAction::Open => raise(&a),
				TrayAction::Toggle => a.borrow_mut().toggle_watch(),
				TrayAction::Exit => a.borrow_mut().exit(),
			}
		});
	}
	let tray = Tray {
		backend: Backend::Wx {
			icon,
			menu: RefCell::new(Menu::builder().build()),
			ids,
		},
	};
	tray.rebuild(&app.borrow());
	Some(tray)
}

// --- Binding -------------------------------------------------------------

pub fn bind(app: &Rc<RefCell<App>>) {
	{
		let a = app.clone();
		app.borrow().add_button.on_click(move |_| {
			let frame = a.borrow().frame;
			a.borrow_mut().add_folder(frame);
		});
	}
	{
		let a = app.clone();
		app.borrow().remove_button.on_click(move |_| {
			a.borrow_mut().remove_folder();
		});
	}
	{
		let a = app.clone();
		app.borrow().browse_button.on_click(move |_| {
			let frame = a.borrow().frame;
			a.borrow_mut().browse_destination(frame);
		});
	}
	{
		let a = app.clone();
		app.borrow().start_button.on_click(move |_| {
			a.borrow_mut().toggle_watch();
		});
	}
	{
		let a = app.clone();
		app.borrow().help_button.on_click(move |_| {
			let frame = a.borrow().frame;
			MessageDialog::builder(&frame, HELP_TEXT, "BlindBack help")
				.build()
				.show_modal();
			focus_returning();
			let _ = &a;
		});
	}
	{
		let a = app.clone();
		app.borrow().exit_button.on_click(move |_| {
			a.borrow_mut().exit();
		});
	}
	{
		let a = app.clone();
		app.borrow().autostart_box.on_toggled(move |e| {
			a.borrow_mut().set_autostart(e.is_checked());
		});
	}
	{
		let a = app.clone();
		app.borrow().minimized_box.on_toggled(move |e| {
			a.borrow_mut().set_start_minimized(e.is_checked());
		});
	}

	{
		app.borrow().frame.on_activate(move |e| {
			let WindowEventData::Activate(data) = e else {
				return;
			};
			if data.is_active() {
				focus_returning();
			}
		});
	}

	{
		let a = app.clone();
		app.borrow().frame.on_close(move |e| {
			let WindowEventData::General(e) = e else {
				return;
			};
			// Explicit Exit already set the flag and stopped the worker.
			if a.borrow().exiting {
				e.skip(true);
				return;
			}
			// Hide to the tray when there is a tray icon to come back by.
			// Otherwise close and stop the worker with the window.
			let mut app = a.borrow_mut();
			if app.tray.is_some() {
				e.veto();
				e.skip(false);
				app.frame.hide();
				app.say_status(
					"BlindBack hid to the tray. Use Exit there to quit.",
					Priority::Low,
				);
			} else {
				app.watch = None;
				e.skip(true);
			}
		});
	}

	{
		let a = app.clone();
		let borrowed = app.borrow();
		let timer = &borrowed.timer;
		timer.on_tick(move |_| {
			// A modal folder dialog holds the app; stand down until it closes.
			if let Ok(mut app) = a.try_borrow_mut() {
				app.poll();
			}
		});
		timer.start(POLL_MS, false);
	}
}
