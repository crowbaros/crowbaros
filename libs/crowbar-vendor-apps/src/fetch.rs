//! Downloads. Only `https`, at every step of a redirect, except a stand-in
//! on this machine's loopback address, which is how the tests serve one.

use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;
use std::time::Duration;

use sha2::{Digest, Sha256, Sha512};

use super::digest::Hashes;

/// The most a release's description or a file of checksums may take.
const SMALL_LIMIT: u64 = 16 * 1024 * 1024;
/// The most a download may take: far more than any app's release.
pub(crate) const DOWNLOAD_LIMIT: u64 = 2 << 30;

/// Whether the command may fetch from this URL.
pub(crate) fn check_url(url: &str) -> Result<(), String> {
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

/// The most redirects followed for a single request.
const MAX_REDIRECTS: usize = 10;

fn agent(url: &str, max_redirects: u32) -> Result<ureq::Agent, String> {
    check_url(url)?;
    let loopback = is_loopback(url);
    Ok(ureq::Agent::config_builder()
        .https_only(!loopback)
        .max_redirects(max_redirects)
        .timeout_connect(Some(Duration::from_secs(30)))
        .timeout_recv_response(Some(Duration::from_secs(60)))
        .timeout_recv_body(Some(Duration::from_secs(60 * 30)))
        .user_agent(concat!("crowbar-install/", env!("CARGO_PKG_VERSION")))
        .build()
        .new_agent())
}

pub(crate) fn theme_archive(url: &str) -> Result<Box<dyn Read>, crowbar_actions::ActionError> {
    use crowbar_actions::{ActionError, appearance::install::MAX_ARCHIVE_BYTES};
    let unavailable = || {
        ActionError::unavailable(
            "Cannot download the pinned release. Check the public repository, commit and connection.",
        )
    };
    let response = agent(url, 0)
        .map_err(|_| unavailable())?
        .get(url)
        .config()
        .timeout_global(Some(Duration::from_secs(120)))
        .build()
        .header("Accept-Encoding", "identity")
        .call()
        .map_err(|_| unavailable())?;
    if response.status().as_u16() != 200
        || response
            .headers()
            .get_all("content-encoding")
            .iter()
            .any(|value| !value.as_bytes().eq_ignore_ascii_case(b"identity"))
    {
        return Err(unavailable());
    }
    if response.body().content_length().is_some_and(|n| n > MAX_ARCHIVE_BYTES) {
        return Err(ActionError::invalid_input("The theme archive exceeds 136 MiB."));
    }
    Ok(Box::new(response.into_body().into_reader()))
}

fn get(url: &str, accept: &str) -> Result<ureq::http::Response<ureq::Body>, String> {
    let redirects = if is_loopback(url) { 0 } else { MAX_REDIRECTS as u32 };
    agent(url, redirects)?
        .get(url)
        .header("Accept", accept)
        .call()
        .map_err(|e| match e {
            ureq::Error::StatusCode(code) => format!("{url} answered with HTTP status {code}"),
            other => format!("cannot fetch {url}: {other}"),
        })
}

/// A small text, such as a release's description or a file of checksums.
pub(crate) fn text(url: &str, accept: &str) -> Result<String, String> {
    get(url, accept)?
        .into_body()
        .with_config()
        .limit(SMALL_LIMIT)
        .read_to_string()
        .map_err(|e| format!("cannot read {url}: {e}"))
}

/// A small text fetched only from under `prefix`: redirects are followed
/// only when they stay on the same origin and beneath `prefix`'s path.
pub(crate) fn text_under(url: &str, accept: &str, prefix: &str) -> Result<String, String> {
    check_url(url)?;
    check_url(prefix)?;
    let prefix = prefix.trim_end_matches('/');
    if !is_under_prefix(url, prefix) {
        return Err(format!("{url} leaves the pinned origin {prefix}, so it is refused"));
    }
    let started_https = url.starts_with("https://");
    let client = ureq::Agent::config_builder()
        .https_only(started_https)
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(30)))
        .timeout_recv_response(Some(Duration::from_secs(60)))
        .timeout_recv_body(Some(Duration::from_secs(60 * 30)))
        .user_agent(concat!("crowbar-install/", env!("CARGO_PKG_VERSION")))
        .build()
        .new_agent();
    let mut current = url.to_string();
    for _ in 0..=MAX_REDIRECTS {
        let response = client
            .get(&current)
            .header("Accept", accept)
            .call()
            .map_err(|e| format!("cannot fetch {current}: {e}"))?;
        let code = response.status().as_u16();
        if matches!(code, 301 | 302 | 303 | 307 | 308) {
            let location = response
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| format!("{current} redirected with HTTP status {code} and no Location"))?;
            let next = resolve_redirect(&current, location)
                .ok_or_else(|| format!("{current} redirected to {location:?}, which is refused"))?;
            if started_https && !next.starts_with("https://") {
                return Err(format!(
                    "{current} redirected to {next}, which is not https, so it is refused"
                ));
            }
            check_url(&next)?;
            if !is_under_prefix(&next, prefix) {
                return Err(format!(
                    "{current} redirected to {next}, outside the pinned origin {prefix}, so it is refused"
                ));
            }
            current = next;
            continue;
        }
        if code >= 400 {
            return Err(format!("{current} answered with HTTP status {code}"));
        }
        if !(200..300).contains(&code) {
            return Err(format!("{current} answered with unexpected HTTP status {code}"));
        }
        return response
            .into_body()
            .with_config()
            .limit(SMALL_LIMIT)
            .read_to_string()
            .map_err(|e| format!("cannot read {current}: {e}"));
    }
    Err(format!("{url} redirected more than {MAX_REDIRECTS} times"))
}

/// Splits `url` into `(scheme://authority, raw_path)`.
fn split_origin_raw_path(url: &str) -> Option<(&str, &str)> {
    let scheme_end = url.find("://")?;
    let rest = &url[scheme_end + 3..];
    let path_start = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..path_start];
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    let origin = &url[..scheme_end + 3 + path_start];
    let after = &rest[path_start..];
    let raw_path = after.split(['?', '#']).next().unwrap_or("");
    Some((origin, raw_path))
}

fn has_scheme(s: &str) -> bool {
    let Some((scheme, _)) = s.split_once("://") else {
        return false;
    };
    let mut bytes = scheme.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    first.is_ascii_alphabetic() && bytes.all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b))
}

fn normalize_path(raw: &str, preserve_trailing_slash: bool) -> Option<String> {
    if raw.contains('\\') || raw.contains('%') {
        // Reject backslashes and percent-encoding (e.g. %2e%2e) during origin/prefix containment checks.
        return None;
    }
    let mut parts: Vec<&str> = Vec::new();
    for seg in raw.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            other => parts.push(other),
        }
    }
    let trailing = preserve_trailing_slash
        && !parts.is_empty()
        && (raw.ends_with('/') || raw == "." || raw == ".." || raw.ends_with("/.") || raw.ends_with("/.."));
    let mut out = format!("/{}", parts.join("/"));
    if trailing {
        out.push('/');
    }
    Some(out)
}

fn is_under_prefix(url: &str, prefix: &str) -> bool {
    let Some((url_origin, url_raw)) = split_origin_raw_path(url) else {
        return false;
    };
    let Some((prefix_origin, prefix_raw)) = split_origin_raw_path(prefix) else {
        return false;
    };
    let (Some(url_path), Some(prefix_path)) = (normalize_path(url_raw, false), normalize_path(prefix_raw, false))
    else {
        return false;
    };
    if !url_origin.eq_ignore_ascii_case(prefix_origin) {
        return false;
    }
    if prefix_path == "/" {
        return true;
    }
    url_path == prefix_path
        || url_path
            .strip_prefix(&prefix_path)
            .is_some_and(|rest| rest.starts_with('/'))
}

fn resolve_redirect(current: &str, location: &str) -> Option<String> {
    let location = location.trim();
    if location.is_empty() {
        return None;
    }
    if has_scheme(location) {
        return Some(location.to_string());
    }
    let (origin, current_raw_path) = split_origin_raw_path(current)?;
    if let Some(rest) = location.strip_prefix("//") {
        let scheme = current.split("://").next()?;
        return Some(format!("{scheme}://{rest}"));
    }
    if location.starts_with(['?', '#']) {
        let normalized = normalize_path(current_raw_path, true)?;
        return Some(format!("{origin}{normalized}{location}"));
    }
    let (loc_path, suffix) = match location.find(['?', '#']) {
        Some(i) => (&location[..i], &location[i..]),
        None => (location, ""),
    };
    let combined = if loc_path.starts_with('/') {
        loc_path.to_string()
    } else {
        let base = current_raw_path.rsplit_once('/').map_or("", |(dir, _)| dir);
        format!("{base}/{loc_path}")
    };
    let normalized = normalize_path(&combined, true)?;
    Some(format!("{origin}{normalized}{suffix}"))
}

/// Downloads `url` into a new file at `to`, and returns its SHA-256 and
/// its SHA-512.
pub(crate) fn download(url: &str, to: &Path) -> Result<Hashes, String> {
    download_at_most(url, to, DOWNLOAD_LIMIT)
}

/// As `download`, refusing a file larger than `limit`, of which nothing is
/// kept.
fn download_at_most(url: &str, to: &Path, limit: u64) -> Result<Hashes, String> {
    let too_large = || format!("{url} is larger than {limit} bytes, so it is refused");
    let response = get(url, "application/octet-stream")?;
    let said = response
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok());
    if said.is_some_and(|n| n > limit) {
        return Err(too_large());
    }
    let mut body = response.into_body().into_reader();
    let mut file = File::create_new(to).map_err(|e| format!("cannot make {}: {e}", to.display()))?;
    let result = read_into(url, &mut body, &mut file, to, limit, too_large);
    if result.is_err() {
        drop(file);
        let _ = std::fs::remove_file(to);
    }
    result
}

fn read_into(
    url: &str,
    body: &mut impl Read,
    file: &mut File,
    to: &Path,
    limit: u64,
    too_large: impl Fn() -> String,
) -> Result<Hashes, String> {
    let mut total: u64 = 0;
    let mut sha256 = Sha256::new();
    let mut sha512 = Sha512::new();
    let mut buffer = vec![0; 256 * 1024];
    loop {
        let n = body
            .read(&mut buffer)
            .map_err(|e| format!("the download of {url} broke off: {e}"))?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > limit {
            return Err(too_large());
        }
        sha256.update(&buffer[..n]);
        sha512.update(&buffer[..n]);
        file.write_all(&buffer[..n])
            .map_err(|e| format!("cannot write {}: {e}", to.display()))?;
    }
    file.sync_all()
        .map_err(|e| format!("cannot write {}: {e}", to.display()))?;
    Ok(Hashes {
        sha256: hex(&sha256.finalize()),
        sha512: hex(&sha512.finalize()),
    })
}

pub(crate) fn hex(bytes: &[u8]) -> String {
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

    /// Serves `body` once on 127.0.0.1, saying its length or not.
    fn serve_once(body: Vec<u8>, say_length: bool) -> String {
        use std::io::{BufRead, BufReader};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            while reader.read_line(&mut line).unwrap_or(0) > 0 && line != "\r\n" {
                line.clear();
            }
            let length = if say_length {
                format!("Content-Length: {}\r\n", body.len())
            } else {
                String::new()
            };
            let _ = write!(stream, "HTTP/1.1 200 OK\r\n{length}Connection: close\r\n\r\n");
            let _ = stream.write_all(&body);
        });
        format!("http://127.0.0.1:{port}/file")
    }

    fn theme_response(response: &'static str) -> Result<Box<dyn Read>, crowbar_actions::ActionError> {
        use std::io::{BufRead, BufReader};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let lines = BufReader::new(&stream)
                .lines()
                .map_while(Result::ok)
                .take_while(|s| !s.is_empty())
                .collect::<Vec<_>>();
            assert!(
                lines
                    .iter()
                    .any(|s| s.eq_ignore_ascii_case("Accept-Encoding: identity"))
            );
            let _ = write!(stream, "HTTP/1.1 {response}\r\nConnection: close\r\n\r\n");
        });
        let transfer = theme_archive(&format!("http://127.0.0.1:{port}/file"));
        server.join().unwrap();
        transfer
    }

    #[test]
    fn a_theme_transfer_reads_bytes_without_redirects_content_coding_or_partial_success() {
        for length in [true, false] {
            let mut received = Vec::new();
            theme_archive(&serve_once(b"archive".to_vec(), length))
                .unwrap()
                .read_to_end(&mut received)
                .unwrap();
            assert_eq!(received, b"archive");
        }
        let mut data = Vec::new();
        let mut short = theme_response("200 OK\r\nContent-Length: 100").unwrap();
        assert!(short.read_to_end(&mut data).is_err());
        for response in [
            "302 Found\r\nLocation: /another\r\nContent-Length: 0",
            "206 Partial Content\r\nContent-Length: 0",
            "200 OK\r\nContent-Encoding: gzip\r\nContent-Length: 0",
            "200 OK\r\nContent-Encoding: identity\r\nContent-Encoding: gzip\r\nContent-Length: 0",
            "200 OK\r\nContent-Encoding: identity, gzip\r\nContent-Length: 0",
            "200 OK\r\nContent-Length: 142606337",
        ] {
            assert!(theme_response(response).is_err(), "{response}");
        }
        let mut plain = theme_response("200 OK\r\nContent-Encoding: Identity\r\nContent-Length: 0").unwrap();
        assert_eq!(plain.read_to_end(&mut data).unwrap(), 0);
    }

    #[test]
    fn a_download_gives_both_its_sha256_and_its_sha512() {
        let dir = tempfile::TempDir::new().unwrap();
        let to = dir.path().join("download");
        let hashes = download_at_most(&serve_once(b"abc".to_vec(), true), &to, 1000).unwrap();
        // FIPS 180-4's own examples for "abc".
        assert_eq!(
            hashes.sha256,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            hashes.sha512,
            "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a\
             2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f"
        );
        assert_eq!(std::fs::read(&to).unwrap(), b"abc");
    }

    #[test]
    fn a_download_larger_than_the_limit_is_refused_and_nothing_kept() {
        let dir = tempfile::TempDir::new().unwrap();
        for say_length in [true, false] {
            let to = dir.path().join(format!("download-{say_length}"));
            let error = download_at_most(&serve_once(vec![7; 5000], say_length), &to, 1000).unwrap_err();
            assert!(error.contains("is larger than 1000 bytes"), "{error}");
            assert!(!to.exists());
        }
        let to = dir.path().join("small");
        download_at_most(&serve_once(vec![7; 500], true), &to, 1000).unwrap();
        assert_eq!(std::fs::read(&to).unwrap().len(), 500);
    }

    #[test]
    fn hex_is_lowercase_with_two_digits_a_byte() {
        assert_eq!(hex(&[0, 15, 255]), "000fff");
    }

    #[test]
    fn text_under_follows_same_repository_redirects_and_refuses_escapes() {
        use std::io::{BufRead, BufReader};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in listener.incoming().take(5) {
                let Ok(mut stream) = stream else { continue };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut first = String::new();
                if reader.read_line(&mut first).is_err() {
                    continue;
                }
                let mut line = String::new();
                while reader.read_line(&mut line).unwrap_or(0) > 0 && line != "\r\n" {
                    line.clear();
                }
                let path = first.split_whitespace().nth(1).unwrap_or("");
                let response = match path {
                    "/repo/dists/a" => {
                        "HTTP/1.1 302 Found\r\nLocation: /repo/dists/b\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    }
                    "/repo/dists/b" => "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                    "/repo/escape-host" => {
                        "HTTP/1.1 302 Found\r\nLocation: https://evil.example/Packages\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    }
                    "/repo/escape-path" => {
                        "HTTP/1.1 302 Found\r\nLocation: /other/Packages\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    }
                    "/repo/escape-dotdot" => {
                        "HTTP/1.1 302 Found\r\nLocation: ../other/Packages\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    }
                    _ => "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                };
                let _ = stream.write_all(response.as_bytes());
            }
        });
        let prefix = format!("http://127.0.0.1:{port}/repo");
        assert_eq!(
            text_under(&format!("{prefix}/dists/a"), "text/plain", &prefix).unwrap(),
            "ok"
        );
        for bad in ["escape-host", "escape-path", "escape-dotdot"] {
            let err = text_under(&format!("{prefix}/{bad}"), "text/plain", &prefix).unwrap_err();
            assert!(err.contains("outside the pinned origin"), "{bad}: {err}");
        }
    }

    #[test]
    fn resolve_redirect_preserves_query_only_trailing_slash_and_non_scheme_queries() {
        assert_eq!(
            resolve_redirect("https://dl.example/repo/dists/Packages", "?v=2").as_deref(),
            Some("https://dl.example/repo/dists/Packages?v=2")
        );
        assert_eq!(
            resolve_redirect("https://dl.example/repo/dists/", "Packages").as_deref(),
            Some("https://dl.example/repo/dists/Packages")
        );
        assert_eq!(
            resolve_redirect("https://dl.example/repo/dists/a", "b?from=https://other").as_deref(),
            Some("https://dl.example/repo/dists/b?from=https://other")
        );
        assert_eq!(
            resolve_redirect("https://dl.example/repo/dists/sub/a", "..").as_deref(),
            Some("https://dl.example/repo/dists/")
        );
    }
}
