use std::{
    collections::HashMap,
    fs, io,
    os::{
        fd::AsFd,
        unix::{fs::PermissionsExt, net::UnixListener},
    },
    path::PathBuf,
};

use crate::{
    event_loop::{EventLoop, Token},
    log,
    model::ids::ClientId,
};

pub(crate) struct ThreadSocket {
    pub id: u64,
    pub thread_id: String,
    pub owner_client: ClientId,
    pub owner_object: u32,
    pub path: PathBuf,
    pub listener: UnixListener,
}

#[derive(Default)]
pub(crate) struct ThreadSockets {
    /// Directory where per-thread sockets are created (typically `<agent-dir>/threads`).
    dir: Option<PathBuf>,
    /// Allowed peer UID for per-thread sockets (`--apps-uid`).
    uid: u32,
    next_id: u64,
    sockets: HashMap<u64, ThreadSocket>,
}

fn random_hex_4() -> String {
    let mut bytes = [0u8; 4];
    let mut filled = 0;
    while filled < bytes.len() {
        match rustix::rand::getrandom(&mut bytes[filled..], rustix::rand::GetRandomFlags::empty()) {
            Ok(n) if n > 0 => filled += n,
            _ => break,
        }
    }
    format!("{:02x}{:02x}{:02x}{:02x}", bytes[0], bytes[1], bytes[2], bytes[3])
}

impl ThreadSockets {
    /// Sets the directory where per-thread Wayland sockets are created and
    /// the user ID allowed to connect to them. Removes any stale `thread-*`
    /// sockets left behind by a previous compositor instance.
    pub(crate) fn configure_dir(&mut self, dir: PathBuf, uid: u32) -> io::Result<()> {
        fs::create_dir_all(&dir)?;
        if let Ok(entries) = fs::read_dir(&dir) {
            for entry in entries.flatten() {
                if let Some(name) = entry.file_name().to_str()
                    && name.starts_with("thread-")
                {
                    let _ = fs::remove_file(entry.path());
                }
            }
        }
        self.dir = Some(dir);
        self.uid = uid;
        Ok(())
    }

    /// The only user ID accepted on a per-thread socket.
    pub(crate) fn uid(&self) -> u32 {
        self.uid
    }

    /// The thread a socket was made for.
    pub(crate) fn thread_id_for(&self, sock_id: u64) -> Option<&str> {
        self.sockets.get(&sock_id).map(|sock| sock.thread_id.as_str())
    }

    /// The thread of every socket there is.
    pub(crate) fn thread_ids(&self) -> impl Iterator<Item = &str> {
        self.sockets.values().map(|sock| sock.thread_id.as_str())
    }

    /// Whether a socket other than `sock_id` was made for `thread_id`.
    pub(crate) fn another_serves(&self, sock_id: u64, thread_id: &str) -> bool {
        self.sockets
            .values()
            .any(|sock| sock.id != sock_id && sock.thread_id == thread_id)
    }

    /// How many sockets were ever made.
    pub(crate) fn made(&self) -> u64 {
        self.next_id
    }

    /// How many sockets there are.
    pub(crate) fn count(&self) -> usize {
        self.sockets.len()
    }

    pub(crate) fn contains(&self, sock_id: u64) -> bool {
        self.sockets.contains_key(&sock_id)
    }

    pub(crate) fn listener(&self, sock_id: u64) -> Option<&UnixListener> {
        self.sockets.get(&sock_id).map(|sock| &sock.listener)
    }

    /// The sockets made for `owner_client`.
    pub(crate) fn owned_by(&self, owner_client: ClientId) -> Vec<u64> {
        self.sockets
            .values()
            .filter(|sock| sock.owner_client == owner_client)
            .map(|sock| sock.id)
            .collect()
    }

    /// Lets go of a socket and hands it back, still listening.
    pub(crate) fn take(&mut self, sock_id: u64) -> Option<ThreadSocket> {
        self.sockets.remove(&sock_id)
    }

    /// Lets go of every socket and removes its file.
    pub(crate) fn unlink_all(&mut self) {
        let paths: Vec<PathBuf> = self.sockets.drain().map(|(_, sock)| sock.path).collect();
        for path in paths {
            let _ = fs::remove_file(&path);
        }
    }

    /// Binds a socket for `thread_id` in the configured directory and
    /// watches it. Returns its number and its path.
    pub(crate) fn create(
        &mut self,
        event_loop: &mut EventLoop,
        owner_client: ClientId,
        owner_object: u32,
        thread_id: &str,
    ) -> Result<(u64, PathBuf), String> {
        let Some(dir) = self.dir.clone() else {
            return Err("thread sockets directory is not configured".to_string());
        };
        if let Err(err) = fs::create_dir_all(&dir) {
            return Err(format!("could not create thread sockets directory: {err}"));
        }
        self.next_id += 1;
        let sock_id = self.next_id;
        let filename = format!("thread-{sock_id}-{}", random_hex_4());
        let path = dir.join(filename);
        let _ = fs::remove_file(&path);
        let listener = UnixListener::bind(&path).map_err(|err| format!("could not bind thread socket: {err}"))?;
        if let Err(err) =
            fs::set_permissions(&path, fs::Permissions::from_mode(0o660)).and_then(|()| listener.set_nonblocking(true))
        {
            drop(listener);
            let _ = fs::remove_file(&path);
            return Err(format!("could not configure thread socket: {err}"));
        }
        if let Err(err) = event_loop.add(listener.as_fd(), Token::ThreadListener(sock_id), false) {
            drop(listener);
            let _ = fs::remove_file(&path);
            return Err(format!("could not watch thread socket: {err}"));
        }
        log::info!(
            "thread socket created id={sock_id} thread={thread_id} path={}",
            path.display()
        );
        self.sockets.insert(
            sock_id,
            ThreadSocket {
                id: sock_id,
                thread_id: thread_id.to_string(),
                owner_client,
                owner_object,
                path: path.clone(),
                listener,
            },
        );
        Ok((sock_id, path))
    }
}
