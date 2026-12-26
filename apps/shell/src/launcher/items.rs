// SPDX-License-Identifier: MIT

mod agent;
mod commands;
mod windows;
pub(super) use agent::Status;

pub(super) use commands::Command;

use crate::{
    catalog::{self, AppEntry},
    model::Model,
};
use crowbar_protocol::launcher::AppOffer;
use crowbar_theme::Appearance;
use crowbar_ui::Icon;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Domain {
    App,
    Command,
    Setting,
    Agent,
    Window,
    Theme,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum ItemKind {
    App(Box<AppEntry>),
    Offer(Box<AppOffer>),
    MoreApps,
    DesktopAction {
        app: String,
        action: String,
    },
    Project {
        id: String,
        primary: String,
        icon: Icon,
        identity: Option<crowbar_protocol::lever::DirectoryIdentity>,
    },
    Command(Command),
    ProjectAction(std::sync::Arc<crate::agent::types::SavedAction>),
    Setting(&'static crowbar_protocol::settings::SettingsPageEntry),
    Applications,
    Themes,
    Tone(crowbar_theme::Appearance),
    Theme(String),
    Thread {
        id: String,
        status: Status,
        title_len: usize,
        project: Option<String>,
    },
    Ask {
        send: bool,
    },
    Window {
        address: String,
        app: Option<String>,
    },
    Workspace(i32),
    AgentWorkspace(String),
}

impl ItemKind {
    pub(super) fn waiting(&self) -> bool {
        matches!(
            self,
            Self::Thread {
                status: Status::Ask | Status::Waiting,
                ..
            }
        )
    }

    pub(super) fn opens_list(&self) -> bool {
        matches!(self, Self::Applications | Self::Themes)
    }

    pub(super) fn domain(&self) -> Domain {
        match self {
            Self::Window { .. } | Self::Workspace(_) | Self::AgentWorkspace(_) => Domain::Window,
            Self::Command(_) | Self::Applications | Self::Themes | Self::Tone(_) => Domain::Command,
            Self::Theme(_) => Domain::Theme,
            Self::App(_) | Self::Offer(_) | Self::MoreApps | Self::DesktopAction { .. } => Domain::App,
            Self::Setting(_) => Domain::Setting,
            Self::Project { .. } | Self::Thread { .. } | Self::Ask { .. } | Self::ProjectAction(_) => Domain::Agent,
        }
    }

    pub(super) fn label(&self) -> &'static str {
        match self {
            Self::Window { .. } => "Window",
            Self::Workspace(_) | Self::AgentWorkspace(_) => "Workspace",
            Self::App(_) | Self::Offer(_) => "App",
            Self::DesktopAction { .. } => "Action",
            Self::Command(_) => "Command",
            Self::Setting(_) => "Setting",
            Self::Applications | Self::MoreApps | Self::Themes => "Browse",
            Self::Theme(_) | Self::Tone(_) => "Theme",
            Self::Project { .. } => "Project",
            Self::ProjectAction(_) => "Action",
            Self::Thread { status, .. } => status.label(),
            Self::Ask { .. } => "Agent",
        }
    }

    pub(super) fn icon(&self) -> Icon {
        match self {
            Self::Window { .. } | Self::DesktopAction { .. } => Icon::Application,
            Self::Workspace(_) => Icon::Display,
            Self::AgentWorkspace(_) => Icon::PanelRight,
            Self::App(app) => app.symbol(),
            Self::Offer(offer) => catalog::symbol_named(&offer.icon),
            Self::MoreApps => Icon::Plus,
            Self::Command(command) => command.icon(),
            Self::Setting(entry) => super::settings::icon(entry.icon),
            Self::Applications => Icon::Apps,
            Self::Themes | Self::Theme(_) | Self::Tone(_) => Icon::Palette,
            Self::Project { icon, .. } => *icon,
            Self::Thread { .. } | Self::Ask { .. } | Self::ProjectAction(_) => Icon::PanelRight,
        }
    }
}

#[derive(Debug, PartialEq)]
pub(super) struct LauncherItem {
    pub(super) id: String,
    pub(super) title: String,
    pub(super) subtitle: String,
    pub(super) kind: ItemKind,
    pub(super) folded: String,
    pub(super) aliases: String,
    pub(super) metadata: String,
    /// Its accessible name says the window is the Agent's.
    pub(super) agent: bool,
}

pub(super) struct FolderMatch<'a> {
    pub(super) path: &'a str,
    pub(super) name: &'a str,
    pub(super) identity: Option<&'a crowbar_protocol::lever::DirectoryIdentity>,
}

impl LauncherItem {
    pub(super) fn new(id: String, title: String, subtitle: String, aliases: &str, kind: ItemKind) -> Self {
        let metadata = subtitle.to_lowercase();
        Self {
            id,
            folded: title.to_lowercase(),
            title,
            subtitle,
            aliases: aliases.to_lowercase(),
            metadata,
            agent: false,
            kind,
        }
    }

    fn with_metadata(mut self, text: &str) -> Self {
        self.metadata.push(' ');
        self.metadata.push_str(&text.to_lowercase());
        self
    }

    pub(super) fn matched_folders<'a>(&self, model: &'a Model, query: &str) -> Vec<FolderMatch<'a>> {
        let ItemKind::Project { id, primary, .. } = &self.kind else {
            return Vec::new();
        };
        let Some(project) = model.agent.project().get(id) else {
            return Vec::new();
        };
        if project.primary != *primary || project.folders.is_empty() {
            return Vec::new();
        }
        let text = query.to_lowercase();
        let shown = self.subtitle.to_lowercase();
        let terms: Vec<_> = text
            .split_whitespace()
            .filter(|term| !self.folded.contains(term) && !shown.contains(term))
            .collect();
        if terms.is_empty() {
            return Vec::new();
        }
        let mut matches = Vec::new();
        let mut partial = Vec::new();
        for path in &project.folders {
            let folded = path.to_lowercase();
            let folder = FolderMatch {
                path,
                name: path,
                identity: project.folder_identities.get(path),
            };
            if terms.iter().all(|term| folded.contains(term)) {
                matches.push(folder);
            } else if terms.iter().any(|term| folded.contains(term)) {
                partial.push(folder);
            }
        }
        if matches.is_empty() {
            return partial;
        }
        if let [folder] = matches.as_mut_slice()
            && let Some((_, leaf)) = folder.path.rsplit_once('/')
            && leaf.trim() == leaf
            && !leaf.contains(char::is_control)
        {
            let folded = leaf.to_lowercase();
            if terms.iter().all(|term| folded.contains(term)) {
                folder.name = leaf;
            }
        }
        matches
    }

    pub(super) fn is_titled(&self, phrase: &str) -> bool {
        self.folded == phrase || self.folded.strip_suffix(" →") == Some(phrase)
    }

    pub(super) fn app(&self) -> Option<&AppEntry> {
        match &self.kind {
            ItemKind::App(app) => Some(app),
            _ => None,
        }
    }

    pub(super) fn desktop(app: AppEntry) -> Self {
        let aliases = match app.id.as_str() {
            "foot.desktop" | "footclient.desktop" => "terminal shell console",
            "chromium.desktop" => "web browser internet",
            "com.crowbaros.Files.desktop" => "folders documents file manager",
            "com.crowbaros.StudioSettings.desktop" => "preferences configuration",
            "com.crowbaros.Editor.desktop" => "text notes",
            "com.crowbaros.Viewer.desktop" => "photos images pdf",
            _ => "",
        };
        let metadata = format!("{} {}", app.keywords, app.id);
        Self::new(
            app.id.clone(),
            app.name.clone(),
            app.description.clone(),
            aliases,
            ItemKind::App(Box::new(app)),
        )
        .with_metadata(&metadata)
    }
}

const INSTALL: &str = "Install ";

impl LauncherItem {
    fn offer(offer: &AppOffer) -> Self {
        Self::new(
            format!("crowbaros:offer/{}", offer.name),
            format!("{INSTALL}{}", offer.title),
            format!("Not installed · {}", offer.line),
            &offer.words,
            ItemKind::Offer(Box::new(offer.clone())),
        )
    }

    pub(super) fn offered(&self) -> Option<&AppOffer> {
        match &self.kind {
            ItemKind::Offer(offer) => Some(offer),
            _ => None,
        }
    }

    pub(super) fn before_name(&self) -> usize {
        self.offered().map_or(0, |_| INSTALL.len())
    }
}

type Provider = fn(&Model, &mut Vec<LauncherItem>);

fn applications(_: &Model, items: &mut Vec<LauncherItem>) {
    items.push(LauncherItem::new(
        "crowbaros:applications".into(),
        "Applications →".into(),
        "Every installed app, from A to Z".into(),
        "apps programs installed all grid",
        ItemKind::Applications,
    ));
}

fn software(model: &Model, items: &mut Vec<LauncherItem>) {
    items.extend(model.software.offers.iter().map(LauncherItem::offer));
    items.push(LauncherItem::new(
        "crowbaros:more-apps".into(),
        "Get more apps".into(),
        "Browse and install apps in Software".into(),
        "",
        ItemKind::MoreApps,
    ));
}

fn themes(model: &Model, items: &mut Vec<LauncherItem>) {
    let Some(catalog) = model.themes.as_ref().filter(|c| !c.themes.is_empty()) else {
        return;
    };
    items.push(LauncherItem::new(
        "crowbaros:themes".into(),
        "Themes →".into(),
        "Preview installed themes".into(),
        "theme themes color scheme palette appearance",
        ItemKind::Themes,
    ));
    for tone in [Appearance::Dark, Appearance::Light] {
        if catalog.themes.iter().any(|theme| theme.appearance == tone) {
            items.push(LauncherItem::new(
                format!("crowbaros:switch/{}", tone.as_str()),
                format!("Switch to {}", tone.label()),
                String::new(),
                "theme themes",
                ItemKind::Tone(tone),
            ));
        }
    }
    items.extend(catalog.themes.iter().map(|theme| {
        LauncherItem::new(
            format!("crowbaros:theme/{}", theme.id),
            theme.name.clone(),
            theme.appearance.label().into(),
            &theme.id,
            ItemKind::Theme(theme.id.clone()),
        )
    }));
}

const PROVIDERS: &[Provider] = &[
    applications,
    software,
    projects,
    commands::provide,
    settings,
    agent::threads,
    agent::scripts,
    windows::provide,
    themes,
];

pub(super) fn entries(apps: Vec<AppEntry>, model: &Model) -> Vec<LauncherItem> {
    let mut items = Vec::with_capacity(apps.len());
    for app in apps {
        for action in &app.actions {
            items.push(LauncherItem::new(
                format!("crowbaros:action/{}/{}", app.id, action.id),
                format!("{} › {}", app.name, action.name),
                String::new(),
                &action.id,
                ItemKind::DesktopAction {
                    app: app.id.clone(),
                    action: action.id.clone(),
                },
            ));
        }
        items.push(LauncherItem::desktop(app));
    }
    for provide in PROVIDERS {
        provide(model, &mut items);
    }
    items.push(agent::ask(model));
    items
}

fn projects(model: &Model, items: &mut Vec<LauncherItem>) {
    let projects = &model.agent.project().saved;
    items.extend(projects.iter().map(|project| {
        LauncherItem::new(
            format!("crowbaros:project/{}", project.id),
            crate::drawer::rows::project_name(project, projects),
            format!("Project · {}", project.primary),
            &format!(
                "project {}",
                project
                    .folders
                    .iter()
                    .filter_map(|folder| std::path::Path::new(folder).file_name()?.to_str())
                    .collect::<Vec<_>>()
                    .join(" ")
            ),
            ItemKind::Project {
                id: project.id.clone(),
                primary: project.primary.clone(),
                identity: project.folder_identities.get(&project.primary).cloned(),
                icon: catalog::project_icon(&project.icon),
            },
        )
        .with_metadata(&project.folders.join(" "))
    }));
}

fn settings(_: &Model, items: &mut Vec<LauncherItem>) {
    items.extend(super::settings::pages().map(|entry| {
        LauncherItem::new(
            entry.uri.to_owned(),
            entry.title.to_owned(),
            entry.subtitle(),
            &entry.aliases_text(),
            ItemKind::Setting(entry),
        )
    }));
}
