// SPDX-License-Identifier: MIT

mod live;
pub use live::{LiveEdit, LivePreview};

use super::{
    AppReport, Appearance, AppearancePaths, ThemeApplyArgs, ThemeCancelArgs, ThemePreviewArgs, apply_theme_result,
    catalog_fingerprint, drafts,
};
use crate::ActionError;
use crowbar_ipc::{current_euid, line::line_exchange_stream, peer_uid};
use crowbar_protocol::launcher::{
    CONNECTED_TRIAL, DraftChoice, DraftReview, MAX_REPLY_BYTES, ONE_SHOT_TRIAL, PersonRequest, Reply, TrialApplied,
    TrialCanceled, TrialCommand, TrialDraft, TrialInfo, TrialReview, TrialStatus,
};
use crowbar_theme::{validate_filename, validate_slug, wallpaper};
use serde::de::DeserializeOwned;
use std::{
    io::{self, Read},
    net::Shutdown,
    os::unix::net::UnixStream,
    time::Duration,
};

/// The committed choice and the application settings projected from the same revision.
pub type ThemeApplied = TrialApplied<Appearance, AppReport>;

impl super::SaveResult {
    pub(super) fn into_applied(self) -> Result<ThemeApplied, ActionError> {
        Ok(TrialApplied {
            appearance: self.appearance,
            applications: self
                .applications
                .ok_or_else(|| ActionError::internal("Missing application report."))?,
        })
    }
}

/// A desktop preview that ends when its owner drops this handle.
pub struct ConnectedTrial {
    info: TrialInfo,
    owner: UnixStream,
}

/// Keeps a desktop preview open until the editor releases it or the launcher ends it.
pub struct TrialWatch(UnixStream);

impl Drop for TrialWatch {
    fn drop(&mut self) {
        let _ = self.0.shutdown(Shutdown::Both);
    }
}

impl ConnectedTrial {
    /// Connect a switcher preview to the catalog tile and saved appearance shown on screen.
    pub fn browse_on(socket: UnixStream, args: &ThemePreviewArgs, review: TrialReview) -> Result<Self, ActionError> {
        check_choice(&args.id, args.background.as_deref())?;
        if args.draft.is_some() {
            return Err(ActionError::invalid_input("Choose a catalog theme in the switcher."));
        }
        stage_on(socket, args, true, Some(review))
    }

    /// Apply this exact preview through a second connection to the same launcher.
    pub fn apply_on(&self, socket: UnixStream) -> Result<ThemeApplied, ActionError> {
        if self.info.draft.is_some() {
            return Err(ActionError::conflict(
                "Cancel the draft preview before applying a theme.",
            ));
        }
        apply_on(
            socket,
            &ThemeApplyArgs {
                draft: None,
                id: self.info.theme_id.clone(),
                background: if self.info.keeps_photo {
                    None
                } else {
                    self.info.background.clone()
                },
                trial_id: Some(self.info.trial_id.clone()),
            },
        )
    }

    /// The receipt needed to keep or cancel this exact choice.
    pub fn info(&self) -> &TrialInfo {
        &self.info
    }

    /// Notify an editor once when the preview connection closes, including lock and expiry.
    pub fn watch_end(self, ended: impl FnOnce() + Send + 'static) -> io::Result<TrialWatch> {
        let mut socket = self.owner;
        socket.set_read_timeout(Some(Duration::from_secs(self.info.expires_in_seconds)))?;
        let watch = TrialWatch(socket.try_clone()?);
        std::thread::Builder::new()
            .name("appearance-preview".into())
            .spawn(move || {
                let _ = socket.read_exact(&mut [0]);
                ended();
            })?;
        Ok(watch)
    }
}

/// A live preview and the original catalog selection for Studio Settings.
pub struct EditorTrial {
    pub owner: ConnectedTrial,
    pub design: crowbar_theme::Theme,
    pub digest: Option<[u8; 32]>,
}

/// Accept a single invitation on the editor's connection and verify the reviewed design and artwork.
pub fn accept_trial(paths: &AppearancePaths, invitation: &str, base_revision: u64) -> Result<EditorTrial, ActionError> {
    if !valid_id(invitation) {
        return Err(ActionError::invalid_input("The theme invitation is invalid."));
    }
    let mut socket = connect(paths)?.ok_or_else(unavailable)?;
    let draft: TrialDraft = request(
        &mut socket,
        TrialCommand::Accept {
            invitation: invitation.into(),
            base_revision,
        },
    )?;
    let info = draft.trial;
    if !valid(&info) || info.draft.is_some() || info.base_revision != base_revision {
        return Err(invalid_reply());
    }
    let changed = || ActionError::conflict("The preview changed. Choose the theme again.");
    let design = paths.theme_store().get_theme(&info.theme_id).ok_or_else(changed)?;
    if catalog_fingerprint(&design)? != draft.design {
        return Err(changed());
    }
    let digest = match (&info.background, info.keeps_photo) {
        (Some(name), false) => Some(super::preview_background(paths, &design, name)?.digest),
        _ => None,
    };
    if draft.digest != digest {
        return Err(changed());
    }
    Ok(EditorTrial {
        owner: ConnectedTrial { info, owner: socket },
        design,
        digest,
    })
}

fn unavailable() -> ActionError {
    ActionError::unavailable("A desktop preview needs the launcher in a running CrowbarOS session.")
}

fn invalid_reply() -> ActionError {
    ActionError::io("The launcher did not confirm this appearance request. Check the current appearance.")
}

fn connect(paths: &AppearancePaths) -> Result<Option<UnixStream>, ActionError> {
    let Some(path) = &paths.launcher_socket else {
        return Ok(None);
    };
    match UnixStream::connect(path) {
        Ok(socket) if peer_uid(&socket).is_ok_and(|uid| uid == current_euid()) => Ok(Some(socket)),
        Ok(_) => Err(ActionError::permission_denied(
            "The launcher must run as the current person.",
        )),
        Err(error) if matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused) => Ok(None),
        Err(_) => Err(unavailable()),
    }
}

fn request<T: DeserializeOwned>(socket: &mut UnixStream, command: TrialCommand) -> Result<T, ActionError> {
    let timeout = if matches!(command, TrialCommand::Current {} | TrialCommand::PreviewEdit {}) {
        Duration::from_secs(2)
    } else {
        Duration::from_secs(30)
    };
    let reply = line_exchange_stream::<_, Reply<T>>(
        socket,
        &PersonRequest::ThemeTrial { command },
        MAX_REPLY_BYTES,
        timeout,
        Duration::from_secs(2),
    )
    .map_err(|_| invalid_reply())?;
    match reply {
        Reply::Accepted(value) => Ok(value),
        Reply::Refused(error) => Err(serde_json::from_value(error).unwrap_or_else(|_| unavailable())),
    }
}

fn valid_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn check_id(id: &str) -> Result<(), ActionError> {
    if !valid_id(id) {
        return Err(ActionError::invalid_input("Use the trial ID from theme preview."));
    }
    Ok(())
}

fn check_choice(id: &str, name: Option<&str>) -> Result<(), ActionError> {
    validate_slug(id).map_err(|_| ActionError::invalid_input("Invalid theme ID."))?;
    if let Some(file) = name {
        validate_filename(file).map_err(|_| ActionError::invalid_input("Invalid background filename."))?;
    }
    Ok(())
}

fn valid_draft(draft: &DraftChoice) -> bool {
    validate_slug(&draft.id).is_ok()
        && draft.revision > 0
        && crowbar_theme::Appearance::ALL
            .iter()
            .any(|v| v.as_str() == draft.variant)
}

fn valid(info: &TrialInfo) -> bool {
    valid_id(&info.trial_id)
        && info.draft.as_ref().is_none_or(valid_draft)
        && info.sequence != 0
        && (1..=CONNECTED_TRIAL.as_secs()).contains(&info.expires_in_seconds)
        && check_choice(&info.theme_id, info.background.as_deref()).is_ok()
}

fn preview(paths: &AppearancePaths, args: &ThemePreviewArgs, connected: bool) -> Result<ConnectedTrial, ActionError> {
    check_choice(&args.id, args.background.as_deref())?;
    if let Some(request) = &args.draft {
        if args.background.is_some() {
            return Err(ActionError::invalid_input("A draft uses its selected picture."));
        }
        let row = drafts::summary(paths, &args.id)?;
        if row.info.revision != request.expected_revision {
            return Err(ActionError::conflict(
                "This draft changed. Check the revision with theme drafts.",
            ));
        }
        return connect_draft_trial(paths, &row, request.variant.unwrap_or(row.info.variant))?.start(connected);
    }
    stage_on(connect(paths)?.ok_or_else(unavailable)?, args, connected, None)
}

fn stage_on(
    mut socket: UnixStream,
    args: &ThemePreviewArgs,
    connected: bool,
    review: Option<TrialReview>,
) -> Result<ConnectedTrial, ActionError> {
    let command = match review {
        Some(review) => TrialCommand::Browse {
            id: args.id.clone(),
            background: args.background.clone(),
            review,
        },
        None => TrialCommand::Preview {
            id: args.id.clone(),
            background: args.background.clone(),
            connected,
        },
    };
    let info: TrialInfo = request(&mut socket, command)?;
    if !valid(&info)
        || info.draft.is_some()
        || review.is_some_and(|shown| shown.base_revision != info.base_revision)
        || info.theme_id != args.id
        || (!connected && info.expires_in_seconds > ONE_SHOT_TRIAL.as_secs())
        || args
            .background
            .as_ref()
            .is_some_and(|bg| info.keeps_photo || info.background.as_ref() != Some(bg))
    {
        return Err(invalid_reply());
    }
    Ok(ConnectedTrial { info, owner: socket })
}

/// A verified connection that has not started a desktop trial.
pub struct DraftConnection {
    socket: UnixStream,
    review: DraftReview,
    picture: bool,
}

/// Connect for a private preview of the saved snapshot and tone shown in the simulator.
pub fn connect_draft_trial(
    paths: &AppearancePaths,
    draft: &drafts::DraftSummary,
    variant: crowbar_theme::Appearance,
) -> Result<DraftConnection, ActionError> {
    Ok(DraftConnection {
        review: draft.review(variant)?,
        socket: connect(paths)?.ok_or_else(unavailable)?,
        picture: draft.info.selected.is_some(),
    })
}

impl DraftConnection {
    fn start(mut self, connected: bool) -> Result<ConnectedTrial, ActionError> {
        let info: TrialInfo = request(
            &mut self.socket,
            TrialCommand::PreviewDraft {
                review: self.review.clone(),
                connected,
            },
        )?;
        if !valid(&info)
            || info.draft.as_ref() != Some(&self.review.choice)
            || info.theme_id != self.review.preview_id()
            || (!connected && info.expires_in_seconds > ONE_SHOT_TRIAL.as_secs())
            || info.background.is_some() != (!info.keeps_photo && self.picture)
        {
            return Err(invalid_reply());
        }
        Ok(ConnectedTrial {
            info,
            owner: self.socket,
        })
    }

    /// Start on a worker. Drop the handle to cancel even while a wallpaper is decoding.
    /// Report a receipt followed by None at the end, or one error if staging fails.
    pub fn watch(
        self,
        mut notify: impl FnMut(Result<Option<TrialInfo>, ActionError>) + Send + 'static,
    ) -> io::Result<TrialWatch> {
        let watch = TrialWatch(self.socket.try_clone()?);
        std::thread::Builder::new()
            .name("draft-preview".into())
            .spawn(move || match self.start(true) {
                Err(error) => notify(Err(error)),
                Ok(mut trial) => {
                    let timeout = Duration::from_secs(trial.info.expires_in_seconds);
                    if trial.owner.set_read_timeout(Some(timeout)).is_err() {
                        notify(Err(unavailable()));
                        return;
                    }
                    notify(Ok(Some(trial.info)));
                    let _ = trial.owner.read_exact(&mut [0]);
                    notify(Ok(None));
                }
            })?;
        Ok(watch)
    }
}

/// Stage a short-lived preview for the calling terminal or Agent thread.
pub fn preview_theme(paths: &AppearancePaths, args: &ThemePreviewArgs) -> Result<TrialInfo, ActionError> {
    Ok(preview(paths, args, false)?.info)
}

/// Keep the trial connected for a native editor until dismissal, lock or expiry.
pub fn connected_trial(paths: &AppearancePaths, args: &ThemePreviewArgs) -> Result<ConnectedTrial, ActionError> {
    preview(paths, args, true)
}

/// Return the caller's own trial, if any. An offline account has no trial.
pub fn current_trial(paths: &AppearancePaths) -> Result<Option<TrialInfo>, ActionError> {
    let Some(mut socket) = connect(paths)? else {
        return Ok(None);
    };
    let status: TrialStatus = request(&mut socket, TrialCommand::Current {})?;
    if status.trial.as_ref().is_some_and(|info| !valid(info)) {
        return Err(invalid_reply());
    }
    Ok(status.trial)
}

/// Discard a matching preview without changing the saved appearance.
pub fn cancel_trial(paths: &AppearancePaths, args: &ThemeCancelArgs) -> Result<TrialCanceled, ActionError> {
    check_id(&args.trial_id)?;
    let mut socket = connect(paths)?.ok_or_else(unavailable)?;
    request(
        &mut socket,
        TrialCommand::Cancel {
            trial_id: args.trial_id.clone(),
        },
    )
}

/// Add this exact saved design to the library and select it in one appearance revision.
pub fn apply_saved_draft(
    paths: &AppearancePaths,
    draft: &drafts::Draft,
    expected_appearance: u64,
) -> Result<ThemeApplied, ActionError> {
    if !draft.unchanged() {
        return Err(ActionError::invalid_input(
            "Save your changes before applying this draft.",
        ));
    }
    if current_trial(paths)?.is_some() {
        return Err(ActionError::conflict(
            "End the desktop preview before applying a draft.",
        ));
    }
    let (_, applied) = drafts::add_to_catalog(paths, draft, &draft.name, Some(expected_appearance))?;
    applied
        .ok_or_else(|| ActionError::internal("Missing appearance receipt."))?
        .into_applied()
}

/// Keep a catalog trial, select a theme, or publish a separately reviewed saved draft.
pub fn apply_named_theme(paths: &AppearancePaths, args: &ThemeApplyArgs) -> Result<ThemeApplied, ActionError> {
    check_choice(&args.id, args.background.as_deref())?;
    if let Some(review) = args.draft {
        if args.background.is_some() || args.trial_id.is_some() || review.expected_revision == 0 {
            return Err(ActionError::invalid_input(
                "Choose a saved draft without a preview or background.",
            ));
        }
        let draft = drafts::reviewed(paths, &args.id, review.expected_revision)?;
        return apply_saved_draft(paths, &draft, review.expected_appearance);
    }
    if let Some(id) = &args.trial_id {
        check_id(id)?;
    }
    let Some(socket) = connect(paths)? else {
        if args.trial_id.is_some() {
            return Err(unavailable());
        }
        let saved = apply_theme_result(paths, &args.id, args.background.as_deref())
            .map_err(|error| ActionError::new(error.kind(), error.to_string()))?;
        return saved.into_applied();
    };
    apply_on(socket, args)
}

fn apply_on(mut socket: UnixStream, args: &ThemeApplyArgs) -> Result<ThemeApplied, ActionError> {
    let receipt: ThemeApplied = request(
        &mut socket,
        TrialCommand::Apply {
            id: args.id.clone(),
            background: args.background.clone(),
            trial_id: args.trial_id.clone(),
        },
    )?;
    let saved = &receipt.appearance;
    if saved.revision == 0
        || saved.revision != receipt.applications.revision
        || saved.theme_id != args.id
        || args
            .background
            .as_ref()
            .is_some_and(|file| saved.selected_background.as_ref() != Some(file))
        || [&saved.background, &saved.selected_background]
            .into_iter()
            .flatten()
            .any(|name| validate_filename(name).is_err())
        || [&saved.wallpaper_revision, &saved.background_revision]
            .into_iter()
            .flatten()
            .any(|id| !wallpaper::valid_revision(id))
    {
        return Err(invalid_reply());
    }
    Ok(receipt)
}
