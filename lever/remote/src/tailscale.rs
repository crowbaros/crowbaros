// SPDX-License-Identifier: MIT

mod command;

use crowbar_protocol::remote::decode;
use serde::{Deserialize, de::IgnoredAny};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use url::Url;

const STATUS: &[&str] = &["status", "--json", "--peers=false"];
const SERVE: &[&str] = &["serve", "status", "--json"];
const UNKNOWN: &str = "Could not read Tailscale settings. Update Tailscale and try again.";
const HTTPS: &str =
    "Ask your tailnet administrator to enable MagicDNS and HTTPS certificates in Tailscale DNS settings.";
const CHANGED: &str = "The Tailscale address has changed. Check tailscale serve status before removing the old route.";
const MISSING: &str =
    "The private HTTPS route has changed. Check tailscale serve status, then disable and enable remote access.";

#[derive(Deserialize)]
struct Status {
    #[serde(rename = "BackendState")]
    state: String,
    #[serde(rename = "Self")]
    node: Option<Node>,
    #[serde(rename = "CertDomains")]
    certificates: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct Node {
    #[serde(rename = "DNSName")]
    name: String,
}

#[derive(Deserialize)]
struct Preferences {
    #[serde(rename = "OperatorUser")]
    operator: Option<String>,
}

impl Status {
    fn name(&self) -> Result<&str, &'static str> {
        match self.state.as_str() {
            "Running" => {}
            "NoState" | "Starting" => return Err("Tailscale is starting. Try again in a moment."),
            "NeedsLogin" => return Err("Sign in to Tailscale. Run tailscale up to get a sign-in link."),
            "NeedsMachineAuth" => return Err("Ask your tailnet administrator to approve this machine in Tailscale."),
            "Stopped" => return Err("Tailscale is stopped. Run tailscale up to reconnect."),
            _ => return Err("Tailscale is not connected. Check tailscale status and try again."),
        }
        let name = &self.node.as_ref().ok_or(HTTPS)?.name;
        let name = name.strip_suffix('.').unwrap_or(name);
        if !name.contains('.')
            || name.split('.').any(|label| {
                label.is_empty() || label.len() > 63 || !label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            })
        {
            return Err(HTTPS);
        }
        Ok(name)
    }

    fn origin(&self, port: u16) -> Result<String, &'static str> {
        let name = self.name()?;
        if !self
            .certificates
            .iter()
            .flatten()
            .any(|domain| domain.eq_ignore_ascii_case(name))
        {
            return Err(HTTPS);
        }
        if port == 0 {
            return Err("Choose an HTTPS port from 1 to 65535.");
        }
        crate::http::origin(&format!("https://{name}:{port}")).map_err(|_| HTTPS)
    }
}

fn operator(bytes: &[u8], user: &str) -> Result<(), &'static str> {
    let prefs: Preferences = decode(bytes).map_err(|_| UNKNOWN)?;
    if user.is_empty() || prefs.operator.as_deref() != Some(user) {
        return Err(command::OPERATOR);
    }
    Ok(())
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "PascalCase", deny_unknown_fields)]
struct Serve {
    #[serde(rename = "TCP")]
    tcp: BTreeMap<u16, Value>,
    web: BTreeMap<String, Web>,
    allow_funnel: BTreeMap<String, bool>,
    foreground: BTreeMap<String, Self>,
    #[serde(rename = "Services")]
    _services: Option<IgnoredAny>,
}

#[derive(Deserialize)]
struct Web {
    #[serde(rename = "Handlers")]
    handlers: BTreeMap<String, Value>,
}

impl Serve {
    fn parse(bytes: &[u8]) -> Result<Self, &'static str> {
        if bytes.trim_ascii() == b"null" {
            return Ok(Self::default());
        }
        decode(bytes).map_err(|_| UNKNOWN)
    }

    fn occupies(&self, port: u16) -> bool {
        let suffix = format!(":{port}");
        self.tcp.contains_key(&port)
            || self.web.keys().any(|key| key.ends_with(&suffix))
            || self.allow_funnel.iter().any(|(key, &on)| on && key.ends_with(&suffix))
            || self.foreground.values().any(|config| config.occupies(port))
    }
}

struct Route {
    port: u16,
    host: String,
    key: String,
    proxy: String,
}

impl Route {
    fn new(origin: &str, local: u16) -> Result<Self, &'static str> {
        let url = Url::parse(origin).map_err(|_| CHANGED)?;
        let host = url.domain().ok_or(CHANGED)?.to_owned();
        let port = url.port().unwrap_or(443);
        if url.scheme() != "https" || url.origin().ascii_serialization() != origin || port == 0 || local == 0 {
            return Err(CHANGED);
        }
        Ok(Self {
            port,
            key: format!("{host}:{port}"),
            host,
            proxy: format!("http://127.0.0.1:{local}"),
        })
    }

    fn installed<'a>(&self, config: &'a Serve) -> Option<&'a Web> {
        config.web.get(&self.key).filter(|web| {
            config.tcp.get(&self.port) == Some(&json!({"HTTPS":true}))
                && web.handlers.get("/") == Some(&json!({"Proxy":self.proxy}))
        })
    }

    fn check(&self, config: &Serve) -> Result<(), &'static str> {
        if self.installed(config).is_some_and(|web| web.handlers.len() == 1)
            && !config.allow_funnel.get(&self.key).copied().unwrap_or_default()
            && !config.foreground.values().any(|other| other.occupies(self.port))
        {
            Ok(())
        } else {
            Err(MISSING)
        }
    }

    fn enable(
        &self,
        mut call: impl FnMut(&[&str]) -> Result<Vec<u8>, String>,
        reserve: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), String> {
        let port = self.port;
        if Serve::parse(&call(SERVE)?)?.occupies(port) {
            return Err(format!(
                "Tailscale Serve already uses port {port}. Choose another with crowbar remote enable --port <port>."
            ));
        }
        reserve()?;
        call(&["serve", "--bg", &format!("--https={port}"), &self.proxy])?;
        Ok(())
    }

    fn disable(&self, mut call: impl FnMut(&[&str]) -> Result<Vec<u8>, String>) -> Result<(), String> {
        let before: Status = decode(&call(STATUS)?).map_err(|_| UNKNOWN)?;
        let machine = before.name()?;
        let config = Serve::parse(&call(SERVE)?)?;
        let after: Status = decode(&call(STATUS)?).map_err(|_| UNKNOWN)?;
        if !after.name()?.eq_ignore_ascii_case(machine) {
            return Err(CHANGED.into());
        }
        let Some(web) = self.installed(&config) else {
            return Ok(());
        };
        if !machine.eq_ignore_ascii_case(&self.host) {
            return Err(CHANGED.into());
        }
        let suffix = format!(":{}", self.port);
        if web.handlers.len() == 1
            && config
                .web
                .keys()
                .any(|host| host != &self.key && host.ends_with(&suffix))
        {
            return Err(
                "Another Tailscale hostname shares this port. Check tailscale serve status before removing the route."
                    .into(),
            );
        }
        call(&["serve", &format!("--https={}", self.port), "--set-path=/", "off"])?;
        Ok(())
    }
}

type Run<'a> = dyn Fn(&[&str]) -> Result<Vec<u8>, String> + 'a;

pub(crate) struct Client<'a> {
    pub(crate) user: &'a str,
    pub(crate) run: &'a Run<'a>,
}

impl<'a> Client<'a> {
    pub(crate) fn installed(user: &'a str) -> Self {
        Self {
            user,
            run: &command::run,
        }
    }

    pub(crate) fn origin(&self, https: u16) -> Result<String, String> {
        let status: Status = decode(&(self.run)(STATUS)?).map_err(|_| UNKNOWN)?;
        let origin = status.origin(https)?;
        operator(&(self.run)(&["debug", "prefs"])?, self.user)?;
        Ok(origin)
    }

    pub(crate) fn enable(
        &self,
        origin: &str,
        local: u16,
        reserve: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), String> {
        Route::new(origin, local)?.enable(self.run, reserve)
    }

    pub(crate) fn disable(&self, origin: &str, local: u16) -> Result<(), String> {
        Route::new(origin, local)?.disable(self.run)
    }

    pub(crate) fn status(&self, route: Option<(&str, u16)>) -> Result<(), String> {
        if let Some((expected, local)) = route {
            let route = Route::new(expected, local)?;
            if self.origin(route.port)? != expected {
                return Err(CHANGED.into());
            }
            route.check(&Serve::parse(&(self.run)(SERVE)?)?)?;
        } else {
            self.origin(443)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
