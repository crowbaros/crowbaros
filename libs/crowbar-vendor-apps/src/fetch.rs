//! Downloads. Only `https`, at every step of a redirect, except a stand-in
//! on this machine's loopback address, which is how the tests serve one.

use std::fs::File;
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::mpsc::{Receiver, RecvTimeoutError, sync_channel};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256, Sha512};

use super::digest::Hashes;

/// The most a release's description or a file of checksums may take.
const SMALL_LIMIT: u64 = 16 * 1024 * 1024;
/// The most a download may take: far more than any app's release.
pub(crate) const DOWNLOAD_LIMIT: u64 = 8 << 30;

#[derive(Clone, Copy)]
struct Patience {
    stalled: Duration,
    least: u64,
    whole: Duration,
}

const FOR_TEXT: Patience = Patience {
    stalled: Duration::from_secs(60),
    least: 64 * 1024,
    whole: Duration::from_secs(60 * 30),
};
const FOR_DOWNLOAD: Patience = Patience {
    stalled: Duration::from_secs(60),
    least: 64 * 1024,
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Place {
    under: String,
    hosts: Vec<String>,
}

impl Place {
    pub(crate) fn new(under: &str, hosts: &[String]) -> Self {
        Self {
            under: under.trim_end_matches('/').to_owned(),
            hosts: hosts.to_vec(),
        }
    }

    pub(crate) fn host_of(url: &str, hosts: &[String]) -> Result<Self, String> {
        own_host(url).map(|host| Self::new(host, hosts))
    }

    fn check(&self, url: &str) -> Result<(), String> {
        let host_of = |url| split_origin_raw_path(url).map(|(host, _)| host);
        let there = host_of(url).ok_or("whose host cannot be told")?;
        let (scheme, host) = there.split_once("://").ok_or("whose host cannot be told")?;
        let is_there = |named: &String| {
            own_host(&format!("{scheme}://{named}")).is_ok_and(|named| named.eq_ignore_ascii_case(there))
        };
        if is_under_prefix(url, &self.under) || self.hosts.iter().any(is_there) {
            Ok(())
        } else if host_of(&self.under).is_some_and(|own| own.eq_ignore_ascii_case(there)) {
            Err(format!("outside the pinned origin {}", self.under))
        } else {
            Err(format!(
                "on a host the recipe does not name in `origin.redirects`, {host}"
            ))
        }
    }

    pub(crate) fn text(&self, url: &str, accept: &'static str) -> Result<String, String> {
        self.text_with(url, accept, FOR_TEXT)
    }

    fn text_with(&self, url: &str, accept: &'static str, patience: Patience) -> Result<String, String> {
        let mut text = String::new();
        arriving(url, accept, self, SMALL_LIMIT, patience, &|| false)?
            .read_to_string(&mut text)
            .map_err(|e| format!("cannot read {url}: {e}"))?;
        Ok(text)
    }

    /// Downloads `url` into a new file at `to`, and returns its SHA-256 and
    /// its SHA-512.
    pub(crate) fn download(
        &self,
        url: &str,
        to: &Path,
        on_bytes: OnBytes<'_>,
        given_up: GivenUp<'_>,
    ) -> Result<Hashes, String> {
        self.download_at_most(url, to, DOWNLOAD_LIMIT, FOR_DOWNLOAD, on_bytes, given_up)
    }

    /// As `download`, refusing a file larger than `limit`, of which nothing is
    /// kept.
    fn download_at_most(
        &self,
        url: &str,
        to: &Path,
        limit: u64,
        patience: Patience,
        on_bytes: OnBytes<'_>,
        given_up: GivenUp<'_>,
    ) -> Result<Hashes, String> {
        let too_large = || format!("{url} is larger than {limit} bytes, so it is refused");
        let mut body = arriving(url, FILE, self, u64::MAX, patience, given_up)?;
        let said = body.length;
        if said.is_some_and(|n| n > limit) {
            return Err(too_large());
        }
        let mut file = File::create_new(to).map_err(|e| format!("cannot make {}: {e}", to.display()))?;
        let mut told = Instant::now();
        let result = read_into(url, &mut body, &mut file, to, limit, too_large, &mut |total| {
            if told.elapsed() >= BETWEEN_LOOKS {
                told = Instant::now();
                on_bytes(total, said);
            }
        });
        if result.is_err() {
            drop(file);
            let _ = std::fs::remove_file(to);
        }
        result
    }

    pub(crate) fn length(&self, url: &str) -> Option<u64> {
        let (_, response) = follow(Wanted::HeadersAlone, url, FILE, self, FOR_TEXT).ok()?;
        length_of(&response)
    }
}

const FILE: &str = "application/octet-stream";

#[derive(Clone, Copy)]
enum Wanted {
    File,
    HeadersAlone,
}

fn follow(
    wanted: Wanted,
    url: &str,
    accept: &str,
    place: &Place,
    patience: Patience,
) -> Result<(ureq::Agent, ureq::http::Response<ureq::Body>), String> {
    let client = agent(url)?;
    let (mut current, mut led_by) = (url.to_string(), String::new());
    for _ in 0..=MAX_REDIRECTS {
        place
            .check(&current)
            .map_err(|e| format!("{led_by}{}, {e}, so it is refused", without_query(&current)))?;
        let request = match wanted {
            Wanted::File => client.get(&current),
            Wanted::HeadersAlone => client.head(&current),
        };
        let response = request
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
            led_by = format!("{} redirected to ", without_query(&current));
            current = redirected(&current, location)?;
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
        return Ok((client, response));
    }
    Err(format!("{url} redirected more than {MAX_REDIRECTS} times"))
}

type OnBytes<'a> = &'a dyn Fn(u64, Option<u64>);
type GivenUp<'a> = &'a dyn Fn() -> bool;

const BETWEEN_LOOKS: Duration = Duration::from_millis(100);
const PIECES_AHEAD: usize = 4;

struct Arriving<'a> {
    client: ureq::Agent,
    length: Option<u64>,
    pieces: Receiver<io::Result<Vec<u8>>>,
    piece: io::Cursor<Vec<u8>>,
    came: u64,
    since: Instant,
    patience: Patience,
    given_up: GivenUp<'a>,
}

fn arriving<'a>(
    url: &str,
    accept: &'static str,
    place: &Place,
    limit: u64,
    patience: Patience,
    given_up: GivenUp<'a>,
) -> Result<Arriving<'a>, String> {
    let (answer, answered) = sync_channel(1);
    let (send, pieces) = sync_channel(PIECES_AHEAD);
    let (from, place) = (url.to_string(), place.clone());
    let reading = move || {
        let (client, response) = match follow(Wanted::File, &from, accept, &place, patience) {
            Ok(followed) => followed,
            Err(error) => {
                let _ = answer.send(Err(error));
                return;
            }
        };
        if answer.send(Ok((client, length_of(&response)))).is_err() {
            return;
        }
        let mut body = response.into_body().into_with_config().limit(limit).reader();
        let mut buffer = vec![0; 256 * 1024];
        loop {
            let read = body.read(&mut buffer).map(|n| buffer[..n].to_vec());
            let is_last = read.as_ref().map_or(true, Vec::is_empty);
            if send.send(read).is_err() || is_last {
                return;
            }
        }
    };
    let cannot = |e: io::Error| format!("cannot fetch {url}: {e}");
    std::thread::Builder::new()
        .name("fetch".into())
        .spawn(reading)
        .map_err(cannot)?;
    let (client, length) = loop {
        if let Some(followed) = next_of(&answered, given_up).map_err(cannot)? {
            break followed?;
        }
    };
    Ok(Arriving {
        client,
        length,
        pieces,
        piece: io::Cursor::default(),
        came: 0,
        since: Instant::now(),
        patience,
        given_up,
    })
}

impl Arriving<'_> {
    fn next_piece(&mut self) -> io::Result<Vec<u8>> {
        loop {
            if self.since.elapsed() >= self.patience.stalled {
                if self.came < self.patience.least {
                    return Err(io::Error::other("it came too slowly"));
                }
                (self.came, self.since) = (0, Instant::now());
            }
            if let Some(piece) = next_of(&self.pieces, self.given_up)? {
                self.came += piece.as_ref().map_or(0, Vec::len) as u64;
                return piece;
            }
        }
    }
}

impl Read for Arriving<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.piece.position() == self.piece.get_ref().len() as u64 {
            self.piece = io::Cursor::new(self.next_piece()?);
        }
        self.piece.read(buffer)
    }
}

impl Drop for Arriving<'_> {
    fn drop(&mut self) {
        self.client.clone().shutdown();
    }
}

fn next_of<T>(pieces: &Receiver<T>, given_up: GivenUp<'_>) -> io::Result<Option<T>> {
    if given_up() {
        return Err(io::Error::other("it was given up"));
    }
    match pieces.recv_timeout(BETWEEN_LOOKS) {
        Ok(next) => Ok(Some(next)),
        Err(RecvTimeoutError::Timeout) => Ok(None),
        Err(RecvTimeoutError::Disconnected) => Err(io::ErrorKind::UnexpectedEof.into()),
    }
}

fn length_of(response: &ureq::http::Response<ureq::Body>) -> Option<u64> {
    response.headers().get("content-length")?.to_str().ok()?.parse().ok()
}

fn redirected(current: &str, location: &str) -> Result<String, String> {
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
    Ok(next)
}

fn without_query(url: &str) -> &str {
    url.split(['?', '#']).next().unwrap_or(url)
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
    let spelled = &url[..scheme_end + 3 + path_start];
    let origin = match spelled.strip_suffix(":443") {
        Some(plain) if url.starts_with("https://") => plain,
        _ => spelled,
    };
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
    let (Some((url_origin, url_raw)), Some((prefix_origin, prefix_raw))) =
        (split_origin_raw_path(url), split_origin_raw_path(prefix))
    else {
        return false;
    };
    if !url_origin.eq_ignore_ascii_case(prefix_origin) {
        return false;
    }
    let prefix_path = prefix_raw.trim_end_matches('/');
    if prefix_path.is_empty() {
        return true;
    }
    let beneath = url_raw.strip_prefix(prefix_path);
    leads_down(url_raw) && beneath.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

pub(crate) fn with_plain_slashes(address: &str) -> String {
    let coded = ["%2f", "%2F", "%5c", "%5C"];
    coded
        .iter()
        .fold(address.to_owned(), |address, slash| address.replace(slash, "/"))
}

fn leads_down(path: &str) -> bool {
    let path = with_plain_slashes(path).replace("%2e", ".").replace("%2E", ".");
    let leads_up = path.split('/').any(|part| [".", ".."].contains(&part));
    !leads_up && !["\\", "%25"].iter().any(|odd| path.contains(odd))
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

pub(crate) fn hashes_of(path: &Path) -> Result<Hashes, String> {
    let cannot = |e| format!("cannot read {}: {e}", path.display());
    let mut file = File::open(path).map_err(cannot)?;
    let mut hashing = Hashing::default();
    let mut buffer = vec![0; 256 * 1024];
    loop {
        match file.read(&mut buffer).map_err(cannot)? {
            0 => return Ok(hashing.finish()),
            n => hashing.update(&buffer[..n]),
        }
    }
}

#[derive(Default)]
struct Hashing {
    sha256: Sha256,
    sha512: Sha512,
}

impl Hashing {
    fn update(&mut self, bytes: &[u8]) {
        self.sha256.update(bytes);
        self.sha512.update(bytes);
    }

    fn finish(self) -> Hashes {
        Hashes {
            sha256: hex(&self.sha256.finalize()),
            sha512: hex(&self.sha512.finalize()),
        }
    }
}

fn read_into(
    url: &str,
    body: &mut impl Read,
    file: &mut File,
    to: &Path,
    limit: u64,
    too_large: impl Fn() -> String,
    here: &mut dyn FnMut(u64),
) -> Result<Hashes, String> {
    let mut total: u64 = 0;
    let mut hashing = Hashing::default();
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
        hashing.update(&buffer[..n]);
        file.write_all(&buffer[..n])
            .map_err(|e| format!("cannot write {}: {e}", to.display()))?;
        here(total);
    }
    file.sync_all()
        .map_err(|e| format!("cannot write {}: {e}", to.display()))?;
    Ok(hashing.finish())
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn under(place: &str, hosts: &[String]) -> Place {
        Place::new(place, hosts)
    }

    fn on_its_host(url: &str, hosts: &[String]) -> Place {
        Place::host_of(url, hosts).unwrap()
    }

    fn led(from: &str, to: &str, home: &str, hosts: &[String]) -> Result<String, String> {
        let next = redirected(from, to)?;
        under(home, hosts).check(&next).map(|()| next)
    }

    fn download_at_most(
        url: &str,
        to: &Path,
        limit: u64,
        patience: Patience,
        on_bytes: OnBytes<'_>,
        given_up: GivenUp<'_>,
    ) -> Result<Hashes, String> {
        on_its_host(url, &[]).download_at_most(url, to, limit, patience, on_bytes, given_up)
    }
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
        let hashes = download_at_most(
            &serve_once(b"abc".to_vec(), true),
            &to,
            1000,
            FOR_DOWNLOAD,
            &|_, _| {},
            &|| false,
        )
        .unwrap();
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
            let error = download_at_most(
                &serve_once(vec![7; 5000], say_length),
                &to,
                1000,
                FOR_DOWNLOAD,
                &|_, _| {},
                &|| false,
            )
            .unwrap_err();
            assert!(error.contains("is larger than 1000 bytes"), "{error}");
            assert!(!to.exists());
        }
        let to = dir.path().join("small");
        download_at_most(
            &serve_once(vec![7; 500], true),
            &to,
            1000,
            FOR_DOWNLOAD,
            &|_, _| {},
            &|| false,
        )
        .unwrap();
        assert_eq!(std::fs::read(&to).unwrap().len(), 500);
    }

    #[test]
    fn a_release_of_several_gib_is_taken_and_one_over_8_gib_is_refused() {
        let dir = tempfile::TempDir::new().unwrap();
        let to = dir.path().join("download");
        let said_to_be = |length: u64| {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                let _ = stream.read(&mut [0; 4096]);
                let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {length}\r\n\r\nstart");
            });
            let url = format!("http://127.0.0.1:{port}/file");
            on_its_host(&url, &[])
                .download(&url, &to, &|_, _| {}, &|| false)
                .unwrap_err()
        };
        let error = said_to_be(8 << 30);
        assert!(error.contains("broke off"), "{error}");
        let error = said_to_be((8 << 30) + 1);
        assert!(error.contains("so it is refused"), "{error}");
        assert!(!to.exists());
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
            least: 1,
            whole: FOR_DOWNLOAD.whole,
        };
        let get = |url: &str, name: &str| {
            download_at_most(url, &dir.path().join(name), 1000, patience, &|_, _| {}, &|| false)
        };
        let start = std::time::Instant::now();
        get(&serve_slowly(12, Duration::from_millis(250), false), "slow").unwrap();
        assert!(start.elapsed() > patience.stalled, "{:?}", start.elapsed());
        assert_eq!(std::fs::read(dir.path().join("slow")).unwrap(), [b'x'; 12]);
        let error = get(&serve_slowly(1, Duration::ZERO, true), "stopped").unwrap_err();
        assert!(error.contains("broke off"), "{error}");
        assert!(!dir.path().join("stopped").exists());
        let slowest = DOWNLOAD_LIMIT / FOR_DOWNLOAD.whole.as_secs();
        assert!(
            slowest < 100 * 1024,
            "the largest download needs {slowest} bytes a second"
        );
    }

    #[test]
    fn a_transfer_that_only_trickles_is_given_up_even_where_no_data_reaches_the_reader() {
        use std::io::{BufRead, BufReader};
        let patience = Patience {
            stalled: Duration::from_secs(1),
            least: 1000,
            whole: FOR_DOWNLOAD.whole,
        };
        let trickle = |start: &'static str, part: &'static [u8]| {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                let lines = BufReader::new(stream.try_clone().unwrap()).lines();
                for _ in lines.map_while(Result::ok).take_while(|line| !line.is_empty()) {}
                let _ = write!(stream, "HTTP/1.1 200 OK\r\n{start}");
                let until = std::time::Instant::now() + Duration::from_secs(20);
                while std::time::Instant::now() < until && stream.write_all(part).is_ok() {
                    std::thread::sleep(Duration::from_millis(100));
                }
            });
            format!("http://127.0.0.1:{port}/file")
        };
        let dir = tempfile::TempDir::new().unwrap();
        let to = dir.path().join("download");
        for (start, part) in [
            ("Content-Length: 100000\r\n\r\n", &b"x"[..]),
            ("Connection: close\r\n\r\n", b"x"),
            ("Transfer-Encoding: chunked\r\n\r\n1\r\nx\r\n0\r\n", b"trailer: 1\r\n"),
        ] {
            let begun = std::time::Instant::now();
            let error =
                download_at_most(&trickle(start, part), &to, 1 << 20, patience, &|_, _| {}, &|| false).unwrap_err();
            assert!(error.contains("broke off: it came too slowly"), "{start}: {error}");
            assert!(!to.exists());
            let url = trickle(start, part);
            let error = on_its_host(&url, &[])
                .text_with(&url, "text/plain", patience)
                .unwrap_err();
            assert!(error.contains("it came too slowly"), "{start}: {error}");
            assert!(begun.elapsed() < Duration::from_secs(15), "{:?}", begun.elapsed());
        }
        for patience in [FOR_TEXT, FOR_DOWNLOAD] {
            assert_eq!((patience.stalled.as_secs(), patience.least), (60, 64 * 1024));
        }
    }

    #[test]
    fn a_download_that_is_given_up_ends_while_the_server_says_nothing_and_keeps_nothing() {
        for answers in [false, true] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}/file", listener.local_addr().unwrap());
            let (over, waits) = sync_channel::<()>(1);
            let server = std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                if answers {
                    let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: 900\r\n\r\nsome");
                    stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
                    assert!(stream.read_to_end(&mut Vec::new()).is_ok(), "the connection stays open");
                }
                let _ = waits.recv();
            });
            let dir = tempfile::TempDir::new().unwrap();
            let to = dir.path().join("download");
            let began = Instant::now();
            let given_up = || began.elapsed() > Duration::from_millis(300);
            let error = download_at_most(&url, &to, 1000, FOR_DOWNLOAD, &|_, _| {}, &given_up).unwrap_err();
            assert!(began.elapsed() < Duration::from_secs(10));
            assert!(error.contains("given up"), "{error}");
            assert!(!to.exists());
            drop(over);
            server.join().unwrap();
        }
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
    fn a_place_follows_redirects_beneath_it_and_refuses_escapes() {
        let (port, _) = serve(&[
            ("/repo/dists/a", ">/repo/dists/b"),
            ("/repo/dists/b", "ok"),
            ("/repo/escape-host", ">https://evil.example/Packages"),
            ("/repo/escape-path", ">/other/Packages"),
            ("/repo/escape-dotdot", ">../other/Packages"),
            ("/repo/escape-encoded", ">/repo/%2e%2e/other/Packages"),
        ]);
        let prefix = format!("http://127.0.0.1:{port}/repo");
        let get = |path: &str| under(&prefix, &[]).text(&format!("{prefix}/{path}"), "text/plain");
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
        assert_eq!(under(&prefix, &named).text(&index, "text/plain").unwrap(), "the index");
        assert_eq!(
            on_its_host(&prefix, &named).text(&index, "text/plain").unwrap(),
            "the index"
        );
        let dir = tempfile::TempDir::new().unwrap();
        on_its_host(&prefix, &named)
            .download(&index, &dir.path().join("named"), &|_, _| {}, &|| false)
            .unwrap();
        assert_eq!(std::fs::read(dir.path().join("named")).unwrap(), b"the index");

        let refused = "does not name in `origin.redirects`";
        for hosts in [&[][..], &["localhost".to_string()], &["127.0.0.1".to_string()]] {
            asked.lock().unwrap().clear();
            let to = dir.path().join("unnamed");
            for error in [
                under(&prefix, hosts).text(&index, "text/plain").unwrap_err(),
                on_its_host(&prefix, hosts).text(&index, "text/plain").unwrap_err(),
                on_its_host(&prefix, hosts)
                    .download(&index, &to, &|_, _| {}, &|| false)
                    .unwrap_err(),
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

        let error = under(&prefix, &named)
            .text(&format!("{prefix}/on"), "text/plain")
            .unwrap_err();
        assert!(error.contains(refused) && error.contains("[::1]"), "{error}");
        let error = under(&prefix, &named)
            .text(&format!("{prefix}/back"), "text/plain")
            .unwrap_err();
        assert!(error.contains("outside the pinned origin"), "{error}");
        assert_eq!(
            on_its_host(&prefix, &named)
                .text(&format!("{prefix}/back"), "text/plain")
                .unwrap(),
            "not for the index"
        );
        let error = on_its_host(&prefix, &named)
            .text(&format!("{prefix}/round"), "text/plain")
            .unwrap_err();
        assert!(error.contains("redirected more than 10 times"), "{error}");
    }

    #[test]
    fn https_s_own_port_spelled_out_is_the_same_host() {
        let (own, with_port) = ("https://a.example/repo", "https://a.example:443/repo");
        let named = |host: &str| [host.to_string()];
        for (from, to, home, hosts) in [
            (own, with_port, "https://a.example", &[][..]),
            (with_port, own, "https://a.example:443", &[]),
            (own, with_port, own, &[]),
            (with_port, own, with_port, &[]),
            (own, "https://b.example:443/x", own, &named("b.example")),
            (own, "https://b.example/x", own, &named("b.example:443")),
        ] {
            led(from, to, home, hosts).unwrap_or_else(|e| panic!("{from} to {to}: {e}"));
        }
        for (from, to, hosts) in [
            (own, "https://a.example:8443/repo", &[][..]),
            (own, "https://a.example:4430/repo", &[]),
            (own, "https://b.example:443/x", &[]),
            (own, "https://b.example:443/x", &named("b.example:8443")),
            ("http://localhost:80/x", "http://localhost:443/x", &named("localhost")),
        ] {
            led(from, to, from, hosts).unwrap_err();
        }
    }

    #[test]
    fn what_is_beneath_a_place_is_told_by_every_way_to_write_an_address() {
        let place = under("https://a.example/repo/app/", &[]);
        for beneath in [
            "https://a.example/repo/app",
            "https://a.example/repo/app/tool?of=another",
            "https://A.example:443/repo/app/v1.2.3%2Bbuild/%40scope%2ftool",
        ] {
            assert_eq!(place.check(beneath), Ok(()), "{beneath}");
        }
        for elsewhere in [
            "https://a.example/repo/apple/tool",
            "https://a.example/repo/app%2fapple/tool",
            "https://a.example/repo/app%2Fapple/tool",
            "https://a.example/repo/app%5capple/tool",
            "https://a.example/repo%2Fapp/tool",
            "https://a.example/repo",
            "https://a.example/repo/app/../../x",
            "https://a.example/repo/app/%2e%2E/x",
            "https://a.example/repo/app/x%2f..%2F..%2fx",
            "https://a.example/repo/app/%252e%252e/x",
            "https://a.example/repo/app/..%5cx",
            "https://a.example/repo/app\\..\\x",
            "https://a.example//../repo/app/x",
            "https://a.example//repo/app/x",
            "https://a.example:8443/repo/app/x",
            "https://a.example.evil/repo/app/x",
            "https://a.example@evil/repo/app/x",
            "http://a.example/repo/app/x",
        ] {
            assert!(place.check(elsewhere).is_err(), "{elsewhere}");
        }
    }

    proptest! {
        #[test]
        fn a_redirect_leads_only_over_https_to_its_own_host_or_one_named(
            named in prop::collection::vec("[a-c]{1,2}\\.example(:8443|:443)?", 0..3),
            scheme in prop_oneof![
                4 => Just("https://"), 1 => Just("http://"), 1 => Just("//"), 1 => Just("HTTPS://"), 1 => Just("")
            ],
            before in prop_oneof![4 => Just(""), 1 => Just("a.example@"), 1 => Just("a.example\\@"), 1 => Just("x.")],
            host in "[a-c]{1,2}\\.example(:8443|:443)?",
            after in prop_oneof![4 => Just(""), 1 => Just("."), 1 => Just(".evil"), 1 => Just("\\"), 1 => Just("@evil")],
            path in "(/[a-z.%2]{0,5}){0,3}(\\?[a-z/:.]{0,9})?",
        ) {
            let home = "https://a.example";
            let plain_port = |host: &str| host.strip_suffix(":443").unwrap_or(host).to_string();
            let named_plainly: Vec<String> = named.iter().map(|n| plain_port(n)).collect();
            let location = format!("{scheme}{before}{host}{after}{path}");
            if let Ok(next) = led("https://a.example/repo/index", &location, home, &named) {
                let uri: ureq::http::Uri = next.parse().unwrap();
                let reached = plain_port(uri.authority().unwrap().as_str());
                prop_assert_eq!(uri.scheme_str(), Some("https"));
                prop_assert!(
                    reached == "a.example" || named_plainly.contains(&reached),
                    "{} from {} with {:?}", reached, location, named
                );
            } else {
                let plain = matches!(scheme, "https://" | "//") && before.is_empty() && after.is_empty();
                let host = plain_port(&host);
                prop_assert!(!plain || (host != "a.example" && !named_plainly.contains(&host)), "{}", location);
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
