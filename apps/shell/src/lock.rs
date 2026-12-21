// SPDX-License-Identifier: MIT
//! Lock screen view, Nightwatch layout geometry, person label discovery, and
//! lock-screen lifecycle.

use gpui::{layer_shell::Anchor, layer_shell::*, prelude::*, *};

use crate::{
    compositor,
    model::{Model, close_active_popover},
    notification_cards, quick_settings,
    ui::{LOCK_LAYER, Unlock, asset, icon, layer},
};

pub(crate) const LOCK_GROUND: u32 = 0x030b13;
pub(crate) const LOCK_VOID: u32 = 0x080d12;
const LOCK_ABYSS: u32 = 0x17212b;
const LOCK_STEEL: u32 = 0x6d8191;
const LOCK_LINE: u32 = 0x364957;
const LOCK_FROST: u32 = 0xd8e5ec;
const LOCK_MUTED: u32 = 0xa8bac7;
const LOCK_ERROR: u32 = 0xff8a80;
const NIGHTWATCH_RATIO: f32 = 1672.0 / 941.0;
const LOGO_RATIO: f32 = 180.0 / 850.0;
const MAX_VISIBLE_DOTS: usize = 22;

#[derive(Clone, Copy, Debug, PartialEq)]
struct LockLayout {
    left_pad: f32,
    top_pad: f32,
    bottom_pad: f32,
    clock_size: f32,
    date_size: f32,
    login_gap: f32,
    field_width: f32,
    field_height: f32,
    avatar: f32,
    art_height: f32,
    logo_width: f32,
    logo_height: f32,
}

impl LockLayout {
    fn for_viewport(width: f32, height: f32) -> Self {
        let w = if width > 0. { width } else { 1600. };
        let h = if height > 0. { height } else { 900. };
        let compact = w < 640. || h < 500.;
        let short = h < 256.;
        let tight = h < 180.;
        let left_pad = (w * if short { 0.055 } else { 0.082 }).clamp(8., 156.);
        let available = (w - 2. * left_pad).max(1.);
        let background = h.min(w * 0.78);
        let field_width = (w - left_pad - background * 0.72).clamp(136., 370.).min(available);
        let art_height = background.min((w - left_pad - field_width).max(1.) / 0.66);
        let clock_size = if compact {
            (h * 0.16).clamp(24., 64.)
        } else {
            (h * 0.138).clamp(64., 140.)
        }
        .min(w * 0.14);
        let date_size = if tight || field_width < 166. {
            0.
        } else if compact {
            (h * 0.04).clamp(12., 16.)
        } else {
            (h * 0.025).clamp(16., 25.)
        };
        let (top_pad, bottom_pad, login_gap, avatar, field_height, logo_width) = if short {
            (h * 0.055, 4., h * 0.05, if tight { 0. } else { 24. }, 32., 0.)
        } else if compact {
            let logo = if h >= 300. && field_width >= 166. { 160. } else { 0. };
            (h * 0.09, h * 0.04, h * 0.072, 32., 40., logo)
        } else {
            (
                (h * 0.145).clamp(40., 160.),
                (h * 0.042).clamp(24., 48.),
                (h * 0.115).clamp(36., 120.),
                44.,
                52.,
                (w * 0.145).clamp(186., 236.),
            )
        };
        Self {
            left_pad,
            top_pad,
            bottom_pad,
            clock_size,
            date_size,
            login_gap,
            field_width,
            field_height,
            avatar,
            art_height,
            logo_width,
            logo_height: logo_width * LOGO_RATIO,
        }
    }

    fn compact(self) -> bool {
        self.field_height < 52.
    }

    fn short(self) -> bool {
        self.field_height <= 32.
    }

    fn person(self, name: String) -> Div {
        let compact = self.compact();
        let avatar = self.avatar;
        div()
            .flex()
            .items_center()
            .gap(px(if compact { 8. } else { 15. }))
            .mb(px(if self.short() {
                5.
            } else if compact {
                10.
            } else {
                22.
            }))
            .when(avatar > 0., |row| {
                row.child(
                    div()
                        .size(px(avatar))
                        .flex_none()
                        .rounded_full()
                        .bg(rgb(LOCK_ABYSS))
                        .border_1()
                        .border_color(rgb(LOCK_LINE))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon("user", LOCK_FROST, (avatar * 0.5).min(20.))),
                )
            })
            .child(
                div()
                    .debug_selector(|| "Sign-in name".into())
                    .min_w_0()
                    .truncate()
                    .when(compact, |d| d.line_height(px(18.)))
                    .text_size(px(if self.short() {
                        14.
                    } else if compact {
                        16.
                    } else {
                        20.
                    }))
                    .child(name),
            )
    }

    fn status(self, password: bool, busy: bool, error: Option<String>, accent: u32) -> Stateful<Div> {
        let compact = self.compact();
        let failed = error.is_some();
        let (message, color, dot) = match error {
            Some(error) => (error, LOCK_ERROR, Some(LOCK_ERROR)),
            None if busy => ("Checking password…".into(), LOCK_MUTED, Some(accent)),
            None if password && self.field_width < 166. => ("Enter to sign in".into(), LOCK_MUTED, None),
            None if password => ("Sign in to your workspace".into(), LOCK_MUTED, None),
            None => ("Press Enter to unlock".into(), LOCK_MUTED, None),
        };
        div()
            .id("sign-in-status")
            .debug_selector(|| "Sign-in status".into())
            .role(if failed { Role::Alert } else { Role::Status })
            .aria_label(message.clone())
            .mt(px(if self.short() {
                4.
            } else if compact {
                8.
            } else {
                14.
            }))
            .min_h(px(if compact { 15. } else { 20. }))
            .flex()
            .items_center()
            .gap(px(if compact { 5. } else { 8. }))
            .when_some(dot, |row, fill| {
                row.child(div().size(px(6.)).flex_none().rounded_full().bg(rgb(fill)))
            })
            .child(
                div()
                    .min_w_0()
                    .line_clamp(2)
                    .text_size(px(if !compact && failed { 13. } else { 12. }))
                    .when(compact, |d| d.line_height(px(15.)))
                    .when(failed, |d| d.font_weight(FontWeight::SEMIBOLD))
                    .text_color(rgb(color))
                    .child(message),
            )
    }
}

/// Keeps Nightwatch at full viewport height anchored to the right edge so the
/// crow and slate perch stay unclipped on 4:3, 16:9, and ultrawide displays.
pub(crate) fn nightwatch_size(viewport_w: f32, viewport_h: f32) -> Option<(f32, f32)> {
    if viewport_w <= 0. || viewport_h <= 0. {
        return None;
    }
    Some((viewport_h * NIGHTWATCH_RATIO, viewport_h))
}

fn lock_controls(accent: u32, on_accent: u32) -> (u32, u32) {
    let fill = crowbar_theme::ensure_contrast(accent, LOCK_VOID, 3.0);
    (fill, crowbar_theme::ensure_contrast(on_accent, fill, 4.5))
}

fn visible_password_dots(password: &str) -> usize {
    password.chars().count().min(MAX_VISIBLE_DOTS)
}

fn is_service_account(name: &str) -> bool {
    name.is_empty() || name == "root" || name == "nobody" || name.starts_with("crowbar-")
}

fn gecos_display_name(gecos: &str) -> Option<String> {
    let first = gecos.split(',').next()?.trim();
    (!first.is_empty()).then(|| first.to_string())
}

fn person_label_from(env_user: Option<&str>, passwd: Option<&str>) -> String {
    let entries: Vec<(&str, u32, &str)> = passwd
        .unwrap_or("")
        .lines()
        .filter_map(|line| {
            let mut fields = line.split(':');
            let name = fields.next()?;
            let _pw = fields.next()?;
            let uid = fields.next()?.parse::<u32>().ok()?;
            let _gid = fields.next()?;
            let gecos = fields.next().unwrap_or("");
            Some((name, uid, gecos))
        })
        .collect();
    if let Some(user) = env_user.map(str::trim).filter(|u| !is_service_account(u)) {
        if let Some((_, _, gecos)) = entries.iter().find(|(n, _, _)| *n == user)
            && let Some(display) = gecos_display_name(gecos)
        {
            return display;
        }
        return user.to_string();
    }
    if let Some((name, _, gecos)) = entries
        .iter()
        .find(|(n, uid, _)| *uid >= 1000 && *uid < 65534 && !is_service_account(n))
    {
        return gecos_display_name(gecos).unwrap_or_else(|| (*name).to_string());
    }
    "Person".into()
}

pub(crate) fn person_label() -> String {
    let env_user = std::env::var("USER").or_else(|_| std::env::var("LOGNAME")).ok();
    let passwd = std::fs::read_to_string("/etc/passwd").ok();
    person_label_from(env_user.as_deref(), passwd.as_deref())
}

/// The lock screen: shown while the compositor has the session locked, and
/// all it shows.
pub(crate) struct LockScreen {
    model: Entity<Model>,
    focus: FocusHandle,
    password: String,
    error: Option<String>,
    busy: bool,
}

impl LockScreen {
    const MAX_PASSWORD: usize = 1024;

    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let m = self.model.read(cx);
        if !m.unlock_client.unlocks_with_password() {
            m.compositor.lock(false);
            return;
        }
        if self.password.is_empty() {
            return;
        }
        let tx = m.tx.carrying();
        let unlock = m.unlock_client.clone();
        self.busy = true;
        self.error = None;
        unlock.unlock_with_password(std::mem::take(&mut self.password), tx);
        cx.notify();
    }

    fn typed(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        if self.busy || !self.model.read(cx).unlock_client.unlocks_with_password() {
            return;
        }
        let k = &event.keystroke;
        if k.modifiers.control || k.modifiers.alt || k.modifiers.platform || k.modifiers.function {
            return;
        }
        match k.key.as_str() {
            "backspace" => {
                self.password.pop();
            }
            "escape" => self.password.clear(),
            _ => match &k.key_char {
                Some(c) if !c.chars().any(char::is_control) && self.password.len() + c.len() <= Self::MAX_PASSWORD => {
                    self.password.push_str(c);
                }
                _ => return,
            },
        }
        self.error = None;
        cx.notify();
    }

    pub(crate) fn answered(&mut self, result: Result<(), String>, cx: &mut Context<Self>) {
        self.busy = false;
        self.error = result.err();
        cx.notify();
    }

    fn password_field(&self, layout: LockLayout, accent: u32, on_accent: u32, cx: &mut Context<Self>) -> Stateful<Div> {
        let busy = self.busy;
        let has_password = !self.password.is_empty();
        let can_submit = has_password && !busy;
        let border = if self.error.is_some() {
            LOCK_ERROR
        } else if busy {
            LOCK_LINE
        } else {
            accent
        };
        let compact = layout.compact();
        let button = (layout.field_height - 8.).min(36.);
        let left = if compact { 10. } else { 17. };
        let right = if compact { 4. } else { 8. };
        let gap = if compact { 6. } else { 10. };
        let dots_width = layout.field_width - left - right - button - gap - 6.;
        let step = (dots_width / MAX_VISIBLE_DOTS as f32).clamp(3., 13.);
        let diameter = (step * 0.63).clamp(2., 7.);
        let caret = div()
            .debug_selector(|| "Password caret".into())
            .w(px(2.))
            .h(px(if compact { 16. } else { 19. }))
            .flex_none()
            .rounded(px(1.))
            .bg(rgb(accent));
        let text = div()
            .id("password-input")
            .role(Role::PasswordInput)
            .aria_label("Password")
            .aria_disabled(busy)
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .flex()
            .items_center();
        let text = if has_password {
            let count = visible_password_dots(&self.password);
            let dots = div()
                .flex()
                .justify_around()
                .min_w_0()
                .w(px(count as f32 * step))
                .children((0..count).map(|_| div().size(px(diameter)).flex_none().rounded_full().bg(rgb(LOCK_FROST))));
            text.child(dots).when(!busy, |field| field.child(caret.ml(px(2.))))
        } else {
            text.when(!busy, |field| field.child(caret.mr(px(6.)))).child(
                div()
                    .text_size(px(if compact { 13. } else { 14. }))
                    .text_color(rgb(LOCK_MUTED))
                    .whitespace_nowrap()
                    .child(if busy { "Checking…" } else { "Password" }),
            )
        };
        div()
            .id("password")
            .debug_selector(|| "Password field".into())
            .w_full()
            .h(px(layout.field_height))
            .flex_none()
            .pl(px(left))
            .pr(px(right))
            .flex()
            .items_center()
            .gap(px(gap))
            .rounded(px(if compact { 8. } else { 10. }))
            .bg(rgb(LOCK_VOID))
            .border_1()
            .border_color(rgb(border))
            .child(text)
            .child(
                div()
                    .id("unlock")
                    .debug_selector(|| "Unlock".into())
                    .role(Role::Button)
                    .aria_label("Unlock")
                    .aria_disabled(!can_submit)
                    .size(px(button))
                    .flex_none()
                    .rounded(px(if compact { 6. } else { 8. }))
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(can_submit, |btn| {
                        btn.bg(rgb(accent))
                            .cursor_pointer()
                            .border_1()
                            .border_color(rgb(accent))
                            .hover(move |s| s.border_color(rgb(on_accent)))
                    })
                    .child(icon(
                        "arrow",
                        if can_submit { on_accent } else { LOCK_STEEL },
                        if compact { 16. } else { 18. },
                    ))
                    .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
            )
    }
}

impl Render for LockScreen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = self.model.read(cx);
        let p = m.palette();
        let studio = m.preferences.studio;
        let (accent, on_accent) = lock_controls(p.accent, p.on_accent);
        let lock_time = m.lock_time.clone();
        let lock_date = m.lock_date.clone();
        let person = m.person.clone();
        let with_password = m.unlock_client.unlocks_with_password();
        let vp = window.viewport_size();
        let vp_w: f32 = vp.width.into();
        let vp_h: f32 = vp.height.into();
        let layout = LockLayout::for_viewport(vp_w, vp_h);
        let background = match nightwatch_size(vp_w, layout.art_height) {
            Some((bg_w, bg_h)) => img(asset("nightwatch.png"))
                .absolute()
                .bottom_0()
                .right_0()
                .w(px(bg_w))
                .h(px(bg_h))
                .object_fit(ObjectFit::Fill),
            None => img(asset("nightwatch.png")).size_full().object_fit(ObjectFit::Cover),
        };
        let logo = ImageSource::Resource(Resource::Embedded(
            if studio {
                "logo-horizontal-frost"
            } else {
                "logo-horizontal-primary"
            }
            .into(),
        ));
        let sign_in = div()
            .mt(px(layout.login_gap))
            .w(px(layout.field_width))
            .flex()
            .flex_col()
            .child(layout.person(person))
            .when(with_password, |d| {
                d.child(self.password_field(layout, accent, on_accent, cx))
            })
            .when(!with_password, |d| {
                d.child(
                    div()
                        .id("unlock")
                        .debug_selector(|| "Unlock".into())
                        .role(Role::Button)
                        .aria_label("Unlock")
                        .w_full()
                        .h(px(layout.field_height.min(48.)))
                        .flex_none()
                        .px(px(if layout.compact() { 12. } else { 18. }))
                        .flex()
                        .items_center()
                        .justify_between()
                        .rounded(px(10.))
                        .bg(rgb(accent))
                        .text_color(rgb(on_accent))
                        .cursor_pointer()
                        .border_1()
                        .border_color(rgb(accent))
                        .hover(move |s| s.border_color(rgb(on_accent)))
                        .child(
                            div()
                                .text_size(px(14.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("Unlock"),
                        )
                        .child(icon("arrow", on_accent, 18.))
                        .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
                )
            })
            .child(layout.status(with_password, self.busy, self.error.clone(), accent));
        let content = div()
            .flex()
            .flex_col()
            .flex_none()
            .child(
                div()
                    .debug_selector(|| "Lock time".into())
                    .text_size(px(layout.clock_size))
                    .font_weight(FontWeight::NORMAL)
                    .line_height(relative(1.))
                    .whitespace_nowrap()
                    .child(lock_time),
            )
            .when(layout.date_size > 0., |d| {
                d.child(
                    div()
                        .mt(px(if layout.compact() { 4. } else { 16. }))
                        .debug_selector(|| "Lock date".into())
                        .text_size(px(layout.date_size))
                        .text_color(rgb(LOCK_MUTED))
                        .whitespace_nowrap()
                        .child(lock_date),
                )
            })
            .child(sign_in);
        div()
            .relative()
            .size_full()
            .overflow_hidden()
            .track_focus(&self.focus)
            .key_context("Lock")
            .on_action(cx.listener(|this, _: &Unlock, _, cx| this.submit(cx)))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| this.typed(event, cx)))
            .bg(rgb(LOCK_GROUND))
            .text_color(rgb(LOCK_FROST))
            .font_family(crowbar_ui::FONT_UI)
            .child(div().absolute().inset_0().overflow_hidden().child(background))
            .child(
                div()
                    .relative()
                    .size_full()
                    .flex()
                    .flex_col()
                    .justify_between()
                    .px(px(layout.left_pad))
                    .pt(px(layout.top_pad))
                    .pb(px(layout.bottom_pad))
                    .child(content)
                    .when(layout.logo_width > 0., |d| {
                        d.child(
                            div().debug_selector(|| "Lock logo".into()).child(
                                img(logo)
                                    .w(px(layout.logo_width))
                                    .h(px(layout.logo_height))
                                    .object_fit(ObjectFit::Contain),
                            ),
                        )
                    }),
            )
    }
}

/// Whether a snapshot puts the lock screen up or takes it down.
pub(crate) fn lock_screen_changes(snapshot: &compositor::Snapshot, showing: bool) -> bool {
    snapshot.connected && snapshot.locked != showing
}

/// Shows the lock screen over every display, or takes it down.
pub(crate) fn set_lock_screen(model: &Entity<Model>, locked: bool, cx: &mut App) {
    crate::screenshot::lock_pins(locked, cx);
    if !locked {
        if let Some(w) = model.update(cx, |m, _| m.lock.take()) {
            log::info!("SHELL lock open=false");
            let _ = w.update(cx, |_, w, _| w.remove_window());
        }
        return;
    }
    if model.read(cx).lock.is_some() {
        return;
    }
    model.update(cx, |m, _| {
        m.pending_screenshot = None;
        m.last_region = None;
        m.screenshots.clear();
    });
    crate::screenshot::close_editor(model, cx);
    crate::screenshot::close_notice(model, cx);
    crate::global_quote::close_landing_pill(model, cx);
    close_active_popover(model, cx);
    quick_settings::close_osd(model, cx);
    notification_cards::close_all(model, cx);
    log::info!("SHELL lock open=true");
    let screen = model.clone();
    let result = cx.open_window(
        layer(
            LOCK_LAYER,
            Layer::Overlay,
            Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
            0.,
            0.,
            Some(-1.),
            KeyboardInteractivity::Exclusive,
        ),
        move |w, cx| {
            let focus = cx.focus_handle();
            w.focus(&focus, cx);
            cx.new(|_| LockScreen {
                model: screen,
                focus,
                password: String::new(),
                error: None,
                busy: false,
            })
        },
    );
    match result {
        Ok(w) => model.update(cx, |m, _| m.lock = Some(w.into())),
        Err(e) => log::error!("Opening the lock screen: {e}"),
    }
}

#[cfg(test)]
mod layout_tests;

#[cfg(test)]
mod tests {
    use super::{
        LockLayout, MAX_VISIBLE_DOTS, lock_screen_changes, nightwatch_size, person_label_from, visible_password_dots,
    };
    use crate::compositor;
    use crate::ui::Assets;
    use gpui::AssetSource;

    #[test]
    fn a_snapshot_that_did_not_reach_the_compositor_leaves_the_lock_screen_alone() {
        let failed = compositor::Snapshot::default();
        assert!(!lock_screen_changes(&failed, true));
        assert!(!lock_screen_changes(&failed, false));

        let unlocked = compositor::Snapshot {
            connected: true,
            ..Default::default()
        };
        assert!(lock_screen_changes(&unlocked, true));
        let locked = compositor::Snapshot {
            connected: true,
            locked: true,
            ..Default::default()
        };
        assert!(lock_screen_changes(&locked, false));
        assert!(!lock_screen_changes(&locked, true));
    }

    #[test]
    fn the_caret_and_unlock_label_stay_visible_with_dark_and_light_accents() {
        let accents = crate::theme::nullkeel_palettes()
            .map(|(_, p)| (p.accent, p.on_accent))
            .chain([(0x333537, 0xffffff), (0x080d12, 0x111111)]);
        for (accent, ink) in accents {
            let (fill, label) = super::lock_controls(accent, ink);
            assert!(
                crowbar_theme::contrast_ratio(fill, super::LOCK_VOID) >= 3.0,
                "{accent:06x}"
            );
            assert!(crowbar_theme::contrast_ratio(label, fill) >= 4.5, "{accent:06x}");
        }
    }

    #[test]
    fn lock_layout_matches_brand_proportions_at_1600x900() {
        let layout = LockLayout::for_viewport(1600., 900.);
        assert!((layout.left_pad - 131.2).abs() < 1.0);
        assert!((layout.clock_size - 124.2).abs() < 1.0);
        assert_eq!(layout.field_width, 370.0);
        assert!((layout.logo_width - 232.0).abs() < 1.0);
        assert!((layout.logo_height - 232.0 * (180.0 / 850.0)).abs() < 0.1);
    }

    #[test]
    fn lock_layout_keeps_login_clear_of_crow_on_1280x960() {
        let layout = LockLayout::for_viewport(1280., 960.);
        let (bg_w, bg_h) = nightwatch_size(1280., 960.).unwrap();
        assert_eq!(bg_h, 960.0);
        assert!(bg_w > 1280.0);
        let crow_left_x = 1280.0 - bg_w * (709.0 / 1672.0);
        assert!(
            layout.left_pad + layout.field_width + 48.0 < crow_left_x,
            "login right {} too close to crow left {}",
            layout.left_pad + layout.field_width,
            crow_left_x
        );
    }

    #[test]
    fn nightwatch_size_handles_zero_viewport() {
        assert_eq!(nightwatch_size(0., 900.), None);
        assert_eq!(nightwatch_size(1600., 0.), None);
    }

    #[test]
    fn person_label_prefers_the_human_account_then_the_fallback() {
        let passwd = concat!(
            "root:x:0:0:root:/root:/bin/sh\n",
            "crowbar-compositor:x:1000:1000::/home/crowbar-compositor:/bin/sh\n",
            "crowbar-shell:x:1001:1001::/home/crowbar-shell:/bin/sh\n",
        );
        assert_eq!(person_label_from(Some("crowbar-shell"), Some(passwd)), "Person");
        let with_lab = format!("{passwd}crowbar:x:1003:1003::/home/crowbar:/bin/bash\n");
        assert_eq!(person_label_from(Some("crowbar-shell"), Some(&with_lab)), "crowbar");
        let with_human = format!("{passwd}jason:x:1003:1003:Jason Alexander,,,:/home/jason:/bin/bash\n");
        assert_eq!(
            person_label_from(Some("crowbar-shell"), Some(&with_human)),
            "Jason Alexander"
        );
        assert_eq!(person_label_from(Some("jason"), Some(&with_human)), "Jason Alexander");
    }

    #[test]
    fn password_dots_cap_at_field_capacity() {
        assert_eq!(visible_password_dots(""), 0);
        assert_eq!(visible_password_dots("crowbar"), 7);
        assert_eq!(visible_password_dots(&"a".repeat(64)), MAX_VISIBLE_DOTS);
    }

    #[test]
    fn embedded_lock_assets_load() {
        let assets = Assets;
        for name in [
            "user",
            "mark-micro",
            "mark-dark",
            "mark-frost",
            "logo-horizontal-primary",
            "logo-horizontal-frost",
        ] {
            let bytes = assets.load(name).unwrap();
            assert!(bytes.is_some_and(|b| !b.is_empty()), "missing asset {name}");
        }
    }
}
