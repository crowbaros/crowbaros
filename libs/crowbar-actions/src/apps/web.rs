// SPDX-License-Identifier: MIT

use url::Url;

/// The icon a web app's launcher entry names when it has none of its own.
/// CrowbarOS ships no picture of that name: whoever draws the entry draws its
/// own symbol for a website.
pub const WEBSITE_ICON: &str = "applications-internet";

const MAX_ADDRESS_BYTES: usize = 1024;
const NEVER_IN_AN_ADDRESS: &[u8] = b"\"`$\\<>|^{}";

/// Checks the `https` address of a page before it is given to a browser or
/// written to a file: ASCII with nothing that needs escaping, whole percent
/// codes, a host with no account before it, and all of it written as a browser
/// writes it, so that what is read here is what is opened.
pub fn check_address(address: &str) -> Result<(), String> {
    let refused = |why: &str| Err(format!("{address:?} is not a page's address: {why}"));
    if address.len() > MAX_ADDRESS_BYTES {
        return Err(format!("an address is at most {MAX_ADDRESS_BYTES} bytes"));
    }
    if !address
        .bytes()
        .all(|b| b.is_ascii_graphic() && !NEVER_IN_AN_ADDRESS.contains(&b))
    {
        return refused("it holds a space or a character that has to be percent-encoded");
    }
    if !address.starts_with("https://") {
        return refused("it must start with `https://`");
    }
    let page = match Url::parse(address) {
        Ok(page) => page,
        Err(why) => return refused(&format!("{why}")),
    };
    if !page.username().is_empty() || page.password().is_some() {
        return refused("it names an account before its host");
    }
    let host = page.host_str().unwrap_or_default();
    if !host.bytes().any(|b| b.is_ascii_alphanumeric()) {
        return refused("it names no host");
    }
    if address.split('%').skip(1).any(|code| {
        !code
            .as_bytes()
            .get(..2)
            .is_some_and(|hex| hex.iter().all(u8::is_ascii_hexdigit))
    }) {
        return refused("a `%` in it does not begin a percent code");
    }
    if page.as_str() != address {
        return refused(&format!("a browser writes it {page}"));
    }
    Ok(())
}

/// What a Chromium browser's app ID says of a web app's address: its host, two
/// underscores and its path, as in `discord.com__app`. The port, the query and
/// the fragment are not in it, so two addresses that differ in those alone have
/// windows that cannot be told apart.
pub fn site(address: &str) -> String {
    let rest = address.strip_prefix("https://").unwrap_or(address);
    let page = rest.split(['?', '#']).next().unwrap_or_default();
    let (authority, path) = page.split_once('/').unwrap_or((page, ""));
    let host = match authority.rsplit_once(':') {
        Some((host, port)) if port.bytes().all(|b| b.is_ascii_digit()) => host,
        _ => authority,
    };
    format!("{host}__{}", path.replace(['/', ':', '*'], "_"))
}

/// The last `most` characters of a host, after an ellipsis where it has more:
/// its end says whose it is.
pub fn end_of_host(host: &str, most: usize) -> String {
    let before = host.chars().count().saturating_sub(most);
    if before == 0 {
        return host.to_string();
    }
    std::iter::once('…').chain(host.chars().skip(before + 1)).collect()
}

/// The app ID that Chromium's first profile gives the windows of the web app
/// at `address`, for its launcher entry's `StartupWMClass`. Another browser or
/// profile gives another, which [`matches_app_id`](super::matches_app_id)
/// matches all the same.
pub fn web_app_id(address: &str) -> String {
    format!("chrome-{}-Default", site(address))
}

fn window_site(app_id: &str) -> Option<&str> {
    let (browser, rest) = app_id.split_once('-')?;
    let (site, profile) = rest.rsplit_once('-')?;
    let (host, _) = site.split_once("__")?;
    let is_web_app = !browser.is_empty()
        && browser.bytes().all(|b| b.is_ascii_alphabetic())
        && !profile.is_empty()
        && host.contains('.');
    is_web_app.then_some(site)
}

/// The host of the site a web app's window shows, from its app ID, whichever
/// browser it opened in. None for any other window's.
pub fn web_app_host(app_id: &str) -> Option<&str> {
    window_site(app_id)?.split_once("__").map(|(host, _)| host)
}

pub(super) fn is_same_web_app(one: &str, other: &str) -> bool {
    window_site(one)
        .zip(window_site(other))
        .is_some_and(|(one, other)| one.eq_ignore_ascii_case(other))
}

#[cfg(test)]
mod tests {
    use super::super::matches_app_id;
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn an_address_that_is_not_a_plain_https_page_is_refused_with_the_reason() {
        for (address, why) in [
            ("http://example.org", "`https://`"),
            ("example.org", "`https://`"),
            ("https://", "empty host"),
            ("https://:443/", "empty host"),
            ("https:///path", "a browser writes it https://path/"),
            ("https://[::]/", "no host"),
            ("https://-/", "no host"),
            ("https://[foo]/", "invalid IPv6 address"),
            ("https://example.org:x/", "invalid port"),
            ("https://1.2.3/", "a browser writes it https://1.2.0.3/"),
            ("https://example.org", "a browser writes it https://example.org/"),
            ("https://@example.org/", "a browser writes it https://example.org/"),
            ("https://example.org:443/", "a browser writes it https://example.org/"),
            ("https://someone@example.org/", "an account"),
            ("https://example.org/a b", "percent-encoded"),
            ("https://exämple.org/", "percent-encoded"),
            ("https://example.org/$(true)", "percent-encoded"),
            ("https://example.org/100%", "percent code"),
            ("https://example.org/%2", "percent code"),
            (
                "https://example.org/a/../b",
                "a browser writes it https://example.org/b",
            ),
            ("https://example.org/%2e/b", "a browser writes it https://example.org/b"),
        ] {
            let error = check_address(address).unwrap_err();
            assert!(error.contains(why), "{address}: {error}");
        }
        assert!(check_address(&format!("https://example.org/{}", "a".repeat(1024))).is_err());
        for address in [
            "https://example.org/",
            "https://[2001:db8::1]/",
            "https://192.0.2.1:8443/",
            "https://example.org:8443/a/b..c/?next=../x#./y",
            "https://en.example.org/wiki/Special:Search?q=%20a&b=@c",
        ] {
            check_address(address).unwrap();
        }
    }

    proptest! {
        #[test]
        fn an_address_taken_holds_nothing_a_desktop_entry_or_a_shell_in_double_quotes_reads(
            rest in "[ -~]{0,40}",
        ) {
            let address = format!("https://example.org/{rest}");
            if check_address(&address).is_ok() {
                prop_assert!(!address.contains(['"', '`', '$', '\\', ' ']));
            }
        }

        #[test]
        fn a_web_app_s_window_matches_its_entry_in_any_browser_and_profile_and_no_other_site_s(
            address in "https://[a-z]{1,8}(\\.[a-z]{2,5}){1,2}(:[0-9]{1,5})?(/[-a-zA-Z0-9_.:*~@%]{0,8}){0,3}([?#][-a-z/=]{0,8})?",
            other in "https://[a-z]{1,3}\\.org(/[-a-z:]{0,3}){0,2}",
            browser in "chrome|brave|msedge|vivaldi",
            profile in "Default|Profile_[0-9]{1,2}|Guest_Profile",
        ) {
            let entry = web_app_id(&address);
            let its_site = site(&address);
            let window = format!("{browser}-{its_site}-{profile}");
            prop_assert_eq!(window_site(&window), Some(its_site.as_str()));
            prop_assert!(matches_app_id("notes.desktop", &entry, &window));
            let window = format!("{browser}-{}-{profile}", site(&other));
            prop_assert_eq!(matches_app_id("notes.desktop", &entry, &window), its_site == site(&other));
        }
    }

    #[test]
    fn a_site_is_what_real_browsers_put_in_the_app_id_of_its_window() {
        for (address, app_id) in [
            ("https://discord.com/app", "chrome-discord.com__app-Default"),
            ("https://discord.com/app", "brave-discord.com__app-Default"),
            ("https://discord.com/app", "msedge-discord.com__app-Default"),
            ("https://discord.com/app", "vivaldi-discord.com__app-Default"),
            (
                "https://app.zoom.us/wc/home?x=1",
                "chrome-app.zoom.us__wc_home-Profile_1",
            ),
            ("https://linear.app", "chrome-linear.app__-Default"),
            (
                "https://example.org:8443/a-b/c.d/?x#y",
                "chrome-example.org__a-b_c.d_-Default",
            ),
            (
                "https://example.org/A%20B/@me/~z",
                "chrome-example.org__A%20B_@me_~z-Default",
            ),
            ("https://web.whatsapp.com/", "chrome-web.whatsapp.com__-Default"),
            (
                "https://en.wikipedia.org/wiki/Special:Search",
                "chrome-en.wikipedia.org__wiki_Special_Search-Default",
            ),
        ] {
            assert_eq!(window_site(app_id), Some(site(address).as_str()), "{address}");
            assert_eq!(web_app_host(app_id), site(address).split("__").next(), "{address}");
        }
        for app_id in [
            "google-chrome",
            "google-chrome-agent",
            "chromium",
            "com.crowbaros.Files",
            "org.kde.kdenlive",
            "code-url-handler",
            "chrome-abcdefghijklmnopabcdefghijklmnop-Default",
            "signal",
            "t3code-foo__bar-x",
            "",
        ] {
            assert_eq!(web_app_host(app_id), None, "{app_id}");
        }
        let nearby = web_app_id("https://nas/files");
        assert!(matches_app_id("nas.desktop", &nearby, "chrome-nas__files-Default"));
        assert!(!matches_app_id("nas.desktop", &nearby, "brave-nas__files-Default"));
    }
}
