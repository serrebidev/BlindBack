#[cfg(windows)]
use embed_manifest::{embed_manifest, new_manifest};

fn main() {
	// wxWidgets warns at startup without a Common Controls v6 manifest.
	#[cfg(windows)]
	if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
		embed_manifest(new_manifest("BlindBack")).expect("unable to embed manifest file");
	}
	println!("cargo:rerun-if-changed=build.rs");
}
