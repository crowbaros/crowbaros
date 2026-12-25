use crate::apps::{check_address, end_of_host, site};
use serde::{Deserialize, Serialize};

const LONGEST_SHOWN_HOST: usize = 69;

/// A website that opens in a window of its own: the `[web]` table of its
/// recipe.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WebApp {
    /// The page it opens at.
    pub address: String,
}

impl WebApp {
    pub(super) fn check(&self) -> Result<(), String> {
        check_address(&self.address).map_err(|e| format!("`web.address`: {e}"))
    }

    /// The host its address names, with no port.
    pub fn host(&self) -> String {
        let site = site(&self.address);
        site.split_once("__").map_or("", |(host, _)| host).to_string()
    }

    /// What is said of a website that nobody but its own address vouches for:
    /// `Website at calendar.google.com`.
    pub fn description(&self) -> String {
        format!("Website at {}", end_of_host(&self.host(), LONGEST_SHOWN_HOST))
    }

    /// Whether the windows of this web app and of one at `address` are alike,
    /// so that nothing could tell whose a window is.
    pub fn is_at(&self, address: &str) -> bool {
        site(&self.address).eq_ignore_ascii_case(&site(address))
    }
}
