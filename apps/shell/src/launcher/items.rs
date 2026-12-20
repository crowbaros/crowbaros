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
    ProjectAction(std::sync::Arc<crate::agent::transport::SavedAction>),
    Setting(&'static crowbar_protocol::settings::SettingsPageEntry),
    Themes,
    Tone(crowbar_theme::Appearance),
    Theme(String),
    Thread {
        id: String,
        status: Status,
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

    pub(super) fn domain(&self) -> Domain {
        match self {
            Self::Window { .. } | Self::Workspace(_) | Self::AgentWorkspace(_) => Domain::Window,
            Self::Command(_) | Self::Themes | Self::Tone(_) => Domain::Command,
            Self::Theme(_) => Domain::Theme,
            Self::App(_) | Self::DesktopAction { .. } => Domain::App,
            Self::Setting(_) => Domain::Setting,
            Self::Project { .. } | Self::Thread { .. } | Self::Ask { .. } | Self::ProjectAction(_) => Domain::Agent,
        }
    }

    pub(super) fn label(&self) -> &'static str {
        match self {
            Self::Window { .. } => "Window",
            Self::Workspace(_) | Self::AgentWorkspace(_) => "Workspace",
            Self::App(_) => "App",
            Self::DesktopAction { .. } => "Action",
            Self::Command(_) => "Command",
            Self::Setting(_) => "Setting",
            Self::Themes => "Browse",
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
            Self::App(app) => app.builtin_icon().unwrap_or(Icon::Application),
            Self::Command(command) => command.icon(),
            Self::Setting(entry) => super::settings::icon(entry.icon),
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
            kind,
        }
    }

    fn with_metadata(mut self, text: &str) -> Self {
        self.metadata.push(' ');
        self.metadata.push_str(&text.to_lowercase());
        self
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

type Provider = fn(&Model, &mut Vec<LauncherItem>);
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
    items.extend(super::settings::pages().iter().map(|entry| {
        LauncherItem::new(
            entry.uri.to_owned(),
            entry.title.to_owned(),
            entry.subtitle(),
            &entry.aliases_text(),
            ItemKind::Setting(entry),
        )
    }));
}
