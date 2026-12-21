// SPDX-License-Identifier: MIT
//! Live GPUI theme palette, filesystem change watcher backed by `crowbar-theme`,
//! and optional `gpui-component` theme synchronization.

mod icons;
mod trials;
mod wallpaper;

pub use wallpaper::{wallpaper_label, watch_user_wallpaper};

pub use crowbar_theme::ThemeSubscription as ThemeWatcher;
use crowbar_theme::{
    ActiveTheme, Theme, ThemeColors, ThemeStore,
    accessibility::{ContrastMode, DisplayColors},
    applications::Application,
    contrast_ratio, mix,
    preferences::AppearancePreferences,
    store::WatchHandle,
    style::{StyleSettings, SurfaceStyle},
};

/// Semantic color palette consumed by all CrowbarOS GPUI UI components.
///
/// Colors are 24-bit `0xRRGGBB` integers ready for `gpui::rgb(...)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UiPalette {
    pub canvas: u32,
    pub surface: u32,
    pub surface_elevated: u32,
    pub text: u32,
    pub muted: u32,
    pub line: u32,
    pub accent: u32,
    pub on_accent: u32,
    pub inks: crowbar_theme::details::Inks,
    pub focus: u32,
    pub danger: u32,
    pub warning: u32,
    pub success: u32,
    pub is_dark: bool,
    pub contrast: ContrastMode,
    pub interface: crate::Typeface,
    pub mono: crate::Typeface,
    /// The text size that rows, buttons and fields are sized to hold.
    pub room: crowbar_theme::typography::TextSize,
    pub icons: crate::IconPalette,
}

impl UiPalette {
    pub fn with_fonts(mut self, fonts: crowbar_theme::typography::ResolvedFonts) -> Self {
        let interface = fonts.interface.value;
        let mono = fonts.monospace.value;
        self.interface = crate::Typeface {
            family: interface.family.name(),
            weight: interface.weight,
            ..self.interface
        };
        self.mono = crate::Typeface {
            family: mono.family.name(),
            weight: mono.weight,
            ..self.mono
        };
        self
    }

    pub fn with_text_size(mut self, size: crowbar_theme::typography::TextSize) -> Self {
        for face in [&mut self.interface, &mut self.mono] {
            face.text_size = size;
            face.leading = size;
        }
        self.room = size;
        self
    }

    /// This palette on a surface too small for larger text: text stops at `most` and
    /// everything that holds text keeps its designed measure.
    pub fn cramped(mut self, most: crowbar_theme::typography::TextSize) -> Self {
        let size = self.text_size().min(most);
        for face in [&mut self.interface, &mut self.mono] {
            face.text_size = size;
            face.leading = size.min(crowbar_theme::typography::TextSize::DEFAULT);
        }
        self.room = crowbar_theme::typography::TextSize::DEFAULT;
        self
    }

    pub fn text_size(self) -> crowbar_theme::typography::TextSize {
        self.interface.text_size
    }

    /// A height or width that holds text: larger beside larger text, never smaller than designed.
    pub fn grow(self, designed: f32) -> gpui::Pixels {
        gpui::px(self.room.grow(designed))
    }

    /// Resolve a translucent desktop against the lightest and darkest possible backdrops.
    pub fn surface_style(self, settings: StyleSettings) -> SurfaceStyle {
        let style = self.contrast.surface_style(settings, true);
        if style.opacity.value == 100 {
            return style;
        }
        let alpha = f64::from(style.opacity.value) / 100.;
        let readable = [0, 0xffffff].into_iter().all(|backdrop| {
            let surface = mix(backdrop, self.canvas, alpha);
            contrast_ratio(self.text, surface) >= 4.5
                && contrast_ratio(self.muted, surface) >= 4.5
                && contrast_ratio(self.focus, surface) >= 4.5
                && contrast_ratio(self.accent, surface) >= 3.
        });
        if readable { style } else { settings.resolve(false) }
    }

    /// A control edge over the actual material on any wallpaper.
    pub fn surface_edge(self, style: SurfaceStyle) -> u32 {
        let alpha = f64::from(style.opacity.value) / 100.;
        if [0, 0xffffff]
            .into_iter()
            .all(|bg| contrast_ratio(self.line, mix(bg, self.canvas, alpha)) >= 3.)
        {
            self.line
        } else {
            self.muted
        }
    }

    /// The desktop background fill, leaving foreground labels and icons opaque.
    pub fn surface_fill(self, style: SurfaceStyle) -> gpui::Hsla {
        gpui::Hsla::from(gpui::rgb(self.canvas)).opacity(f32::from(style.opacity.value) / 100.)
    }

    /// Derive a [`UiPalette`] directly from a [`ThemeColors`] struct and dark/light flag.
    pub fn from_colors(colors: &ThemeColors, dark: bool) -> Self {
        Self {
            canvas: colors.canvas,
            surface: colors.surface,
            surface_elevated: colors.surface_elevated,
            text: colors.text,
            muted: colors.muted,
            line: colors.line,
            accent: colors.accent,
            on_accent: colors.on_accent,
            inks: colors.inks(),
            focus: colors.focus,
            danger: colors.danger,
            warning: colors.warning,
            success: colors.success,
            is_dark: dark,
            contrast: ContrastMode::Standard,
            interface: crate::Typeface::regular(crate::FONT_UI),
            mono: crate::Typeface::regular(crate::FONT_MONO),
            room: crowbar_theme::typography::TextSize::DEFAULT,
            icons: crate::IconPalette {
                treatment: crowbar_theme::icons::Treatment::Outline,
                folder: colors.accent,
            },
        }
    }

    pub fn from_display(display: &DisplayColors) -> Self {
        Self {
            contrast: display.contrast,
            ..Self::from_colors(&display.colors, display.is_dark)
        }
    }

    /// Derive a [`UiPalette`] from a live [`ActiveTheme`].
    pub fn from_active(active: &ActiveTheme) -> Self {
        Self::from_book(active, &crate::FontBook::default())
    }

    pub fn from_book(active: &ActiveTheme, fonts: &crate::FontBook) -> Self {
        let colors = if active.studio && active.contrast != ContrastMode::High {
            Self::studio_neutral()
        } else {
            Self {
                contrast: active.contrast,
                ..Self::from_colors(&active.colors, active.studio || active.appearance.is_dark())
            }
        };
        colors
            .with_fonts(fonts.resolve(active.typography))
            .with_text_size(active.text_size)
            .with_icons(active.icons.resolve(active.studio))
    }

    /// Derive a [`UiPalette`] from a [`Theme`] bundle.
    pub fn from_theme(theme: &Theme) -> Self {
        Self::from_display(&AppearancePreferences::default().display_colors(
            theme.appearance,
            &theme.colors,
            Default::default(),
        ))
    }

    /// CrowbarOS neutral palette with muted status and terminal hues used when Studio Mode is enabled.
    pub fn studio_neutral() -> Self {
        let neutral = ThemeColors::studio_neutral();
        Self::from_colors(&neutral, true)
    }

    /// High-contrast foreground color for text/borders drawn on top of [`Self::danger`].
    pub fn on_danger(&self) -> u32 {
        const DARK_INK: u32 = 0x080d12;
        const LIGHT_INK: u32 = 0xffffff;
        if contrast_ratio(LIGHT_INK, self.danger) >= 4.5 {
            LIGHT_INK
        } else {
            crowbar_theme::ensure_contrast(DARK_INK, self.danger, 4.5)
        }
    }

    /// Soft translucent fill (`0xRRGGBBAA`) for active/selected list and menu rows.
    pub const fn selection_bg(&self) -> u32 {
        ((self.inks.selection & 0x00ff_ffff) << 8) | crowbar_theme::color::SELECTION_ALPHA as u32
    }

    /// High-contrast signal accent for icons and section labels on canvas/surface backgrounds.
    pub const fn signal_fg(&self) -> u32 {
        self.focus
    }
}

impl Default for UiPalette {
    fn default() -> Self {
        Self::from_theme(&crowbar_theme::builtin::nullkeel_dark())
    }
}

/// Load the person's active [`ActiveTheme`] from [`ThemeStore::for_user`], falling back to
/// Nullkeel Dark when user theme storage is unavailable.
pub fn load_user_active_theme() -> ActiveTheme {
    ThemeStore::for_user().map_or_else(|_| ActiveTheme::fallback(), |store| store.load_active())
}

struct UserTheme {
    active: ActiveTheme,
    wallpapers: async_channel::Receiver<Option<crowbar_theme::wallpaper::Status>>,
    _watch: Option<WatchHandle>,
    _trials: Option<std::os::unix::net::UnixStream>,
}

impl gpui::Global for UserTheme {}

impl UserTheme {
    fn prepare(
        watcher: Result<ThemeWatcher, String>,
        app: Option<Application>,
    ) -> (Self, async_channel::Receiver<ActiveTheme>) {
        let socket = crowbar_protocol::launcher::trial_socket(|| {
            watcher.as_ref().is_ok_and(|w| w.store().uses_account_config())
        });
        Self::prepare_with_socket(watcher, socket, app)
    }

    fn prepare_with_socket(
        watcher: Result<ThemeWatcher, String>,
        socket: Option<std::path::PathBuf>,
        app: Option<Application>,
    ) -> (Self, async_channel::Receiver<ActiveTheme>) {
        let (tx, rx) = async_channel::bounded(1);
        let (changes, wallpapers) = async_channel::bounded(1);
        let (active, watch, trials) = match watcher {
            Ok(watcher) => {
                let store = watcher.store().clone();
                let saved = trials::Saved::resolve(&store, watcher.saved(), app);
                let initial = saved.active.clone();
                let _ = changes.force_send(watcher.wallpaper_status());
                let shared = trials::Shared::new(app, saved, tx);
                let trials = socket.and_then(|path| shared.clone().follow(store.clone(), path).ok());
                let watch = watcher.spawn_with_choice(move |saved| {
                    let _ = changes.force_send(
                        saved
                            .as_ref()
                            .map(crowbar_theme::store::SavedAppearance::wallpaper_status),
                    );
                    shared.saved(trials::Saved::resolve(&store, saved.as_ref(), app))
                });
                (initial, watch.map_err(|error| error.to_string()), trials)
            }
            Err(error) => {
                let active = ThemeStore::for_user().map_or_else(
                    |_| ActiveTheme::fallback(),
                    |store| trials::Saved::resolve(&store, store.display_appearance().ok().as_ref(), app).active,
                );
                (active, Err(error), None)
            }
        };
        if let Err(error) = &watch {
            eprintln!("Could not watch the saved appearance: {error}");
        }
        (
            Self {
                active,
                wallpapers,
                _watch: watch.ok(),
                _trials: trials,
            },
            rx,
        )
    }

    fn install(mut self, rx: async_channel::Receiver<ActiveTheme>, cx: &mut gpui::App) {
        if let Ok(active) = rx.try_recv() {
            self.active = active;
        }
        wallpaper::install(self.wallpapers.clone(), cx);
        cx.set_global(self);
        cx.spawn(async move |cx| {
            while let Ok(active) = rx.recv().await {
                cx.update(|cx| {
                    if cx.try_global::<Self>().is_some_and(|theme| theme.active != active) {
                        cx.global_mut::<Self>().active = active;
                    }
                });
            }
        })
        .detach();
    }
}

/// Prepare the initial theme before GPUI runs and share one subscription across the app's views.
pub fn with_user_theme(start: impl FnOnce(&mut gpui::App) + 'static) -> impl FnOnce(&mut gpui::App) {
    start_with_theme(None, start)
}

/// Share one app-specific palette across all views, following desktop trials only when requested.
pub fn with_app_theme(app: Application, start: impl FnOnce(&mut gpui::App) + 'static) -> impl FnOnce(&mut gpui::App) {
    start_with_theme(Some(app), start)
}

fn start_with_theme(
    app: Option<Application>,
    start: impl FnOnce(&mut gpui::App) + 'static,
) -> impl FnOnce(&mut gpui::App) {
    let watcher = ThemeWatcher::for_user();
    let (theme, changes) = UserTheme::prepare(watcher, app);
    move |cx| {
        theme.install(changes, cx);
        start(cx);
    }
}

/// Subscribe an entity to the app's live appearance until it is released.
pub fn spawn_theme_watcher<T, F>(cx: &mut gpui::Context<T>, on_change: F)
where
    T: 'static,
    F: FnMut(&mut T, ActiveTheme, &mut gpui::Context<T>) + 'static,
{
    watch_user_theme(cx, on_change);
}

fn ensure_theme(cx: &mut gpui::App) {
    if !cx.has_global::<UserTheme>() {
        let (theme, changes) = UserTheme::prepare(ThemeWatcher::for_user(), None);
        theme.install(changes, cx);
    }
}

/// Return the subscribed snapshot and deliver later changes to the entity.
pub fn watch_user_theme<T, F>(cx: &mut gpui::Context<T>, mut on_change: F) -> ActiveTheme
where
    T: 'static,
    F: FnMut(&mut T, ActiveTheme, &mut gpui::Context<T>) + 'static,
{
    ensure_theme(cx);
    let subscription = cx.observe_global::<UserTheme>(move |entity, cx| {
        on_change(entity, cx.global::<UserTheme>().active.clone(), cx);
    });
    cx.on_release(move |_, _| drop(subscription)).detach();
    cx.global::<UserTheme>().active.clone()
}

fn watch_palette<T, F>(cx: &mut gpui::Context<T>, on_change: F) -> (ActiveTheme, UiPalette)
where
    T: 'static,
    F: FnMut(&mut T, ActiveTheme, UiPalette, &mut gpui::Context<T>) + 'static,
{
    ensure_theme(cx);
    let deliver = std::rc::Rc::new(std::cell::RefCell::new(on_change));
    let update = move |entity: &mut T, cx: &mut gpui::Context<T>| {
        let active = cx.global::<UserTheme>().active.clone();
        let palette = UiPalette::from_book(&active, &crate::FontBook::current(cx));
        deliver.borrow_mut()(entity, active, palette, cx);
    };
    let saved = cx.observe_global::<UserTheme>(update.clone());
    let fonts = cx.observe_global::<crate::FontBook>(update);
    cx.on_release(move |_, _| drop((saved, fonts))).detach();
    let active = cx.global::<UserTheme>().active.clone();
    let palette = UiPalette::from_book(&active, &crate::FontBook::current(cx));
    (active, palette)
}

/// Load the initial user [`UiPalette`] and spawn a live watcher that delivers updated palettes.
pub fn watch_user_palette<T, F>(cx: &mut gpui::Context<T>, mut on_change: F) -> UiPalette
where
    T: 'static,
    F: FnMut(&mut T, UiPalette, &mut gpui::Context<T>) + 'static,
{
    watch_palette(cx, move |entity, _, palette, cx| on_change(entity, palette, cx)).1
}

/// Synchronize `gpui_component::Theme` with a CrowbarOS [`UiPalette`].
#[cfg(feature = "gpui-component")]
pub fn sync_component_theme(palette: UiPalette, cx: &mut gpui::App) {
    use gpui::{rgb, rgba};
    use gpui_component::{Theme, ThemeMode};

    Theme::change(
        if palette.is_dark {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        },
        None,
        cx,
    );
    // Use Theme::update so gpui_component refreshes theme.tokens (used by Root and controls), not just colors.
    Theme::update(cx, |theme| {
        theme.font_family = palette.interface.family.into();
        theme.font_size = palette.interface.px(16.);
        theme.mono_font_family = palette.mono.family.into();
        theme.mono_font_size = palette.mono.px(13.);
        theme.colors.background = rgb(palette.canvas).into();
        theme.colors.foreground = rgb(palette.text).into();
        theme.colors.border = rgb(palette.line).into();
        theme.colors.primary = rgb(palette.accent).into();
        theme.colors.primary_foreground = rgb(palette.on_accent).into();
        theme.colors.primary_hover = rgb(palette.inks.hover).into();
        theme.colors.primary_active = rgb(palette.inks.pressed).into();
        theme.colors.ring = rgb(palette.focus).into();
        theme.colors.caret = rgb(palette.focus).into();
        theme.colors.selection = rgba(palette.selection_bg()).into();
        theme.colors.input = rgb(palette.line).into();
        let config = if palette.is_dark {
            &theme.dark_theme
        } else {
            &theme.light_theme
        };
        theme.shadow = palette.contrast != ContrastMode::High && config.shadow.unwrap_or(true);
        theme.colors.muted_foreground = rgb(palette.muted).into();
    });
}

/// Load the initial user [`ActiveTheme`], sync `gpui_component::Theme`, and spawn a live watcher
/// that automatically re-syncs `gpui_component::Theme` before invoking `on_change`.
#[cfg(feature = "gpui-component")]
pub fn watch_component_theme<T, F>(cx: &mut gpui::Context<T>, mut on_change: F) -> (ActiveTheme, UiPalette)
where
    T: 'static,
    F: FnMut(&mut T, ActiveTheme, UiPalette, &mut gpui::Context<T>) + 'static,
{
    let (active, palette) = watch_palette(cx, move |entity, active, palette, cx| {
        sync_component_theme(palette, cx);
        on_change(entity, active, palette, cx);
    });
    sync_component_theme(palette, cx);
    (active, palette)
}

/// Subscribe one entity to an explicit theme store until the entity is released.
pub fn spawn_theme_watcher_with<T, F>(watcher: ThemeWatcher, cx: &mut gpui::Context<T>, mut on_change: F)
where
    T: 'static,
    F: FnMut(&mut T, ActiveTheme, &mut gpui::Context<T>) + 'static,
{
    let (tx, rx) = async_channel::bounded(1);
    let Ok(watch) = watcher.spawn_with(move |active| tx.force_send(active).is_ok()) else {
        return;
    };
    cx.on_release(move |_, _| drop(watch)).detach();
    cx.spawn(async move |this, cx| {
        while let Ok(active) = rx.recv().await {
            if this.update(cx, |entity, cx| on_change(entity, active, cx)).is_err() {
                break;
            }
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_theme::{Appearance, SCHEMA_VERSION, builtin};
    use std::{
        fs,
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
        time::{SystemTime, UNIX_EPOCH},
    };

    mod trials;

    static TEST_DIR_COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TempStore {
        root: PathBuf,
        store: ThemeStore,
    }

    impl TempStore {
        fn new(label: &str) -> Self {
            let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
            let seq = TEST_DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
            let root =
                std::env::temp_dir().join(format!("crowbar-ui-test-{label}-{}-{stamp}-{seq}", std::process::id()));
            let config_dir = root.join("xdg/crowbaros");
            let system_dir = root.join("system-themes");
            fs::create_dir_all(&config_dir).unwrap();
            fs::create_dir_all(&system_dir).unwrap();
            let store = ThemeStore::new(config_dir, system_dir);
            Self { root, store }
        }
    }

    impl Drop for TempStore {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn make_active(theme: Theme, studio: bool) -> ActiveTheme {
        ActiveTheme {
            schema_version: SCHEMA_VERSION,
            theme_id: theme.id,
            theme_name: theme.name,
            appearance: theme.appearance,
            studio,
            background: theme.backgrounds.first().cloned(),
            background_path: None,
            background_revision: None,
            colors: theme.colors,
            contrast: Default::default(),
            visuals: Default::default(),
            typography: Default::default(),
            text_size: Default::default(),
            icons: Default::default(),
            cursor: Default::default(),
            generation: 1,
        }
    }

    #[test]
    fn palette_from_active_handles_dark_light_warm_paper_and_studio_override() {
        let dark_theme = builtin::nullkeel_dark();
        let dark = UiPalette::from_active(&make_active(dark_theme.clone(), false));
        assert!(dark.is_dark);
        assert_eq!(dark.canvas, 0x080d12);
        assert_eq!(dark.surface, 0x17212b);
        assert_eq!(dark.surface_elevated, dark_theme.colors.surface_elevated);
        assert_eq!(dark.text, 0xd8e5ec);
        assert_eq!(dark.muted, 0xa8bac7);
        assert_eq!(dark.line, 0x667781);
        assert_eq!(dark.accent, 0x49d7e8);
        assert_eq!(dark.on_accent, 0x080d12);
        assert_eq!(dark.focus, 0x79eafa);
        assert_eq!(dark.danger, dark_theme.colors.danger);
        assert_eq!(dark.warning, dark_theme.colors.warning);
        assert_eq!(dark.success, dark_theme.colors.success);

        let light = UiPalette::from_active(&make_active(builtin::nullkeel_light(), false));
        assert!(!light.is_dark);
        assert_eq!(light.canvas, 0xf4f7f9);
        assert_eq!(light.surface, 0xeaf0f3);
        assert_eq!(light.text, 0x080d12);
        assert_eq!(light.focus, 0x003c48);

        let paper = UiPalette::from_active(&make_active(builtin::warm_paper(), false));
        assert!(!paper.is_dark);
        assert_eq!(paper.canvas, 0xf7f2e8);
        assert_eq!(paper.surface, 0xeae3d7);
        assert_eq!(paper.focus, 0x243934);

        let studio = UiPalette::from_active(&make_active(builtin::nullkeel_light(), true));
        let neutral = ThemeColors::studio_neutral();
        assert!(studio.is_dark);
        assert_eq!(studio, UiPalette::from_colors(&neutral, true));
        assert_eq!(studio.canvas, 0x111111);
        assert_eq!(studio.surface, 0x212121);
        assert_eq!(studio.accent, 0xe5e5e5);
        assert_eq!(studio.on_accent, 0x111111);
        assert_eq!(studio.focus, 0xe5e5e5);
    }

    #[test]
    fn desktop_fills_keep_the_installed_palettes_and_studio_readable_over_wallpaper() {
        use crowbar_theme::style::Opacity;

        let temp = TempStore::new("materials");
        let system = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../crowbar-theme");
        let themes = ThemeStore::new(temp.root.join("config"), system).list_themes();
        assert!(themes.len() > crowbar_theme::BUILTIN_THEME_IDS.len());
        let installed = themes.iter().map(|t| (t.id.as_str(), UiPalette::from_theme(t)));
        for (id, palette) in installed.chain([("studio", UiPalette::studio_neutral())]) {
            assert_eq!(palette.contrast, ContrastMode::Standard, "{id}");
            for ground in [palette.canvas, palette.surface, palette.surface_elevated] {
                let selected = crowbar_theme::color::selection_background(ground, palette.inks.selection);
                assert!(contrast_ratio(crate::compact::signal(palette), selected) >= 4.5, "{id}");
            }
            for (opacity, requested) in [(Opacity::Glass, 90), (Opacity::Tinted, 96), (Opacity::Opaque, 100)] {
                let style = palette.surface_style(StyleSettings {
                    opacity,
                    ..Default::default()
                });
                assert_eq!(style.opacity.choice, requested);
                assert!(style.opacity.value == requested || style.opacity.value == 100);
                let fill = palette.surface_fill(style);
                assert!((fill.a - f32::from(style.opacity.value) / 100.).abs() < 0.001);
                for backdrop in [0, 0xffffff] {
                    let surface = mix(backdrop, palette.canvas, f64::from(style.opacity.value) / 100.);
                    for (ink, minimum) in [
                        (palette.text, 4.5),
                        (palette.muted, 4.5),
                        (palette.focus, 4.5),
                        (palette.accent, 3.),
                        (palette.surface_edge(style), 3.),
                    ] {
                        let ratio = contrast_ratio(ink, surface);
                        assert!(
                            ratio >= minimum,
                            "{id}: {opacity:?} {ink:06x} on {surface:06x} is {ratio}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn all_filled_danger_buttons_keep_their_label_readable() {
        let mut p = UiPalette::default();
        for ink in 0..=255 {
            p.danger = ink * 0x010101;
            assert!(contrast_ratio(p.on_danger(), p.danger) >= 4.5, "{:06x}", p.danger);
        }
    }

    #[test]
    fn a_private_theme_preview_uses_readable_ink_without_editing_its_source() {
        let mut theme = builtin::nullkeel_dark();
        theme.colors.text = theme.colors.canvas;
        let p = UiPalette::from_theme(&theme);
        assert!(contrast_ratio(p.text, p.canvas) >= 4.5);
        assert_eq!(theme.colors.text, theme.colors.canvas);
    }

    #[test]
    fn palette_on_danger_maintains_wcag_contrast_across_builtins() {
        for theme in builtin::builtin_themes() {
            let p = UiPalette::from_theme(&theme);
            let fg = p.on_danger();
            assert!(
                contrast_ratio(fg, p.danger) >= 4.5,
                "on_danger contrast too low for {}: {:.2}",
                theme.id,
                contrast_ratio(fg, p.danger)
            );
        }
    }

    #[test]
    fn theme_watcher_detects_creation_switch_and_studio_changes() {
        let fx = TempStore::new("watcher");
        let mut watcher = ThemeWatcher::new(fx.store.clone()).unwrap();

        assert_eq!(watcher.revision(), Some(0));
        assert!(watcher.drain().unwrap().is_none());
        assert_eq!(watcher.current().theme_id, "nullkeel-dark");
        assert!(!fx.store.appearance_directory().exists());

        fx.store.apply_theme("tokyo-night", None, Some(false)).unwrap();
        let changed = watcher
            .drain()
            .unwrap()
            .expect("watcher must detect initial theme write");
        assert_eq!(changed.theme_id, "tokyo-night");
        assert_eq!(changed.appearance, Appearance::Dark);
        assert!(!changed.studio);
        assert_eq!(watcher.revision(), Some(1));
        assert!(watcher.drain().unwrap().is_none());

        fx.store.apply_theme("catppuccin-mocha", None, Some(false)).unwrap();
        let next = watcher.drain().unwrap().expect("watcher must detect theme switch");
        assert_eq!(next.theme_id, "catppuccin-mocha");
        assert_eq!(UiPalette::from_active(&next).canvas, 0x1e1e2e);
        assert!(watcher.drain().unwrap().is_none());

        fx.store.apply_theme("catppuccin-mocha", None, Some(true)).unwrap();
        let studio = watcher.drain().unwrap().expect("watcher must detect studio toggle");
        assert!(studio.studio);
        assert_eq!(UiPalette::from_active(&studio), UiPalette::studio_neutral());

        assert!(watcher.drain().unwrap().is_none());
        assert_eq!(watcher.current(), studio);
        fs::remove_dir_all(fx.store.appearance_directory()).unwrap();
        let fallback = watcher
            .drain()
            .unwrap()
            .expect("watcher must detect removal of the active revision");
        assert_eq!(fallback.theme_id, "nullkeel-dark");
        assert_eq!(watcher.revision(), Some(0));
        assert!(watcher.drain().unwrap().is_none());

        fx.store.apply_theme("nord", None, Some(false)).unwrap();
        assert_eq!(watcher.drain().unwrap().unwrap().theme_id, "nord");
        assert!(watcher.drain().unwrap().is_none());
        assert_eq!(watcher.current().theme_id, "nord");
    }

    #[test]
    fn duplicate_events_and_older_revisions_do_not_redraw_the_app() {
        let fx = TempStore::new("duplicate");
        fx.store.apply_theme("tokyo-night", None, None).unwrap();
        let path = fx.store.active_path();
        let stale = fs::read(&path).unwrap();
        fx.store.apply_theme("warm-paper", None, None).unwrap();
        let mut watcher = ThemeWatcher::new(fx.store.clone()).unwrap();
        let current = fs::read(&path).unwrap();
        fs::write(&path, &current).unwrap();
        assert!(watcher.drain().unwrap().is_none(), "same revision was delivered twice");
        fs::write(&path, stale).unwrap();
        assert!(
            watcher.drain().unwrap().is_none(),
            "a stale revision replaced the current palette"
        );
        fs::write(&path, current).unwrap();
        assert!(watcher.drain().unwrap().is_none());
    }

    #[gpui::test]
    fn app_views_share_the_initial_snapshot_and_receive_only_the_latest_pending_palette(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext;

        let light = make_active(builtin::nullkeel_light(), false);
        let studio = make_active(builtin::warm_paper(), true);
        let (tx, rx) = async_channel::bounded(1);
        let initial = UserTheme {
            active: ActiveTheme::fallback(),
            wallpapers: async_channel::bounded(1).1,
            _watch: None,
            _trials: None,
        };
        tx.force_send(light.clone()).unwrap();
        cx.update(|cx| initial.install(rx, cx));
        let view = |cx: &mut gpui::Context<Vec<UiPalette>>| {
            let first = watch_user_palette(cx, |palettes, palette, _| palettes.push(palette));
            vec![first]
        };
        let a = cx.new(view);
        let b = cx.new(view);
        cx.run_until_parked();
        let first = UiPalette::from_active(&light);
        cx.update(|cx| {
            assert_eq!(a.read(cx), &[first]);
            assert_eq!(b.read(cx), &[first]);
        });
        tx.force_send(make_active(builtin::warm_paper(), false)).unwrap();
        tx.force_send(studio.clone()).unwrap();
        cx.run_until_parked();
        let expected = [first, UiPalette::studio_neutral()];
        cx.update(|cx| {
            assert_eq!(a.read(cx), &expected);
            assert_eq!(b.read(cx), &expected);
        });
        drop(a);
        tx.force_send(studio).unwrap();
        cx.run_until_parked();
        cx.update(|cx| assert_eq!(b.read(cx), &expected));
        tx.force_send(light).unwrap();
        cx.run_until_parked();
        cx.update(|cx| assert_eq!(b.read(cx), &[first, UiPalette::studio_neutral(), first]));
        let mut changed = make_active(builtin::nullkeel_light(), true);
        crowbar_theme::typography::FontEdits {
            pairing: Some(crowbar_theme::typography::Pairing::Traditional),
            monospace_weight: Some(crowbar_theme::typography::Weight::Bold),
            ..Default::default()
        }
        .apply(&mut changed.typography);
        changed.text_size = crowbar_theme::typography::TextSize::new(15).unwrap();
        tx.force_send(changed).unwrap();
        cx.run_until_parked();
        cx.update(|cx| {
            let last = *b.read(cx).last().unwrap();
            assert_eq!(last.canvas, UiPalette::studio_neutral().canvas);
            assert_eq!(last.interface.family, crate::FONT_UI);
            assert_eq!(last.interface.px(13.), gpui::px(15.));
            assert_eq!(last.mono.family, crate::FONT_MONO);
            assert_eq!(last.mono.px(13.), gpui::px(15.));
            assert_eq!(last.mono.font().weight, gpui::FontWeight::BOLD);
        });
    }

    #[test]
    fn a_cramped_palette_caps_its_text_and_keeps_designed_rows_and_lines() {
        use crowbar_theme::typography::TextSize;

        let most = TextSize::DEFAULT;
        for size in TextSize::STOPS {
            let chosen = UiPalette::default().with_text_size(size);
            assert_eq!(chosen.grow(32.), gpui::px(size.grow(32.)));
            assert_eq!(chosen.interface.line(18.), chosen.interface.px(18.));
            let cramped = chosen.cramped(most);
            assert_eq!(cramped.text_size(), size.min(most));
            assert_eq!(cramped.mono.text_size, size.min(most));
            assert_eq!(cramped.grow(32.), gpui::px(32.));
            assert_eq!(cramped.interface.px(13.), gpui::px(f32::from(size.min(most).px())));
            assert_eq!(cramped.interface.line(18.), gpui::px(size.min(most).scale(18.)));
            assert!(cramped.interface.line(18.) <= gpui::px(18.));
        }
    }

    #[test]
    fn palette_default_matches_nullkeel_dark() {
        let def = UiPalette::default();
        assert!(def.is_dark);
        assert_eq!(def.canvas, 0x080d12);
        assert_eq!(def.accent, 0x49d7e8);
        assert_eq!(def.signal_fg(), 0x79eafa);
        assert_eq!(def.selection_bg(), 0x79eafa24);

        let light = UiPalette::from_theme(&builtin::nullkeel_light());
        assert_eq!(light.signal_fg(), 0x003c48);
        assert_eq!(light.selection_bg(), 0x003c4824);
    }

    #[test]
    fn typography_tokens_match_design_system() {
        assert_eq!(crate::FONT_UI, "Manrope");
        assert_eq!(crate::FONT_MONO, "IBM Plex Mono");
        assert_eq!(crate::TEXT_TITLE, 28.0);
        assert_eq!(crate::TEXT_SECTION, 14.0);
        assert_eq!(crate::TEXT_BODY, 13.0);
        assert_eq!(crate::TEXT_LABEL, 13.0);
        assert_eq!(crate::TEXT_SUPPORTING, 12.0);
        assert_eq!(crate::TEXT_TECHNICAL, 11.0);
        assert_eq!(crate::TEXT_SELECTION_LABEL, 10.0);
    }

    #[test]
    fn theme_watcher_detects_a_new_revision_with_the_same_timestamp() {
        let fx = TempStore::new("appearance-watch");
        fx.store.apply_theme("nullkeel-light", None, Some(false)).unwrap();
        let mut watcher = ThemeWatcher::new(fx.store.clone()).unwrap();
        assert_eq!(UiPalette::from_active(&watcher.current()).canvas, 0xf4f7f9);
        assert!(watcher.drain().unwrap().is_none());

        let head = fx.store.active_path();
        let mtime = head.metadata().unwrap().modified().unwrap();
        fx.store.apply_theme("warm-paper", None, Some(false)).unwrap();
        fs::File::open(head).unwrap().set_modified(mtime).unwrap();
        let paper = watcher
            .drain()
            .unwrap()
            .expect("a new revision is visible even with the same timestamp");
        assert_eq!(paper.theme_id, "warm-paper");
        assert_eq!(UiPalette::from_active(&paper).canvas, 0xf7f2e8);
    }

    #[cfg(feature = "gpui-component")]
    #[gpui::test]
    fn high_contrast_fields_keep_a_visible_border_and_release_the_shadow_override(cx: &mut gpui::TestAppContext) {
        use gpui::rgb;
        use gpui_component::Theme;

        cx.update(|cx| {
            gpui_component::init(cx);
            let prefs = AppearancePreferences {
                high_contrast: true,
                ..Default::default()
            };
            for design in [builtin::nullkeel_dark(), builtin::nullkeel_light()] {
                let normal = UiPalette::from_theme(&design);
                sync_component_theme(normal, cx);
                let shadow = Theme::global(cx).shadow;
                let high = UiPalette::from_display(&prefs.display_colors(
                    design.appearance,
                    &design.colors,
                    Default::default(),
                ));
                sync_component_theme(high, cx);
                let theme = Theme::global(cx);
                assert_eq!(theme.colors.input, rgb(high.line).into());
                assert!(contrast_ratio(high.line, high.canvas) >= 3.);
                assert_eq!(theme.colors.ring, rgb(high.focus).into());
                assert!(!theme.shadow);
                sync_component_theme(normal, cx);
                assert_eq!(Theme::global(cx).shadow, shadow);
            }
        });
    }

    #[cfg(feature = "gpui-component")]
    #[gpui::test]
    fn a_personal_palette_carries_its_own_button_states_and_row_tint_into_controls(cx: &mut gpui::TestAppContext) {
        use crowbar_theme::color::Rgb;
        use gpui::{rgb, rgba};
        use gpui_component::Theme;

        cx.update(|cx| {
            gpui_component::init(cx);
            let mut theme = builtin::nullkeel_dark();
            theme.colors.details.selection = Some(Rgb::from_color(0xb3aaff));
            theme.colors.details.hover = Some(Rgb::from_color(0xbbffcc));
            theme.colors.details.pressed = Some(Rgb::from_color(0x99eebb));
            let palette = UiPalette::from_theme(&theme);
            sync_component_theme(palette, cx);
            let colors = &Theme::global(cx).colors;
            assert_eq!(palette.selection_bg(), 0xb3aaff24);
            assert_eq!(colors.selection, rgba(0xb3aaff24).into());
            assert_eq!(colors.primary_hover, rgb(0xbbffcc).into());
            assert_eq!(colors.primary_active, rgb(0x99eebb).into());
            assert_eq!(colors.ring, rgb(theme.colors.focus).into());
        });
    }

    #[cfg(feature = "gpui-component")]
    #[gpui::test]
    fn native_and_component_inputs_share_a_visible_selection_on_matching_backgrounds(cx: &mut gpui::TestAppContext) {
        use crowbar_theme::color::{Rgb, selection_background};
        use gpui::rgba;
        use gpui_component::Theme;

        cx.update(|cx| {
            gpui_component::init(cx);
            for mut theme in [builtin::nullkeel_dark(), builtin::nullkeel_light()] {
                let c = &theme.colors;
                for ground in [c.canvas, c.surface, c.surface_elevated] {
                    theme.colors.details.selection = Some(Rgb::from_color(ground));
                    let palette = UiPalette::from_theme(&theme);
                    sync_component_theme(palette, cx);
                    let ink = palette.inks.selection;
                    assert_eq!(theme.colors.selection_tint(), ground);
                    assert_eq!(ink, palette.focus);
                    assert!(crowbar_theme::contrast_ratio(ink, selection_background(ground, ink)) >= 3.);
                    assert_eq!(Theme::global(cx).colors.selection, rgba(palette.selection_bg()).into());
                }
            }
        });
    }

    #[cfg(feature = "gpui-component")]
    #[gpui::test]
    fn sync_component_theme_sets_all_palette_and_font_roles(cx: &mut gpui::TestAppContext) {
        use gpui::{rgb, rgba};
        use gpui_component::Theme;

        cx.update(|cx| {
            gpui_component::init(cx);
            let light = UiPalette::from_theme(&builtin::nullkeel_light());
            sync_component_theme(light, cx);
            let theme = Theme::global(cx);
            assert_eq!(theme.font_family.as_ref(), crate::FONT_UI);
            assert_eq!(theme.mono_font_family.as_ref(), crate::FONT_MONO);
            assert_eq!(theme.colors.background, rgb(light.canvas).into());
            assert_eq!(theme.colors.foreground, rgb(light.text).into());
            assert_eq!(theme.colors.border, rgb(light.line).into());
            assert_eq!(theme.colors.ring, rgb(light.focus).into());
            assert_eq!(theme.colors.caret, rgb(light.focus).into());
            assert_eq!(theme.colors.selection, rgba(light.selection_bg()).into());
            assert_eq!(theme.colors.input, rgb(light.line).into());
            assert_eq!(theme.colors.muted_foreground, rgb(light.muted).into());
            // The library's `Root` paints its tokens' background, not `colors`.
            let canvas: gpui::Hsla = rgb(light.canvas).into();
            assert_eq!(theme.tokens.background, canvas.into());
            let line: gpui::Hsla = rgb(light.line).into();
            assert_eq!(theme.tokens.input, line.into());
            let mut fonts = crowbar_theme::typography::Typography::default();
            crowbar_theme::typography::FontEdits {
                pairing: Some(crowbar_theme::typography::Pairing::Modern),
                ..Default::default()
            }
            .apply(&mut fonts);
            let larger = crowbar_theme::typography::TextSize::new(15).unwrap();
            sync_component_theme(light.with_fonts(fonts.requested()).with_text_size(larger), cx);
            let theme = Theme::global(cx);
            assert_eq!(theme.font_family.as_ref(), "Inter");
            assert_eq!(theme.mono_font_family.as_ref(), "JetBrains Mono");
            assert_eq!(theme.font_size, gpui::px(18.));
            assert_eq!(theme.mono_font_size, gpui::px(15.));
        });
    }
}
