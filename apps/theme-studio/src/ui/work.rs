// SPDX-License-Identifier: MIT

use super::{Key, session::Session};
use crowbar_actions::{
    ActionError, ErrorKind,
    appearance::{
        AppearancePaths, SaveResult, install,
        library::{self, LibraryTheme, PictureUse, ThemeOrigin, WorkingTheme},
    },
};
use crowbar_theme::{Appearance, store::SavedAppearance};
use std::{
    fs,
    path::{Path, PathBuf},
};

pub(super) enum Proceed {
    Run(Job),
    Discard,
    Latest,
    Close,
}

pub(super) struct Question {
    pub(super) title: String,
    pub(super) detail: String,
    pub(super) keep: &'static str,
    pub(super) confirm: &'static str,
    pub(super) harmless: bool,
    pub(super) proceed: Proceed,
    pub(super) back: Key,
}

impl Question {
    fn install(review: install::LocalReview) -> Self {
        let release = review.release();
        let primary = &release.variants[&release.default_variant];
        let digest = release
            .sha256
            .as_bytes()
            .chunks(8)
            .map(String::from_utf8_lossy)
            .collect::<Vec<_>>()
            .join(" ");
        let ids = release
            .variants
            .values()
            .map(|theme| theme.id.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let count = |number: usize, noun: &str| format!("{number} {noun}{}", if number == 1 { "" } else { "s" });
        let detail = format!(
            "{} · opens as {} · {} · {}\nThemes · {ids}\nSHA-256 · {digest}",
            release.version.as_deref().unwrap_or("No version"),
            primary.id,
            count(primary.backgrounds.len(), "wallpaper"),
            count(review.warnings(), "readability warning"),
        );
        let name = review.name();
        let (title, detail) = match review.collision() {
            Some(id) => (
                format!("Install “{name}” as “{}”?", primary.id),
                format!("You have a theme with the ID {id}, so this one gets its own. {detail}"),
            ),
            None => (format!("Install “{name}”?"), detail),
        };
        Self {
            title,
            detail,
            keep: "Cancel",
            confirm: "Install",
            harmless: true,
            proceed: Proceed::Run(Job::Install(Box::new(review))),
            back: Key::ImportFile,
        }
    }

    pub(super) fn delete(entry: &LibraryTheme, version: String, unsaved: bool, next: Option<&str>) -> Self {
        let mut detail = match (entry.origin, entry.modified || unsaved) {
            (ThemeOrigin::Personal, _) => "Its colors and wallpapers are removed for good.",
            (_, true) => "Your edits are removed. The original stays in Hidden themes.",
            (_, false) => "It stays in Hidden themes, where you can restore it.",
        }
        .to_owned();
        if let Some(next) = next {
            detail = format!("{detail} The desktop changes to {next}.");
        }
        Self {
            title: format!("Delete “{}”?", entry.theme.name),
            detail,
            keep: "Cancel",
            confirm: "Delete",
            harmless: false,
            proceed: Proceed::Run(Job::Delete(Target::new(entry, version))),
            back: Key::More,
        }
    }

    pub(super) fn reset(entry: &LibraryTheme, version: String, active: bool) -> Self {
        let mut detail = "Your edits and added wallpapers are removed.".to_owned();
        if active {
            detail.push_str(" The desktop stays as it is until you apply the theme.");
        }
        Self {
            title: format!("Reset “{}” to the original?", entry.theme.name),
            detail,
            keep: "Cancel",
            confirm: "Reset",
            harmless: false,
            proceed: Proceed::Run(Job::Reset(Target::new(entry, version))),
            back: Key::More,
        }
    }

    pub(super) fn discard(name: &str) -> Self {
        Self {
            title: format!("Discard “{name}”?"),
            detail: "This theme was never saved.".into(),
            keep: "Keep editing",
            confirm: "Discard",
            harmless: false,
            proceed: Proceed::Discard,
            back: Key::Name,
        }
    }

    pub(super) fn latest(name: &str, listed: bool) -> Self {
        Self {
            title: format!("Discard your edits to “{name}”?"),
            detail: if listed {
                "The version saved somewhere else opens in their place."
            } else {
                "The theme itself was deleted somewhere else, so nothing of it stays."
            }
            .into(),
            keep: "Keep editing",
            confirm: "Discard",
            harmless: false,
            proceed: Proceed::Latest,
            back: Key::Latest,
        }
    }

    pub(super) fn close(names: &[String]) -> Self {
        let quoted: Vec<_> = names.iter().map(|name| format!("“{name}”")).collect();
        let listed = match quoted.as_slice() {
            [one] => format!("{one} has unsaved changes."),
            [first, second] => format!("{first} and {second} have unsaved changes."),
            [first, rest @ ..] => format!("{first} and {} other themes have unsaved changes.", rest.len()),
            [] => String::new(),
        };
        Self {
            title: "Close without saving?".into(),
            detail: listed,
            keep: "Keep editing",
            confirm: "Discard & close",
            harmless: false,
            proceed: Proceed::Close,
            back: Key::Name,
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
    Import(PathBuf),
    FromPicture(PathBuf),
    AddPictures(Vec<PathBuf>),
    PictureColors,
    CheckArtwork { joins: bool },
    Save { revision: u64, apply: bool },
    Reset(Target),
    Delete(Target),
    Restore(String),
    Versions(install::ThemeUpdateArgs),
    ReviewUpdate(String, PathBuf),
    Install(Box<install::LocalReview>),
}

pub(super) struct Saved {
    pub(super) theme: WorkingTheme,
    pub(super) revision: u64,
    pub(super) applied: Option<Result<SaveResult, ActionError>>,
}

pub(super) struct Deleted {
    pub(super) id: String,
    pub(super) message: String,
    pub(super) moved: bool,
    pub(super) warned: bool,
}

pub(super) enum Outcome {
    Ask(Question),
    Artwork(Result<library::ArtworkOffer, String>, bool),
    Versions(Box<(install::ThemeUpdateArgs, install::UpdateReport)>),
    Made(Box<Session>),
    Changed(Box<WorkingTheme>, String),
    Saved(Box<Saved>),
    Reset(String, String),
    Deleted(Deleted),
    Listed(String, String),
}

pub(super) struct Listing {
    pub(super) themes: Vec<LibraryTheme>,
    pub(super) desktop: Option<String>,
    pub(super) tone: Appearance,
    pub(super) applied: Option<library::OnDesktop>,
    pub(super) saved: Option<SavedAppearance>,
}

impl Listing {
    pub(super) fn read(paths: &AppearancePaths) -> Self {
        let store = paths.theme_store();
        let themes = store.library();
        let saved = store.display_appearance().ok();
        Self {
            applied: saved
                .as_ref()
                .and_then(|desktop| library::OnDesktop::read(paths, desktop, &themes)),
            tone: saved.as_ref().map_or(Appearance::Dark, SavedAppearance::appearance),
            desktop: saved.as_ref().map(|desktop| desktop.theme_id().to_owned()),
            saved,
            themes,
        }
    }
}

pub(super) fn open(paths: &AppearancePaths, id: &str) -> Result<Session, ActionError> {
    Session::prepare(library::open_theme(paths, id)?)
}

fn explained(paths: &AppearancePaths, id: Option<&str>, error: ActionError) -> ActionError {
    if error.kind != ErrorKind::PermissionDenied {
        return error;
    }
    let store = paths.theme_store();
    let themes = store.user_themes_dir();
    let locked = |folder: &PathBuf| fs::metadata(folder).is_ok_and(|found| found.permissions().readonly());
    let folder = [Some(themes.clone()), id.map(|id| themes.join(id))]
        .into_iter()
        .flatten()
        .find(locked)
        .unwrap_or_else(|| store.config_dir().to_owned());
    let home = std::env::home_dir().unwrap_or_default();
    let shown = match folder.strip_prefix(&home) {
        Ok(rest) if home.is_absolute() => Path::new("~").join(rest),
        _ => folder,
    };
    ActionError::permission_denied(format!(
        "Theme Studio cannot write to {}. Make the folder writable, then try again.",
        shown.display()
    ))
}

fn unsaved(paths: &AppearancePaths, theme: &WorkingTheme, error: ActionError) -> ActionError {
    let error = explained(paths, theme.id(), error);
    let name = theme.name.trim();
    match error.kind {
        ErrorKind::InvalidInput | ErrorKind::Conflict => error,
        _ => ActionError::new(error.kind, format!("Could not save “{name}”. {}", error.message)),
    }
}

fn quoted(path: &Path) -> String {
    let name = path.file_name().unwrap_or(path.as_os_str());
    format!("“{}”", name.to_string_lossy())
}

fn refused(path: &Path, count: usize, error: ActionError) -> ActionError {
    let others = if count > 1 { ", so none of these were" } else { "" };
    let message = format!("{} was not added{others}. {}", quoted(path), error.message);
    ActionError::new(error.kind, message)
}

impl Job {
    pub(super) fn status(&self) -> &'static str {
        match self {
            Self::Import(_) => "Reading the file…",
            Self::FromPicture(_) | Self::AddPictures(_) | Self::PictureColors => "Reading the picture…",
            Self::Install(_) => "Installing…",
            Self::Versions(_) | Self::ReviewUpdate(..) => "Checking the release…",
            Self::Save { apply: true, .. } => "Applying…",
            Self::Save { .. } => "Saving…",
            Self::CheckArtwork { .. } => "Checking image generation…",
            Self::Reset(_) => "Resetting…",
            Self::Delete(_) => "Deleting…",
            Self::Restore(_) => "Restoring…",
        }
    }

    pub(super) fn perform(
        self,
        paths: &AppearancePaths,
        current: Option<WorkingTheme>,
    ) -> Result<Outcome, ActionError> {
        let theme = move || current.ok_or_else(|| ActionError::invalid_input("Open a theme first."));
        Ok(match self {
            Self::Import(path) if path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("json")) => {
                Outcome::Ask(Question::install(install::review_local(paths, &path)?))
            }
            Self::Import(path) => Outcome::Made(Box::new(Session::imported(library::import_palette(&path, None)?)?)),
            Self::FromPicture(path) => {
                let mut made = WorkingTheme::blank();
                made.picture(paths, &path, PictureUse::Study).map_err(|error| {
                    ActionError::new(error.kind, format!("{} did not open. {}", quoted(&path), error.message))
                })?;
                Outcome::Made(Box::new(Session::prepare(made)?))
            }
            Self::AddPictures(files) => {
                let mut theme = theme()?;
                for path in &files {
                    theme
                        .picture(paths, path, PictureUse::Add)
                        .map_err(|error| refused(path, files.len(), error))?;
                }
                let message = match files.len() {
                    1 => "Wallpaper added.".to_owned(),
                    count => format!("{count} wallpapers added."),
                };
                Outcome::Changed(Box::new(theme), message)
            }
            Self::PictureColors => {
                let mut theme = theme()?;
                theme.use_picture_colors()?;
                Outcome::Changed(Box::new(theme), "The palette now comes from this wallpaper.".into())
            }
            Self::CheckArtwork { joins } => {
                use library::ArtworkResult::{Ambiguous, Off, Offered};
                let offer = match library::artwork_offer(paths) {
                    Offered(offer) => Ok(offer),
                    Off => Err("Image generation is off. Turn it on in Lever Settings."),
                    Ambiguous => Err("Several Models can make pictures. Choose a default in Lever Settings."),
                    _ => Err("No Model is set up to make pictures. Add one in Lever Settings."),
                }
                .map_err(str::to_owned);
                Outcome::Artwork(offer, joins)
            }
            Self::Save { revision, apply } => {
                let theme = theme()?;
                let refused = |error| unsaved(paths, &theme, error);
                let (theme, applied) = if apply {
                    let (saved, applied) = library::save_and_apply(paths, &theme, None).map_err(refused)?;
                    (
                        saved,
                        Some(applied.map_err(|error| explained(paths, theme.id(), error))),
                    )
                } else {
                    (library::save_theme(paths, &theme).map_err(refused)?, None)
                };
                Outcome::Saved(Box::new(Saved {
                    theme,
                    revision,
                    applied,
                }))
            }
            Self::Reset(Target { id, name, version }) => {
                library::reset_theme(paths, &id, &version)?;
                Outcome::Reset(id, format!("“{name}” is back to the original."))
            }
            Self::Delete(Target { id, name, version }) => {
                let deleted = library::delete_theme(paths, &id, &version)?;
                let shown = deleted
                    .desktop_theme
                    .as_ref()
                    .and_then(|id| paths.theme_store().get_theme(id))
                    .map_or_default(|theme| format!(" The desktop now shows {}.", theme.name));
                let warnings: String = deleted.warnings.iter().map(|text| format!(" {text}")).collect();
                Outcome::Deleted(Deleted {
                    message: format!("Deleted “{name}”.{shown}{warnings}"),
                    moved: deleted.desktop_theme.is_some(),
                    warned: !deleted.warnings.is_empty(),
                    id,
                })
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
                return Self::Versions(install::ThemeUpdateArgs::local(id, &manifest)?).perform(paths, None);
            }
            Self::Install(review) => {
                let report = install::install_reviewed(paths, *review)?;
                Outcome::Listed(report.id, format!("Installed “{}”.", report.name))
            }
        })
    }
}
