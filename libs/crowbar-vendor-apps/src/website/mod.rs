mod icon;
mod net;
mod page;
#[cfg(test)]
mod tests;

pub(crate) use icon::{cannot_be_one, from_catalog, from_file, from_site};
pub(crate) use net::Online;

use crowbar_actions::apps::{check_address, end_of_host};
use crowbar_actions::vendor_apps::recipe::{App, check_app_name};
use std::fmt::Write as _;
use std::time::Duration;
use url::{Host, Url};

const MOST_REDIRECTS: usize = 5;
const MOST_ICONS: usize = 5;
const PAGE_BYTES: u64 = 512 << 10;
const MANIFEST_BYTES: u64 = 256 << 10;
const ICON_BYTES: u64 = 1 << 20;

pub(crate) struct Answer {
    pub(crate) location: Option<String>,
    pub(crate) kind: String,
    pub(crate) body: Vec<u8>,
}

impl Answer {
    fn is_page(&self) -> bool {
        let kind = self.kind.split(';').next().unwrap_or_default().trim();
        ["text/html", "application/xhtml+xml"]
            .iter()
            .any(|page| kind.eq_ignore_ascii_case(page))
    }
}

pub(crate) trait Reader {
    fn get(&self, url: &Url, accept: &str, most: u64, within: Duration) -> Result<Answer, String>;
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Found {
    pub(crate) name: String,
    pub(crate) icon: Option<Vec<u8>>,
    pub(crate) unread: Option<String>,
}

pub(crate) fn address_of(typed: &str) -> Result<String, String> {
    let typed = typed.trim();
    if typed.is_empty() {
        return Err("Type the website's address.".into());
    }
    let no_website = || format!("“{}” isn't a website's address.", shortened(typed));
    let has_scheme = typed.split_once("://").is_some_and(|(scheme, _)| is_scheme(scheme));
    let url = if has_scheme {
        Url::parse(typed)
    } else {
        Url::parse(&format!("https://{typed}"))
    }
    .map_err(|_| no_website())?;
    match url.scheme() {
        "https" => {}
        "http" => return Err("A web app needs an address that starts with https://. This one isn't encrypted.".into()),
        _ => return Err(no_website()),
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("Leave the user name and password out of the address.".into());
    }
    if !has_scheme && matches!(url.host(), Some(Host::Domain(host)) if !host.contains('.')) {
        return Err(no_website());
    }
    let address = encoded(url.as_str());
    check_address(&address).map_err(|_| match address.len() {
        ..=1024 => no_website(),
        _ => "This address is too long for a web app.".into(),
    })?;
    Ok(address)
}

fn is_scheme(text: &str) -> bool {
    text.starts_with(|c: char| c.is_ascii_alphabetic())
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
}

fn shortened(typed: &str) -> String {
    typed
        .chars()
        .filter(|c| !crowbar_ipc::root_helper::misleads(*c))
        .take(60)
        .collect()
}

fn encoded(url: &str) -> String {
    let mut address = String::with_capacity(url.len());
    for (at, c) in url.char_indices() {
        let begins_a_code = || {
            let code = url.as_bytes().get(at + 1..at + 3);
            code.is_some_and(|code| code.iter().all(u8::is_ascii_hexdigit))
        };
        match c {
            '"' | '`' | '$' | '\\' | '<' | '>' | '|' | '^' | '{' | '}' | ' ' => {
                let _ = write!(address, "%{:02X}", u32::from(c));
            }
            '%' if !begins_a_code() => address.push_str("%25"),
            _ => address.push(c),
        }
    }
    address
}

pub(crate) fn look_up(reader: &dyn Reader, address: &str) -> Found {
    let Ok(asked) = Url::parse(address) else {
        return Found {
            name: address.to_string(),
            icon: None,
            unread: Some("Its address cannot be read.".into()),
        };
    };
    let (page, unread) = match follow(
        reader,
        &asked,
        "text/html,application/xhtml+xml",
        PAGE_BYTES,
        page_patience(),
    ) {
        Ok((at, answer)) if is_its_own(&asked, &at) && answer.is_page() => {
            let mut page = page::read(&at, &String::from_utf8_lossy(&answer.body));
            if let Some(manifest) = page.manifest.take() {
                page.add_manifest(&manifest, read_manifest(reader, &manifest));
            }
            (page, None)
        }
        Ok(_) => (page::Page::default(), None),
        Err(why) => (page::Page::default(), Some(why)),
    };
    let name = page.names.iter().find_map(|name| usable_name(name));
    let icon = match unread {
        Some(_) => None,
        None => first_icon(reader, page.icons, asked.join("/favicon.ico").ok()),
    };
    Found {
        name: name.unwrap_or_else(|| name_of_host(&asked)),
        icon,
        unread,
    }
}

pub(crate) struct WhileWanted<'a> {
    pub(crate) reader: &'a dyn Reader,
    pub(crate) goes_on: &'a dyn Fn() -> bool,
}

impl Reader for WhileWanted<'_> {
    fn get(&self, url: &Url, accept: &str, most: u64, within: Duration) -> Result<Answer, String> {
        if !(self.goes_on)() {
            return Err("It was called off.".into());
        }
        self.reader.get(url, accept, most, within)
    }
}

fn page_patience() -> Duration {
    Duration::from_secs(20)
}

fn part_patience() -> Duration {
    Duration::from_secs(8)
}

fn follow(reader: &dyn Reader, from: &Url, accept: &str, most: u64, within: Duration) -> Result<(Url, Answer), String> {
    let mut at = from.clone();
    for _ in 0..=MOST_REDIRECTS {
        if at.scheme() != "https" || !at.username().is_empty() || at.password().is_some() {
            return Err("It leads to an address that isn't https.".into());
        }
        let answer = reader.get(&at, accept, most, within)?;
        match &answer.location {
            Some(location) => {
                at = at.join(location).map_err(|_| "It leads to no address.".to_string())?;
            }
            None => return Ok((at, answer)),
        }
    }
    Err("It leads from one address to the next without end.".into())
}

fn whole(reader: &dyn Reader, from: &Url, accept: &str, most: u64) -> Option<Vec<u8>> {
    let (_, Answer { body, .. }) = follow(reader, from, accept, most, part_patience()).ok()?;
    (body.len() as u64 <= most).then_some(body)
}

fn read_manifest(reader: &dyn Reader, at: &Url) -> Option<serde_json::Value> {
    let accept = "application/manifest+json,application/json";
    serde_json::from_slice(&whole(reader, at, accept, MANIFEST_BYTES)?).ok()
}

fn first_icon(reader: &dyn Reader, mut icons: Vec<page::Icon>, favicon: Option<Url>) -> Option<Vec<u8>> {
    icons.sort_by_key(page::Icon::rank);
    let mut tried: Vec<Url> = Vec::new();
    for icon in icons {
        if tried.len() < MOST_ICONS && !tried.contains(&icon.at) {
            tried.push(icon.at);
        }
    }
    tried.extend(favicon.filter(|favicon| !tried.contains(favicon)));
    tried
        .iter()
        .find_map(|at| icon::from_site(&whole(reader, at, "image/png,image/x-icon", ICON_BYTES)?))
}

const SIGN_IN: &[&str] = &["accounts", "auth", "login", "signin", "sso"];

fn is_its_own(asked: &Url, at: &Url) -> bool {
    let (Some(one), Some(other)) = (asked.host_str(), at.host_str()) else {
        return false;
    };
    let is_part_of = |one: &str, other: &str| one.strip_suffix(other).is_some_and(|before| before.ends_with('.'));
    let is_sign_in = other.split('.').next().is_some_and(|label| SIGN_IN.contains(&label));
    let are_named = asked.domain().is_some() && at.domain().is_some();
    let is_one_site = is_part_of(one, other) || is_part_of(other, one);
    one == other || (are_named && is_one_site && !is_sign_in)
}

const UNDER_A_COUNTRY: &[&str] = &[
    "ac", "co", "com", "edu", "go", "gob", "gov", "gv", "ltd", "mil", "ne", "net", "nhs", "or", "org", "plc", "sch",
];

fn owner(host: &str) -> &str {
    let host = host.trim_end_matches('.');
    let labels: Vec<&str> = host.split('.').collect();
    let kept = match labels[..] {
        [.., third, second, last] if last.len() == 2 && UNDER_A_COUNTRY.contains(&second) && third != "www" => 3,
        _ => 2,
    };
    let cut: usize = labels.iter().rev().take(kept).map(|label| label.len() + 1).sum();
    &host[host.len().saturating_sub(cut.saturating_sub(1))..]
}

fn usable_name(name: &str) -> Option<String> {
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    let is_shown_whole = !name.contains(char::REPLACEMENT_CHARACTER) && check_app_name(&name).is_ok();
    is_shown_whole.then_some(name)
}

pub(crate) fn name_from(address: &str) -> String {
    Url::parse(address).map_or_else(|_| address.to_string(), |asked| name_of_host(&asked))
}

fn name_of_host(asked: &Url) -> String {
    let host = asked.host_str().unwrap_or_default();
    let is_plain = matches!(asked.host(), Some(Host::Domain(_))) && !host.contains("xn--");
    let words = if is_plain {
        let owner = owner(host);
        let (site, _) = owner.split_once('.').unwrap_or((owner, ""));
        let before = host.trim_end_matches('.').strip_suffix(owner).unwrap_or_default();
        let part = before
            .split('.')
            .find(|label| !matches!(*label, "" | "www" | "app" | "web" | "m"));
        format!("{site} {}", part.unwrap_or_default().replace(['-', '_'], " "))
            .split_whitespace()
            .collect::<Vec<_>>()
            .join("-")
    } else {
        String::new()
    };
    usable_name(&App::named_for(&words).name).unwrap_or_else(|| end_of_host(host, 40))
}
