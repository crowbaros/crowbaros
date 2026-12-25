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

struct Patience {
    stalled: Duration,
    whole: Duration,
}

const FOR_TEXT: Patience = Patience {
    stalled: Duration::from_secs(60),
    whole: Duration::from_secs(60 * 30),
};
const FOR_DOWNLOAD: Patience = Patience {
    stalled: Duration::from_secs(60),
    whole: Duration::from_secs(60 * 60 * 24),
};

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

fn agent(url: &str) -> Result<ureq::Agent, String> {
    check_url(url)?;
    let loopback = is_loopback(url);
    Ok(ureq::Agent::config_builder()
        .https_only(!loopback)
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(30)))
        .timeout_recv_response(Some(Duration::from_secs(60)))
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
    let response = agent(url)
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

fn follow(
    url: &str,
    accept: &str,
    home: &str,
    hosts: &[String],
    patience: &Patience,
) -> Result<ureq::http::Response<ureq::Body>, String> {
    let client = agent(url)?;
    let mut current = url.to_string();
    for _ in 0..=MAX_REDIRECTS {
        let response = client
            .get(&current)
            .config()
            .timeout_per_read(Some(patience.stalled))
            .timeout_recv_body(Some(patience.whole))
            .build()
            .header("Accept", accept)
            .call()
            .map_err(|e| format!("cannot fetch {}: {e}", without_query(&current)))?;
        let code = response.status().as_u16();
        if matches!(code, 301 | 302 | 303 | 307 | 308) {
            let location = response
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| {
                    format!(
                        "{} redirected with HTTP status {code} and no Location",
                        without_query(&current)
                    )
                })?;
            current = redirected(&current, location, home, hosts)?;
            continue;
        }
        if code >= 400 {
            return Err(format!("{} answered with HTTP status {code}", without_query(&current)));
        }
        if !(200..300).contains(&code) {
            return Err(format!(
                "{} answered with unexpected HTTP status {code}",
                without_query(&current)
            ));
        }
        return Ok(response);
    }
    Err(format!("{url} redirected more than {MAX_REDIRECTS} times"))
}

fn redirected(current: &str, location: &str, home: &str, hosts: &[String]) -> Result<String, String> {
    let from = without_query(current);
    let next = resolve_redirect(current, location)
        .ok_or_else(|| format!("{from} redirected to {:?}, which is refused", without_query(location)))?;
    let to = without_query(&next);
    if current.starts_with("https://") && !next.starts_with("https://") {
        return Err(format!(
            "{from} redirected to {to}, which is not https, so it is refused"
        ));
    }
    check_url(to)?;
    check_destination(&next, home, hosts).map_err(|e| format!("{from} redirected to {to}, {e}, so it is refused"))?;
    Ok(next)
}

fn without_query(url: &str) -> &str {
    url.split(['?', '#']).next().unwrap_or(url)
}

fn check_destination(url: &str, home: &str, hosts: &[String]) -> Result<(), String> {
    let origin = |url| split_origin_raw_path(url).map(|(origin, _)| origin);
    let there = origin(url).ok_or("whose host cannot be told")?;
    let (_, host) = there.split_once("://").ok_or("whose host cannot be told")?;
    if is_under_prefix(url, home) || hosts.iter().any(|named| named.eq_ignore_ascii_case(host)) {
        Ok(())
    } else if origin(home).is_some_and(|own| own.eq_ignore_ascii_case(there)) {
        Err(format!("outside the pinned origin {home}"))
    } else {
        Err(format!(
            "on a host the recipe does not name in `origin.redirects`, {host}"
        ))
    }
}

/// A small text, such as a release's description or a file of checksums.
/// Redirects are followed on its own host and to `hosts`.
pub(crate) fn text(url: &str, accept: &str, hosts: &[String]) -> Result<String, String> {
    small_text(url, follow(url, accept, own_host(url)?, hosts, &FOR_TEXT)?)
}

/// A small text fetched only from under `prefix`: redirects are followed
/// only when they stay on the same origin and beneath `prefix`'s path, or
/// lead to `hosts`.
pub(crate) fn text_under(url: &str, accept: &str, prefix: &str, hosts: &[String]) -> Result<String, String> {
    check_url(prefix)?;
    let prefix = prefix.trim_end_matches('/');
    if !is_under_prefix(url, prefix) {
        return Err(format!("{url} leaves the pinned origin {prefix}, so it is refused"));
    }
    small_text(url, follow(url, accept, prefix, hosts, &FOR_TEXT)?)
}

fn small_text(url: &str, response: ureq::http::Response<ureq::Body>) -> Result<String, String> {
    response
        .into_body()
        .with_config()
        .limit(SMALL_LIMIT)
        .read_to_string()
        .map_err(|e| format!("cannot read {url}: {e}"))
}

fn own_host(url: &str) -> Result<&str, String> {
    split_origin_raw_path(url)
        .map(|(origin, _)| origin)
        .ok_or_else(|| format!("{url} names no host to fetch from"))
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
    if raw.contains('\\') {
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
    if !url_origin.eq_ignore_ascii_case(prefix_origin) {
        return false;
    }
    if prefix_raw.trim_matches('/').is_empty() {
        return true;
    }
    if url_raw.contains('%') {
        return false;
    }
    let (Some(url_path), Some(prefix_path)) = (normalize_path(url_raw, false), normalize_path(prefix_raw, false))
    else {
        return false;
    };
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
/// its SHA-512. Redirects are followed on its own host and to `hosts`.
pub(crate) fn download(url: &str, to: &Path, hosts: &[String]) -> Result<Hashes, String> {
    download_at_most(url, to, hosts, DOWNLOAD_LIMIT, &FOR_DOWNLOAD)
}

/// As `download`, refusing a file larger than `limit`, of which nothing is
/// kept.
fn download_at_most(url: &str, to: &Path, hosts: &[String], limit: u64, patience: &Patience) -> Result<Hashes, String> {
    let too_large = || format!("{url} is larger than {limit} bytes, so it is refused");
    let response = follow(url, "application/octet-stream", own_host(url)?, hosts, patience)?;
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
    use proptest::prelude::*;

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
        let hashes = download_at_most(&serve_once(b"abc".to_vec(), true), &to, &[], 1000, &FOR_DOWNLOAD).unwrap();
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
            let error =
                download_at_most(&serve_once(vec![7; 5000], say_length), &to, &[], 1000, &FOR_DOWNLOAD).unwrap_err();
            assert!(error.contains("is larger than 1000 bytes"), "{error}");
            assert!(!to.exists());
        }
        let to = dir.path().join("small");
        download_at_most(&serve_once(vec![7; 500], true), &to, &[], 1000, &FOR_DOWNLOAD).unwrap();
        assert_eq!(std::fs::read(&to).unwrap().len(), 500);
    }

    fn serve_slowly(parts: usize, apart: Duration, then_hold: bool) -> String {
        use std::io::{BufRead, BufReader};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let lines = BufReader::new(stream.try_clone().unwrap()).lines();
            for _ in lines.map_while(Result::ok).take_while(|line| !line.is_empty()) {}
            let length = parts + usize::from(then_hold);
            let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {length}\r\n\r\n");
            for _ in 0..parts {
                std::thread::sleep(apart);
                let _ = stream.write_all(b"x");
            }
            if then_hold {
                let _ = stream.read(&mut [0]);
            }
        });
        format!("http://127.0.0.1:{port}/file")
    }

    #[test]
    fn a_slow_download_goes_on_while_data_comes_and_one_that_stops_is_given_up() {
        let dir = tempfile::TempDir::new().unwrap();
        let patience = Patience {
            stalled: Duration::from_secs(2),
            whole: FOR_DOWNLOAD.whole,
        };
        let get = |url: &str, name: &str| download_at_most(url, &dir.path().join(name), &[], 1000, &patience);
        let start = std::time::Instant::now();
        get(&serve_slowly(12, Duration::from_millis(250), false), "slow").unwrap();
        assert!(start.elapsed() > patience.stalled, "{:?}", start.elapsed());
        assert_eq!(std::fs::read(dir.path().join("slow")).unwrap(), [b'x'; 12]);
        let error = get(&serve_slowly(1, Duration::ZERO, true), "stopped").unwrap_err();
        assert!(error.contains("broke off"), "{error}");
        assert!(!dir.path().join("stopped").exists());
        let slowest = DOWNLOAD_LIMIT / FOR_DOWNLOAD.whole.as_secs();
        assert!(
            slowest < 32 * 1024,
            "the largest download needs {slowest} bytes a second"
        );
    }

    #[test]
    fn hex_is_lowercase_with_two_digits_a_byte() {
        assert_eq!(hex(&[0, 15, 255]), "000fff");
    }

    fn serve(routes: &[(&str, &str)]) -> (u16, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        use std::io::{BufRead, BufReader};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let routes: std::collections::HashMap<String, String> = routes
            .iter()
            .map(|(path, answer)| (path.to_string(), answer.replace("{port}", &port.to_string())))
            .collect();
        let asked: std::sync::Arc<std::sync::Mutex<Vec<String>>> = std::sync::Arc::default();
        let seen = asked.clone();
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let mut lines = BufReader::new(stream.try_clone().unwrap())
                    .lines()
                    .map_while(Result::ok);
                let first = lines.next().unwrap_or_default();
                while lines.next().is_some_and(|line| !line.is_empty()) {}
                let path = first.split_whitespace().nth(1).unwrap_or("").to_string();
                let (head, body) = match routes.get(&path).map(|answer| (answer, answer.strip_prefix('>'))) {
                    Some((_, Some(to))) => (format!("302 Found\r\nLocation: {to}"), ""),
                    Some((body, None)) => ("200 OK".to_string(), body.as_str()),
                    None => ("404 Not Found".to_string(), ""),
                };
                seen.lock().unwrap().push(path);
                let length = body.len();
                let _ = write!(
                    stream,
                    "HTTP/1.1 {head}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}"
                );
            }
        });
        (port, asked)
    }

    #[test]
    fn text_under_follows_same_repository_redirects_and_refuses_escapes() {
        let (port, _) = serve(&[
            ("/repo/dists/a", ">/repo/dists/b"),
            ("/repo/dists/b", "ok"),
            ("/repo/escape-host", ">https://evil.example/Packages"),
            ("/repo/escape-path", ">/other/Packages"),
            ("/repo/escape-dotdot", ">../other/Packages"),
            ("/repo/escape-encoded", ">/repo/%2e%2e/other/Packages"),
        ]);
        let prefix = format!("http://127.0.0.1:{port}/repo");
        let get = |path: &str| text_under(&format!("{prefix}/{path}"), "text/plain", &prefix, &[]);
        assert_eq!(get("dists/a").unwrap(), "ok");
        for bad in ["escape-path", "escape-dotdot", "escape-encoded"] {
            let err = get(bad).unwrap_err();
            assert!(err.contains("outside the pinned origin"), "{bad}: {err}");
        }
        let err = get("escape-host").unwrap_err();
        assert!(
            err.contains("does not name in `origin.redirects`, evil.example, so it is refused"),
            "{err}"
        );
    }

    #[test]
    fn a_redirect_to_another_host_is_followed_only_to_one_named_and_each_step_is_held_to_that() {
        let (port, asked) = serve(&[
            ("/repo/index", ">http://localhost:{port}/cdn/index?key=a~b"),
            ("/cdn/index?key=a~b", "the index"),
            ("/repo/back", ">http://localhost:{port}/cdn/back"),
            ("/cdn/back", ">http://127.0.0.1:{port}/elsewhere"),
            ("/repo/on", ">http://localhost:{port}/cdn/on"),
            ("/cdn/on", ">http://[::1]:{port}/unnamed"),
            ("/elsewhere", "not for the index"),
            ("/unnamed", "not named"),
            ("/repo/round", ">/repo/round"),
        ]);
        let prefix = format!("http://127.0.0.1:{port}/repo");
        let named = [format!("LocalHost:{port}")];
        let index = format!("{prefix}/index");
        assert_eq!(text_under(&index, "text/plain", &prefix, &named).unwrap(), "the index");
        assert_eq!(text(&index, "text/plain", &named).unwrap(), "the index");
        let dir = tempfile::TempDir::new().unwrap();
        download(&index, &dir.path().join("named"), &named).unwrap();
        assert_eq!(std::fs::read(dir.path().join("named")).unwrap(), b"the index");

        let refused = "does not name in `origin.redirects`";
        for hosts in [&[][..], &["localhost".to_string()], &["127.0.0.1".to_string()]] {
            asked.lock().unwrap().clear();
            let to = dir.path().join("unnamed");
            for error in [
                text_under(&index, "text/plain", &prefix, hosts).unwrap_err(),
                text(&index, "text/plain", hosts).unwrap_err(),
                download(&index, &to, hosts).unwrap_err(),
            ] {
                assert!(error.contains(refused), "{hosts:?}: {error}");
            }
            assert!(!to.exists());
            assert_eq!(
                *asked.lock().unwrap(),
                ["/repo/index"; 3],
                "the other host is never asked"
            );
        }

        let error = text_under(&format!("{prefix}/on"), "text/plain", &prefix, &named).unwrap_err();
        assert!(error.contains(refused) && error.contains("[::1]"), "{error}");
        let error = text_under(&format!("{prefix}/back"), "text/plain", &prefix, &named).unwrap_err();
        assert!(error.contains("outside the pinned origin"), "{error}");
        assert_eq!(
            text(&format!("{prefix}/back"), "text/plain", &named).unwrap(),
            "not for the index"
        );
        let error = text(&format!("{prefix}/round"), "text/plain", &named).unwrap_err();
        assert!(error.contains("redirected more than 10 times"), "{error}");
    }

    proptest! {
        #[test]
        fn a_redirect_leads_only_over_https_to_its_own_host_or_one_named(
            named in prop::collection::vec("[a-c]{1,2}\\.example(:8443)?", 0..3),
            scheme in prop_oneof![
                4 => Just("https://"), 1 => Just("http://"), 1 => Just("//"), 1 => Just("HTTPS://"), 1 => Just("")
            ],
            before in prop_oneof![4 => Just(""), 1 => Just("a.example@"), 1 => Just("a.example\\@"), 1 => Just("x.")],
            host in "[a-c]{1,2}\\.example(:8443)?",
            after in prop_oneof![4 => Just(""), 1 => Just("."), 1 => Just(".evil"), 1 => Just("\\"), 1 => Just("@evil")],
            path in "(/[a-z.%2]{0,5}){0,3}(\\?[a-z/:.]{0,9})?",
        ) {
            let home = "https://a.example";
            let location = format!("{scheme}{before}{host}{after}{path}");
            if let Ok(next) = redirected("https://a.example/repo/index", &location, home, &named) {
                let uri: ureq::http::Uri = next.parse().unwrap();
                let reached = uri.authority().unwrap().as_str();
                prop_assert_eq!(uri.scheme_str(), Some("https"));
                prop_assert!(
                    reached == "a.example" || named.iter().any(|n| n == reached),
                    "{} from {} with {:?}", reached, location, named
                );
            } else {
                let plain = matches!(scheme, "https://" | "//") && before.is_empty() && after.is_empty();
                prop_assert!(!plain || (host != "a.example" && !named.contains(&host)), "{}", location);
            }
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
