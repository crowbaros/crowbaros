// SPDX-License-Identifier: MIT

use super::MAX_NAME;
use crate::{ActionError, text::plain_line};

const SITE: &str = "https://themes.omarchy.org/";
const PAGE: &str = "https://themes.omarchy.org/themes/";
const GITHUB: &str = "https://github.com/";
const MAX_SLUG: usize = 64;

/// What a person can give for a theme that is not on this machine.
#[derive(Debug, PartialEq, Eq)]
pub(in super::super) enum Address {
    Page(String),
    Name(String),
    GitHub(String),
}

pub(super) fn is_slug(text: &str) -> bool {
    text.len() <= MAX_SLUG
        && text.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && !text.contains("..")
        && text
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_.".contains(&b))
}

/// Whether this is the address of a theme rather than words to search for.
pub fn is_address(text: &str) -> bool {
    has_host(text) && Address::parse(text).is_ok()
}

/// Whether this leads to a site rather than to a file or the name of a theme.
pub fn has_host(text: &str) -> bool {
    whole(text.trim()).is_some()
}

fn after<'a>(text: &'a str, start: &str) -> Option<&'a str> {
    let given = text.get(..start.len())?;
    given.eq_ignore_ascii_case(start).then(|| &text[start.len()..])
}

fn short(text: &str) -> &str {
    after(text, "www.")
        .filter(|rest| after(rest, "github.com").is_some())
        .unwrap_or(text)
}

/// The address with its scheme and without the `www.` of GitHub, or nothing if the text names no site.
fn whole(text: &str) -> Option<String> {
    if let Some(rest) = ["https://", "http://"].iter().find_map(|scheme| after(text, scheme)) {
        return Some(format!("https://{}", short(rest)));
    }
    let text = short(text);
    let on_site =
        |host: &&str| after(text, host).is_some_and(|rest| rest.is_empty() || rest.starts_with(['/', '?', '#']));
    ["themes.omarchy.org", "github.com"]
        .iter()
        .any(on_site)
        .then(|| format!("https://{text}"))
}

impl Address {
    pub(in super::super) fn parse(text: &str) -> Result<Self, ActionError> {
        let text = text.trim();
        let Some(whole) = whole(text).or_else(|| text.contains('/').then(|| text.to_owned())) else {
            return plain_line(text, MAX_NAME).map(Self::Name).ok_or_else(|| {
                ActionError::invalid_input(
                    "Give a theme's page on themes.omarchy.org, its public GitHub repository or its name.",
                )
            });
        };
        let address = whole.split(['?', '#']).next().unwrap_or_default();
        let address = format!("{}/", address.trim_end_matches('/'));
        if let Some(rest) = after(&address, PAGE) {
            let slug = rest.trim_end_matches('/').to_ascii_lowercase();
            if is_slug(&slug) {
                return Ok(Self::Page(slug));
            }
        }
        if let Some(rest) = after(&address, GITHUB) {
            return Ok(Self::GitHub(format!("{GITHUB}{}", rest.trim_end_matches('/'))));
        }
        Err(ActionError::invalid_input(if after(&address, SITE).is_some() {
            "This page of themes.omarchy.org is not a theme. Open the theme there and use the address of its own page."
        } else {
            "This link is not from themes.omarchy.org or GitHub. Use a theme's page or its public GitHub repository."
        }))
    }
}
