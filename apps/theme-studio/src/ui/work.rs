// SPDX-License-Identifier: MIT

use super::{Opened, PathBuf, Pick, StudioControl as Control, WorkingTheme};
use crowbar_actions::{
    ActionError, ErrorKind,
    appearance::{
        AppearancePaths, SaveResult, install,
        library::{self, LibraryTheme, ThemeOrigin},
    },
};

pub(super) enum Proceed {
    Run(Job),
    Generate,
}

pub(super) struct Decision {
    pub(super) question: String,
    pub(super) detail: String,
    pub(super) label: &'static str,
    pub(super) proceed: Proceed,
    pub(super) back: Control,
}

impl Decision {
    pub(super) fn in_library(&self) -> bool {
        matches!(self.back, Control::Install)
    }

    fn install(review: install::LocalReview, open: bool) -> Self {
        let release = review.release();
        let primary = &release.variants[&release.default_variant];
        let version = release.version.as_deref().unwrap_or("v1");
        let variants = release
            .variants
            .values()
            .map(|t| t.id.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let digest = release
            .sha256
            .as_bytes()
            .chunks(8)
            .map(String::from_utf8_lossy)
            .collect::<Vec<_>>()
            .join(" ");
        let wallpapers = primary.backgrounds.len();
        let warnings = review.warnings();
        let plural = |count| if count == 1 { "" } else { "s" };
        let detail = format!(
            "Desktop unchanged. {version} · Default {} · {wallpapers} wallpaper{} · {warnings} readability warning{}\nCatalog IDs · {variants}\nSHA-256 · {digest}",
            primary.id,
            plural(wallpapers),
            plural(warnings)
        );
        let name = review.name();
        let (question, detail) = if let Some(id) = review.collision() {
            (
                format!("Install “{name}” as “{}”?", primary.id),
                format!("{id} is taken. Keep both themes. {detail}"),
            )
        } else {
            (format!("Install “{name}”?"), detail)
        };
        Self {
            question,
            detail,
            label: "Install",
            proceed: Proceed::Run(Job::Install(Box::new(review), open)),
            back: Control::Install,
        }
    }

    pub(super) fn delete(entry: &LibraryTheme, version: String, unsaved: bool, active: bool) -> Self {
        let mut detail = match (entry.origin, entry.modified || unsaved) {
            (ThemeOrigin::Personal, _) => "Its colors and wallpapers are removed for good.",
            (_, true) => "Your edits are removed. The original stays in Hidden themes.",
            (_, false) => "It stays in Hidden themes, where you can restore it.",
        }
        .to_owned();
        if active {
            detail.push_str(" The desktop changes to Nullkeel.");
        }
        Self {
            question: format!("Delete “{}”?", entry.theme.name),
            detail,
            label: "Delete theme",
            proceed: Proceed::Run(Job::Delete(Target::new(entry, version))),
            back: Control::Delete,
        }
    }

    pub(super) fn reset(entry: &LibraryTheme, version: String, active: bool) -> Self {
        let mut detail = "Your edits and added wallpapers are removed.".to_owned();
        if active {
            detail.push_str(" The desktop stays as it is until you apply the theme.");
        }
        Self {
            question: format!("Reset “{}” to the original?", entry.theme.name),
            detail,
            label: "Reset theme",
            proceed: Proceed::Run(Job::Reset(Target::new(entry, version))),
            back: Control::Reset,
        }
    }
}

pub(super) struct Target {
    id: String,
    name: String,
    version: String,
}

impl Target {
    fn new(entry: &LibraryTheme, version: String) -> Self {
        Self {
            id: entry.theme.id.clone(),
            name: entry.theme.name.clone(),
            version,
        }
    }
}

pub(super) enum Job {
    Refresh,
    Open(String),
    Import(PathBuf),
    Picture(PathBuf, Pick),
    CheckArtwork,
    Save { revision: u64, apply: bool },
    Reset(Target),
    Delete(Target),
    Restore(String),
    Versions(install::ThemeUpdateArgs),
    ReviewUpdate(String, PathBuf),
    ReviewInstall(PathBuf, bool),
    Install(Box<install::LocalReview>, bool),
}

pub(super) struct Saved {
    pub(super) opened: Opened,
    pub(super) revision: u64,
    pub(super) applied: Option<Result<SaveResult, ActionError>>,
}

pub(super) enum Outcome {
    Message(String),
    Decision(Decision),
    ArtworkStatus(Result<library::ArtworkOffer, String>),
    Versions(Box<(install::ThemeUpdateArgs, install::UpdateReport)>),
    Opened(Box<Opened>, String),
    Picture(Box<Opened>, Pick),
    Saved(Box<Saved>),
    Listed(String, String),
    Deleted(String),
}

pub(super) struct Failure {
    pub(super) message: String,
    pub(super) brief: Option<&'static str>,
}

impl From<ActionError> for Failure {
    fn from(error: ActionError) -> Self {
        let brief = match error.kind {
            ErrorKind::PermissionDenied => Some("Access denied."),
            ErrorKind::CorruptState | ErrorKind::IoError => Some("Read error."),
            ErrorKind::Unavailable => Some("Not found."),
            ErrorKind::Conflict | ErrorKind::InvalidInput | ErrorKind::Internal => None,
        };
        Self {
            message: error.message,
            brief,
        }
    }
}

impl Job {
    pub(super) fn refreshes(&self) -> bool {
        match self {
            Self::Versions(args) => args.accept.is_some(),
            Self::Import(_)
            | Self::Picture(..)
            | Self::CheckArtwork
            | Self::ReviewUpdate(..)
            | Self::ReviewInstall(..) => false,
            _ => true,
        }
    }

    pub(super) fn status(&self) -> &'static str {
        match self {
            Self::Picture(..) => "Reading picture…",
            Self::Import(_) => "Reading colors…",
            Self::ReviewInstall(..) => "Checking theme…",
            Self::Install(..) => "Installing theme…",
            Self::Versions(_) | Self::ReviewUpdate(..) => "Checking release…",
            Self::Open(_) => "Opening theme…",
            Self::Save { apply: true, .. } => "Applying theme…",
            Self::Save { .. } => "Saving…",
            Self::CheckArtwork => "Checking image generation…",
            Self::Refresh | Self::Reset(_) | Self::Delete(_) | Self::Restore(_) => "",
        }
    }

    pub(super) fn perform(self, paths: &AppearancePaths, current: Option<WorkingTheme>) -> Result<Outcome, Failure> {
        let open = |id: &str| library::open_theme(paths, id).and_then(Opened::prepare).map(Box::new);
        Ok(match self {
            Self::Refresh => Outcome::Message(String::new()),
            Self::Open(id) => Outcome::Opened(open(&id)?, String::new()),
            Self::Import(path) => {
                let imported = Opened::imported(library::import_palette(&path, None)?)?;
                Outcome::Opened(Box::new(imported), String::new())
            }
            Self::Picture(path, kind) => {
                let mut theme = current.unwrap_or_else(WorkingTheme::blank);
                theme.picture(paths, &path, kind)?;
                Outcome::Picture(Box::new(Opened::prepare(theme)?), kind)
            }
            Self::CheckArtwork => Outcome::ArtworkStatus(match library::artwork_offer(paths) {
                library::ArtworkResult::Offered(offer) => Ok(offer),
                reason => Err(reason.message()),
            }),
            Self::Save { revision, apply } => {
                let theme = current.ok_or_else(|| ActionError::invalid_input("Open a theme first."))?;
                let (theme, applied) = if apply {
                    let (saved, applied) = library::save_and_apply(paths, &theme, None)?;
                    (saved, Some(applied))
                } else {
                    (library::save_theme(paths, &theme)?, None)
                };
                Outcome::Saved(Box::new(Saved {
                    opened: Opened::prepare(theme)?,
                    revision,
                    applied,
                }))
            }
            Self::Reset(Target { id, name, version }) => {
                library::reset_theme(paths, &id, &version)?;
                Outcome::Message(format!("“{name}” is back to the original."))
            }
            Self::Delete(Target { id, name, version }) => {
                let deleted = library::delete_theme(paths, &id, &version)?;
                let shown = deleted
                    .desktop_theme
                    .and_then(|id| paths.theme_store().get_theme(&id))
                    .map_or_default(|theme| format!(" The desktop now shows {}.", theme.name));
                let warnings: String = deleted.warnings.iter().map(|text| format!(" {text}")).collect();
                Outcome::Deleted(format!("Deleted “{name}”.{shown}{warnings}"))
            }
            Self::Restore(id) => {
                let restored = library::restore_theme(paths, &id)?;
                Outcome::Listed(id, format!("Restored “{}”.", restored.theme.name))
            }
            Self::Versions(args) => {
                let report = install::update(paths, &args, None, &|| false)?;
                Outcome::Versions(Box::new((args, report)))
            }
            Self::ReviewUpdate(id, manifest) => {
                return Self::Versions(install::ThemeUpdateArgs::local(id, &manifest)?).perform(paths, current);
            }
            Self::ReviewInstall(manifest, open) => {
                Outcome::Decision(Decision::install(install::review_local(paths, &manifest)?, open))
            }
            Self::Install(review, opens) => {
                let report = install::install_reviewed(paths, *review)?;
                let message = format!("Installed “{}”. Desktop unchanged.", report.name);
                if opens {
                    Outcome::Opened(open(&report.id)?, message)
                } else {
                    Outcome::Listed(report.id, message)
                }
            }
        })
    }
}

pub(super) fn follow(
    paths: &AppearancePaths,
    current: &WorkingTheme,
    outcome: &Outcome,
    library: &[LibraryTheme],
) -> Option<Opened> {
    let id = current.id()?;
    let listed = |id: &str| library.iter().find(|entry| entry.theme.id == id && !entry.hidden);
    let entry = match (listed(id), outcome) {
        (Some(entry), Outcome::Message(_) | Outcome::Listed(..) | Outcome::Versions(_)) => entry,
        (None, Outcome::Versions(result)) => listed(&result.1.id)?,
        _ => return None,
    };
    if Some(entry.theme.version()) == current.version() && !matches!(outcome, Outcome::Versions(_)) {
        return None;
    }
    let theme = library::open_theme(paths, &entry.theme.id).ok()?;
    Opened::prepare(theme).ok()
}
