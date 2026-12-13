// SPDX-License-Identifier: MIT
//! Theme metadata crosses the launcher seam; no personal image path is opened.

use crate::channel::{Closed, Sender};
use crate::compositor::CompositorClient;
use crate::launcher_client::LauncherClient;
use crate::theme::ThemeCatalog;

use crowbar_theme::ThemeColors;

#[derive(Default)]
struct Delivery {
    sent: Option<ThemeCatalog>,
    retry: bool,
}

impl Delivery {
    fn update(
        &mut self,
        catalog: ThemeCatalog,
        sender: &Sender<ThemeCatalog>,
        set_theme: impl FnOnce(&ThemeColors) -> anyhow::Result<()>,
    ) -> Result<(), Closed> {
        if self.sent.as_ref() != Some(&catalog) {
            sender.send(catalog.clone())?;
        } else if !self.retry {
            return Ok(());
        }
        let result = set_theme(&catalog.active.colors);
        self.sent = Some(catalog);
        self.retry = result.is_err();
        if let Err(error) = result {
            log::warn!("Applying compositor theme: {error}");
        }
        Ok(())
    }
}

pub(crate) fn watch(sender: Sender<ThemeCatalog>, compositor: CompositorClient, launcher: LauncherClient) {
    std::thread::spawn(move || {
        let mut delivery = Delivery::default();
        loop {
            if let Ok(catalog) = launcher.themes()
                && delivery
                    .update(catalog, &sender, |colors| compositor.set_theme(colors))
                    .is_err()
            {
                break;
            }
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::channel::channel;

    fn selection() -> ThemeCatalog {
        let mut active = crowbar_theme::ActiveTheme::fallback();
        active.theme_id = "ember".into();
        active.background = Some("open-vein.webp".into());
        active.background_revision = Some("ab".repeat(16));
        ThemeCatalog {
            active,
            themes: Vec::new(),
            shipped_backgrounds: Vec::new(),
            original_family: None,
        }
    }

    #[test]
    fn returning_to_an_override_after_a_compositor_failure_revokes_the_painter() {
        let (tx, rx) = channel();
        let mut delivery = Delivery::default();
        let personal = selection();
        let mut original = personal.clone();
        original.original_family = Some("ember".into());
        original.active.colors.canvas ^= 1;
        delivery.update(personal.clone(), &tx, |_| Ok(())).unwrap();
        delivery
            .update(original.clone(), &tx, |_| anyhow::bail!("unavailable"))
            .unwrap();
        delivery.update(personal.clone(), &tx, |_| Ok(())).unwrap();
        assert_eq!(rx.try_recv(), Ok(personal.clone()));
        assert_eq!(rx.try_recv(), Ok(original));
        assert_eq!(rx.try_recv(), Ok(personal));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn retrying_the_compositor_does_not_repeat_catalog_events() {
        let (tx, rx) = channel();
        let mut delivery = Delivery::default();
        let catalog = selection();
        let mut calls = 0;
        for _ in 0..4 {
            delivery
                .update(catalog.clone(), &tx, |_| {
                    calls += 1;
                    if calls < 3 {
                        anyhow::bail!("unavailable");
                    }
                    Ok(())
                })
                .unwrap();
        }
        assert_eq!(calls, 3);
        assert_eq!(rx.try_recv(), Ok(catalog));
        assert!(rx.try_recv().is_err());
    }
}
