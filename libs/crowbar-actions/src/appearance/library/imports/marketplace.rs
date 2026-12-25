// SPDX-License-Identifier: MIT
//! The Omarchy Marketplace: the files its site publishes, checked before use and kept in the
//! account's cache. Nothing here runs until a caller asks for the list, a theme or a picture.

mod address;
mod catalog;
mod entry;
#[cfg(any(test, feature = "test-support"))]
pub mod fixture;
mod previews;
mod store;
#[cfg(test)]
mod tests;

pub(super) use address::Address;
pub use address::{has_host, is_address};
pub use catalog::{Catalog, MarketTheme};
pub(super) use entry::Entry;
pub use previews::Preview;

use super::Watch;
use crate::{
    ActionError, ErrorKind,
    appearance::{AppearancePaths, thumbnails::Thumbnails},
    curl::{self, Curl, Failure, Newer, Request},
};
use crowbar_theme::Appearance;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

const SITE: &str = "https://cdn.themes.omarchy.org/v1";
const JSON: &str = "Accept: application/json";
const PICTURE: &str = "Accept: image/webp";
const MAX_CATALOG: u64 = 4 * 1024 * 1024;
const MAX_ENTRY: u64 = 64 * 1024;
const MAX_PREVIEW: u64 = 1024 * 1024;
const PREVIEW_CACHE: u64 = 64 * 1024 * 1024;
const PAGE: usize = 50;
pub(super) const MAX_NAME: usize = 80;
/// The most characters to search the list for.
pub const MAX_QUERY: usize = 200;

/// Why the marketplace did not give what it was asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trouble {
    Stopped,
    /// Nothing answered.
    Away,
    /// The site answered with this status and nothing else.
    Refused(u16),
    /// The site sends its readers to another address.
    Moved,
    TooLarge,
    Unreadable,
    /// The site has a later format than this version of CrowbarOS knows.
    Newer,
}

impl Trouble {
    /// Whether another try can end better before CrowbarOS or the site changes.
    pub fn may_pass(self) -> bool {
        match self {
            Self::Refused(status) => !matches!(status, 404 | 410),
            Self::Stopped | Self::Away | Self::Unreadable => true,
            Self::Moved | Self::TooLarge | Self::Newer => false,
        }
    }

    /// A few words to stand beside a list that is kept from before.
    pub fn label(self) -> &'static str {
        match self {
            Self::Stopped => "Stopped",
            Self::Away => "Offline",
            Self::Refused(_) => "Site has a problem",
            Self::Moved => "Site has moved",
            Self::TooLarge => "List too large",
            Self::Unreadable => "List unreadable",
            Self::Newer => "Newer format",
        }
    }

    pub fn message(self) -> String {
        match self {
            Self::Stopped => "Stopped.".into(),
            Self::Away => "The Omarchy Marketplace cannot be reached. Check your connection, then try again.".into(),
            Self::Refused(status) if self.may_pass() => {
                format!("The Omarchy Marketplace has a problem and answered with status {status}. Try again later.")
            }
            Self::Refused(status) => format!(
                "The Omarchy Marketplace no longer has what CrowbarOS asks for and answered with status {status}. Update CrowbarOS to use it."
            ),
            Self::Moved => "The Omarchy Marketplace has moved. Update CrowbarOS to use it.".into(),
            Self::TooLarge => {
                "The Omarchy Marketplace sent more than CrowbarOS reads. Update CrowbarOS to use it.".into()
            }
            Self::Unreadable => "The Omarchy Marketplace sent something CrowbarOS cannot read. Try again later.".into(),
            Self::Newer => "The Omarchy Marketplace has a newer format. Update CrowbarOS to use it.".into(),
        }
    }

    fn of<E>(failure: &Failure<E>) -> Self {
        match failure {
            Failure::Stopped(_) => Self::Stopped,
            Failure::TooLong => Self::TooLarge,
            Failure::Refused(301 | 302 | 303 | 307 | 308) => Self::Moved,
            Failure::Refused(status) => Self::Refused(*status),
            Failure::Unavailable => Self::Away,
        }
    }
}

impl From<Trouble> for ActionError {
    fn from(trouble: Trouble) -> Self {
        let kind = match trouble {
            Trouble::Stopped => ErrorKind::Conflict,
            _ => ErrorKind::Unavailable,
        };
        Self::new(kind, trouble.message())
    }
}

pub(super) fn unknown(name: &str) -> ActionError {
    ActionError::invalid_input(format!(
        "The Omarchy Marketplace has no theme called “{name}”. Check the name, or paste the address of its page."
    ))
}

/// The Omarchy Marketplace, read through this account's cache. Get it from
/// [`AppearancePaths::marketplace`].
#[derive(Clone, Debug)]
pub struct Marketplace {
    folder: Option<PathBuf>,
    curl: Curl,
    previews: Thumbnails,
}

impl AppearancePaths {
    /// The Omarchy Marketplace, with what it sent before in this account's cache.
    pub fn marketplace(&self) -> Marketplace {
        let folder = self.marketplace_cache();
        let previews = folder.as_ref().map(|folder| folder.join("previews"));
        Marketplace {
            folder,
            curl: self.curl.clone(),
            previews: Thumbnails::within(previews, PREVIEW_CACHE),
        }
    }
}

impl Marketplace {
    /// The list as it was last read, without a request.
    pub fn kept(&self) -> Option<Catalog> {
        store::load(self.folder.as_ref()?)
    }

    /// Ask the site for its list, or whether `known` is still the latest one. This blocks, so call
    /// it on a worker.
    pub fn refresh(&self, known: Option<&Catalog>, cancelled: &dyn Fn() -> bool) -> Result<Catalog, Trouble> {
        let etag = known.and_then(Catalog::etag);
        let check = |_| if cancelled() { Err(()) } else { Ok(()) };
        let url = format!("{SITE}/catalog.min.json");
        let request = Request {
            compressed: true,
            ..request(&url, JSON, MAX_CATALOG)
        };
        let answer = curl::read_newer(&self.curl, request, etag, check).map_err(|failure| Trouble::of(&failure))?;
        let catalog = match (answer, known) {
            (Newer::Same, Some(known)) => {
                if let Some(folder) = &self.folder {
                    store::confirm(folder);
                }
                return Ok(known.confirmed());
            }
            (Newer::Changed { body, etag }, _) => {
                let catalog = Catalog::read(&body, etag)?;
                if let Some(folder) = &self.folder {
                    let _ = store::save(folder, &body, catalog.etag());
                }
                catalog
            }
            (Newer::Same, None) => return Err(Trouble::Unreadable),
        };
        Ok(catalog)
    }

    /// The kept list while it is recent enough, else the latest one. If the site is away an older
    /// kept list comes with the reason.
    pub fn latest(&self, cancelled: &dyn Fn() -> bool) -> Result<(Catalog, Option<Trouble>), Trouble> {
        let kept = self.kept();
        match kept {
            Some(kept) if kept.is_recent() => Ok((kept, None)),
            Some(kept) => match self.refresh(Some(&kept), cancelled) {
                Ok(catalog) => Ok((catalog, None)),
                Err(Trouble::Stopped) => Err(Trouble::Stopped),
                Err(trouble) => Ok((kept, Some(trouble))),
            },
            None => Ok((self.refresh(None, cancelled)?, None)),
        }
    }

    /// What the site says about the theme with this slug, or nothing if there is none.
    pub(super) fn entry(&self, slug: &str, watch: Watch<'_>) -> Result<Option<Entry>, ActionError> {
        let url = format!("{SITE}/themes/{slug}.json");
        match curl::read_https(&self.curl, request(&url, JSON, MAX_ENTRY), |_| watch.check()) {
            Ok(body) => Entry::read(&body, slug).map(Some),
            Err(Failure::Stopped(error)) => Err(error),
            Err(Failure::Refused(404 | 410)) => Ok(None),
            Err(failure) => Err(Trouble::of(&failure).into()),
        }
    }

    /// The theme a person means by a name. A slug comes first, then the one theme of the list that
    /// has the name, then the slug that the name would usually get. A list that could not be renewed
    /// may lack the theme, so its reason is given in place of a wrong name.
    pub(super) fn named(&self, name: &str, watch: Watch<'_>) -> Result<Entry, ActionError> {
        let is_slug = address::is_slug(name);
        if is_slug && let Some(entry) = self.entry(name, watch)? {
            return Ok(entry);
        }
        let (catalog, late) = self.latest(watch.cancelled)?;
        let missing = || late.map_or_else(|| unknown(name), ActionError::from);
        let guess = name.to_ascii_lowercase().replace(' ', "-");
        let slug = match catalog.called(name).as_slice() {
            [] if !is_slug && address::is_slug(&guess) => guess,
            [] => return Err(missing()),
            [one] => one.slug().to_owned(),
            several => {
                let slugs: Vec<_> = several.iter().take(5).map(|theme| theme.slug()).collect();
                return Err(ActionError::invalid_input(format!(
                    "{} marketplace themes are called “{name}”. Use one of these names instead: {}.",
                    several.len(),
                    slugs.join(", ")
                )));
            }
        };
        self.entry(&slug, watch)?.ok_or_else(missing)
    }

    pub(super) fn curl(&self) -> &Curl {
        &self.curl
    }
}

fn request<'a>(url: &'a str, accept: &'a str, limit: u64) -> Request<'a> {
    Request {
        url,
        accept,
        user_agent: "curl",
        limit,
        connect_secs: 10,
        total_secs: 60,
        ipv4_only: false,
        redirects: false,
        compressed: false,
    }
}

/// Arguments for `theme marketplace`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MarketplaceArgs {
    pub query: Option<String>,
    pub appearance: Option<Appearance>,
    #[serde(default)]
    pub offset: usize,
}

/// A page of the marketplace's themes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarketplacePage {
    pub themes: Vec<ListedTheme>,
    pub total: usize,
    pub next_offset: Option<usize>,
    /// Minutes since the site last confirmed the list, or nothing if this machine's clock was set
    /// back since then.
    pub age_minutes: Option<u64>,
    /// Why an older list was used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListedTheme {
    pub slug: String,
    pub name: String,
    pub author: String,
    pub appearance: Appearance,
    pub tags: Vec<String>,
    pub repository: String,
    pub stars: u32,
    pub featured: bool,
    pub video: bool,
    /// The theme of the library that came from the same repository.
    pub library_id: Option<String>,
}

/// Search the marketplace's list (`theme marketplace`).
pub fn marketplace(
    paths: &AppearancePaths,
    args: &MarketplaceArgs,
    cancelled: &dyn Fn() -> bool,
) -> Result<MarketplacePage, ActionError> {
    let query = args.query.as_deref().unwrap_or_default();
    if query.chars().count() > MAX_QUERY {
        return Err(ActionError::invalid_input(format!(
            "Search with at most {MAX_QUERY} characters."
        )));
    }
    let library = paths.theme_store().library();
    let (catalog, late) = paths.marketplace().latest(cancelled)?;
    let found = catalog.find(query, args.appearance);
    let themes = catalog.themes();
    let end = found.len().min(args.offset.saturating_add(PAGE));
    let page = found.get(args.offset..end).unwrap_or_default();
    let listed = |index: &usize| {
        let theme = &themes[*index];
        let mine = library.iter().find(|entry| {
            let credits = entry.theme.credits.as_deref();
            !entry.hidden && credits.is_some_and(|credits| theme.is_credited_in(credits))
        });
        ListedTheme {
            slug: theme.slug().into(),
            name: theme.name().into(),
            author: theme.author().into(),
            appearance: theme.appearance(),
            tags: theme.tags().to_vec(),
            repository: theme.repository(),
            stars: theme.stars(),
            featured: theme.featured(),
            video: theme.has_video(),
            library_id: mine.map(|entry| entry.theme.id.clone()),
        }
    };
    Ok(MarketplacePage {
        themes: page.iter().map(listed).collect(),
        total: found.len(),
        next_offset: (end < found.len()).then_some(end),
        age_minutes: catalog.age().map(|age| age.as_secs() / 60),
        warning: late.map(Trouble::message),
    })
}
