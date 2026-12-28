// SPDX-License-Identifier: MIT

mod socket;

use crate::{
    Auth, Error, bridge, http,
    server::{self, Authority, Server, now},
    stream, tailscale,
};
use crowbar_fs::{ReadError, person_config_dir, person_state_dir, read_regular_bounded};
use crowbar_protocol::remote::{
    control::{HTTPS_PORT, MAX_NAME_BYTES, Reply, Request, Status},
    decode,
};
use serde::{Deserialize, Serialize};
use std::{
    io,
    net::TcpListener,
    num::NonZeroU16,
    path::{Path, PathBuf},
    sync::{Arc, MutexGuard},
};

const LOCAL_PORT: u16 = 8371;
const SAVE: &str = "Could not save remote access. Check free space and permissions in your state folder.";
const RETRY: &str = "Remote access is off. Choose Finish turning off in Settings or run crowbar remote disable to remove the Tailscale route.";
const LISTEN: &str =
    "Could not start remote access. Check that the local port is free, then run crowbar remote enable.";

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Settings {
    pub(super) name: Option<String>,
    route: Option<Route>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Route {
    origin: String,
    local: NonZeroU16,
    enabled: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Defaults {
    origin: String,
    port: NonZeroU16,
    name: Option<String>,
}

impl Defaults {
    fn read(home: &Path) -> io::Result<Option<Self>> {
        let path = person_config_dir(home).join("remote.json");
        let bytes = match read_regular_bounded(&path, 4096) {
            Ok(bytes) => bytes,
            Err(ReadError::NotFound(_)) => return Ok(None),
            Err(_) => return Err(io::Error::other("Cannot read remote settings.")),
        };
        let settings: Self = decode(&bytes)?;
        http::origin(&settings.origin).map_err(|_| io::ErrorKind::InvalidData)?;
        Ok(Some(settings))
    }
}

struct Control<'a> {
    tailscale: tailscale::Client<'a>,
    auth: Arc<Authority>,
    person: PathBuf,
    local: u16,
    server: Option<Server>,
}

pub(super) fn run(home: &Path) -> io::Result<()> {
    let defaults = Defaults::read(home)?;
    let local = defaults.as_ref().map_or(LOCAL_PORT, |settings| settings.port.get());
    let name = defaults
        .and_then(|settings| settings.name)
        .unwrap_or_else(|| rustix::system::uname().nodename().to_string_lossy().into_owned());
    let auth = Auth::load(&person_state_dir(home).join("remote"), None, name)
        .map_err(|_| io::Error::other("Cannot open private remote state."))?;
    let user = std::env::var("USER").unwrap_or_default();
    let mut control = Control {
        tailscale: tailscale::Client::installed(&user),
        auth: Authority::start(auth)?,
        person: crowbar_protocol::lever::default_person_socket_path(),
        local,
        server: None,
    };
    if let Err(message) = control.restore() {
        eprintln!("{message}");
    }
    socket::serve(|request| {
        control
            .handle(request)
            .unwrap_or_else(|message| Reply::Error { message })
    })
}

fn storage(_: Error) -> String {
    SAVE.into()
}

impl Control<'_> {
    fn auth(&self) -> Result<MutexGuard<'_, Auth>, String> {
        self.auth.state.lock().map_err(|_| SAVE.into())
    }

    fn route(&self) -> Result<Option<Route>, String> {
        Ok(self.auth()?.state.settings.route.clone())
    }

    fn running(&self) -> bool {
        self.server.as_ref().is_some_and(Server::running)
    }

    fn restore(&mut self) -> Result<(), String> {
        if let Some(route) = self.route()? {
            if !route.enabled {
                return self.remove(route);
            }
            let listener = server::bind(route.local.get()).map_err(|_| LISTEN)?;
            self.start(listener, &route)?;
        }
        Ok(())
    }

    fn start(&mut self, listener: TcpListener, route: &Route) -> Result<(), String> {
        let origin = http::origin(&route.origin).map_err(|_| LISTEN)?;
        let stream = stream::Stream::new().map_err(|_| LISTEN)?;
        let feed = stream.feed();
        let server = {
            let mut auth = self.auth()?;
            if !route.enabled {
                let mut next = auth.state.clone();
                next.settings.route = Some(Route {
                    enabled: true,
                    ..route.clone()
                });
                next.grants.clear();
                next.tickets.clear();
                auth.commit(next).map_err(storage)?;
            }
            let bridge = bridge::start(self.person.clone(), stream).map_err(|_| LISTEN)?;
            let server = server::serve(listener, self.auth.clone(), bridge, feed).map_err(|_| LISTEN)?;
            auth.origin = Some(origin);
            server
        };
        self.server = Some(server);
        Ok(())
    }

    fn enable(&mut self, port: Option<u16>) -> Result<(), String> {
        if let Some(route) = self.route()? {
            if !route.enabled {
                return Err(RETRY.into());
            }
            if let Some(port) = port
                && self.tailscale.origin(port)? != route.origin
            {
                return Err("Run crowbar remote disable before changing the HTTPS port.".into());
            }
            self.tailscale.status(Some((&route.origin, route.local.get())))?;
            if !self.running() {
                self.restore()?;
            }
            return Ok(());
        }
        let origin = self.tailscale.origin(port.unwrap_or(HTTPS_PORT))?;
        let listener = server::bind(self.local).map_err(|_| LISTEN)?;
        let local = NonZeroU16::new(listener.local_addr().map_err(|_| LISTEN)?.port()).ok_or(LISTEN)?;
        let route = Route {
            origin,
            local,
            enabled: false,
        };
        let install = self.tailscale.enable(&route.origin, local.get(), || {
            let mut auth = self.auth()?;
            let mut next = auth.state.clone();
            next.settings.route = Some(route.clone());
            auth.commit(next).map_err(storage)
        });
        if let Err(error) = install.and_then(|()| self.start(listener, &route)) {
            if self.route()?.is_some()
                && let Err(cleanup) = self.remove(route)
                && cleanup != error
            {
                return Err(format!("{error} {cleanup}"));
            }
            return Err(error);
        }
        Ok(())
    }

    fn disable(&mut self) -> Result<(), String> {
        if let Some(route) = self.route()? {
            self.server = None;
            self.remove(route)?;
        }
        Ok(())
    }

    fn remove(&self, mut route: Route) -> Result<(), String> {
        route.enabled = false;
        let saved = {
            let mut auth = self.auth()?;
            auth.origin = None;
            auth.state.grants.clear();
            auth.state.tickets.clear();
            auth.state.settings.route = Some(route.clone());
            auth.save_removals()
        };
        if let Err(why) = self.tailscale.disable(&route.origin, route.local.get()) {
            let warning = if saved.is_err() {
                " The change could not be saved and may be lost on restart."
            } else {
                ""
            };
            return Err(format!("{RETRY} {why}{warning}"));
        }
        let mut auth = self.auth()?;
        auth.state.settings.route = None;
        auth.save_removals().map_err(storage)
    }

    fn status(&self) -> Result<Status, String> {
        let route = self.route()?;
        let enabled = self.running();
        let diagnostic = match &route {
            Some(r) if !r.enabled => Some(RETRY.into()),
            Some(_) if !enabled => Some(LISTEN.into()),
            Some(r) => self.tailscale.status(Some((&r.origin, r.local.get()))).err(),
            None => self.tailscale.status(None).err(),
        };
        let mut auth = self.auth()?;
        auth.expire(now()).map_err(storage)?;
        Ok(Status {
            enabled,
            machine: auth.machine(),
            origin: route.map(|r| r.origin),
            sessions: auth.state.sessions.len(),
            diagnostic,
        })
    }

    fn handle(&mut self, request: Request) -> Result<Reply, String> {
        match request {
            Request::Status => return self.status().map(Reply::Status),
            Request::Enable { port } => self.enable(port)?,
            Request::Disable => self.disable()?,
            Request::Name { name } => {
                if name.trim().is_empty() || name.trim().len() > MAX_NAME_BYTES || name.chars().any(char::is_control) {
                    return Err(format!(
                        "Choose a display name of up to {MAX_NAME_BYTES} bytes on one line."
                    ));
                }
                let mut auth = self.auth()?;
                let mut next = auth.state.clone();
                next.settings.name = Some(name.trim().into());
                auth.commit(next).map_err(storage)?;
            }
            Request::Devices => return self.auth()?.devices(now()).map(Reply::Devices).map_err(storage),
            Request::Revoke { id } => {
                if !self.auth()?.revoke(&id).map_err(storage)? {
                    return Err("No device has that ID. Check crowbar remote devices.".into());
                }
            }
            Request::Pair { scopes } => {
                if !self.running() {
                    return Err("Remote access is off. Run crowbar remote enable before pairing.".into());
                }
                if scopes.is_empty() || scopes.narrow(scopes) != scopes {
                    return Err("Choose at least one supported pairing scope.".into());
                }
                if let Some(message) = self.status()?.diagnostic {
                    return Err(message);
                }
                return self.auth()?.pair(scopes, now()).map(Reply::Paired).map_err(storage);
            }
        }
        Ok(Reply::Done)
    }
}

#[cfg(test)]
mod tests;
