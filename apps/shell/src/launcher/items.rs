// SPDX-License-Identifier: MIT

mod windows;

use crate::{
    catalog::{self, AppEntry},
    model::Model,
};
use crowbar_ui::Icon;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Domain {
    App,
    Command,
    Setting,
    Agent,
    Window,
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
    Screenshot,
    Setting(&'static crowbar_protocol::settings::SettingsPageEntry),
    WaitingThread(String),
    Window {
        address: String,
        app: Option<String>,
    },
    Workspace(i32),
    AgentWorkspace(String),
}

impl ItemKind {
    pub(super) fn domain(&self) -> Domain {
        match self {
            Self::Window { .. } | Self::Workspace(_) | Self::AgentWorkspace(_) => Domain::Window,
            Self::App(_) | Self::DesktopAction { .. } => Domain::App,
            Self::Screenshot => Domain::Command,
            Self::Setting(_) => Domain::Setting,
            Self::Project { .. } | Self::WaitingThread(_) => Domain::Agent,
        }
    }

    pub(super) fn label(&self) -> &'static str {
        match self {
            Self::Window { .. } => "Window",
            Self::Workspace(_) | Self::AgentWorkspace(_) => "Workspace",
            Self::App(_) => "App",
            Self::DesktopAction { .. } => "Action",
            Self::Screenshot => "Command",
            Self::Setting(_) => "Setting",
            Self::Project { .. } => "Project",
            Self::WaitingThread(_) => "Waiting",
        }
    }

    pub(super) fn icon(&self) -> Icon {
        match self {
            Self::Window { .. } | Self::DesktopAction { .. } => Icon::Application,
            Self::Workspace(_) => Icon::Display,
            Self::AgentWorkspace(_) => Icon::PanelRight,
            Self::App(app) => app.builtin_icon().unwrap_or(Icon::Application),
            Self::Screenshot => Icon::Display,
            Self::Setting(entry) => super::settings::icon(entry.icon),
            Self::Project { icon, .. } => *icon,
            Self::WaitingThread(_) => Icon::PanelRight,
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
const PROVIDERS: &[Provider] = &[projects, commands, settings, waiting, windows::provide];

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
    items
}

fn projects(model: &Model, items: &mut Vec<LauncherItem>) {
    let projects = &model.agent.project().saved;
    items.extend(projects.iter().map(|project| {
        LauncherItem::new(
            format!("crowbaros:project/{}", project.id),
            crate::drawer::rows::project_name(project, projects),
            format!("Project · {}", project.primary),
            "project",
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

fn commands(_: &Model, items: &mut Vec<LauncherItem>) {
    items.push(LauncherItem::new(
        "crowbaros:screenshot".into(),
        "Screenshot".into(),
        "Capture and edit a region, window, or display".into(),
        "print screen capture annotate redact snip",
        ItemKind::Screenshot,
    ));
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

fn waiting(model: &Model, items: &mut Vec<LauncherItem>) {
    let state = model.agent.state();
    let mut seen = std::collections::HashSet::new();
    for id in state.ask_threads().iter().chain(state.waiting_threads()) {
        if !seen.insert(id) {
            continue;
        }
        let title = state
            .threads()
            .iter()
            .find(|t| t.thread == *id)
            .map(|t| t.title.trim())
            .filter(|title| !title.is_empty())
            .unwrap_or(id);
        items.push(LauncherItem::new(
            format!("crowbaros:thread/{id}"),
            title.to_owned(),
            "Agent · Waiting for you".into(),
            "request",
            ItemKind::WaitingThread(id.clone()),
        ));
    }
}
