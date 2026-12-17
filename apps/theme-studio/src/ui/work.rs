// SPDX-License-Identifier: MIT

use super::{Draft, PathBuf, Pick, StudioControl as Control, artwork::Artwork};
use crowbar_actions::{
    ActionError, ErrorKind,
    appearance::{self, Appearance, AppearancePaths, ThemeRemoval, drafts, install},
};
use crowbar_theme::personalization::Source;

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
        matches!(self.back, Control::Delete | Control::Dismiss | Control::Install)
    }

    fn install(review: install::LocalReview) -> Self {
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
            proceed: Proceed::Run(Job::Install(Box::new(review))),
            back: Control::Install,
        }
    }

    fn delete(review: Box<ThemeRemoval>) -> Self {
        let name = review.name();
        let question = if let Some(replacement) = review.replacement_name() {
            format!("Delete “{name}” and its wallpapers? The desktop will use {replacement}.")
        } else {
            format!("Delete “{name}” and its copied wallpapers?")
        };
        Self {
            question,
            detail: String::new(),
            label: "Delete theme",
            proceed: Proceed::Run(Job::Delete(review)),
            back: Control::Delete,
        }
    }

    fn apply(draft: &Draft, desktop: &Appearance) -> Self {
        let mut details = vec![format!(
            "Keep {} and {}.",
            desktop.typography.interface.choice.family.name(),
            desktop.typography.monospace.choice.family.name()
        )];
        if desktop.accent.choice_source == Source::Locked {
            details.push(format!("Keep the locked accent {}.", desktop.accent.choice));
        }
        details.push(
            if desktop.wallpaper_pinned {
                "Keep your pinned picture."
            } else if draft.selected().is_some() {
                "Use the selected wallpaper."
            } else {
                "Use the built-in wallpaper."
            }
            .to_owned(),
        );
        if desktop.studio {
            details.push("Studio Mode stays on.".into());
        }
        if desktop.high_contrast {
            details.push("High contrast stays on.".into());
        }
        details.push("Undo restores the desktop and keeps the theme.".into());
        Self {
            question: format!("Add “{}” to Themes and apply it?", draft.name),
            detail: details.join(" "),
            label: "Apply draft",
            proceed: Proceed::Run(Job::ApplyDraft(desktop.revision)),
            back: Control::ApplyDraft,
        }
    }
}

pub(super) enum Job {
    Refresh,
    Duplicate(String),
    Import(PathBuf),
    Suggest(String),
    Dismiss(String),
    CheckArtwork,
    DiscardArtwork,
    ReviewDraft,
    ApplyDraft(u64),
    Open(String),
    Picture(PathBuf, Pick),
    Save(u64),
    Create(String),
    Apply(Box<crowbar_theme::Theme>),
    Versions(install::ThemeUpdateArgs),
    ReviewUpdate(String, PathBuf),
    ReviewInstall(PathBuf),
    Install(Box<install::LocalReview>),
    ReviewDelete(String),
    Delete(Box<appearance::ThemeRemoval>),
}

pub(super) enum Outcome {
    Message(String),
    Suggested(String),
    Decision(Decision),
    Dismissed(String),
    ArtworkDiscarded,
    Applied(String, String),
    Installed(String, String),
    Versions(Box<(install::ThemeUpdateArgs, install::UpdateReport)>),
    Opened(Artwork),
    Picture(Artwork, Pick),
    Saved(Draft, u64),
    Created(drafts::SavedTheme),
}

pub(super) struct Failure {
    pub(super) message: String,
    pub(super) brief: Option<&'static str>,
}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        Self { message, brief: None }
    }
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
    pub(super) fn perform(self, paths: &AppearancePaths, current: Option<Draft>) -> Result<Outcome, Failure> {
        let missing = || "Choose or create a draft first.".to_owned();
        Ok(match self {
            Self::Refresh => {
                if let Some(draft) = current {
                    draft.check_saved(paths)?;
                }
                Outcome::Message(String::new())
            }
            Self::Suggest(id) => {
                let suggestions = drafts::suggest(paths, Some(&id))?;
                let [first, ..] = suggestions.choices;
                Outcome::Suggested(first.id)
            }
            Self::Dismiss(request) => {
                drafts::cancel_suggestions(paths, &request)?;
                Outcome::Dismissed(request)
            }
            Self::CheckArtwork => {
                let status = drafts::artwork_offer(paths);
                let detail = match status {
                    drafts::ArtworkResult::AskAgent =>
                        "Ask the Agent in a thread to check image generation. Share only the words or picture you choose. Review the result in Drafts. Generate works offline.".to_owned(),
                    drafts::ArtworkResult::Unknown =>
                        "The Agent could not confirm image generation. Ask in a thread. Use Generate for local wallpapers.".to_owned(),
                    drafts::ArtworkResult::Offered { .. } =>
                        "An image generator is listed. Ask the Agent to check access. Share only the words or picture you choose. Review the result in Drafts. Generate works offline.".to_owned(),
                    reason => reason.message(),
                };
                Outcome::Decision(Decision {
                    question: "Agent artwork".into(),
                    detail,
                    label: "Generate",
                    proceed: Proceed::Generate,
                    back: Control::CheckArtwork,
                })
            }
            Self::DiscardArtwork => {
                let draft = current.ok_or_else(missing)?;
                drafts::discard_artwork(paths, draft.saved().ok_or_else(missing)?)?;
                Outcome::ArtworkDiscarded
            }
            Self::ReviewDraft => {
                let draft = current.ok_or_else(missing)?;
                draft.check_saved(paths)?;
                Outcome::Decision(Decision::apply(&draft, &appearance::get(paths)?))
            }
            Self::ApplyDraft(revision) => {
                let draft = current.ok_or_else(missing)?;
                let applied = appearance::apply_saved_draft(paths, &draft, revision).map_err(|error| {
                    if error.kind == ErrorKind::Conflict
                        && appearance::get(paths).is_ok_and(|current| current.revision != revision)
                    {
                        Failure {
                            message: "The appearance changed. Review the draft again.".into(),
                            brief: Some("Desktop changed."),
                        }
                    } else {
                        error.into()
                    }
                })?;
                let message = if let Some(warning) = applied.applications.warning() {
                    format!("Theme applied. {warning}")
                } else {
                    format!("Applied “{}”. Undo in Appearance history.", draft.name)
                };
                Outcome::Applied(applied.appearance.theme_id, message)
            }
            Self::Duplicate(id) => Outcome::Opened(Artwork::prepare(Draft::duplicate(paths, &id)?)?),
            Self::Import(path) => {
                let source = drafts::ImportSource {
                    format: drafts::ImportFormat::Omarchy,
                    path,
                };
                Outcome::Opened(Artwork::prepare(drafts::import_palette(&source)?)?)
            }
            Self::Open(id) => Outcome::Opened(Artwork::prepare(drafts::open_draft(paths, &id)?)?),
            Self::Picture(path, kind) => {
                let mut draft = current.unwrap_or_else(Draft::blank);
                draft.picture(&path, kind)?;
                Outcome::Picture(Artwork::prepare(draft)?, kind)
            }
            Self::Save(revision) => {
                let current = current.ok_or_else(missing)?;
                let draft = if current.saved().is_some_and(|row| row.info.artwork) {
                    drafts::keep_artwork(paths, &current)?
                } else {
                    drafts::save_draft(paths, &current)?
                };
                Outcome::Saved(draft, revision)
            }
            Self::Create(name) => Outcome::Created(drafts::save_as_theme(paths, &current.ok_or_else(missing)?, &name)?),
            Self::Versions(args) => {
                let report = install::update(paths, &args, None, &|| false)?;
                Outcome::Versions(Box::new((args, report)))
            }
            Self::ReviewUpdate(id, manifest) => {
                return Self::Versions(install::ThemeUpdateArgs::local(id, &manifest)?).perform(paths, current);
            }
            Self::Apply(shown) => Outcome::Message(crowbaros_theme_studio::saved_message(
                appearance::apply_listed_theme(paths, &shown),
                |active| format!("Applied {}", active.theme_name),
            )?),
            Self::ReviewInstall(manifest) => {
                Outcome::Decision(Decision::install(install::review_local(paths, &manifest)?))
            }
            Self::Install(review) => {
                let report = install::install_reviewed(paths, *review)?;
                Outcome::Installed(report.id, report.name)
            }
            Self::ReviewDelete(id) => {
                let review = appearance::review_theme_removal(paths, &id).map_err(|e| e.to_string())?;
                Outcome::Decision(Decision::delete(Box::new(review)))
            }
            Self::Delete(review) => match appearance::delete_reviewed_theme(paths, *review) {
                Err(appearance::AppearanceError::Conflict { .. }) => {
                    return Err("Nothing deleted. Review the theme again.".to_owned().into());
                }
                result => Outcome::Message(crowbaros_theme_studio::saved_message(result, |()| {
                    "Theme deleted.".into()
                })?),
            },
        })
    }
}
