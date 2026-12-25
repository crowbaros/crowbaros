use super::{Answer, Reader};
use std::io::{self, Read};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::time::{Duration, Instant};
use ureq::config::Config;
use ureq::http::Uri;
use ureq::unversioned::resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::{DefaultConnector, NextTimeout};
use url::Url;

const IN_ALL: Duration = Duration::from_secs(45);

pub(crate) struct Online {
    agent: ureq::Agent,
    until: Instant,
}

impl Online {
    pub(crate) fn new() -> Self {
        let own = std::fs::read_to_string("/proc/net/if_inet6").unwrap_or_default();
        Self::through(
            PublicAlone {
                names: DefaultResolver::default(),
                own_networks: networks(&own),
            },
            true,
        )
    }

    fn through(resolver: impl Resolver, https_only: bool) -> Self {
        let config = ureq::Agent::config_builder()
            .https_only(https_only)
            .max_redirects(0)
            .http_status_as_error(false)
            .proxy(None)
            .user_agent("Mozilla/5.0 (X11; Linux x86_64)")
            .build();
        Self {
            agent: ureq::Agent::with_parts(config, DefaultConnector::default(), resolver),
            until: Instant::now() + IN_ALL,
        }
    }
}

impl Reader for Online {
    fn get(&self, url: &Url, accept: &str, most: u64, within: Duration) -> Result<Answer, String> {
        let left = self.until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(TOO_LONG.into());
        }
        let response = self
            .agent
            .get(url.as_str())
            .config()
            .timeout_global(Some(within.min(left)))
            .build()
            .header("Accept", accept)
            .header("Accept-Encoding", "identity")
            .call()
            .map_err(|e| in_words(&e))?;
        let code = response.status().as_u16();
        let header = |name: &str| response.headers().get(name).and_then(|said| said.to_str().ok());
        let location = header("location");
        let kind = header("content-type").unwrap_or_default().to_string();
        match (code, location) {
            (301 | 302 | 303 | 307 | 308, Some(location)) => {
                return Ok(Answer {
                    location: Some(location.to_string()),
                    kind,
                    body: Vec::new(),
                });
            }
            (200..=299, _) => {}
            _ => return Err(format!("It answered with HTTP status {code}.")),
        }
        let mut body = Vec::new();
        response
            .into_body()
            .into_reader()
            .take(most + 1)
            .read_to_end(&mut body)
            .map_err(|_| "Its answer broke off.".to_string())?;
        Ok(Answer {
            location: None,
            kind,
            body,
        })
    }
}

const TOO_LONG: &str = "It took too long to answer.";

fn in_words(error: &ureq::Error) -> String {
    match error {
        ureq::Error::Timeout(_) => TOO_LONG.into(),
        ureq::Error::Io(e) if matches!(e.get_ref(), Some(e) if e.is::<NotPublic>()) => {
            "It is on a private network, where CrowbarOS reads no page by itself.".into()
        }
        _ => "It could not be reached. Check the address and your connection.".into(),
    }
}

#[derive(Debug)]
struct NotPublic;

impl std::fmt::Display for NotPublic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the address is not on the public internet")
    }
}

impl std::error::Error for NotPublic {}

#[derive(Debug)]
struct PublicAlone<R> {
    names: R,
    own_networks: Vec<u64>,
}

impl<R: Resolver> Resolver for PublicAlone<R> {
    fn resolve(&self, uri: &Uri, config: &Config, timeout: NextTimeout) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let found = self.names.resolve(uri, config, timeout)?;
        if found.iter().all(|at| is_public(at.ip(), &self.own_networks)) {
            Ok(found)
        } else {
            Err(ureq::Error::Io(io::Error::other(NotPublic)))
        }
    }
}

fn networks(addresses: &str) -> Vec<u64> {
    let network = |line: &str| u64::from_str_radix(line.get(..16)?, 16).ok();
    addresses.lines().filter_map(network).collect()
}

fn is_public(address: IpAddr, own_networks: &[u64]) -> bool {
    match address {
        IpAddr::V4(address) => is_public_v4(address),
        IpAddr::V6(address) => match v4_within(address) {
            Some(address) => is_public_v4(address),
            None => {
                let network = (address.to_bits() >> 64) as u64;
                is_public_v6(address) && !own_networks.contains(&network)
            }
        },
    }
}

fn is_public_v4(address: Ipv4Addr) -> bool {
    let [a, b, c, _] = address.octets();
    !matches!(
        (a, b, c),
        (0 | 10 | 127 | 224.., _, _)
            | (100, 64..=127, _)
            | (169, 254, _)
            | (172, 16..=31, _)
            | (192, 0, 0 | 2)
            | (192, 88, 99)
            | (192, 168, _)
            | (198, 18 | 19, _)
            | (198, 51, 100)
            | (203, 0, 113)
    )
}

fn is_public_v6(address: Ipv6Addr) -> bool {
    match address.segments() {
        [0x2001, 0..=0x1ff | 0xdb8, ..] | [0x2002, ..] | [0x3fff, 0..=0xfff, ..] => false,
        [first, ..] => first & 0xe000 == 0x2000,
    }
}

fn v4_within(address: Ipv6Addr) -> Option<Ipv4Addr> {
    match address.segments() {
        [0, 0, 0, 0, 0, 0xffff, ..] | [0x64, 0xff9b, 0, 0, 0, 0, ..] => {
            Some(Ipv4Addr::from_bits(address.to_bits() as u32))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use std::io::Write;
    use std::net::{SocketAddr, TcpListener};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const NOT_PUBLIC: &[(&str, u32)] = &[
        ("0.0.0.0", 8),
        ("10.0.0.0", 8),
        ("100.64.0.0", 10),
        ("127.0.0.0", 8),
        ("169.254.0.0", 16),
        ("172.16.0.0", 12),
        ("192.0.0.0", 24),
        ("192.0.2.0", 24),
        ("192.88.99.0", 24),
        ("192.168.0.0", 16),
        ("198.18.0.0", 15),
        ("198.51.100.0", 24),
        ("203.0.113.0", 24),
        ("224.0.0.0", 4),
        ("240.0.0.0", 4),
        ("::", 64),
        ("100::", 64),
        ("64:ff9b:1::", 48),
        ("2001::", 23),
        ("2001:db8::", 32),
        ("2002::", 16),
        ("3fff::", 20),
        ("fc00::", 7),
        ("fe80::", 10),
        ("fec0::", 10),
        ("ff00::", 8),
    ];
    const OWN: u64 = 0x2a02_1234_5678_9abc;

    fn within(network: IpAddr, length: u32, address: IpAddr) -> bool {
        match (network, address) {
            (IpAddr::V4(network), IpAddr::V4(address)) => (network.to_bits() ^ address.to_bits()) >> (32 - length) == 0,
            (IpAddr::V6(network), IpAddr::V6(address)) => {
                (network.to_bits() ^ address.to_bits()) >> (128 - length) == 0
            }
            _ => false,
        }
    }

    fn is_listed(address: IpAddr) -> bool {
        NOT_PUBLIC
            .iter()
            .any(|(network, length)| within(network.parse().unwrap(), *length, address))
    }

    fn private() -> impl Strategy<Value = IpAddr> {
        (0..=NOT_PUBLIC.len(), any::<u128>())
            .prop_map(|(at, bits)| {
                let Some((network, length)) = NOT_PUBLIC.get(at) else {
                    return Ipv6Addr::from_bits((u128::from(OWN) << 64) | (bits >> 64)).into();
                };
                match network.parse().unwrap() {
                    IpAddr::V4(network) => Ipv4Addr::from_bits(network.to_bits() | ((bits as u32) >> length)).into(),
                    IpAddr::V6(network) => Ipv6Addr::from_bits(network.to_bits() | (bits >> length)).into(),
                }
            })
            .prop_filter(
                "no IPv4 address in it",
                |address| !matches!(address, IpAddr::V6(address) if address.to_ipv4_mapped().is_some()),
            )
    }

    fn public() -> impl Strategy<Value = IpAddr> {
        prop_oneof![
            any::<u32>().prop_map(|bits| IpAddr::from(Ipv4Addr::from_bits(bits))),
            any::<u128>().prop_map(|bits| IpAddr::from(Ipv6Addr::from_bits((bits >> 3) | (1 << 125)))),
        ]
        .prop_filter("on the public internet", |address| !is_listed(*address))
    }

    #[derive(Debug)]
    struct Named(Vec<IpAddr>);

    impl Resolver for Named {
        fn resolve(&self, _: &Uri, _: &Config, _: NextTimeout) -> Result<ResolvedSocketAddrs, ureq::Error> {
            let mut found = self.empty();
            for address in &self.0 {
                found.push(SocketAddr::new(*address, 443));
            }
            Ok(found)
        }
    }

    fn is_reached(addresses: Vec<IpAddr>) -> bool {
        let resolver = PublicAlone {
            names: Named(addresses),
            own_networks: vec![OWN],
        };
        let uri = Uri::from_static("https://site.example/");
        let timeout = NextTimeout {
            after: Duration::from_secs(1).into(),
            reason: ureq::Timeout::Global,
            ..NextTimeout::default()
        };
        resolver.resolve(&uri, &Config::default(), timeout).is_ok()
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(2048))]
        #[test]
        fn a_name_with_any_address_off_the_public_internet_is_never_reached(
            mut addresses in prop::collection::vec(public(), 0..4),
            inside in private(),
            at in any::<prop::sample::Index>(),
        ) {
            addresses.insert(at.index(addresses.len() + 1), inside);
            prop_assert!(!is_reached(addresses.clone()), "{:?}", addresses);
        }

        #[test]
        fn a_name_whose_every_address_is_public_is_reached(addresses in prop::collection::vec(public(), 1..5)) {
            prop_assert!(is_reached(addresses.clone()), "{:?}", addresses);
        }

        #[test]
        fn an_ipv4_address_written_as_an_ipv6_one_is_as_public_as_it_was(bits in any::<u32>()) {
            let address = Ipv4Addr::from_bits(bits);
            let translated = Ipv6Addr::from_bits((0x64_ff9b_u128 << 96) | u128::from(bits));
            for written in [address.to_ipv6_mapped(), translated] {
                prop_assert_eq!(is_public(written.into(), &[]), is_public(address.into(), &[]));
            }
        }
    }

    #[test]
    fn a_network_off_the_public_internet_ends_exactly_where_its_registry_says() {
        for (network, length) in NOT_PUBLIC {
            let (first, last, at): (u128, u128, fn(u128) -> IpAddr) = match network.parse().unwrap() {
                IpAddr::V4(network) => {
                    let first = u128::from(network.to_bits());
                    let at = |bits| Ipv4Addr::from_bits(bits as u32).into();
                    (first, first | u128::from(u32::MAX >> length), at)
                }
                IpAddr::V6(network) => {
                    let first = network.to_bits();
                    (first, first | (u128::MAX >> length), |bits| {
                        Ipv6Addr::from_bits(bits).into()
                    })
                }
            };
            for edge in [at(first.wrapping_sub(1)), at(first), at(last), at(last.wrapping_add(1))] {
                let is_given_out = match edge {
                    IpAddr::V4(_) => true,
                    IpAddr::V6(address) => address.to_bits() >> 125 == 1,
                };
                assert_eq!(is_public(edge, &[]), is_given_out && !is_listed(edge), "{edge}");
            }
        }
    }

    #[test]
    fn this_machine_s_own_networks_are_read_from_its_addresses() {
        let addresses = "00000000000000000000000000000001 01 80 10 80       lo\n\
                         2a02123456789abc0211223344556677 02 40 00 00     eth0\n\
                         short\n";
        assert_eq!(networks(addresses), [0, OWN]);
    }

    fn serve(answer: &'static str) -> (u16, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let came = Arc::new(AtomicUsize::new(0));
        let counted = came.clone();
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                counted.fetch_add(1, Ordering::SeqCst);
                let mut asked = [0; 1024];
                let _ = stream.read(&mut asked);
                let _ = stream.write_all(answer.as_bytes());
            }
        });
        (port, came)
    }

    #[test]
    fn this_machine_is_never_reached_however_its_address_is_written() {
        let (port, came) = serve("HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n");
        for host in [
            "127.0.0.1",
            "localhost",
            "127.1",
            "2130706433",
            "0x7f000001",
            "0.0.0.0",
            "[::1]",
            "[::ffff:127.0.0.1]",
            "[::]",
        ] {
            let url = Url::parse(&format!("https://{host}:{port}/")).unwrap();
            let error = Online::new()
                .get(&url, "*/*", 16, Duration::from_secs(5))
                .map(drop)
                .unwrap_err();
            assert!(error.contains("private network"), "{host}: {error}");
        }
        assert_eq!(came.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn one_request_gives_its_body_up_to_the_limit_or_where_it_leads_or_why_there_is_none() {
        let get = |answer: &'static str| {
            let (port, came) = serve(answer);
            let url = Url::parse(&format!("http://127.0.0.1:{port}/")).unwrap();
            let got = Online::through(DefaultResolver::default(), false).get(&url, "*/*", 4, Duration::from_secs(5));
            assert_eq!(came.load(Ordering::SeqCst), 1);
            got.map(|answer| (answer.location, answer.kind, String::from_utf8(answer.body).unwrap()))
        };
        let body = |body: &str| Ok((None, String::new(), body.to_string()));
        assert_eq!(get("HTTP/1.1 200 OK\r\nConnection: close\r\n\r\nabc"), body("abc"));
        assert_eq!(
            get("HTTP/1.1 200 OK\r\nConnection: close\r\n\r\nabcdefgh"),
            body("abcde")
        );
        assert_eq!(
            get("HTTP/1.1 302 Found\r\nLocation: /next\r\nConnection: close\r\n\r\n"),
            Ok((Some("/next".into()), String::new(), String::new()))
        );
        assert_eq!(
            get("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nConnection: close\r\n\r\na"),
            Ok((None, "text/html".into(), "a".into()))
        );
        let not_found = "HTTP/1.1 404 Not Found\r\nConnection: close\r\n\r\n";
        assert_eq!(get(not_found), Err("It answered with HTTP status 404.".into()));
    }
}
