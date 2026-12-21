// Debug builds keep a console, so the stderr log is visible.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod config;
mod engine;
#[cfg(target_os = "linux")]
mod linux_tray;
mod remote;
#[cfg(windows)]
mod store;
mod ui;
mod watch;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc::sync_channel;

fn main() {
	let (report_tx, report_rx) = sync_channel::<watch::Report>(64);
	let _ = wxdragon::main(|_| {
		let app = Rc::new(RefCell::new(ui::build(report_rx, report_tx)));
		ui::bind(&app);
		let tray = ui::install_tray(&app);
		app.borrow_mut().tray = tray;
		app.borrow_mut().auto_start_if_configured();
		let arg_minimized = std::env::args().any(|arg| arg == "--minimized");
		// A tray icon to come back by is required before staying hidden.
		let minimized = (arg_minimized || app.borrow().wants_minimized())
			&& app.borrow().tray.is_some();
		if !minimized {
			let frame = app.borrow().frame;
			frame.show(true);
			frame.centre();
			app.borrow().sources_focus();
		}
	});
}
