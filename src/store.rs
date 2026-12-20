//! Starting at login for a copy from the Microsoft Store. Windows ignores a
//! Run entry written by such a copy; it has a startup task in its package
//! manifest instead.

use windows::ApplicationModel::{StartupTask, StartupTaskState};

/// The TaskId in the Store package's manifest.
const TASK_ID: &str = "BlindBackStartup";

/// Whether this process runs from an MSIX package, which is how the Store installs apps.
pub fn store_install() -> bool {
	#[link(name = "kernel32")]
	unsafe extern "system" {
		fn GetCurrentPackageFullName(length: *mut u32, name: *mut u16) -> i32;
	}
	const ERROR_INSUFFICIENT_BUFFER: i32 = 122;
	let mut length = 0;
	// SAFETY: a zero length with a null buffer only asks for the size.
	let result = unsafe { GetCurrentPackageFullName(&raw mut length, std::ptr::null_mut()) };
	result == ERROR_INSUFFICIENT_BUFFER
}

pub fn set_autostart(on: bool) -> Result<(), String> {
	let state = change_task(on).map_err(|e| e.to_string())?;
	if !on || state == StartupTaskState::Enabled || state == StartupTaskState::EnabledByPolicy {
		return Ok(());
	}
	// Once someone turns it off in Windows, only they can turn it back on.
	Err("Windows has it turned off. Turn BlindBack on in Windows Settings, Apps, Startup.".into())
}

fn change_task(on: bool) -> windows::core::Result<StartupTaskState> {
	let task = StartupTask::GetAsync(&TASK_ID.into())?.join()?;
	if on {
		return task.RequestEnableAsync()?.join();
	}
	task.Disable()?;
	task.State()
}

#[cfg(test)]
mod tests {
	#[test]
	fn an_unpackaged_build_is_not_a_store_install() {
		assert!(!super::store_install());
	}
}
