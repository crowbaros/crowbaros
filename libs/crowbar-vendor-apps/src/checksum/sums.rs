//! A file of checksums in the release, as `sha256sum` writes one: a line
//! for each file, `<sha256>  <name>`, or `<sha256> *<name>`.

use crate::digest::{Expected, sha256_hex};
use crate::fetch;
use crate::origin::Release;

pub(crate) fn expected(release: &Release, sums: &str, file: &str) -> Result<Expected, String> {
    let asset = release.asset(sums)?;
    let text = fetch::text(&asset.url, "text/plain", &release.redirects)?;
    let sha256 = find(&text, file).map_err(|e| format!("{sums}: {e}"))?;
    Ok(Expected::sha256(
        sha256,
        format!("the release's file of checksums, {sums}"),
    ))
}

/// The SHA-256 the text gives `file`. Two lines that disagree are refused.
fn find(text: &str, file: &str) -> Result<String, String> {
    let mut found: Option<String> = None;
    for line in text.lines() {
        let Some((hash, name)) = line.trim_end().split_once(char::is_whitespace) else {
            continue;
        };
        let name = name.trim_start();
        let name = name.strip_prefix('*').unwrap_or(name);
        let name = name.strip_prefix("./").unwrap_or(name);
        if name != file {
            continue;
        }
        let hash = sha256_hex(hash).ok_or_else(|| format!("the line for {file} holds no SHA-256"))?;
        match &found {
            Some(other) if *other != hash => return Err(format!("two lines for {file} disagree")),
            _ => found = Some(hash),
        }
    }
    found.ok_or_else(|| format!("no line for {file}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_line_for_the_file_is_found() {
        let a = "a".repeat(64);
        let b = "B".repeat(64);
        let text = format!("{a}  other.tar.gz\n{b} *codex.tar.gz\n");
        assert_eq!(find(&text, "codex.tar.gz").unwrap(), "b".repeat(64));
        assert_eq!(find(&format!("{a}  ./codex.tar.gz\n"), "codex.tar.gz").unwrap(), a);
    }

    #[test]
    fn a_missing_bad_or_doubtful_line_is_refused() {
        let a = "a".repeat(64);
        assert!(find(&format!("{a}  other\n"), "codex").unwrap_err().contains("no line"));
        assert!(find("xyz  codex\n", "codex").unwrap_err().contains("no SHA-256"));
        let both = format!("{a}  codex\n{}  codex\n", "b".repeat(64));
        assert!(find(&both, "codex").unwrap_err().contains("disagree"));
        assert!(find(&format!("{a}  codex.tar.gz.sig\n"), "codex.tar.gz").is_err());
    }
}
