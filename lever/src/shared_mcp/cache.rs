// SPDX-License-Identifier: MIT

#[cfg(test)]
mod tests;

use super::{CHECK_TIME, McpTarget, Result, SharedMcpServer, Tools, Values, discover, secrets, tools};
use crate::keyring::Keyring;
use crate::{runtime_dir, sys};
use base64::{Engine, engine::general_purpose::STANDARD};
use rustix::fs::{Mode, OFlags, RenameFlags, mkdirat, openat, renameat_with};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::fs::File;
use std::io::Read;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

const ENV_CACHE: &str = "CROWBAR_MCP_TOOLS";
const AGE: Duration = Duration::from_secs(24 * 60 * 60);
const LIMIT: u64 = tools::MAX_BYTES as u64 + super::MAX_MESSAGE + 1024;
const WRITE_FAILED: &str =
    "Lever could not save the tool list. Check permission to write Lever settings and try again.";
pub(super) const UNAVAILABLE: &str =
    "Lever has no saved tools for this server. Check the server in Settings and try again.";

#[derive(Clone, Default)]
pub(crate) struct ToolCache {
    path: Option<PathBuf>,
    resolve_parent: bool,
    updates: Arc<Mutex<Updates>>,
}

#[derive(Default)]
struct Updates {
    failures: HashMap<String, Failure>,
}

struct Failure {
    program: String,
    when: Instant,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved<T = Tools> {
    setup: String,
    program: String,
    checked: SystemTime,
    tools: T,
}

fn name(server: &SharedMcpServer) -> Result<String> {
    let hash = Sha256::digest(serde_json::to_vec(server).map_err(|_| super::INVALID)?);
    Ok(format!("{hash:x}.json"))
}

fn stamp(server: &SharedMcpServer, values: &Values) -> String {
    let McpTarget::Command { program, args } = &server.setup.target else {
        return String::new();
    };
    let mut digest = Sha256::new();
    let path = values.get("PATH").map(|v| [("PATH".to_owned(), v.as_str().to_owned())]);
    let program = crate::harness::resolve_executable(program, path.as_ref().map_or(&[], |p| p.as_slice()));
    let script = args.first().map(PathBuf::from).filter(|p| p.is_absolute());
    for path in program.into_iter().chain(script) {
        if let Ok(info) = path.metadata()
            && info.is_file()
        {
            for v in [
                info.dev(),
                info.ino(),
                info.len(),
                info.ctime() as u64,
                info.ctime_nsec() as u64,
            ] {
                digest.update(v.to_le_bytes());
            }
        }
    }
    format!("{:x}", digest.finalize())
}

impl Saved {
    fn fresh(&self, server: &SharedMcpServer, values: &Values) -> bool {
        self.checked.elapsed().is_ok_and(|age| age < AGE) && self.program == stamp(server, values)
    }
}

impl ToolCache {
    pub(crate) fn for_settings(settings: Option<&Path>) -> Self {
        let mut resolve_parent = false;
        Self {
            path: settings.and_then(|p| std::path::absolute(p).ok()).and_then(|p| {
                let parent = p.parent()?;
                let dir = parent.canonicalize().unwrap_or_else(|_| {
                    resolve_parent = true;
                    parent.to_path_buf()
                });
                Some(dir.join(p.file_name()?).with_added_extension("mcp-tools"))
            }),
            resolve_parent,
            ..Self::default()
        }
    }

    fn location(&self) -> Option<PathBuf> {
        let path = self.path.as_ref()?;
        if self.resolve_parent {
            return Some(path.parent()?.canonicalize().ok()?.join(path.file_name()?));
        }
        Some(path.clone())
    }

    pub(crate) fn register(&self, spec: &mut crate::mcp::McpServerSpec) {
        if let Some(path) = self.location() {
            spec.env
                .push((ENV_CACHE.into(), STANDARD.encode(path.as_os_str().as_bytes())));
        }
    }

    pub(super) fn from_env() -> Self {
        let path = std::env::var(ENV_CACHE)
            .ok()
            .and_then(|text| STANDARD.decode(text).ok());
        Self {
            path: path
                .as_deref()
                .and_then(|p| runtime_dir::normalize_abs_dir(Path::new(OsStr::from_bytes(p)))),
            ..Self::default()
        }
    }

    fn dir(&self, create: bool) -> Option<OwnedFd> {
        let path = self.location()?;
        let uid = sys::current_uid();
        let parent = runtime_dir::open_verified_root_dir(path.parent()?, Some(uid))?;
        let component = path.file_name()?.to_str()?;
        if create
            && let Err(err) = mkdirat(&parent, component, Mode::from_raw_mode(0o700))
            && err != rustix::io::Errno::EXIST
        {
            return None;
        }
        let dir = runtime_dir::open_verified_subdir(parent.as_fd(), component, uid, None)?;
        (rustix::fs::fstat(&dir).ok()?.st_mode & 0o077 == 0).then_some(dir)
    }

    fn read(&self, server: &SharedMcpServer) -> Option<Saved> {
        let file = name(server).ok()?;
        let dir = self.dir(false)?;
        let flags = OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC | OFlags::NOFOLLOW;
        let input = File::from(openat(&dir, file.as_str(), flags, Mode::empty()).ok()?);
        let info = input.metadata().ok()?;
        if !info.is_file() || info.uid() != sys::current_uid() || info.mode() & 0o077 != 0 || info.len() > LIMIT {
            return None;
        }
        let mut bytes = Vec::new();
        input.take(LIMIT + 1).read_to_end(&mut bytes).ok()?;
        if bytes.len() as u64 > LIMIT {
            return None;
        }
        let mut saved: Saved = serde_json::from_slice(&bytes).ok()?;
        if saved.setup != file || saved.checked.elapsed().is_err() {
            return None;
        }
        saved.tools = saved.tools.validate().ok()?;
        Some(saved)
    }

    pub(super) fn load(&self, server: &SharedMcpServer) -> Result<Tools> {
        self.read(server).map(|saved| saved.tools).ok_or(UNAVAILABLE)
    }

    pub(super) fn session(&self, server: &SharedMcpServer, values: &Values) -> SessionCache {
        SessionCache {
            cache: self.clone(),
            server: server.clone(),
            program: stamp(server, values),
            snapshot: None,
        }
    }

    fn reserve(&self, server: &SharedMcpServer) -> Result<()> {
        let dir = self.dir(true).ok_or(WRITE_FAILED)?;
        match runtime_dir::create_private_file_at(dir.as_fd(), &name(server)?, &[], false) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
            Err(_) => Err(WRITE_FAILED),
        }
    }

    pub(crate) fn check(&self, server: &SharedMcpServer, keys: &dyn Keyring) -> Result<usize> {
        self.discover_if_current(server, keys, &AtomicBool::new(false))
    }

    fn discover_if_current(
        &self,
        server: &SharedMcpServer,
        keys: &dyn Keyring,
        cancelled: &AtomicBool,
    ) -> Result<usize> {
        let deadline = Instant::now() + CHECK_TIME;
        let publish = self.path.is_some() && server.setup.enabled && !server.setup.start_with_session;
        if publish {
            let _guard = self.updates.lock().map_err(|_| WRITE_FAILED)?;
            if cancelled.load(Ordering::Acquire) {
                return Err(super::TIMEOUT);
            }
            self.reserve(server)?;
        }
        let values = secrets::read(server, keys)?;
        let session = self.session(server, &values);
        if cancelled.load(Ordering::Acquire) || Instant::now() >= deadline {
            return Err(super::TIMEOUT);
        }
        let mut result = discover(server, &values, deadline);
        if publish {
            let file = name(server)?;
            let mut updates = self.updates.lock().map_err(|_| WRITE_FAILED)?;
            if !cancelled.load(Ordering::Acquire) {
                result = result.and_then(|tools| {
                    session.save(&tools)?;
                    Ok(tools)
                });
                if result.is_ok() {
                    updates.failures.remove(&file);
                } else {
                    updates.failures.insert(
                        file,
                        Failure {
                            program: session.program,
                            when: Instant::now(),
                        },
                    );
                }
            }
        }
        result.map(|tools| tools.len())
    }

    pub(crate) fn refresh(&self, server: &SharedMcpServer, keys: &dyn Keyring, cancelled: &AtomicBool) {
        if !server.setup.enabled
            || server.setup.start_with_session
            || self.path.is_none()
            || cancelled.load(Ordering::Acquire)
        {
            return;
        }
        let values = if server.setup.variables.iter().any(|name| name == "PATH") {
            let Ok(values) = secrets::read(server, keys) else {
                return;
            };
            values
        } else {
            Values::new()
        };
        if self.read(server).is_some_and(|saved| saved.fresh(server, &values)) || cancelled.load(Ordering::Acquire) {
            return;
        }
        let program = stamp(server, &values);
        if let Ok(file) = name(server)
            && let Ok(updates) = self.updates.lock()
            && updates
                .failures
                .get(&file)
                .is_some_and(|f| f.program == program && f.when.elapsed() < AGE)
        {
            return;
        }
        let _ = self.discover_if_current(server, keys, cancelled);
    }

    pub(crate) fn retain(&self, servers: &[SharedMcpServer], cancelled: &AtomicBool) {
        let Ok(mut updates) = self.updates.lock() else { return };
        if cancelled.load(Ordering::Acquire) {
            return;
        }
        let Some(dir) = self.dir(false) else { return };
        let files: HashSet<_> = servers
            .iter()
            .filter(|s| s.setup.enabled && !s.setup.start_with_session)
            .filter_map(|s| name(s).ok())
            .collect();
        updates.failures.retain(|name, _| files.contains(name));
        runtime_dir::sweep_regular_files_at(dir.as_fd(), sys::current_uid(), |file| {
            file.strip_suffix(b".json")
                .is_some_and(|s| s.len() == 64 && s.iter().all(u8::is_ascii_hexdigit))
                && std::str::from_utf8(file).is_ok_and(|s| !files.contains(s))
        });
    }
}

pub(super) struct SessionCache {
    cache: ToolCache,
    server: SharedMcpServer,
    program: String,
    snapshot: Option<Tools>,
}

impl SessionCache {
    pub(super) fn load(&mut self) -> Result<&Tools> {
        if let Ok(tools) = self.cache.load(&self.server) {
            self.snapshot = Some(tools);
        }
        self.snapshot.as_ref().ok_or(UNAVAILABLE)
    }

    pub(super) fn release_snapshot(&mut self) {
        self.snapshot = None;
    }

    pub(super) fn connected(&mut self, values: &Values) {
        self.program = stamp(&self.server, values);
    }

    pub(super) fn save(&self, tools: &Tools) -> Result<()> {
        let saved = Saved {
            setup: name(&self.server)?,
            program: self.program.clone(),
            checked: SystemTime::now(),
            tools,
        };
        let bytes = serde_json::to_vec(&saved).map_err(|_| WRITE_FAILED)?;
        if bytes.len() as u64 > LIMIT {
            return Err(WRITE_FAILED);
        }
        let dir = self.cache.dir(false).ok_or(WRITE_FAILED)?;
        let temp = format!(".{}.tmp", sys::random_hex(16));
        runtime_dir::create_private_file_at(dir.as_fd(), &temp, &bytes, false).map_err(|_| WRITE_FAILED)?;
        let result = renameat_with(&dir, temp.as_str(), &dir, saved.setup.as_str(), RenameFlags::EXCHANGE);
        runtime_dir::unlink_at(dir.as_fd(), &temp);
        result.map_err(|_| WRITE_FAILED)
    }
}
