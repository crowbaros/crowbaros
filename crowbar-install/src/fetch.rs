//! Downloads. Only `https`, at every step of a redirect, except a stand-in
//! on this machine's loopback address, which is how the tests serve one.

use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;
use std::time::Duration;

use sha2::{Digest, Sha256};

/// The most a release's description or a file of checksums may take.
const SMALL_LIMIT: u64 = 16 * 1024 * 1024;

/// Whether the command may fetch from this URL.
pub fn check_url(url: &str) -> Result<(), String> {
    if url.starts_with("https://") || is_loopback(url) {
        Ok(())
    } else {
        Err(format!("{url} is not an https address, so it is not fetched"))
    }
}

fn is_loopback(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("http://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.contains('@') {
        return false;
    }
    let host = match authority.strip_prefix("[::1]") {
        Some(port) => return port.is_empty() || port.starts_with(':'),
        None => authority.split(':').next().unwrap_or(""),
    };
    host == "127.0.0.1" || host == "localhost"
}

fn agent(url: &str) -> Result<ureq::Agent, String> {
    check_url(url)?;
    let loopback = is_loopback(url);
    Ok(ureq::Agent::config_builder()
        .https_only(!loopback)
        .max_redirects(if loopback { 0 } else { 10 })
        .timeout_connect(Some(Duration::from_secs(30)))
        .timeout_recv_response(Some(Duration::from_secs(60)))
        .timeout_recv_body(Some(Duration::from_secs(60 * 30)))
        .user_agent(concat!("crowbar-install/", env!("CARGO_PKG_VERSION")))
        .build()
        .new_agent())
}

fn get(url: &str, accept: &str) -> Result<ureq::http::Response<ureq::Body>, String> {
    agent(url)?
        .get(url)
        .header("Accept", accept)
        .call()
        .map_err(|e| match e {
            ureq::Error::StatusCode(code) => format!("{url} answered with HTTP status {code}"),
            other => format!("cannot fetch {url}: {other}"),
        })
}

/// A small text, such as a release's description or a file of checksums.
pub fn text(url: &str, accept: &str) -> Result<String, String> {
    get(url, accept)?
        .into_body()
        .with_config()
        .limit(SMALL_LIMIT)
        .read_to_string()
        .map_err(|e| format!("cannot read {url}: {e}"))
}

/// Downloads `url` into a new file at `to`, and returns its SHA-256 in hex.
pub fn download(url: &str, to: &Path) -> Result<String, String> {
    let response = get(url, "application/octet-stream")?;
    let mut body = response.into_body().into_reader();
    let mut file = File::create_new(to).map_err(|e| format!("cannot make {}: {e}", to.display()))?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0; 256 * 1024];
    loop {
        let n = body
            .read(&mut buffer)
            .map_err(|e| format!("the download of {url} broke off: {e}"))?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
        file.write_all(&buffer[..n])
            .map_err(|e| format!("cannot write {}: {e}", to.display()))?;
    }
    file.sync_all()
        .map_err(|e| format!("cannot write {}: {e}", to.display()))?;
    Ok(hex(&hash.finalize()))
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_https_or_this_machine_is_fetched() {
        for url in [
            "https://api.github.com/repos/openai/codex/releases/latest",
            "http://127.0.0.1:8080/x",
            "http://localhost/x",
            "http://[::1]:9/x",
        ] {
            check_url(url).unwrap();
        }
        for url in [
            "http://github.com/x",
            "http://127.0.0.1.example.org/x",
            "http://localhost:80@example.org/x",
            "http://127.0.0.1@example.org/",
            "http://[::1].example.org/",
            "ftp://127.0.0.1/x",
            "file:///etc/passwd",
        ] {
            assert!(check_url(url).is_err(), "{url}");
        }
    }

    #[test]
    fn hex_is_lowercase_with_two_digits_a_byte() {
        assert_eq!(hex(&[0, 15, 255]), "000fff");
    }
}
