// SPDX-License-Identifier: MIT

use super::packaged::apps_of;
use super::{MB, catalog, own_recipe, own_website};
use crate::model::item::{AppItem, From, ItemId, Mine};
use crate::model::page::{Details, PackageDetails, WebDetails};
use crate::model::shelf::VoidRow;
use crowbar_actions::software::SoftwarePackage;
use crowbar_actions::vendor_apps::recipe::{AppKind, TakenFrom};
use crowbar_actions::vendor_apps::{
    Held, HeldBy, VendorAppDetails, VendorAppKeeps, VendorAppProcess, VendorAppRelease, VendorAppSetup,
};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::LazyLock;

const LATEST: [(&str, &str, u64); 9] = [
    ("firefox", "162.0.2", 99),
    ("google-chrome", "159.0.8154.112", 152),
    ("obsidian", "1.16.2", 135),
    ("ghostty", "1.4.0", 49),
    ("signal", "8.39.1", 132),
    ("slack", "4.53.304", 97),
    ("spotify", "1.3.4.258", 179),
    ("tailscale", "1.106.4", 19),
    ("zed", "1.33.0", 99),
];

const LOCALSEND: &str = r#"description = "Send files to nearby devices"
format = "appimage"
updates_itself = false

[origin]
github = "localsend/localsend"

[checksum]
source = "github-digest"
"#;

/// What the page of an app or a package says.
pub fn details(id: &ItemId) -> Option<Details> {
    details_from(id, Path::new(""))
}

/// The same with the icons of the apps in a package in `icons`.
pub fn details_from(id: &ItemId, icons: &Path) -> Option<Details> {
    match id {
        ItemId::App(_) => {
            let known = catalog(Path::new("")).into_iter().chain([own_recipe(), own_website()]);
            let item = known.into_iter().find(|app| app.id == *id)?;
            Some(match &item.from {
                From::Web(place) => Details::Web(Box::new(WebDetails {
                    app: website(&item, place),
                    browser: Some("Chromium".into()),
                })),
                _ => Details::App(Box::new(app(&item))),
            })
        }
        ItemId::Package(name) => Some(Details::Package(Box::new(package(name, icons)?))),
        ItemId::Website(_) => None,
    }
}

fn from(address: &str) -> TakenFrom {
    TakenFrom {
        address: address.into(),
        ..TakenFrom::default()
    }
}

/// What is told of `LocalSend` from a site many share, with commands of its
/// recipe's own.
pub fn from_a_shared_site() -> Details {
    let place = TakenFrom {
        checksum: Some("https://gitlab.example.org/localsend/checksums/-/raw/main".into()),
        redirects: vec!["cdn.example.org".into()],
        ..from("https://gitlab.example.org/another-person/localsend/-/package_files/downloads/linux/stable/1.18.0")
    };
    of_the_own_recipe(|app| {
        app.commands = vec![
            "bin/localsend setup --yes".into(),
            "localsend register --server https://example.org/a-long-address/that/does/not/fit --name 'My desk'".into(),
        ];
        app.commands_added = vec!["localsend".into(), "localsend-send".into()];
        if let Some(latest) = &mut app.latest {
            latest.checksum_source = "the file SHA256SUMS".into();
            latest.taken_from = Some(place.clone());
        }
        app.taken_from = Some(place);
    })
}

/// What is told of an installed `LocalSend` whose recipe is another one now.
pub fn with_a_changed_recipe() -> Details {
    of_the_own_recipe(|app| {
        app.installed = true;
        app.version = Some("1.17.0".into());
        let taken_from = TakenFrom {
            file: Some("https://files.example.net/localsend/1.18.0/localsend.tar.gz".into()),
            ..from("https://downloads.example.org/another-maker/localsend/linux.json")
        };
        if let Some(latest) = &mut app.latest {
            latest.checksum_source = "the SHA-512 the manifest gives the file".into();
            latest.taken_from = Some(taken_from.clone());
        }
        app.commands = vec!["bin/localsend setup --yes".into()];
        app.commands_added = vec!["localsend".into()];
        app.held = Some(Held {
            why: HeldBy::RecipeChanged,
            taken_from,
        });
    })
}

/// What is told of an installed `LocalSend` whose release has its file in
/// another place now.
pub fn with_a_moved_release() -> Details {
    let place = |file: &str| TakenFrom {
        file: Some(file.into()),
        ..from("https://downloads.example.org/localsend/linux.json")
    };
    of_the_own_recipe(|app| {
        app.installed = true;
        app.version = Some("1.17.0".into());
        app.taken_from = Some(place("https://files.example.org/localsend/1.17.0/localsend.tar.gz"));
        app.commands_added = vec!["localsend".into()];
        let taken_from = place("https://files.example.net/uploads/localsend-1.18.0.tar.gz");
        if let Some(latest) = &mut app.latest {
            latest.checksum_source = "the SHA-512 the manifest gives the file".into();
            latest.taken_from = Some(taken_from.clone());
        }
        app.held = Some(Held {
            why: HeldBy::ReleaseMoved,
            taken_from,
        });
    })
}

fn of_the_own_recipe(change: impl FnOnce(&mut VendorAppDetails)) -> Details {
    let mut told = app(&own_recipe());
    change(&mut told);
    Details::App(Box::new(told))
}

fn package(name: &str, icons: &Path) -> Option<PackageDetails> {
    static VOID: LazyLock<Vec<VoidRow>> = LazyLock::new(super::void);
    let row = VOID.iter().find(|row| row.name == name)?.clone();
    let (app, other_apps) = apps_of(name, icons);
    let is_there = super::packages().rows.iter().any(|there| there.name == name);
    let details = PackageDetails {
        package: SoftwarePackage {
            name: row.name,
            description: row.line,
            installed: false,
            installed_version: None,
            version: row.version,
            installed_size: Some("12MB".into()),
            download_size: Some("4MB".into()),
            license: Some("GPL-3.0-or-later".into()),
            homepage: None,
            repository: None,
            architecture: None,
            incomplete: false,
            app,
            other_apps,
        },
        download: Some(4 * MB),
        also: Vec::new(),
        opens: Vec::new(),
    };
    Some(if is_there { once_added(details) } else { details })
}

pub(super) fn once_added(details: PackageDetails) -> PackageDetails {
    let version = details.package.version.clone();
    let apps = details
        .package
        .app
        .as_deref()
        .into_iter()
        .chain(&details.package.other_apps);
    PackageDetails {
        opens: apps.map(|app| app.entry.clone()).collect(),
        package: SoftwarePackage {
            installed: true,
            installed_version: Some(version),
            ..details.package
        },
        ..details
    }
}

fn website(item: &AppItem, place: &str) -> VendorAppDetails {
    let in_calls = ["discord", "microsoft-teams", "zoom"].contains(&item.id.name());
    let note = in_calls.then(|| "Screen sharing in calls doesn't work on CrowbarOS yet.".into());
    let address = format!("https://{place}/");
    VendorAppDetails {
        kind: AppKind::Web,
        about: None,
        notes: note.into_iter().collect(),
        format: None,
        updates_itself: None,
        toml: Some(format!(
            "description = {:?}\n\n[web]\naddress = {address:?}\n",
            item.line
        )),
        origin: Some(place.into()),
        address: Some(address),
        ..app(item)
    }
}

fn of_void(app: &mut VendorAppDetails, item: &AppItem) {
    let is_tailscale = app.name == "tailscale";
    let services = Vec::from_iter(is_tailscale.then(|| String::from("tailscaled")));
    app.kind = AppKind::Void;
    app.origin = Some("Void".into());
    app.format = None;
    app.updates_itself = None;
    app.next.clone_from(&item.next);
    app.entry = (!is_tailscale).then(|| format!("{}.desktop", app.name));
    app.needs_root = true;
    app.root_packages.clone_from(&item.packages);
    app.setup = Some(VendorAppSetup {
        services: services.clone(),
        turns_off: if app.installed { services } else { Vec::new() },
        stays: is_tailscale.then(|| "This machine's sign-in stays, in /var/lib/tailscale.".into()),
        ..VendorAppSetup::default()
    });
    if app.installed {
        app.removes_packages.clone_from(&item.packages);
    } else {
        app.missing_packages.clone_from(&item.packages);
    }
}

fn app(item: &AppItem) -> VendorAppDetails {
    let name = item.id.name();
    let own = item.mine != Mine::No;
    let latest = LATEST.iter().find(|(latest, ..)| *latest == name);
    let mut app = VendorAppDetails {
        name: name.into(),
        title: item.name.clone(),
        description: item.line.clone(),
        kind: AppKind::Download,
        address: None,
        taken_from: None,
        commands: Vec::new(),
        commands_added: Vec::new(),
        held: None,
        group: item.group,
        maker: match &item.from {
            From::Maker(maker) => Some(maker.clone()),
            From::Place(_) | From::Void | From::Web(_) => None,
        },
        about: Some(format!("{}.", item.line)),
        notes: Vec::new(),
        homepage: None,
        format: Some("deb".into()),
        updates_itself: Some(false),
        needs_root: false,
        source: if own { "person" } else { "shipped" }.into(),
        replaces_shipped: false,
        recipe_path: None,
        recipe_error: None,
        toml: None,
        origin: Some(format!("https://downloads.example.org/{name}")),
        entry: Some(format!("{name}.desktop")),
        installed: item.is_installed(),
        version: None,
        version_error: None,
        running: Vec::new(),
        installed_path: None,
        links: BTreeMap::new(),
        creates: Vec::new(),
        root_packages: Vec::new(),
        root_install: Vec::new(),
        root_remove: Vec::new(),
        system: None,
        missing_packages: Vec::new(),
        missing_packages_bytes: None,
        removes_packages: Vec::new(),
        removes_packages_error: None,
        keeps: Vec::new(),
        trash_error: None,
        trash_waits_for: Vec::new(),
        work: Vec::new(),
        holds: None,
        latest: latest.map(|(_, release, megabytes)| VendorAppRelease {
            release: (*release).into(),
            bytes: Some(megabytes * MB),
            checksum_source: "the maker's own index".into(),
            taken_from: None,
            id: Some("3".repeat(64)),
        }),
        latest_error: None,
        setup: None,
        next: None,
    };
    if item.from == From::Void {
        of_void(&mut app, item);
    }
    match name {
        "tailscale" => {
            app.about =
                Some("Connects your machines over a private network, so you can reach them wherever you are.".into());
        }
        "spotify" => {
            let adds = ["libayatana-appindicator", "libayatana-indicator"].map(String::from);
            app.about = Some(
                "Stream music and podcasts, and control playback on your other devices. You sign in the first time you open it."
                    .into(),
            );
            app.origin = Some("https://repository.spotify.com (spotify-client)".into());
            app.root_packages = adds.to_vec();
            app.missing_packages = adds.to_vec();
            app.missing_packages_bytes = Some(200_000);
            app.needs_root = true;
        }
        "google-chrome" => {
            app.version = Some("158.0.8104.71".into());
            app.running = vec![VendorAppProcess {
                pid: 7,
                command: "google-chrome".into(),
            }];
            app.trash_waits_for.clone_from(&app.running);
            app.holds = Some("bookmarks, history and saved passwords on this machine".into());
            app.keeps = vec![VendorAppKeeps {
                path: ".config/google-chrome".into(),
                bytes: Some(1_800 * MB),
                used_by: Vec::new(),
            }];
        }
        "localsend" => {
            app.about = None;
            app.origin = Some("github:localsend/localsend".into());
            app.taken_from = Some(from("https://github.com/localsend/localsend"));
            app.toml = Some(LOCALSEND.into());
            app.latest = Some(VendorAppRelease {
                release: "1.18.0".into(),
                bytes: None,
                checksum_source: "GitHub's checksum for the file".into(),
                taken_from: app.taken_from.clone(),
                id: Some("2".repeat(64)),
            });
        }
        _ => {}
    }
    app
}
