use super::*;
use crate::checksum;
use crowbar_actions::vendor_apps::recipe::Entry;
use proptest::prelude::*;
use proptest::string::string_regex;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread::spawn;

const MACHINE: &str = "x86_64";
const VERSION: &str = "1.2.3";

fn found(mine: bool, origin: &str, asset: &str, checksum: &str, format: &str) -> Result<Found, String> {
    let toml = format!(
        "description = \"A tool\"\nformat = \"{format}\"\nupdates_itself = false\nversion = [\"tool\", \"-V\"]\n\
         [origin]\n{origin}\n[assets]\n{MACHINE} = \"{asset}\"\n[checksum]\n{checksum}\n[links]\ntool = \"tool\"\n"
    );
    Ok(Found {
        name: "tool".into(),
        path: "/nowhere/tool.toml".into(),
        entry: Entry::parse("tool", &toml)?,
        toml,
        mine,
        replaces: None,
    })
}

fn folder(address: &str) -> &str {
    address.rsplit_once('/').unwrap().0
}

fn path() -> impl Strategy<Value = String> {
    let of = |pattern| string_regex(pattern).unwrap();
    prop_oneof![4 => of("(/([a-c]{1,2}|a,b|\\{version\\})){0,3}/?"), 1 => of(ODD)]
}

const ODD: &str = "(/([a-c]{1,2}|\\.|\\.\\.|,|a,b|%2e%2e|%61|[ab]\\.|\\{version\\}|é|a b|\\\\)){0,4}/{0,2}";

proptest! {
    #[test]
    fn a_site_s_files_are_asked_for_in_the_folders_that_are_named_and_nowhere_else(
        base in path(), asset in path(), sums in path(), latest in path(),
    ) {
        let site = "https://site.example";
        let origin = format!("url = '{site}{base}'\nlatest = '{}l'", latest.trim_start_matches('/'));
        let checksum = format!("source = \"sums\"\nfile = '{}s'", sums.trim_start_matches('/'));
        let asset = format!("{}t", asset.trim_start_matches('/'));
        if let Ok(unpinned) = found(true, &origin, &asset.replace('\\', "\\\\"), &checksum, "tarball") {
            let named = TakenFrom::of(unpinned.download().unwrap(), MACHINE, Some(VERSION)).unwrap();
            let pinned = format!("{origin}\ntag = \"{VERSION}\"");
            let pinned = found(true, &pinned, &asset.replace('\\', "\\\\"), &checksum, "tarball").unwrap();
            let release = release(&pinned, MACHINE).unwrap();
            let from = release.taken_from().unwrap();
            prop_assert_eq!((&from.address, &from.checksum), (&named.address, &named.checksum));
            prop_assert_eq!((from.latest, from.file), (None, None));
            let asked = |asset: &Asset| {
                let url = &asset.url;
                assert_eq!(::url::Url::parse(url).unwrap().as_str(), url, "it is asked for as it is written");
                folder(url).to_owned()
            };
            prop_assert_eq!(&asked(release.file().unwrap()), &named.address);
            let of_sums = asked(release.checksum_file().unwrap().unwrap());
            prop_assert_eq!(&of_sums, named.checksum.as_ref().unwrap_or(&named.address));
            let of_latest = format!("{site}{}/{}l", base.trim_end_matches('/'), latest.trim_start_matches('/'));
            prop_assert_eq!(::url::Url::parse(&of_latest).unwrap().to_string(), of_latest.clone());
            prop_assert_eq!(folder(&of_latest), named.latest.as_ref().unwrap_or(&named.address));
        }
    }
}

fn told(url: &str, sums: Option<&str>, tag: &str) -> Release {
    let asset = |name: &str, url: &str| Asset {
        name: name.into(),
        key: None,
        url: url.into(),
        digest: None,
        size: None,
    };
    Release {
        tag: tag.into(),
        origin: String::new(),
        assets: [asset("tool", url)]
            .into_iter()
            .chain(sums.map(|url| asset("SUMS", url)))
            .collect(),
        file: "tool".into(),
        checksum: sums.map(|_| "SUMS".into()),
        takes_every_file: false,
        named: TakenFrom {
            address: "https://a.example/m/x.json".into(),
            ..TakenFrom::default()
        },
        is_own: true,
        hosts: vec!["cdn.example".into()],
    }
}

#[test]
fn a_release_is_another_one_once_any_file_that_is_taken_of_it_is_another() {
    for takes_every_file in [false, true] {
        let release = |sums: &str| {
            let told = told("https://a.example/m/tool", Some(sums), "v1");
            Release {
                takes_every_file,
                checksum: None,
                ..told
            }
        };
        let id = |release: Release| release.id("a recipe").unwrap();
        let one = release("https://a.example/m/SUMS");
        assert_eq!(one.files().unwrap().len(), 1 + usize::from(takes_every_file));
        assert_ne!(id(one) == id(release("https://a.example/m/OTHER")), takes_every_file);
    }
}

#[test]
fn a_release_s_file_is_only_taken_from_an_address_that_says_where_it_is() {
    for url in [
        "http://127.0.0.1:9/h/x.json/../../evil/tool",
        "http://127.0.0.1:9/h/official/../../evil/tool",
        "http://127.0.0.1:9/h/official/%2e%2e/%2E%2e/evil/tool",
        "https://files.example/official/..%2f..%2Fevil/tool",
        "https://files.example/official/%2e%2e%5cevil/tool",
        "https://files.example/official\\evil/tool",
        "https://github.com@files.example/tool",
        "https://github.com:x@files.example/tool",
        "https://g\u{456}thub.com/a/tool",
        "https://files.example/tool?of=another",
        "https://files.example/tool#part",
        "files.example/tool",
    ] {
        let why = told(url, None, "1.2.3").file().unwrap_err();
        assert!(why.contains("leads elsewhere"), "{url}: {why}");
    }
    for url in [
        "https://github.com/a/b/releases/download/v1.37.4%2Bk3s1/tool",
        "https://github.com/a/b/releases/download/%40scope/tool%402.6.12/tool",
        "https://github.com/a/b/releases/download/%40scope%2Ftool%402.6.12/tool",
        "http://127.0.0.1:9/x/tool",
    ] {
        assert_eq!(told(url, None, "1.2.3").file().unwrap().url, url);
    }
}

#[test]
fn a_later_release_is_where_the_last_one_was_only_where_nothing_but_its_version_differs() {
    let files = |path: &str| format!("https://files.example/{path}");
    let manifest = |path: &str| format!("https://a.example/m/{path}");
    let then = files("tool/1.6.4-4620/linux/tool-1.6.4.tar.gz");
    let later = files("tool/1.7.0-99/linux/tool-1.7.0.tar.gz");
    for (now, sums, is_there) in [
        (&then, None, true),
        (&later, None, true),
        (&files("other/1.7.0-99/linux/tool-1.7.0.tar.gz"), None, false),
        (&files("tool/1.7.0-evil/linux/tool-1.7.0.tar.gz"), None, false),
        (&files("tool/1.7.0-99/x/linux/tool-1.7.0.tar.gz"), None, false),
        (&files("tool2/1.7.0-99/linux/tool-1.7.0.tar.gz"), None, false),
        (&later.replace("files.example", "evil.example"), None, false),
        (&"https://cdn.example/anything".into(), None, true),
        (&manifest("x.json/tool"), None, true),
        (&manifest("tool"), None, false),
        (&later, Some(files("sums/1.7.0/SUMS")), true),
        (&later, Some(files("other/1.7.0/SUMS")), false),
        (&later, Some("https://evil.example/sums/1.7.0/SUMS".into()), false),
        (&later, Some("https://cdn.example/x/SUMS".into()), true),
        (&later, Some(manifest("x.json/SUMS")), true),
    ] {
        let before = told(&then, Some(&files("sums/1.6.4/SUMS")), "1.6.4");
        let was = before.taken_from().unwrap();
        let release = told(now, sums.as_deref(), "v1.7.0");
        assert_eq!(
            release.is_where_it_was(&was, "1.6.4").unwrap(),
            is_there,
            "{now} {sums:?}"
        );
    }
}

#[test]
fn a_place_moves_on_with_the_numbers_of_its_version_but_with_no_word_of_the_tag() {
    let at = |tag: &str, folder: &str| told(&format!("https://files.example/{folder}/files/tool"), None, tag);
    for (then, was, now, is, is_there) in [
        ("1.0.0", "1.0.0", "2.0.0", "2.0.0", true),
        ("1.0.0", "1.0.0", "2.0.0-stranger", "2.0.0-stranger", false),
        ("1.0.0", "1.0.0", "2.0.0+stranger", "2.0.0+stranger", false),
        ("2.0.0-beta.1", "2.0.0-beta.1", "2.0.0-beta.12", "2.0.0-beta.12", true),
        ("1.6.4", "tool-1.6.4-4620", "1.7.0", "tool-1.7.0-99", true),
        ("1.6.4", "tool1-1.6.4", "1.7.0", "tool2-1.7.0", true),
        ("1.6.4", "tool1", "1.7.0", "tool2", false),
        ("r5", "r5", "r6", "r6", false),
    ] {
        let was = at(then, was).taken_from().unwrap();
        assert_eq!(at(now, is).is_where_it_was(&was, then).unwrap(), is_there, "{now} {is}");
    }
}

fn tag() -> impl Strategy<Value = String> {
    string_regex("(v|[a-c]{1,2})?[0-9]{0,2}(\\.[0-9]{1,2}){0,2}([-+/@]?[a-c]{0,2}[0-9]{0,2})").unwrap()
}

proptest! {
    #[test]
    fn a_place_moves_on_with_the_numbers_of_a_dotted_version_and_with_nothing_else(
        then in tag(), now in tag(), around in "[a-c]{0,2}[-/]?", with_plus in any::<bool>(),
    ) {
        let written = |tag: &str| if with_plus { tag.replace('+', "%2B") } else { tag.to_owned() };
        let at = |tag: &str| format!("https://files.example/{around}{}/files/tool", written(tag));
        let (was, is) = (at(&then), at(&now));
        let is_there = told(&is, None, &now)
            .is_where_it_was(&told(&was, None, &then).taken_from().unwrap(), &then)
            .unwrap();
        let but_its_numbers = |of: &str| of.replace(|c: char| c.is_ascii_digit() || c == '.', "");
        prop_assert!(!is_there || but_its_numbers(&was) == but_its_numbers(&is), "{} then {}", was, is);
        let has_a_version = |tag: &str| version::number(tag).is_some();
        prop_assert!(!is_there || was == is || has_a_version(&then) && has_a_version(&now), "{} then {}", was, is);
    }
}

#[test]
fn an_id_is_of_the_recipe_the_version_the_file_and_what_checks_it() {
    let (url, sums) = ("https://files.example/x/tool", "https://files.example/s/SUMS");
    let id = |release: &Release, recipe: &str| release.id(recipe).unwrap();
    let shown = id(&told(url, Some(sums), "1.2.3"), "a recipe");
    assert_eq!(shown.len(), 64);
    assert_eq!(shown, id(&told(url, Some(sums), "1.2.3"), "a recipe"));
    let mut another_sum = told(url, Some(sums), "1.2.3");
    another_sum.assets[0].digest = Some(format!("sha256:{}", "a".repeat(64)));
    let mut another_place = told(url, Some(sums), "1.2.3");
    another_place.named.redirects = vec!["cdn.example".into()];
    for other in [
        told(url, Some(sums), "1.2.4"),
        told("https://files.example/x/other", Some(sums), "1.2.3"),
        told(url, Some("https://files.example/s/OTHER"), "1.2.3"),
        told(url, None, "1.2.3"),
        another_sum,
        another_place,
    ] {
        assert_ne!(id(&other, "a recipe"), shown, "{other:?}");
    }
    assert_ne!(id(&told(url, Some(sums), "1.2.3"), "another recipe"), shown);
}

type Asked = Arc<Mutex<Vec<String>>>;
type Names = Arc<Mutex<(String, String)>>;
type Leads = Arc<Mutex<Vec<(&'static str, Vec<String>)>>>;

struct Makers {
    hosts: [String; 3],
    names: Names,
    leads: Leads,
    asked: Asked,
}

const DOWNLOAD: &str = "the file";

fn answer(name: &str, (file, sums): &(String, String)) -> String {
    let hex = fetch::hex(&Sha256::digest(DOWNLOAD));
    match name {
        "latest.txt" => VERSION.into(),
        "Packages" => {
            format!("Package: tool\nArchitecture: amd64\nVersion: {VERSION}\nFilename: pool/tool.deb\nSHA256: {hex}\n")
        }
        "x.json" => format!(r#"{{"version": "{VERSION}", "url": "{file}", "sha256": "{hex}"}}"#),
        "latest" => format!(
            r#"{{"tag_name": "{VERSION}", "assets": [{{"name": "tool.tar.gz", "browser_download_url": "{file}"}},
                {{"name": "SUMS", "browser_download_url": "{sums}"}}]}}"#
        ),
        "SUMS" => format!("{hex}  tool.tar.gz\n"),
        _ => DOWNLOAD.into(),
    }
}

impl Makers {
    fn new() -> Self {
        let (names, leads, asked) = (Names::default(), Leads::default(), Asked::default());
        let listeners = [(); 3].map(|()| TcpListener::bind("127.0.0.1:0").unwrap());
        let hosts = listeners
            .each_ref()
            .map(|listener| format!("http://{}", listener.local_addr().unwrap()));
        for (listener, host) in listeners.into_iter().zip(hosts.clone()) {
            let (names, leads, asked) = (Arc::clone(&names), Arc::clone(&leads), Arc::clone(&asked));
            spawn(move || {
                for stream in listener.incoming().flatten() {
                    let mut lines = BufReader::new(stream.try_clone().unwrap())
                        .lines()
                        .map_while(Result::ok);
                    let first = lines.next().unwrap_or_default();
                    while lines.next().is_some_and(|line| !line.is_empty()) {}
                    let path = first.split(' ').nth(1).unwrap_or_default().to_owned();
                    let name = path.rsplit('/').next().unwrap_or_default();
                    let hops = path.matches("/hop/").count();
                    let leads = leads.lock().unwrap();
                    let to = leads
                        .iter()
                        .find(|(of, _)| *of == name)
                        .and_then(|(_, to)| to.get(hops));
                    let (head, body) = match to {
                        Some(to) => {
                            let here = folder(&path);
                            let to = to.replace("{here}", here).replace("{hops}", &"/hop".repeat(hops + 1));
                            (format!("302 Found\r\nLocation: {to}/{name}"), String::new())
                        }
                        None => ("200 OK".into(), answer(name, &names.lock().unwrap())),
                    };
                    asked.lock().unwrap().push(format!("{host}{path}"));
                    let length = body.len();
                    let _ = write!(
                        &stream,
                        "HTTP/1.1 {head}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}"
                    );
                }
            });
        }
        Self {
            hosts,
            names,
            leads,
            asked,
        }
    }

    fn recipe(&self, mine: bool, origin: &str) -> Found {
        let [maker, _, named] = &self.hosts;
        let named = named.trim_start_matches("http://");
        let (origin, asset, checksum, format) = match origin {
            "url" => (
                format!("url = \"{maker}\"\nlatest = \"now/latest.txt\""),
                "maker/{version}/tool.tar.gz",
                "source = \"sums\"\nfile = \"sums/SUMS\"",
                "tarball",
            ),
            "apt" => (
                format!("apt = \"{maker}/maker/deb\"\nsuite = \"stable\"\ncomponent = \"main\"\npackage = \"tool\""),
                "amd64",
                "source = \"apt\"",
                "deb",
            ),
            "manifests" => (
                format!("manifests = \"{maker}/maker\""),
                "linux/x.json",
                "source = \"manifests\"",
                "tarball",
            ),
            _ => (
                format!("github = \"maker/tool\"\napi = \"{maker}/api\""),
                "tool.tar.gz",
                "source = \"sums\"\nfile = \"SUMS\"",
                "tarball",
            ),
        };
        let origin = format!("{origin}\nredirects = [\"{named}\"]");
        found(mine, &origin, asset, checksum, format).unwrap()
    }
}

fn is_beneath(asked: &str, named: &str) -> bool {
    let (asked, named) = (Url::parse(asked).unwrap(), Url::parse(named).unwrap());
    let place = named.path().trim_end_matches('/');
    let beneath = asked.path().strip_prefix(place);
    asked.origin() == named.origin() && beneath.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

const BENEATH: &str = "{here}{hops}";
const ELSEWHERE: [&str; 5] = [
    "/stranger{hops}",
    "{here}%2fstranger{hops}",
    "{here}/../../../../stranger{hops}",
    "{here}/%2e%2e/%2E%2e/%2e%2e/%2e%2e/stranger{hops}",
    "{here}/..%2f..%2f..%2f..%2fstranger{hops}",
];

proptest! {
    #[test]
    fn nothing_but_the_places_an_own_recipe_s_page_names_is_ever_asked_for(
        origin in prop::sample::select(vec!["url", "apt", "manifests", "api"]),
        file_at in 0..3_usize, sums_at in 0..3_usize, is_folder_shared in any::<bool>(),
        leads in prop::collection::vec((0..3_usize, prop::collection::vec(0..3 + ELSEWHERE.len(), 0..3)), 0..4),
    ) {
        static MAKERS: std::sync::LazyLock<Makers> = std::sync::LazyLock::new(Makers::new);
        let makers = &*MAKERS;
        let [maker, stranger, named] = &makers.hosts;
        let folder = if is_folder_shared { "maker" } else { "elsewhere" };
        *makers.names.lock().unwrap() = (
            format!("{}/{folder}/tool.tar.gz", makers.hosts[file_at]),
            format!("{}/{folder}/SUMS", makers.hosts[sums_at]),
        );
        let description = match origin { "url" => "latest.txt", "apt" => "Packages", "manifests" => "x.json", _ => "latest" };
        let file = if origin == "apt" { "tool.deb" } else { "tool.tar.gz" };
        *makers.leads.lock().unwrap() = leads.iter().map(|(part, hops)| {
            let to = hops.iter().map(|kind| match kind {
                0 => BENEATH.to_owned(),
                1 => format!("{named}/x{{hops}}"),
                2 => format!("{stranger}/maker{{hops}}"),
                kind => ELSEWHERE[kind - 3].to_owned(),
            }).collect();
            ([description, "SUMS", file][*part], to)
        }).collect();
        makers.asked.lock().unwrap().clear();

        let recipe = makers.recipe(true, origin);
        let of_recipe = TakenFrom::of(recipe.download().unwrap(), MACHINE, None).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let looked_up = release(&recipe, MACHINE);
        let named_by_release = looked_up.as_ref().ok().map(|release| release.taken_from().unwrap());
        let taken = looked_up.and_then(|release| {
            let expected = checksum::expected(recipe.download()?, &release, release.file()?, MACHINE)?;
            assert_eq!(expected.hex, fetch::hex(&Sha256::digest(DOWNLOAD)));
            release.size();
            release.download(release.file()?, &dir.path().join("got"), &|_, _| {}, &|| false)
        });
        for asked in makers.asked.lock().unwrap().iter() {
            let part = asked.rsplit('/').next().unwrap();
            let place = match (&named_by_release, part) {
                (Some(from), "SUMS") => from.checksum.as_ref().unwrap_or(&from.address),
                (Some(from), part) if part == file => from.file.as_ref().unwrap_or(&from.address),
                _ => of_recipe.latest.as_ref().unwrap_or(&of_recipe.address),
            };
            let place = place.replace("{version}", VERSION);
            prop_assert!(is_beneath(asked, &place) || is_beneath(asked, named), "{} for {}", asked, place);
        }
        let straight = leads.iter().all(|(_, hops)| hops.is_empty());
        prop_assert!(!straight || taken.is_ok(), "{:?}", taken);
        prop_assert!(taken.is_err() || std::fs::read(dir.path().join("got")).unwrap() == DOWNLOAD.as_bytes());
        prop_assert!(makers.asked.lock().unwrap().iter().any(|asked| asked.starts_with(maker.as_str())));
    }
}

#[test]
fn a_shipped_recipe_s_files_may_move_on_their_own_host_and_an_own_one_s_may_not() {
    let makers = Makers::new();
    for (origin, part) in [
        ("url", "SUMS"),
        ("url", "latest.txt"),
        ("url", "tool.tar.gz"),
        ("api", "latest"),
    ] {
        *makers.names.lock().unwrap() = ["tool.tar.gz", "SUMS"]
            .map(|name| format!("{}/maker/{name}", makers.hosts[0]))
            .into();
        *makers.leads.lock().unwrap() = vec![(part, vec![ELSEWHERE[0].into()])];
        for mine in [false, true] {
            let recipe = makers.recipe(mine, origin);
            let dir = tempfile::tempdir().unwrap();
            let taken = release(&recipe, MACHINE).and_then(|release| {
                checksum::expected(recipe.download()?, &release, release.file()?, MACHINE)?;
                release.download(release.file()?, &dir.path().join("got"), &|_, _| {}, &|| false)
            });
            assert_eq!(taken.is_err(), mine, "{origin} {part}: {taken:?}");
        }
    }
}
