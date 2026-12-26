// SPDX-License-Identifier: MIT
//! The links that open Software on one of its pages, which its launcher entry
//! passes on. None of them installs, removes or sends anything.

use super::is_valid_xbps_package_name;
use crate::apps::valid_id;
use crate::vendor_apps::recipe::check_name;
use crowbar_fs::{percent_decode_strict, percent_encode_path};
use std::fmt;
use std::path::Path;

const SCHEME: &str = "crowbar-packages://";

/// Opens Software on Updates.
pub const SOFTWARE_UPDATES_LINK: &str = "crowbar-packages://updates";

/// Where a link leads in Software. Shown, it is the link.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SoftwareLink {
    Discover,
    Installed,
    Updates,
    System,
    /// The empty form that adds a website as an app. The link carries no
    /// address: the person types it.
    AddWebsite,
    /// The page of the catalog's app of this name.
    App(String),
    /// The question that removes that app.
    RemoveApp(String),
    /// The page of a Void package.
    Package(String),
    /// The question that removes what owns the launcher entry of this ID.
    RemoveEntry(String),
}

impl SoftwareLink {
    /// Reads a link, or `None` for one that leads nowhere in Software.
    pub fn parse(link: &str) -> Option<Self> {
        let mut parts = Vec::new();
        for part in link.strip_prefix(SCHEME)?.trim_end_matches('/').split('/') {
            parts.push(String::from_utf8(percent_decode_strict(part.as_bytes()).ok()?).ok()?);
        }
        let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
        match parts[..] {
            ["" | "discover"] => Some(Self::Discover),
            ["installed"] => Some(Self::Installed),
            ["updates" | "vendor-apps"] => Some(Self::Updates),
            ["system"] => Some(Self::System),
            ["website"] => Some(Self::AddWebsite),
            ["app", name] if check_name(name).is_ok() => Some(Self::App(name.into())),
            ["app", name, "remove"] if check_name(name).is_ok() => Some(Self::RemoveApp(name.into())),
            ["package", name] if is_valid_xbps_package_name(name) => Some(Self::Package(name.into())),
            ["entry", id, "remove"] if valid_id(id) => Some(Self::RemoveEntry(id.into())),
            _ => None,
        }
    }
}

impl fmt::Display for SoftwareLink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let part = |name: &str| percent_encode_path(Path::new(name));
        f.write_str(SCHEME)?;
        match self {
            Self::Discover => f.write_str("discover"),
            Self::Installed => f.write_str("installed"),
            Self::Updates => f.write_str("updates"),
            Self::System => f.write_str("system"),
            Self::AddWebsite => f.write_str("website"),
            Self::App(name) => write!(f, "app/{}", part(name)),
            Self::RemoveApp(name) => write!(f, "app/{}/remove", part(name)),
            Self::Package(name) => write!(f, "package/{}", part(name)),
            Self::RemoveEntry(id) => write!(f, "entry/{}/remove", part(id)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vendor_apps::PACKAGES_VENDOR_APPS_LINK;
    use proptest::prelude::*;

    fn links() -> impl Strategy<Value = SoftwareLink> {
        let app = || "[a-z][a-z0-9-]{0,20}".prop_filter("an app's name", |name| check_name(name).is_ok());
        let package =
            "[A-Za-z0-9][A-Za-z0-9._+-]{0,20}".prop_filter("a package's name", |name| is_valid_xbps_package_name(name));
        let entry = "[ -~é]{1,20}[.]desktop".prop_filter("an entry's ID", |id| valid_id(id));
        prop_oneof![
            Just(SoftwareLink::Discover),
            Just(SoftwareLink::Installed),
            Just(SoftwareLink::Updates),
            Just(SoftwareLink::System),
            Just(SoftwareLink::AddWebsite),
            app().prop_map(SoftwareLink::App),
            app().prop_map(SoftwareLink::RemoveApp),
            package.prop_map(SoftwareLink::Package),
            entry.prop_map(SoftwareLink::RemoveEntry),
        ]
    }

    proptest! {
        #[test]
        fn a_link_written_leads_where_it_says(link in links()) {
            let written = link.to_string();
            prop_assert!(crate::apps::is_valid_uri(&written), "{}", written);
            prop_assert_eq!(SoftwareLink::parse(&written), Some(link));
        }
    }

    #[test]
    fn the_older_and_shorter_links_still_lead_to_their_pages() {
        for (link, leads_to) in [
            ("crowbar-packages://", SoftwareLink::Discover),
            (PACKAGES_VENDOR_APPS_LINK, SoftwareLink::Updates),
            (SOFTWARE_UPDATES_LINK, SoftwareLink::Updates),
            ("crowbar-packages://installed/", SoftwareLink::Installed),
        ] {
            assert_eq!(SoftwareLink::parse(link), Some(leads_to), "{link}");
        }
    }

    #[test]
    fn a_link_that_names_nothing_real_leads_nowhere() {
        for link in [
            "https://example.org",
            "updates",
            "crowbar-packages://elsewhere",
            "crowbar-packages://app",
            "crowbar-packages://app/../remove",
            "crowbar-packages://app/%2e%2e",
            "crowbar-packages://app/spotify/install",
            "crowbar-packages://website/example.org",
            "crowbar-packages://website?address=example.org",
            "crowbar-packages://package/--repository",
            "crowbar-packages://package/a%2Fb",
            "crowbar-packages://entry/a%2Fb.desktop/remove",
            "crowbar-packages://entry/%ff.desktop/remove",
        ] {
            assert_eq!(SoftwareLink::parse(link), None, "{link}");
        }
    }
}
