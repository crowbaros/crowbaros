// SPDX-License-Identifier: MIT

use super::{Account, appearance_paths, read_appearance};
use base64::Engine;
use crowbar_actions::appearance::{self, ThemeFavoriteArgs, ThemeHints, catalog_fingerprint};
use crowbar_protocol::launcher::{AccentHint, MAX_APPEARANCE_REPLY_BYTES, Reply, ThemeGuide, ThemeHint, ThemePicture};
use crowbar_theme::{validate_filename, validate_slug};
use serde_json::Value;

fn bounded(reply: Value) -> Result<Value, String> {
    if reply.to_string().len() + 1 > MAX_APPEARANCE_REPLY_BYTES {
        return Err("This theme preview exceeds the transfer limit.".into());
    }
    Ok(reply)
}

pub(crate) fn browse_themes(person: &Account) -> Result<Value, String> {
    let paths = appearance_paths(person);
    let store = paths.theme_store();
    let saved = read_appearance(&store, person.uid)?;
    let hints = ThemeHints::read(&paths);
    let mut choices = Vec::new();
    for theme in store.list_themes().into_iter().take(128) {
        let accents = saved.personalization().accents(&theme);
        let accent = accents.locked.or(accents.adjustment).map(|color| {
            let (r, g, b) = crowbar_theme::rgb_components(color.rgb());
            AccentHint {
                rgb: [r, g, b],
                locked: accents.locked.is_some(),
            }
        });
        choices.push(ThemeHint {
            accent,
            design: catalog_fingerprint(&theme).map_err(|error| error.message)?,
            personal_theme: !theme.builtin,
            favorite: hints.favorite(&theme),
            recent_rank: hints.recent_rank(&theme),
            background: saved
                .background_for(&theme)
                .map(str::to_owned)
                .or_else(|| theme.backgrounds.first().cloned()),
            id: theme.id,
        });
    }
    bounded(
        Reply::Accepted(ThemeGuide {
            revision: saved.revision(),
            choices,
        })
        .to_value(),
    )
}

pub(crate) fn theme_thumbnail(person: &Account, id: &str, design: [u8; 32], background: &str) -> Result<Value, String> {
    validate_slug(id).map_err(|_| "Invalid theme ID.")?;
    validate_filename(background).map_err(|_| "Invalid wallpaper name.")?;
    let paths = appearance_paths(person);
    let theme = paths.theme_store().get_theme(id).ok_or("Theme unavailable.")?;
    if catalog_fingerprint(&theme).map_err(|error| error.message)? != design {
        return Err("The theme changed. Choose it again.".into());
    }
    let picture =
        appearance::preview_background(&paths, &theme, background).map_err(|_| "Wallpaper preview unavailable.")?;
    bounded(
        Reply::Accepted(ThemePicture {
            design,
            background: background.into(),
            width: picture.width,
            height: picture.height,
            rgba: base64::engine::general_purpose::STANDARD.encode(picture.rgba),
            digest: picture.digest,
        })
        .to_value(),
    )
}

pub(crate) fn favorite_theme(person: &Account, id: String, design: [u8; 32], favorite: bool) -> Result<Value, String> {
    let saved = appearance::favorite_theme(
        &appearance_paths(person),
        &ThemeFavoriteArgs { id, remove: !favorite },
        Some(design),
    )
    .map_err(|_| "Cannot change favorites. Check the catalog and try again.")?;
    Ok(Reply::Accepted(saved).to_value())
}
