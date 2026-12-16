use crate::image::Image;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum IconTreatment {
    #[default]
    Outline,
    Solid,
    Duotone,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Symbol {
    Agent,
    Family(&'static [u8; 768]),
}

impl Symbol {
    fn for_app(app_id: &str) -> Self {
        Self::Family(match app_id {
            "com.crowbaros.StudioSettings" | "com.crowbaros.LeverSettings" => {
                include_bytes!("../../assets/icons/settings.alpha")
            }
            "com.crowbaros.Files" => include_bytes!("../../assets/icons/folder.alpha"),
            "com.crowbaros.Editor" => include_bytes!("../../assets/icons/pencil.alpha"),
            "com.crowbaros.Monitor" => include_bytes!("../../assets/icons/monitor.alpha"),
            "com.crowbaros.Calc" => include_bytes!("../../assets/icons/calculator.alpha"),
            "com.crowbaros.Software" => include_bytes!("../../assets/icons/package.alpha"),
            "com.crowbaros.ThemeStudio" => include_bytes!("../../assets/icons/palette.alpha"),
            "com.crowbaros.Viewer" | "mpv" => include_bytes!("../../assets/icons/image.alpha"),
            "com.crowbaros.Agent" => return Self::Agent,
            "foot" | "footclient" | "foot-server" => include_bytes!("../../assets/icons/terminal.alpha"),
            "chromium" | "chromium-browser" => include_bytes!("../../assets/icons/browser.alpha"),
            _ => include_bytes!("../../assets/icons/application.alpha"),
        })
    }

    fn mask(self, treatment: IconTreatment) -> &'static [u8; 256] {
        let Self::Family(views) = self else {
            return include_bytes!("../../assets/robot.alpha");
        };
        let index = match treatment {
            IconTreatment::Outline => 0,
            IconTreatment::Solid => 1,
            IconTreatment::Duotone => 2,
        };
        &views.as_chunks::<256>().0[index]
    }
}

#[derive(PartialEq, Eq)]
pub(crate) enum Icon {
    Symbol(Symbol, Image),
    Launcher(Image),
}

impl Icon {
    pub(crate) fn for_app(app_id: &str, ink: u32, treatment: IconTreatment) -> Self {
        let mut icon = Icon::Symbol(Symbol::for_app(app_id), Image::new(16, 16));
        icon.refresh(ink, treatment);
        icon
    }

    pub(crate) fn decode(text: &str) -> Option<Self> {
        if text.len() != 2048 || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return None;
        }
        let mut icon = Image::new(16, 16);
        for (i, pixel) in icon.pixels.iter_mut().enumerate() {
            let rgba = u32::from_str_radix(&text[8 * i..8 * i + 8], 16).ok()?;
            *pixel = premultiply(rgba >> 8, rgba & 255);
        }
        Some(Icon::Launcher(icon))
    }

    pub(crate) fn image(&self) -> &Image {
        match self {
            Self::Symbol(_, image) | Self::Launcher(image) => image,
        }
    }

    pub(crate) fn refresh(&mut self, ink: u32, treatment: IconTreatment) -> bool {
        let Self::Symbol(symbol, image) = self else {
            return false;
        };
        let mut changed = false;
        for (pixel, alpha) in image.pixels.iter_mut().zip(symbol.mask(treatment)) {
            let tinted = premultiply(ink, u32::from(*alpha));
            changed |= *pixel != tinted;
            *pixel = tinted;
        }
        changed
    }
}

fn premultiply(rgb: u32, alpha: u32) -> u32 {
    let channel = |shift: u32| (((rgb >> shift) & 255) * alpha + 127) / 255;
    alpha << 24 | channel(16) << 16 | channel(8) << 8 | channel(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_built_in_icons_change_ink_even_when_the_launcher_sends_the_same_pixels() {
        let mut symbol = Icon::for_app("com.crowbaros.Files", 0xff22_2222, IconTreatment::Outline);
        let mut supplied = Icon::Launcher(symbol.image().clone());
        assert!(symbol != supplied);
        let original = symbol.image().clone();
        assert!(symbol.refresh(0xffe5_e5e5, IconTreatment::Outline));
        assert!(!supplied.refresh(0xffe5_e5e5, IconTreatment::Outline));
        assert_eq!(supplied.image(), &original);
        assert_ne!(symbol.image(), &original);
        assert!(symbol.refresh(0xff22_2222, IconTreatment::Outline));
        assert_eq!(symbol.image(), &original);
    }

    #[test]
    fn the_window_symbols_match_the_shells_desktop_ids() {
        use crate::json::{Value, parse_object};

        let written = parse_object(include_str!("../../tests/fixtures/app-ids/window-icons.json")).unwrap();
        for (app_id, name) in written {
            let Value::String(name) = name else {
                panic!("expected a symbol name")
            };
            let Symbol::Family(views) = Symbol::for_app(&app_id) else {
                panic!("expected a native icon")
            };
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("assets/icons")
                .join(format!("{name}.alpha"));
            assert_eq!(views.as_slice(), std::fs::read(path).unwrap(), "{app_id}");
        }
    }

    #[test]
    fn window_aliases_use_the_same_symbols_until_launcher_artwork_arrives() {
        for (alias, app_id) in [("chromium-browser", "chromium"), ("mpv", "com.crowbaros.Viewer")] {
            assert!(Symbol::for_app(alias) == Symbol::for_app(app_id), "{alias}");
        }
    }

    #[test]
    fn the_agent_mark_ignores_treatments_and_unknown_apps_keep_a_window() {
        let mut agent = Icon::for_app("com.crowbaros.Agent", 0xffffffff, IconTreatment::Outline);
        let mut fallback = Icon::for_app("org.example.Files", 0xffffffff, IconTreatment::Outline);
        assert!(
            matches!(fallback, Icon::Symbol(Symbol::Family(views), _) if views == include_bytes!("../../assets/icons/application.alpha"))
        );
        for treatment in [IconTreatment::Solid, IconTreatment::Duotone, IconTreatment::Outline] {
            assert!(!agent.refresh(0xffffffff, treatment));
            assert!(fallback.refresh(0xffffffff, treatment));
            assert!(!fallback.refresh(0xffffffff, treatment));
        }
    }
}
