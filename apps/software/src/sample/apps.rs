// SPDX-License-Identifier: MIT

use super::MB;
use super::packaged::apps_of;
use crate::model::item::{AppItem, From, IconRef, ItemId, Mine, Picture, State, Symbol};
use crate::model::shelf::{InstalledApp, InstalledPackages, VoidRow};
use crate::model::system::{SystemRow, Why};
use crowbar_actions::job::NextStep;
use crowbar_actions::vendor_apps::recipe::Group::{self, Browsers, Chat, Create, Develop, Services, Work};
use std::collections::HashMap;
use std::path::Path;

const VOID: &str = "Void";
const WEB: &str = "web";

struct Known {
    name: &'static str,
    title: &'static str,
    line: &'static str,
    group: Group,
    from: &'static str,
    icon: &'static str,
}

const fn known(
    name: &'static str,
    title: &'static str,
    line: &'static str,
    group: Group,
    from: &'static str,
    icon: &'static str,
) -> Known {
    Known {
        name,
        title,
        line,
        group,
        from,
        icon,
    }
}

const APPS: [Known; 32] = [
    known(
        "blender",
        "Blender",
        "3D modelling and animation",
        Create,
        VOID,
        "blender",
    ),
    known(
        "brave-browser",
        "Brave",
        "Browser with ads and trackers blocked",
        Browsers,
        "Brave",
        "brave",
    ),
    known("chatgpt", "ChatGPT", "OpenAI's assistant", Develop, "OpenAI", "chatgpt"),
    known(
        "claude-desktop",
        "Claude Desktop",
        "Anthropic's assistant",
        Develop,
        "Anthropic",
        "claude-ai",
    ),
    known(
        "discord",
        "Discord",
        "Voice, video and text communities",
        Chat,
        WEB,
        "discord",
    ),
    known(
        "docker",
        "Docker",
        "Run software in containers",
        Develop,
        VOID,
        "docker",
    ),
    known("figma", "Figma", "Interface design in the browser", Work, WEB, "figma"),
    known("firefox", "Firefox", "Mozilla's web browser", Browsers, VOID, "firefox"),
    known("ghostty", "Ghostty", "Fast terminal", Develop, "pkgforge", "ghostty"),
    known("gimp", "GIMP", "Photo and image editing", Create, VOID, "gimp"),
    known(
        "google-chrome",
        "Google Chrome",
        "Google's web browser",
        Browsers,
        "Google",
        "google-chrome",
    ),
    known("kdenlive", "Kdenlive", "Video editing", Create, VOID, "si-kdenlive"),
    known(
        "libreoffice",
        "LibreOffice",
        "Documents, spreadsheets and slides",
        Work,
        VOID,
        "libreoffice",
    ),
    known("linear", "Linear", "Issues and project planning", Work, WEB, "linear"),
    known(
        "microsoft-edge",
        "Microsoft Edge",
        "Microsoft's web browser",
        Browsers,
        "Microsoft",
        "microsoft-edge",
    ),
    known(
        "microsoft-teams",
        "Microsoft Teams",
        "Meetings and chat for work",
        Chat,
        WEB,
        "microsoft-teams",
    ),
    known("notion", "Notion", "Notes, docs and team projects", Work, WEB, "notion"),
    known(
        "obsidian",
        "Obsidian",
        "Notes kept as plain files",
        Work,
        "Obsidian",
        "obsidian",
    ),
    known(
        "ollama",
        "Ollama",
        "Run AI models on this machine",
        Services,
        "Ollama",
        "ollama",
    ),
    known("signal", "Signal", "Private messages and calls", Chat, VOID, "signal"),
    known("slack", "Slack", "Team messages and channels", Chat, "Slack", "slack"),
    known("spotify", "Spotify", "Music and podcasts", Create, "Spotify", "spotify"),
    known(
        "syncthing",
        "Syncthing",
        "Keep folders in sync between machines",
        Services,
        VOID,
        "syncthing",
    ),
    known(
        "tailscale",
        "Tailscale",
        "Reach your own machines from anywhere",
        Services,
        VOID,
        "tailscale",
    ),
    known(
        "telegram",
        "Telegram",
        "Fast messages across devices",
        Chat,
        VOID,
        "telegram",
    ),
    known("todoist", "Todoist", "To-do lists and reminders", Work, WEB, "todoist"),
    known(
        "vscode",
        "Visual Studio Code",
        "Microsoft's code editor",
        Develop,
        "Microsoft",
        "vscode",
    ),
    known(
        "vivaldi",
        "Vivaldi",
        "Browser with a lot to customize",
        Browsers,
        VOID,
        "vivaldi",
    ),
    known(
        "whatsapp",
        "WhatsApp",
        "Messages linked to your phone",
        Chat,
        WEB,
        "whatsapp",
    ),
    known("zed", "Zed", "Fast code editor", Develop, "Zed", "si-zedindustries"),
    known(
        "zen",
        "Zen",
        "Firefox-based browser with side tabs",
        Browsers,
        "Zen",
        "zen-browser",
    ),
    known("zoom", "Zoom", "Video meetings", Chat, WEB, "zoom"),
];

const PLATED: [&str; 9] = [
    "chatgpt",
    "docker",
    "kdenlive",
    "linear",
    "notion",
    "ollama",
    "tailscale",
    "zed",
    "zen",
];

const HOSTS: [(&str, &str); 8] = [
    ("discord", "discord.com"),
    ("figma", "www.figma.com"),
    ("linear", "linear.app"),
    ("microsoft-teams", "teams.microsoft.com"),
    ("notion", "app.notion.com"),
    ("todoist", "app.todoist.com"),
    ("whatsapp", "web.whatsapp.com"),
    ("zoom", "app.zoom.us"),
];

const NEEDED_BY_SPOTIFY: [&str; 2] = ["libayatana-appindicator", "libayatana-indicator"];

const IN_VOID: [(&str, &str); 1] = [("signal", "Signal-Desktop")];

const INSTALLED: [(&str, Option<(&str, u64)>); 5] = [
    ("ghostty", Some(("1.3.1", 49 * MB))),
    ("google-chrome", Some(("158.0.8104.71", 470 * MB))),
    ("linear", None),
    ("obsidian", Some(("1.16.1", 135 * MB))),
    ("signal", Some(("8.38.0", 369 * MB))),
];

/// The catalog. Each icon is a file of `icons`, or the symbol where that
/// folder has none.
pub fn catalog(icons: &Path) -> Vec<AppItem> {
    APPS.iter().map(|app| app.item(icons)).collect()
}

impl Known {
    fn host(&self) -> &'static str {
        let of_it = HOSTS.iter().find(|(name, _)| *name == self.name);
        of_it.map_or("", |(_, host)| host)
    }

    fn item(&self, icons: &Path) -> AppItem {
        let file = ["svg", "png"]
            .iter()
            .flat_map(|kind| [self.icon, self.name].map(|name| icons.join(format!("{name}.{kind}"))))
            .find(|file| file.is_file());
        let is_there = INSTALLED.iter().any(|(name, ..)| *name == self.name);
        AppItem {
            id: ItemId::App(self.name.into()),
            name: self.title.into(),
            line: self.line.into(),
            from: match self.from {
                VOID => From::Void,
                WEB => From::Web(self.host().into()),
                maker => From::Maker(maker.into()),
            },
            group: Some(self.group),
            words: Vec::new(),
            icon: IconRef {
                picture: file.map(|path| Picture::File {
                    path,
                    plate: PLATED.contains(&self.name),
                }),
                ..IconRef::symbol(if self.from == WEB { Symbol::Website } else { Symbol::App })
            },
            mine: Mine::No,
            state: if is_there {
                State::Installed
            } else {
                State::NotInstalled
            },
            needed_by: Vec::new(),
            version: None,
            bytes: None,
            opens: is_there.then(|| format!("{}.desktop", self.name)),
            revision: Some("0".repeat(64)),
            next: (self.name == "tailscale").then(|| NextStep {
                label: "Sign in".into(),
                says: "One step left. Sign in to add this machine to your network.".into(),
            }),
            packages: if self.from == VOID {
                let named = IN_VOID.iter().find(|(app, _)| *app == self.name);
                vec![named.map_or(self.name, |(_, package)| package).into()]
            } else {
                Vec::new()
            },
            needs: if self.name == "spotify" {
                NEEDED_BY_SPOTIFY.map(String::from).into()
            } else {
                Vec::new()
            },
            has_root_change_files: false,
            thread: None,
        }
    }
}

/// `LocalSend`, from a recipe of the person's own.
pub fn own_recipe() -> AppItem {
    AppItem {
        id: ItemId::App("localsend".into()),
        name: "LocalSend".into(),
        line: "Send files to nearby devices".into(),
        from: From::Place("github.com/localsend/localsend".into()),
        group: None,
        words: Vec::new(),
        icon: IconRef::symbol(Symbol::App),
        mine: Mine::Own {
            replaces_shipped: false,
        },
        state: State::NotInstalled,
        needed_by: Vec::new(),
        version: None,
        bytes: None,
        opens: None,
        revision: Some("1".repeat(64)),
        next: None,
        packages: Vec::new(),
        needs: Vec::new(),
        has_root_change_files: false,
        thread: None,
    }
}

/// `LocalSend`, from a recipe the Agent saved.
pub fn found_by_the_agent() -> AppItem {
    AppItem {
        thread: Some("t-0123456789ab".into()),
        ..own_recipe()
    }
}

/// `Hacker News`, a website the person added.
pub fn own_website() -> AppItem {
    AppItem {
        id: ItemId::App("website-news.ycombinator.com".into()),
        name: "Hacker News".into(),
        line: "Website at news.ycombinator.com".into(),
        from: From::Web("news.ycombinator.com".into()),
        icon: IconRef::symbol(Symbol::Website),
        state: State::Installed,
        opens: Some("website-news.ycombinator.com.desktop".into()),
        ..own_recipe()
    }
}

pub fn installed() -> Vec<InstalledApp> {
    INSTALLED
        .iter()
        .map(|(name, measured)| InstalledApp {
            name: (*name).into(),
            version: measured.map(|(version, _)| version.into()),
            bytes: measured.map(|(_, bytes)| bytes),
            setup_unfinished: false,
        })
        .collect()
}

const PACKAGES: [(&str, &str, Why); 18] = [
    (
        "acl-2.4.0_1",
        "Access Control List filesystem support",
        Why::NeededByOthers,
    ),
    (
        "alsa-lib-1.2.16.1_1",
        "Advanced Linux Sound Architecture (ALSA) library",
        Why::NeededByOthers,
    ),
    (
        "atk-2.56.5_1",
        "Set of interfaces for accessibility",
        Why::NeededByOthers,
    ),
    (
        "attr-2.6.0_1",
        "Extended attribute support library for ACL support",
        Why::NeededByOthers,
    ),
    ("btrfs-progs-7.3_1", "Btrfs filesystem utilities", Why::PartOfCrowbar),
    ("chromium-159.0.8154.58_1", "Web browser", Why::PartOfCrowbar),
    ("git-2.56.1_1", "Git Tree History Storage Tool", Why::PartOfCrowbar),
    ("htop-3.4.1_1", "Interactive process viewer", Why::PartOfCrowbar),
    ("krita-6.0.5.1_1", "Painting and image editing program", Why::Added),
    (
        "LuaJIT-2.1.1785192264_1",
        "Just-In-Time Compiler for Lua",
        Why::NeededByOthers,
    ),
    (
        "mesa-26.2.8_2",
        "Open source implementation of OpenGL and Vulkan",
        Why::NeededByOthers,
    ),
    (
        "mpv-0.42.0_3",
        "Video player based on MPlayer/mplayer2",
        Why::PartOfCrowbar,
    ),
    ("nvidia-620.85.02_1", "NVIDIA drivers for linux", Why::PartOfCrowbar),
    ("openssh-10.6p2_1", "OpenSSH client and server", Why::PartOfCrowbar),
    (
        "pipewire-1.6.12_2",
        "Server and user space API for multimedia pipelines",
        Why::PartOfCrowbar,
    ),
    (
        "python3-3.14.10_1",
        "Python programming language (3.14 series)",
        Why::PartOfCrowbar,
    ),
    (
        "SDL2-2.32.10_1",
        "Simple DirectMedia Layer (version 2)",
        Why::NeededByOthers,
    ),
    (
        "Signal-Desktop-8.39.1_1",
        "Signal Private Messenger for Linux",
        Why::Added,
    ),
];

const ONLY_IN_VOID: [(&str, &str); 10] = [
    (
        "budgie-desktop-10.9.4_1",
        "Modern desktop environment from the Solus Project",
    ),
    ("calibre-9.14.0_2", "Ebook management application"),
    ("cups-2.4.21_1", "Common Unix Printing System"),
    ("inkscape-1.4.3_10", "Vector-based drawing program"),
    ("ncspot-1.5.0_1", "Terminal Spotify client"),
    ("notion-4.0.4_1", "Tabbed, tiling window manager"),
    (
        "puzzles-20260410.06e37f1_1",
        "Simon Tatham's Portable Puzzle Collection",
    ),
    ("spotifyd-0.4.2_1", "Spotify daemon"),
    ("spotify-player-0.25.2_1", "Spotify player for the terminal"),
    ("todoist-0.25.0_1", "Todoist CLI Client"),
];

const HOW_MANY_DRAWN: usize = PACKAGES.len() + ONLY_IN_VOID.len();
const HOW_MANY_INSTALLED: usize = 605;
const HOW_MANY_IN_VOID: usize = 14_917;

fn filler(from: usize, to: usize) -> impl Iterator<Item = String> {
    (from..to).map(|at| format!("zz-library-{at:05}"))
}

fn split(package: &str) -> (String, &str) {
    let (name, version) = package.rsplit_once('-').unwrap_or((package, ""));
    (name.into(), version)
}

/// The installed packages, with made-up ones after the drawn ones up to the
/// number in the pictures.
pub fn packages() -> InstalledPackages {
    let row = |name: String, version: &str, line: &str, why| SystemRow {
        name,
        version: version.into(),
        line: line.into(),
        why,
        needed_by: match why {
            Why::NeededByOthers => vec!["mpv".into()],
            _ => Vec::new(),
        },
        unfinished: None,
        bytes: Some(3 * MB),
    };
    let drawn = PACKAGES.iter().map(|(package, line, why)| {
        let (name, version) = split(package);
        row(name, version, line, *why)
    });
    let rest = filler(HOW_MANY_DRAWN, HOW_MANY_INSTALLED + ONLY_IN_VOID.len())
        .map(|name| row(name, "1.0_1", "Shared library", Why::NeededByOthers));
    let rows: Vec<_> = drawn.chain(rest).collect();
    InstalledPackages {
        named: named(&rows, Path::new("")),
        rows,
        apps: Vec::new(),
    }
}

fn named(rows: &[SystemRow], icons: &Path) -> HashMap<String, VoidRow> {
    let rows = rows
        .iter()
        .map(|row| of_void(row.name.clone(), &row.version, &row.line, icons));
    let with_apps = rows.filter(VoidRow::has_apps);
    with_apps.map(|row| (row.name.clone(), row)).collect()
}

fn of_void(name: String, version: &str, line: &str, icons: &Path) -> VoidRow {
    let (app, others) = apps_of(&name, icons);
    let others = others.into_iter().map(|app| app.name).collect();
    VoidRow::new(name, version.into(), line.into()).with_apps(app, others)
}

/// The installed packages once the person added these of Void's too, each with
/// its launcher entries.
pub fn packages_with(added: &[&str], icons: &Path) -> InstalledPackages {
    let mut there = packages();
    there.rows.retain(|row| !added.contains(&row.name.as_str()));
    let of_void = void_from(icons);
    for row in of_void.iter().filter(|row| added.contains(&row.name.as_str())) {
        let app = AppItem {
            state: State::Installed,
            bytes: Some(3 * MB),
            ..row.item()
        };
        there.rows.push(SystemRow {
            name: row.name.clone(),
            version: row.version.clone(),
            line: row.line.clone(),
            why: Why::Added,
            needed_by: Vec::new(),
            unfinished: None,
            bytes: app.bytes,
        });
        let opens = apps_of(&row.name, icons).0.map(|app| app.entry);
        there.apps.push(AppItem { opens, ..app });
    }
    there.rows.sort_by_key(|row| row.name.to_lowercase());
    there.named = named(&there.rows, icons);
    there
}

/// Void's index, filled up in the same way.
pub fn void() -> Vec<VoidRow> {
    void_from(Path::new(""))
}

/// The same index with the icons of its apps in `icons`.
pub fn void_from(icons: &Path) -> Vec<VoidRow> {
    let row = |name: String, version: &str, line: &str| of_void(name, version, line, icons);
    let there = PACKAGES.iter().map(|(package, line, _)| (*package, *line));
    let mut drawn: Vec<_> = there
        .chain(ONLY_IN_VOID)
        .map(|(package, line)| {
            let (name, version) = split(package);
            row(name, version, line)
        })
        .collect();
    drawn.sort_by_key(|row| row.name.to_lowercase());
    let made_up = filler(HOW_MANY_DRAWN, HOW_MANY_IN_VOID).map(|name| row(name, "1.0_1", "Shared library"));
    drawn.extend(made_up);
    drawn
}
