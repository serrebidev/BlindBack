//! Remote destinations: `sftp://` (SSH/SFTP, what `scp` uses) and
//! `ftp://` / `ftps://`, alongside plain local folders.
//!
//! SSH goes through the ssh2 crate (SFTP): password login, or public-key
//! login with a private key file; the password field then holds the key
//! passphrase when the key has one. FTP goes through the system `curl`
//! (Windows 11, macOS and Linux all ship it): username/password login, or
//! FTPS with a client certificate file in the key field.
//!
//! A remote sync mirrors the same rules as the local engine: copy new and
//! changed files, skip files that already match, propagate deletes.

use std::collections::HashSet;
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::config::Config;
use crate::engine::{self, SyncReport};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
	Sftp,
	Ftp,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dest {
	pub kind: Kind,
	pub host: String,
	pub port: u16,
	/// Remote base folder, always starting with `/` (`/` when none given).
	pub base: String,
	pub user: String,
}

fn is_remote_text(text: &str) -> bool {
	let lower = text.to_ascii_lowercase();
	lower.starts_with("sftp://")
		|| lower.starts_with("ssh://")
		|| lower.starts_with("scp://")
		|| lower.starts_with("ftp://")
		|| lower.starts_with("ftps://")
}

pub fn is_remote(config: &Config) -> bool {
	is_remote_text(&config.destination.to_string_lossy())
}

/// Parses the destination when it is a remote URL. `Ok(None)` means a
/// plain local folder. The login comes from the URL user part when
/// present, else from the config's remote user field.
pub fn parse(config: &Config) -> Result<Option<Dest>, String> {
	let text = config.destination.to_string_lossy().into_owned();
	if !is_remote_text(&text) {
		return Ok(None);
	}
	let lower = text.to_ascii_lowercase();
	let (kind, rest) = if lower.starts_with("ftp://") {
		(Kind::Ftp, &text[6..])
	} else if lower.starts_with("ftps://") {
		(Kind::Ftp, &text[7..])
	} else {
		(Kind::Sftp, text.split("://").nth(1).unwrap_or(""))
	};
	let (authority, path) = match rest.find('/') {
		Some(i) => (&rest[..i], &rest[i..]),
		None => (rest, "/"),
	};
	let (url_user, hostport) = match authority.rfind('@') {
		Some(i) => (Some(authority[..i].to_string()), &authority[i + 1..]),
		None => (None, authority),
	};
	let (host, port) = match hostport.rfind(':') {
		Some(i) => {
			let port: u16 = hostport[i + 1..]
				.parse()
				.map_err(|_| "The destination port must be a number.".to_string())?;
			(hostport[..i].to_string(), port)
		}
		None => (
			hostport.to_string(),
			match kind {
				Kind::Sftp => 22,
				Kind::Ftp => 21,
			},
		),
	};
	if host.is_empty() {
		return Err("The remote destination needs a host, such as sftp://host/backup.".to_string());
	}
	let user = url_user
		.filter(|u| !u.is_empty())
		.unwrap_or_else(|| config.remote_user.clone());
	if user.is_empty() {
		return Err("Set the remote user name for the remote destination.".to_string());
	}
	let base = if path.is_empty() { "/".to_string() } else { path.to_string() };
	Ok(Some(Dest {
		kind,
		host,
		port,
		base,
		user,
	}))
}

/// Validates a destination the user typed: remote URLs parse, local
/// folders pass the usual layout check.
pub fn check_destination(config: &Config, text: &str) -> Result<(), String> {
	let mut probe = config.clone();
	probe.destination = PathBuf::from(text);
	if is_remote_text(text) {
		probe.remote_user = config.remote_user.clone();
		parse(&probe).map(|_| ())
	} else {
		engine::check_layout(Path::new(text), &config.sources)
	}
}

fn join_remote(base: &str, name: &str) -> String {
	format!("{}/{}", base.trim_end_matches('/'), name)
}

fn rel_string(source: &Path, path: &Path) -> Option<String> {
	path
		.strip_prefix(source)
		.ok()
		.map(|rel| rel.to_string_lossy().replace('\\', "/"))
}

/// One connected remote. Every method takes remote absolute paths.
pub(crate) trait Ops {
	fn mkdir_p(&mut self, dir: &str) -> Result<(), String>;
	/// (size, mtime seconds) when the remote file exists.
	fn file_info(&mut self, path: &str) -> Option<(u64, Option<u64>)>;
	fn upload(&mut self, local: &Path, remote: &str, mtime_secs: u64) -> Result<(), String>;
	/// Entry names directly inside a remote folder.
	fn list(&mut self, dir: &str) -> Result<Vec<String>, String>;
	fn delete_file(&mut self, path: &str) -> Result<(), String>;
	fn delete_dir(&mut self, path: &str) -> Result<(), String>;
}

// --- SFTP over ssh2 -------------------------------------------------------

struct SftpOps {
	session: ssh2::Session,
}

impl SftpOps {
	fn connect(dest: &Dest, config: &Config) -> Result<SftpOps, String> {
		let tcp = std::net::TcpStream::connect((dest.host.as_str(), dest.port))
			.map_err(|e| format!("Could not connect to {}:{}: {e}", dest.host, dest.port))?;
		let mut session = ssh2::Session::new().map_err(|e| format!("SSH error: {e}"))?;
		session.set_tcp_stream(tcp);
		// Current OpenSSH servers lead with post-quantum key exchange
		// libssh2 cannot do; ask for the shared classic one up front.
		let _ = session.method_pref(ssh2::MethodType::Kex, "curve25519-sha256,curve25519-sha256@libssh.org,ecdh-sha2-nistp256,ecdh-sha2-nistp384,ecdh-sha2-nistp521,diffie-hellman-group14-sha256,diffie-hellman-group16-sha512,diffie-hellman-group-exchange-sha256");
		let _ = session.method_pref(ssh2::MethodType::HostKey, "ssh-ed25519,ecdsa-sha2-nistp256,rsa-sha2-512,rsa-sha2-256");
		session
			.handshake()
			.map_err(|e| format!("Could not start SSH with {}: {e}", dest.host))?;
		if !config.remote_key_file.as_os_str().is_empty() {
			let passphrase = if config.remote_password.is_empty() {
				None
			} else {
				Some(config.remote_password.as_str())
			};
			session
				.userauth_pubkey_file(&dest.user, None, &config.remote_key_file, passphrase)
				.map_err(|e| {
					format!(
						"SSH key login failed for {} (key {}): {e}",
						dest.user,
						config.remote_key_file.display()
					)
				})?;
		} else if !config.remote_password.is_empty() {
			session
				.userauth_password(&dest.user, &config.remote_password)
				.map_err(|e| format!("SSH password login failed for {}: {e}", dest.user))?;
		} else {
			return Err(
				"Set a remote password, or a key file, for the SSH destination.".to_string(),
			);
		}
		if !session.authenticated() {
			return Err(format!("SSH login failed for {}.", dest.user));
		}
		Ok(SftpOps { session })
	}

	fn sftp(&self) -> Result<ssh2::Sftp, String> {
		self.session
			.sftp()
			.map_err(|e| format!("Could not open SFTP on {}: {e}", "the server"))
	}
}

impl Ops for SftpOps {
	fn mkdir_p(&mut self, dir: &str) -> Result<(), String> {
		let sftp = self.sftp()?;
		let mut current = String::new();
		for part in dir.split('/').filter(|p| !p.is_empty()) {
			current.push('/');
			current.push_str(part);
			// Already-existing folders are the normal case here, so a
			// mkdir failure only matters when the folder is still absent.
			let mkdir_error = sftp.mkdir(Path::new(&current), 0o755).err();
			if sftp.stat(Path::new(&current)).is_err() {
				return Err(match mkdir_error {
					Some(e) => format!("Could not create folder {current} on the server: {e}"),
					None => format!("Could not create folder {current} on the server."),
				});
			}
		}
		Ok(())
	}

	fn file_info(&mut self, path: &str) -> Option<(u64, Option<u64>)> {
		let stat = self.sftp().ok()?.stat(Path::new(path)).ok()?;
		stat.size.map(|size| (size, stat.mtime))
	}

	fn upload(&mut self, local: &Path, remote: &str, mtime_secs: u64) -> Result<(), String> {
		let sftp = self.sftp()?;
		if let Some(parent) = remote.rsplit_once('/').map(|(p, _)| p.to_string()) {
			self.mkdir_p(&parent)?;
		}
		let tmp = format!("{remote}.blindback-tmp");
		let mut file = std::fs::File::open(local)
			.map_err(|e| format!("Could not read {}: {e}", local.display()))?;
		let mut out = sftp
			.create(Path::new(&tmp))
			.map_err(|e| format!("Could not write {remote}: {e}"))?;
		std::io::copy(&mut file, &mut out)
			.map_err(|e| format!("Could not copy {} to the server: {e}", local.display()))?;
		drop(out);
		let stat = ssh2::FileStat {
			size: None,
			uid: None,
			gid: None,
			perm: None,
			atime: None,
			mtime: Some(mtime_secs),
		};
		let _ = sftp.setstat(Path::new(&tmp), stat);
		let _ = sftp.unlink(Path::new(remote));
		sftp.rename(Path::new(&tmp), Path::new(remote), None)
			.map_err(|e| format!("Could not save {remote}: {e}"))
	}

	fn list(&mut self, dir: &str) -> Result<Vec<String>, String> {
		let sftp = self.sftp()?;
		let entries = sftp
			.readdir(Path::new(dir))
			.map_err(|e| format!("Could not list {dir}: {e}"))?;
		Ok(entries
			.iter()
			.filter_map(|(path, _)| {
				path.file_name().map(|n| n.to_string_lossy().into_owned())
			})
			.collect())
	}

	fn delete_file(&mut self, path: &str) -> Result<(), String> {
		self.sftp()?
			.unlink(Path::new(path))
			.map_err(|e| format!("Could not delete {path}: {e}"))
	}

	fn delete_dir(&mut self, path: &str) -> Result<(), String> {
		self.sftp()?
			.rmdir(Path::new(path))
			.map_err(|e| format!("Could not delete folder {path}: {e}"))
	}
}

// --- FTP / FTPS over the system curl --------------------------------------

struct FtpOps {
	dest: Dest,
	config: Config,
}

impl FtpOps {
	fn url(&self, remote: &str) -> String {
		let scheme = if self.config.destination.to_string_lossy().to_ascii_lowercase().starts_with("ftps://") {
			"ftps"
		} else {
			"ftp"
		};
		let encoded = remote
			.split('/')
			.map(|seg| seg.replace(' ', "%20").replace('#', "%23").replace('?', "%3F"))
			.collect::<Vec<_>>()
			.join("/");
		format!("{scheme}://{}:{}{}", self.dest.host, self.dest.port, encoded)
	}

	fn curl(&self, args: &[String]) -> Result<String, String> {
		let mut cmd = std::process::Command::new("curl");
		cmd.arg("--fail").arg("--silent").arg("--show-error");
		if !self.config.remote_key_file.as_os_str().is_empty() {
			// FTPS client certificate login: the file holds cert and key.
			cmd.arg("--cert").arg(&self.config.remote_key_file);
			cmd.arg("--key").arg(&self.config.remote_key_file);
		}
		if !self.dest.user.is_empty() {
			cmd.arg("--user")
				.arg(format!("{}:{}", self.dest.user, self.config.remote_password));
		}
		cmd.args(args);
		let out = cmd
			.output()
			.map_err(|e| format!("Could not run curl for FTP (is curl installed?): {e}"))?;
		if !out.status.success() {
			let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
			return Err(format!("FTP failed: {err}"));
		}
		Ok(String::from_utf8_lossy(&out.stdout).into_owned())
	}

	fn command(&self, verb: &str, remote: &str) -> Result<(), String> {
		// FTP verbs go as quote commands before a harmless root listing;
		// curl's -X does not send them on FTP.
		self.curl(&[
			"--quote".to_string(),
			format!("{verb} {remote}"),
			"--list-only".to_string(),
			self.url("/"),
		])
		.map(|_| ())
	}
}

impl Ops for FtpOps {
	fn mkdir_p(&mut self, dir: &str) -> Result<(), String> {
		let mut current = String::new();
		for part in dir.split('/').filter(|p| !p.is_empty()) {
			current.push('/');
			current.push_str(part);
			// Already-existing folders are the normal case here.
			let _ = self.command("MKD", &current);
		}
		Ok(())
	}

	fn file_info(&mut self, path: &str) -> Option<(u64, Option<u64>)> {
		// FTP can cheaply promise a size only; mtime stays unknown, so
		// the incremental check compares sizes on FTP.
		let head = self
			.curl(&["--head".to_string(), self.url(path)])
			.ok()?;
		head.lines().find_map(|line| {
			let (name, value) = line.split_once(':')?;
			if name.trim().eq_ignore_ascii_case("Content-Length") {
				value.trim().parse::<u64>().ok().map(|size| (size, None))
			} else {
				None
			}
		})
	}

	fn upload(&mut self, local: &Path, remote: &str, _mtime_secs: u64) -> Result<(), String> {
		if let Some(parent) = remote.rsplit_once('/').map(|(p, _)| p.to_string()) {
			self.mkdir_p(&parent)?;
		}
		self.curl(&[
			"-T".to_string(),
			local.to_string_lossy().into_owned(),
			self.url(remote),
		])
		.map(|_| ())
	}

	fn list(&mut self, dir: &str) -> Result<Vec<String>, String> {
		let text = self.curl(&["--list-only".to_string(), format!("{}/", self.url(dir))])?;
		Ok(text
			.lines()
			.map(|l| l.trim().to_string())
			.filter(|l| !l.is_empty() && l != "." && l != "..")
			.collect())
	}

	fn delete_file(&mut self, path: &str) -> Result<(), String> {
		self.command("DELE", path)
	}

	fn delete_dir(&mut self, path: &str) -> Result<(), String> {
		self.command("RMD", path)
	}
}

// --- The sync itself -------------------------------------------------------

fn connect(config: &Config) -> Result<Option<Box<dyn Ops>>, String> {
	let Some(dest) = parse(config)? else {
		return Ok(None);
	};
	match dest.kind {
		Kind::Sftp => Ok(Some(Box::new(SftpOps::connect(&dest, config)?))),
		Kind::Ftp => Ok(Some(Box::new(FtpOps {
			dest,
			config: config.clone(),
		}))),
	}
}

/// Remote subfolder for one source, mirroring `engine::dest_root`.
pub fn remote_root(config: &Config, source: &Path) -> Result<String, String> {
	let dest = parse(config)?.ok_or("Not a remote destination.")?;
	let name = engine::root_name(source);
	let mut seen = 0usize;
	for earlier in &config.sources {
		if earlier == source {
			break;
		}
		if engine::root_name(earlier) == name {
			seen += 1;
		}
	}
	let folder = if seen == 0 {
		name
	} else {
		format!("{name} ({})", seen + 1)
	};
	Ok(join_remote(&dest.base, &folder))
}

fn local_mtime_secs(path: &Path) -> u64 {
	std::fs::metadata(path)
		.and_then(|m| m.modified())
		.ok()
		.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
		.map(|d| d.as_secs())
		.unwrap_or(0)
}

/// A plan path (OS separators) as a remote relative path (`/` separators).
fn rel_of(rel: &Path) -> String {
	rel.to_string_lossy().replace('\\', "/")
}

/// A remote relative path (`/` separators) as a plan path.
fn rel_path(rel: &str) -> PathBuf {
	rel.split('/').collect()
}

/// Computes what mirroring `source` into the remote `root` would do,
/// without writing anything: the remote twin of `engine::plan_tree`.
/// The copy test is the one `sync_tree_remote` has always used, so the
/// plan predicts the sync's own decisions: size, plus modified time
/// when the server reports one (SSH does, FTP does not).
pub fn plan_tree_remote(
	ops: &mut dyn Ops,
	source: &Path,
	root: &str,
) -> Result<engine::ChangeSet, String> {
	let mut plan = engine::ChangeSet::default();
	let mut keep: HashSet<String> = HashSet::new();
	let mut stack = vec![source.to_path_buf()];
	while let Some(dir) = stack.pop() {
		let entries = std::fs::read_dir(&dir)
			.map_err(|e| format!("Could not read {}: {e}", dir.display()))?;
		for entry in entries {
			let entry = entry.map_err(|e| format!("Could not read {}: {e}", dir.display()))?;
			let path = entry.path();
			let Some(rel) = rel_string(source, &path) else {
				continue;
			};
			if !rel.is_empty() {
				keep.insert(rel.clone());
			}
			let kind = entry
				.file_type()
				.map_err(|e| format!("Could not read {}: {e}", path.display()))?;
			if kind.is_dir() {
				stack.push(path);
			} else {
				let target = join_remote(root, &rel);
				let local_len = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
				let mtime = local_mtime_secs(&path);
				match ops.file_info(&target) {
					None => plan.added.push(rel_path(&rel)),
					Some((size, Some(remote_mtime)))
						if size == local_len && remote_mtime == mtime =>
					{
						plan.unchanged += 1;
					}
					Some((size, None)) if size == local_len => {
						plan.unchanged += 1;
					}
					Some(_) => plan.changed.push(rel_path(&rel)),
				}
			}
		}
	}
	collect_deleted_remote(ops, root, root, &keep, &mut plan)?;
	plan.added.sort();
	plan.changed.sort();
	plan.deleted.sort();
	Ok(plan)
}

/// Collects the remote entries under `root` that the source no longer
/// has, mirroring `engine::plan_tree`'s deletion scan. A folder that
/// cannot be listed (the root before the first sync, above all) simply
/// contributes nothing. Folder-ness is tested the way the prune in the
/// sync itself tests it: a listing that succeeds.
fn collect_deleted_remote(
	ops: &mut dyn Ops,
	root: &str,
	dir: &str,
	keep: &HashSet<String>,
	plan: &mut engine::ChangeSet,
) -> Result<(), String> {
	let Ok(names) = ops.list(dir) else {
		return Ok(());
	};
	for name in names {
		let path = join_remote(dir, &name);
		let rel = path
			.strip_prefix(&format!("{}/", root.trim_end_matches('/')))
			.unwrap_or("")
			.to_string();
		if ops.list(&path).is_ok() {
			collect_deleted_remote(ops, root, &path, keep, plan)?;
		}
		if !keep.contains(&rel) {
			plan.deleted.push(rel_path(&rel));
		}
	}
	Ok(())
}

fn remote_exists(ops: &mut dyn Ops, path: &str) -> bool {
	ops.file_info(path).is_some() || ops.list(path).is_ok()
}

/// The remote twin of `engine::renamed_target`: the first free
/// `name (2).ext`, `name (3).ext`, ... for `rel` under `root`, checked
/// against the server at apply time.
fn renamed_target_remote(ops: &mut dyn Ops, root: &str, rel: &Path) -> String {
	let rel_str = rel_of(rel);
	let (parent, file_name) = match rel_str.rsplit_once('/') {
		Some((p, n)) => (p.to_string(), n.to_string()),
		None => (String::new(), rel_str.clone()),
	};
	let (stem, extension) = match file_name.rsplit_once('.') {
		Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
		_ => (file_name.clone(), String::new()),
	};
	let mut n = 2;
	loop {
		let candidate = if stem.is_empty() {
			format!("{file_name} ({n})")
		} else {
			format!("{stem} ({n}){extension}")
		};
		let candidate_rel = if parent.is_empty() {
			candidate
		} else {
			format!("{parent}/{candidate}")
		};
		if !remote_exists(ops, &join_remote(root, &candidate_rel)) {
			return candidate_rel;
		}
		n += 1;
	}
}

/// Creates the remote copy of every source folder, including empty
/// ones, so a plan application mirrors the full tree shape.
fn create_source_dirs_remote(
	ops: &mut dyn Ops,
	source: &Path,
	root: &str,
) -> Result<(), String> {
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
				if let Some(rel) = rel_string(source, &path) {
					ops.mkdir_p(&join_remote(root, &rel))?;
				}
				stack.push(path);
			}
		}
	}
	Ok(())
}

/// Applies a plan from [`plan_tree_remote`] under the user's decisions:
/// the remote twin of `engine::apply_plan`.
pub fn apply_plan_remote(
	ops: &mut dyn Ops,
	source: &Path,
	root: &str,
	plan: &engine::ChangeSet,
	decisions: &engine::Decisions,
) -> Result<SyncReport, String> {
	let mut report = SyncReport {
		copied: 0,
		skipped: plan.unchanged,
		deleted: 0,
	};
	ops.mkdir_p(root)?;
	create_source_dirs_remote(ops, source, root)?;
	for rel in &plan.added {
		let local = source.join(rel);
		ops.upload(&local, &join_remote(root, &rel_of(rel)), local_mtime_secs(&local))?;
		report.copied += 1;
	}
	for rel in &plan.changed {
		let local = source.join(rel);
		match decisions.action_for(rel) {
			engine::ChangedAction::Overwrite => {
				ops.upload(&local, &join_remote(root, &rel_of(rel)), local_mtime_secs(&local))?;
				report.copied += 1;
			}
			engine::ChangedAction::Rename => {
				let target = renamed_target_remote(ops, root, rel);
				ops.upload(&local, &join_remote(root, &target), local_mtime_secs(&local))?;
				report.copied += 1;
			}
			engine::ChangedAction::Skip => {
				report.skipped += 1;
			}
		}
	}
	if decisions.apply_deletions {
		for rel in &plan.deleted {
			let target = join_remote(root, &rel_of(rel));
			if ops.list(&target).is_ok() {
				delete_tree(ops, &target, &mut report)?;
			} else if ops.file_info(&target).is_some() {
				ops.delete_file(&target)?;
				report.deleted += 1;
			}
		}
	}
	Ok(report)
}

/// Mirrors `source` into the remote `root`: copies new and changed files,
/// then deletes remote entries that no longer exist in the source.
pub fn sync_tree_remote(
	ops: &mut dyn Ops,
	source: &Path,
	root: &str,
) -> Result<SyncReport, String> {
	let plan = plan_tree_remote(ops, source, root)?;
	apply_plan_remote(ops, source, root, &plan, &engine::Decisions::default())
}

/// One open remote connection, for the worker's preview flow: plan a
/// source, wait for the user's decision, then apply it, all over the
/// same connection.
pub struct RemoteSession {
	ops: Box<dyn Ops>,
	config: Config,
}

/// Connects for a preview session. `Ok(None)` = local destination.
pub fn connect_session(config: &Config) -> Result<Option<RemoteSession>, String> {
	Ok(connect(config)?.map(|ops| RemoteSession {
		ops,
		config: config.clone(),
	}))
}

impl RemoteSession {
	/// The remote root and plan for one source; writes nothing.
	pub fn plan(
		&mut self,
		source: &Path,
	) -> Result<(String, engine::ChangeSet), String> {
		let root = remote_root(&self.config, source)?;
		let plan = plan_tree_remote(&mut *self.ops, source, &root)?;
		Ok((root, plan))
	}

	/// Applies a plan under the user's decisions.
	pub fn apply(
		&mut self,
		source: &Path,
		root: &str,
		plan: &engine::ChangeSet,
		decisions: &engine::Decisions,
	) -> Result<SyncReport, String> {
		apply_plan_remote(&mut *self.ops, source, root, plan, decisions)
	}
}

fn delete_tree(ops: &mut dyn Ops, dir: &str, report: &mut SyncReport) -> Result<(), String> {
	for name in ops.list(dir)? {
		let path = join_remote(dir, &name);
		if ops.list(&path).is_ok() {
			delete_tree(ops, &path, report)?;
		} else {
			ops.delete_file(&path)?;
			report.deleted += 1;
		}
	}
	ops.delete_dir(dir)?;
	report.deleted += 1;
	Ok(())
}

/// Applies one watched path against a remote root.
pub fn sync_path_remote(
	ops: &mut dyn Ops,
	source_root: &Path,
	root: &str,
	path: &Path,
) -> Result<(), String> {
	let Some(rel) = rel_string(source_root, path) else {
		return Ok(());
	};
	let target = join_remote(root, &rel);
	match std::fs::symlink_metadata(path) {
		Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => ops.mkdir_p(&target),
		Ok(_) => ops.upload(path, &target, local_mtime_secs(path)),
		Err(_) => {
			// Gone locally: delete the remote file, or the folder tree.
			let mut report = SyncReport::default();
			if ops.list(&target).is_ok() {
				delete_tree(ops, &target, &mut report)
			} else {
				let _ = ops.delete_file(&target);
				Ok(())
			}
		}
	}
}

/// One full remote pass over every source. `Ok(None)` = local destination.
pub fn full_sync_remote(config: &Config) -> Result<Option<(usize, Option<String>)>, String> {
	let Some(mut ops) = connect(config)? else {
		return Ok(None);
	};
	let mut copied = 0usize;
	for source in &config.sources {
		let root = remote_root(config, source)?;
		match sync_tree_remote(&mut *ops, source, &root) {
			Ok(rep) => copied += rep.copied,
			Err(e) => return Ok(Some((copied, Some(e)))),
		}
	}
	Ok(Some((copied, None)))
}

/// Connects once and applies a batch of watched paths. `Ok(None)` = local.
pub fn apply_paths_remote(
	config: &Config,
	paths: &[PathBuf],
	owner: &dyn Fn(&Path) -> Option<PathBuf>,
) -> Result<Option<Option<String>>, String> {
	let Some(mut ops) = connect(config)? else {
		return Ok(None);
	};
	let mut first_error: Option<String> = None;
	for path in paths {
		let Some(source) = owner(path) else {
			continue;
		};
		let root = match remote_root(config, &source) {
			Ok(r) => r,
			Err(e) => return Err(e),
		};
		let result = if path.is_dir() && path.exists() {
			let sub = join_remote(&root, &rel_string(&source, path).unwrap_or_default());
			sync_tree_remote(&mut *ops, path, &sub).map(|_| ())
		} else {
			sync_path_remote(&mut *ops, &source, &root, path)
		};
		if let Err(e) = result
			&& first_error.is_none()
		{
			first_error = Some(e);
		}
	}
	Ok(Some(first_error))
}

// Keep the reader import used on platforms where io::copy needs it named.
#[allow(dead_code)]
fn _unused(_: &dyn Read) {}

#[cfg(test)]
mod tests {
	use super::*;

	fn cfg(destination: &str) -> Config {
		Config {
			destination: PathBuf::from(destination),
			remote_user: "u123".to_string(),
			..Config::default()
		}
	}

	#[test]
	fn parses_sftp_and_ftp_urls() {
		let dest = parse(&cfg("sftp://u123@box.example/backup")).unwrap().unwrap();
		assert_eq!(dest.kind, Kind::Sftp);
		assert_eq!(dest.host, "box.example");
		assert_eq!(dest.port, 22);
		assert_eq!(dest.base, "/backup");
		assert_eq!(dest.user, "u123");
		let dest = parse(&cfg("ftps://box.example:2121/data")).unwrap().unwrap();
		assert_eq!(dest.kind, Kind::Ftp);
		assert_eq!(dest.port, 2121);
		let dest = parse(&cfg("scp://box.example/data")).unwrap().unwrap();
		assert_eq!(dest.kind, Kind::Sftp);
		assert!(parse(&cfg("D:\\Backup")).unwrap().is_none());
		assert!(check_destination(&cfg(""), "sftp://box.example/data").is_ok());
		assert!(check_destination(&cfg(""), "sftp:///data").is_err());
	}

	/// Live check against a real SSH/FTP server, run by hand:
	/// BLINDBACK_LIVE_URL=sftp://127.0.0.1:2222/tmp/bb-live (or ftp://...)
	/// plus BLINDBACK_LIVE_USER and BLINDBACK_LIVE_PASSWORD, or
	/// BLINDBACK_LIVE_KEY for key login. Ignored in normal runs.
	#[test]
	#[ignore]
	fn live_remote_sync_round_trip() {
		let url = std::env::var("BLINDBACK_LIVE_URL").expect("BLINDBACK_LIVE_URL");
		let base = std::env::temp_dir().join(format!("blindback-live-{}", std::process::id()));
		let _ = std::fs::remove_dir_all(&base);
		let src = base.join("Docs");
		std::fs::create_dir_all(src.join("sub")).expect("src");
		std::fs::write(src.join("a.txt"), "one").expect("a");
		std::fs::write(src.join("sub/b.txt"), "two").expect("b");
		let config = Config {
			destination: PathBuf::from(url),
			sources: vec![src.clone()],
			remote_user: std::env::var("BLINDBACK_LIVE_USER").unwrap_or_default(),
			remote_password: std::env::var("BLINDBACK_LIVE_PASSWORD").unwrap_or_default(),
			remote_key_file: PathBuf::from(
				std::env::var("BLINDBACK_LIVE_KEY").unwrap_or_default(),
			),
			..Config::default()
		};
		let (copied, error) = full_sync_remote(&config).expect("connect").expect("remote");
		assert_eq!(error, None);
		assert_eq!(copied, 2);
		let (copied, error) = full_sync_remote(&config).expect("connect").expect("remote");
		assert_eq!(error, None);
		assert_eq!(copied, 0, "second sync skips unchanged files");
		std::fs::remove_file(src.join("a.txt")).expect("delete source");
		let (_, error) = full_sync_remote(&config).expect("connect").expect("remote");
		assert_eq!(error, None);
		let mut ops = connect(&config).expect("connect").expect("remote");
		let root = remote_root(&config, &src).unwrap();
		assert!(ops.file_info(&format!("{root}/a.txt")).is_none(), "delete propagated");
		assert!(ops.file_info(&format!("{root}/sub/b.txt")).is_some());
		let _ = std::fs::remove_dir_all(&base);
	}

	#[test]
	fn remote_roots_get_suffixes() {
		let mut config = cfg("sftp://box.example/backup");
		let one = PathBuf::from("one").join("Docs");
		let two = PathBuf::from("two").join("Docs");
		config.sources = vec![one.clone(), two.clone()];
		assert_eq!(remote_root(&config, &one).unwrap(), "/backup/Docs");
		assert_eq!(remote_root(&config, &two).unwrap(), "/backup/Docs (2)");
	}

	/// In-memory `Ops`: an SFTP-shaped server (sizes and mtimes).
	/// `hide_mtime` makes it answer like FTP, which reports sizes only.
	#[derive(Default)]
	struct FakeOps {
		files: std::collections::HashMap<String, (u64, Option<u64>)>,
		dirs: HashSet<String>,
		hide_mtime: bool,
	}

	impl FakeOps {
		fn new() -> FakeOps {
			FakeOps::default()
		}
	}

	impl Ops for FakeOps {
		fn mkdir_p(&mut self, dir: &str) -> Result<(), String> {
			let mut current = String::new();
			for part in dir.split('/').filter(|p| !p.is_empty()) {
				current.push('/');
				current.push_str(part);
				self.dirs.insert(current.clone());
			}
			Ok(())
		}

		fn file_info(&mut self, path: &str) -> Option<(u64, Option<u64>)> {
			self.files.get(path).map(|(size, mtime)| {
				(*size, if self.hide_mtime { None } else { *mtime })
			})
		}

		fn upload(&mut self, local: &Path, remote: &str, mtime_secs: u64) -> Result<(), String> {
			let len = std::fs::metadata(local).map(|m| m.len()).unwrap_or(0);
			if let Some((parent, _)) = remote.rsplit_once('/') {
				self.mkdir_p(parent)?;
			}
			self.files.insert(remote.to_string(), (len, Some(mtime_secs)));
			Ok(())
		}

		fn list(&mut self, dir: &str) -> Result<Vec<String>, String> {
			let dir = dir.trim_end_matches('/');
			if !self.dirs.contains(dir) {
				return Err(format!("Could not list {dir}"));
			}
			let prefix = format!("{dir}/");
			let mut names: Vec<String> = Vec::new();
			for key in self.dirs.iter().chain(self.files.keys()) {
				if let Some(rest) = key.strip_prefix(&prefix)
					&& !rest.contains('/')
				{
					names.push(rest.to_string());
				}
			}
			names.sort();
			names.dedup();
			Ok(names)
		}

		fn delete_file(&mut self, path: &str) -> Result<(), String> {
			self.files
				.remove(path)
				.map(|_| ())
				.ok_or_else(|| format!("Could not delete {path}"))
		}

		fn delete_dir(&mut self, path: &str) -> Result<(), String> {
			if self.dirs.remove(path.trim_end_matches('/')) {
				Ok(())
			} else {
				Err(format!("Could not delete folder {path}"))
			}
		}
	}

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

	/// A source synced to a fake server, then one file added, one
	/// changed, one deleted. The remote root is "/backup/Docs".
	fn seeded_remote(name: &str) -> (PathBuf, PathBuf, FakeOps) {
		let base = scratch(name);
		let src = base.join("Docs");
		put(&src.join("same.txt"), "same");
		put(&src.join("edit.txt"), "before");
		put(&src.join("sub").join("gone.txt"), "gone");
		let mut ops = FakeOps::new();
		sync_tree_remote(&mut ops, &src, "/backup/Docs").expect("seed sync");
		put(&src.join("new.txt"), "new");
		put(&src.join("edit.txt"), "after, edited");
		std::fs::remove_file(src.join("sub").join("gone.txt")).expect("delete source");
		(base, src, ops)
	}

	#[test]
	fn remote_plan_classifies_and_writes_nothing() {
		let (base, src, mut ops) = seeded_remote("rplan");
		let plan = plan_tree_remote(&mut ops, &src, "/backup/Docs").expect("plan");
		assert_eq!(plan.added, vec![PathBuf::from("new.txt")]);
		assert_eq!(plan.changed, vec![PathBuf::from("edit.txt")]);
		assert_eq!(plan.deleted, vec![PathBuf::from("sub").join("gone.txt")]);
		assert_eq!(plan.unchanged, 1);
		assert!(ops.file_info("/backup/Docs/new.txt").is_none(), "plan must not upload");
		assert_eq!(
			ops.file_info("/backup/Docs/edit.txt").unwrap().0,
			6,
			"plan must not overwrite"
		);
		assert!(
			ops.file_info("/backup/Docs/sub/gone.txt").is_some(),
			"plan must not delete"
		);
		let _ = std::fs::remove_dir_all(&base);
	}

	#[test]
	fn remote_apply_honours_rename_and_deletion_decisions() {
		let (base, src, mut ops) = seeded_remote("rapply");
		let plan = plan_tree_remote(&mut ops, &src, "/backup/Docs").expect("plan");
		let decisions = engine::Decisions {
			changed: vec![(PathBuf::from("edit.txt"), engine::ChangedAction::Rename)],
			apply_deletions: false,
		};
		let report = apply_plan_remote(&mut ops, &src, "/backup/Docs", &plan, &decisions)
			.expect("apply");
		assert_eq!(report.copied, 2, "the added file and the renamed copy");
		assert_eq!(report.deleted, 0, "deletions were kept");
		assert_eq!(ops.file_info("/backup/Docs/edit.txt").unwrap().0, 6);
		assert_eq!(ops.file_info("/backup/Docs/edit (2).txt").unwrap().0, 13);
		assert!(
			ops.file_info("/backup/Docs/sub/gone.txt").is_some(),
			"kept deletion stays"
		);
		let plan = plan_tree_remote(&mut ops, &src, "/backup/Docs").expect("replan");
		apply_plan_remote(
			&mut ops,
			&src,
			"/backup/Docs",
			&plan,
			&engine::Decisions::default(),
		)
		.expect("apply mirror");
		assert!(ops.file_info("/backup/Docs/sub/gone.txt").is_none());
		assert_eq!(ops.file_info("/backup/Docs/edit.txt").unwrap().0, 13);
		let _ = std::fs::remove_dir_all(&base);
	}

	#[test]
	fn remote_apply_skip_leaves_the_backup_copy() {
		let (base, src, mut ops) = seeded_remote("rskip");
		let plan = plan_tree_remote(&mut ops, &src, "/backup/Docs").expect("plan");
		let decisions = engine::Decisions {
			changed: vec![(PathBuf::from("edit.txt"), engine::ChangedAction::Skip)],
			apply_deletions: true,
		};
		let report = apply_plan_remote(&mut ops, &src, "/backup/Docs", &plan, &decisions)
			.expect("apply");
		assert_eq!(report.copied, 1, "only the added file copies");
		assert_eq!(report.skipped, 2, "unchanged plus the skipped change");
		assert_eq!(ops.file_info("/backup/Docs/edit.txt").unwrap().0, 6);
		let _ = std::fs::remove_dir_all(&base);
	}

	#[test]
	fn remote_plan_without_mtimes_compares_sizes_only() {
		let base = scratch("rftp");
		let src = base.join("Docs");
		put(&src.join("a.txt"), "one");
		let mut ops = FakeOps::new();
		sync_tree_remote(&mut ops, &src, "/backup/Docs").expect("seed sync");
		ops.hide_mtime = true;
		put(&src.join("a.txt"), "two");
		let plan = plan_tree_remote(&mut ops, &src, "/backup/Docs").expect("plan");
		assert!(
			plan.is_empty(),
			"size-only comparison sees no change, like the FTP sync itself"
		);
		put(&src.join("a.txt"), "two, longer");
		let plan = plan_tree_remote(&mut ops, &src, "/backup/Docs").expect("plan");
		assert_eq!(plan.changed, vec![PathBuf::from("a.txt")]);
		let _ = std::fs::remove_dir_all(&base);
	}

	#[test]
	fn remote_sync_mirrors_then_skips_then_deletes() {
		let base = scratch("rmirror");
		let src = base.join("Docs");
		put(&src.join("a.txt"), "one");
		put(&src.join("sub").join("b.txt"), "two");
		let mut ops = FakeOps::new();
		let first = sync_tree_remote(&mut ops, &src, "/backup/Docs").expect("first sync");
		assert_eq!(first.copied, 2);
		let second = sync_tree_remote(&mut ops, &src, "/backup/Docs").expect("second sync");
		assert_eq!(second.copied, 0, "unchanged files are skipped");
		assert_eq!(second.skipped, 2);
		std::fs::remove_file(src.join("a.txt")).expect("delete source");
		let third = sync_tree_remote(&mut ops, &src, "/backup/Docs").expect("third sync");
		assert_eq!(third.deleted, 1);
		assert!(ops.file_info("/backup/Docs/a.txt").is_none(), "delete propagated");
		let _ = std::fs::remove_dir_all(&base);
	}
}
