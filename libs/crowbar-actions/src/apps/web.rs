// SPDX-License-Identifier: MIT

const MAX_ADDRESS_BYTES: usize = 1024;
const NEVER_IN_AN_ADDRESS: &[u8] = b"\"`$\\<>|^{}";

/// Checks the `https` address of a page before it is given to a browser or
/// written to a file: ASCII with nothing that needs escaping, a host with no
/// account before it, whole percent codes, and no `.` or `..` in its path.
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
    let Some(rest) = address.strip_prefix("https://") else {
        return refused("it must start with `https://`");
    };
    let (authority, after) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
    if authority.contains('@') {
        return refused("it names an account before its host");
    }
    if authority.split(':').next().is_none_or(str::is_empty) {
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
    let path = after.split(['?', '#']).next().unwrap_or_default();
    if path.split('/').any(|part| part == "." || part == "..") {
        return refused("its path holds `.` or `..`");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn an_address_that_is_not_a_plain_https_page_is_refused_with_the_reason() {
        for (address, why) in [
            ("http://example.org", "`https://`"),
            ("example.org", "`https://`"),
            ("https://", "no host"),
            ("https://:443/", "no host"),
            ("https:///path", "no host"),
            ("https://someone@example.org/", "an account"),
            ("https://example.org/a b", "percent-encoded"),
            ("https://exämple.org/", "percent-encoded"),
            ("https://example.org/$(true)", "percent-encoded"),
            ("https://example.org/100%", "percent code"),
            ("https://example.org/%2", "percent code"),
            ("https://example.org/a/../b", "`..`"),
            ("https://example.org/./b", "`..`"),
        ] {
            let error = check_address(address).unwrap_err();
            assert!(error.contains(why), "{address}: {error}");
        }
        assert!(check_address(&format!("https://example.org/{}", "a".repeat(1024))).is_err());
        for address in [
            "https://example.org",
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
            let address = format!("https://example.org{rest}");
            if check_address(&address).is_ok() {
                prop_assert!(!address.contains(['"', '`', '$', '\\', ' ']));
            }
        }
    }
}
