// SPDX-License-Identifier: MIT
//! Standard themed CrowbarOS GPUI UI primitives following `DESIGN.md`.

use crate::{
    RADIUS_CARD, RADIUS_CONTROL, RADIUS_PREVIEW, TEXT_LABEL, TEXT_SECTION, TEXT_SUPPORTING, TEXT_TECHNICAL,
    TITLEBAR_HEIGHT, UiPalette,
};
use gpui::{
    AnyElement, App, Div, ElementId, FocusHandle, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, PathBuilder,
    RenderOnce, Role, SharedString, Stateful, Window, canvas, div, point, prelude::*, px, rgb, transparent_black,
};
use std::rc::Rc;

/// Visual intent variants for [`button`] and [`action_button`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonVariant {
    Primary,
    Secondary,
    Ghost,
    Danger,
}

pub struct ButtonLabel {
    name: SharedString,
    face: ButtonFace,
}

enum ButtonFace {
    Text,
    Icon(crate::Icon),
    Leading(crate::Icon),
}

impl ButtonLabel {
    pub fn icon(icon: crate::Icon, name: impl Into<SharedString>) -> Self {
        Self {
            name: name.into(),
            face: ButtonFace::Icon(icon),
        }
    }

    pub fn leading(icon: crate::Icon, name: impl Into<SharedString>) -> Self {
        Self {
            name: name.into(),
            face: ButtonFace::Leading(icon),
        }
    }
}

impl<T: Into<SharedString>> From<T> for ButtonLabel {
    fn from(name: T) -> Self {
        Self {
            name: name.into(),
            face: ButtonFace::Text,
        }
    }
}

fn button_hover(style: gpui::StyleRefinement) -> gpui::StyleRefinement {
    style.underline()
}

/// Whether `event` is a fresh, unmodified Enter or Space press that should activate a focused control.
///
/// Key-repeat events (`is_held == true`) are ignored so holding Enter/Space cannot fire a button
/// repeatedly or activate a second button after focus moves.
pub fn is_activate_key(event: &KeyDownEvent) -> bool {
    !event.is_held && !event.keystroke.modifiers.modified() && matches!(event.keystroke.key.as_str(), "enter" | "space")
}

/// Attach pointer click and keyboard (`Enter`/`Space`) activation to any stateful GPUI element.
///
/// GPUI synthesizes a keyboard [`gpui::ClickEvent`] on Enter/Space key-up for focused clickable
/// elements; `bind_activate` filters those out in `on_click` so `on_key_down` is the single
/// keyboard activation path (preventing double activation and preventing a key-up from firing on
/// a button that just received focus during key-down).
///
/// When `enabled` is `false`, neither click nor key handlers are attached.
pub fn bind_activate<F>(el: Stateful<Div>, enabled: bool, on_activate: F) -> Stateful<Div>
where
    F: Fn(&mut Window, &mut App) + 'static,
{
    if !enabled {
        return el;
    }
    let click_cb = Rc::new(on_activate);
    let key_cb = click_cb.clone();
    el.on_click(move |event, window, cx| {
        if !event.is_keyboard() {
            click_cb(window, cx);
        }
    })
    .on_key_down(move |event, window, cx| {
        if is_activate_key(event) {
            cx.stop_propagation();
            key_cb(window, cx);
        }
    })
}

/// Standard CrowbarOS button (`DESIGN.md`: 40px height, 10px radius, 2px border,
/// dashed focus border vs solid resting border, Manrope 13px SemiBold).
///
/// `focus_handle` accepts either `&FocusHandle` or `Option<&FocusHandle>` (e.g. `None`).
pub fn button<'a>(
    id: impl Into<ElementId>,
    focus_handle: impl Into<Option<&'a FocusHandle>>,
    label: impl Into<ButtonLabel>,
    palette: UiPalette,
    window: &Window,
    variant: ButtonVariant,
    enabled: bool,
) -> Stateful<Div> {
    let focus_handle = focus_handle.into();
    let focused = focus_handle.is_some_and(|h| h.is_focused(window));
    let ButtonLabel { name, face } = label.into();
    let ink = match variant {
        ButtonVariant::Primary => palette.on_accent,
        ButtonVariant::Danger => palette.on_danger(),
        ButtonVariant::Ghost | ButtonVariant::Secondary => palette.text,
    };

    let base = div()
        .id(id)
        .role(Role::Button)
        .aria_label(name.clone())
        .text_color(rgb(ink))
        .aria_disabled(!enabled)
        .when_some(focus_handle, gpui::InteractiveElement::track_focus)
        .flex()
        .items_center()
        .justify_center()
        .h(palette.grow(40.))
        .px(px(16.))
        .rounded(px(RADIUS_CONTROL))
        .border_2()
        .when(focused, gpui::Styled::border_dashed)
        .text_size(palette.interface.px(TEXT_LABEL))
        .font_weight(palette.interface.emphasis());

    let styled = match variant {
        ButtonVariant::Primary => base
            .border_color(rgb(if focused { palette.on_accent } else { palette.accent }))
            .bg(rgb(palette.accent))
            .when(enabled, |d| {
                d.cursor_pointer()
                    .hover(move |s| button_hover(s).bg(rgb(palette.inks.hover)))
                    .active(move |s| s.bg(rgb(palette.inks.pressed)))
            }),
        ButtonVariant::Secondary => base
            .border_color(rgb(if focused { palette.focus } else { palette.line }))
            .bg(rgb(palette.surface))
            .when(enabled, |d| d.cursor_pointer().hover(button_hover)),
        ButtonVariant::Ghost => base
            .border_color(if focused {
                rgb(palette.focus).into()
            } else {
                transparent_black()
            })
            .when(enabled, |d| {
                d.cursor_pointer()
                    .hover(move |s| s.bg(rgb(palette.surface)).underline())
            }),
        ButtonVariant::Danger => base
            .border_color(rgb(if focused { ink } else { palette.danger }))
            .bg(rgb(palette.danger))
            .when(enabled, |d| d.cursor_pointer().hover(button_hover)),
    };

    let styled = styled.when(!enabled, |d| d.opacity(0.5));
    match face {
        ButtonFace::Text => styled.child(name),
        ButtonFace::Icon(icon) => styled.child(palette.icon(icon, ink, 16.).flex_none()),
        ButtonFace::Leading(icon) => styled
            .gap(px(8.))
            .child(
                palette
                    .icon(icon, ink, 16.)
                    .flex_none()
                    .debug_selector(move || format!("Button icon: {}", icon.name())),
            )
            .child(div().debug_selector(|| name.to_string()).child(name)),
    }
}

/// Keyboard-activatable (`Enter`/`Space`) and clickable CrowbarOS [`button`].
#[expect(
    clippy::too_many_arguments,
    reason = "each argument mirrors a button property directly"
)]
pub fn action_button<'a, F>(
    id: impl Into<ElementId>,
    focus_handle: impl Into<Option<&'a FocusHandle>>,
    label: impl Into<ButtonLabel>,
    palette: UiPalette,
    window: &Window,
    variant: ButtonVariant,
    enabled: bool,
    on_activate: F,
) -> Stateful<Div>
where
    F: Fn(&mut Window, &mut App) + 'static,
{
    bind_activate(
        button(id, focus_handle, label, palette, window, variant, enabled),
        enabled,
        on_activate,
    )
}

/// Compact toggleable action / filter chip (32px height, 10px radius, 2px border).
pub fn action_chip(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    palette: UiPalette,
    active: bool,
) -> Stateful<Div> {
    let label = label.into();
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .h(palette.grow(32.))
        .px(px(12.))
        .rounded(px(RADIUS_CONTROL))
        .border_2()
        .border_color(rgb(if active { palette.accent } else { palette.line }))
        .bg(rgb(if active { palette.accent } else { palette.surface }))
        .text_color(rgb(if active { palette.on_accent } else { palette.text }))
        .flex()
        .items_center()
        .justify_center()
        .text_size(palette.interface.px(TEXT_SUPPORTING))
        .font_weight(palette.interface.emphasis())
        .cursor_pointer()
        .hover(button_hover)
        .child(label)
}

/// Stable tab-stoppable focus handles for the standard window control buttons
/// (`Minimize`, `Maximize`/`Restore`, and `Close`).
#[derive(Clone, Debug)]
pub struct WindowControlFocus {
    pub minimize: FocusHandle,
    pub maximize: FocusHandle,
    pub close: FocusHandle,
}

impl WindowControlFocus {
    /// Allocate tab-stoppable focus handles in Minimize, Maximize/Restore, Close order.
    pub fn new(cx: &mut App) -> Self {
        Self {
            minimize: cx.focus_handle().tab_stop(true),
            maximize: cx.focus_handle().tab_stop(true),
            close: cx.focus_handle().tab_stop(true),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WindowControlIcon {
    Minimize,
    Maximize,
    Restore,
    Close,
}

fn window_control_glyph(icon: WindowControlIcon) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let color = window.text_style().color;
            let sx = f32::from(bounds.size.width) / 12.0;
            let sy = f32::from(bounds.size.height) / 12.0;
            let pt = |x: f32, y: f32| bounds.origin + point(px(x * sx), px(y * sy));
            let stroke = |start: (f32, f32), points: &[(f32, f32)], close: bool, window: &mut Window| {
                let mut path = PathBuilder::stroke(px(1.5));
                path.move_to(pt(start.0, start.1));
                for &(x, y) in points {
                    path.line_to(pt(x, y));
                }
                if close {
                    path.close();
                }
                if let Ok(built) = path.build() {
                    window.paint_path(built, color);
                }
            };
            match icon {
                WindowControlIcon::Minimize => {
                    stroke((1.5, 6.0), &[(10.5, 6.0)], false, window);
                }
                WindowControlIcon::Maximize => {
                    stroke((1.5, 1.5), &[(10.5, 1.5), (10.5, 10.5), (1.5, 10.5)], true, window);
                }
                WindowControlIcon::Restore => {
                    stroke((1.5, 3.5), &[(8.5, 3.5), (8.5, 10.5), (1.5, 10.5)], true, window);
                    stroke((3.5, 1.5), &[(10.5, 1.5), (10.5, 8.5)], false, window);
                }
                WindowControlIcon::Close => {
                    stroke((2.0, 2.0), &[(10.0, 10.0)], false, window);
                    stroke((10.0, 2.0), &[(2.0, 10.0)], false, window);
                }
            }
        },
    )
    .size(px(12.))
}

type WindowCallback = Rc<dyn Fn(&mut Window, &mut App)>;

struct WindowControlButtonSpec<'a> {
    id: ElementId,
    label: &'static str,
    icon: WindowControlIcon,
    focus_handle: Option<&'a FocusHandle>,
    palette: UiPalette,
    enabled: bool,
    danger_hover: bool,
    on_activate: WindowCallback,
}

fn window_control_button(spec: WindowControlButtonSpec<'_>, window: &Window) -> Stateful<Div> {
    let focused = spec.focus_handle.is_some_and(|h| h.is_focused(window));
    let palette = spec.palette;
    let hover_bg = crowbar_theme::mix(palette.surface, palette.text, 0.09);
    let on_danger = palette.on_danger();
    let danger_hover = spec.danger_hover;
    let on_activate = spec.on_activate;

    let base = div()
        .id(spec.id)
        .role(Role::Button)
        .aria_label(spec.label)
        .aria_disabled(!spec.enabled)
        .when_some(spec.focus_handle, gpui::InteractiveElement::track_focus)
        .size(px(30.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(RADIUS_PREVIEW))
        .border_2()
        .when(focused, gpui::Styled::border_dashed)
        .border_color(if focused {
            rgb(palette.focus).into()
        } else {
            transparent_black()
        })
        .text_color(rgb(if focused { palette.text } else { palette.muted }))
        .when(spec.enabled, |d| {
            d.cursor_pointer()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .hover(move |s| {
                    if danger_hover {
                        s.bg(rgb(palette.danger)).text_color(rgb(on_danger))
                    } else {
                        s.bg(rgb(hover_bg)).text_color(rgb(palette.text))
                    }
                })
        })
        .when(!spec.enabled, |d| d.opacity(0.5))
        .child(window_control_glyph(spec.icon));

    bind_activate(base, spec.enabled, move |w, cx| on_activate(w, cx))
}

/// Quiet Minimize, Maximize/Restore, and Close icon buttons for a window titlebar (`DESIGN.md`).
///
/// Reflects [`Window::is_maximized`] for the Maximize/Restore icon and accessible label, invokes
/// [`Window::minimize_window`] and [`Window::zoom_window`] by default, and runs the caller's
/// close callback on Close.
#[derive(IntoElement)]
pub struct WindowControls {
    id_prefix: SharedString,
    palette: UiPalette,
    maximized: bool,
    minimize_focus: Option<FocusHandle>,
    maximize_focus: Option<FocusHandle>,
    close_focus: Option<FocusHandle>,
    close_enabled: bool,
    on_minimize: WindowCallback,
    on_maximize: WindowCallback,
    on_close: WindowCallback,
}

impl WindowControls {
    /// Override the element ID prefix (`"titlebar"` by default, yielding
    /// `"<prefix>-minimize"`, `"<prefix>-maximize"`, `"<prefix>-close"`).
    pub fn id_prefix(mut self, prefix: impl Into<SharedString>) -> Self {
        self.id_prefix = prefix.into();
        self
    }

    /// Attach a [`WindowControlFocus`] bundle for keyboard Tab focus and dashed focus rings.
    pub fn focus(mut self, focus: &WindowControlFocus) -> Self {
        self.minimize_focus = Some(focus.minimize.clone());
        self.maximize_focus = Some(focus.maximize.clone());
        self.close_focus = Some(focus.close.clone());
        self
    }

    /// Attach optional individual [`FocusHandle`]s for Minimize, Maximize/Restore, and Close.
    pub fn focus_handles(
        mut self,
        minimize: Option<FocusHandle>,
        maximize: Option<FocusHandle>,
        close: Option<FocusHandle>,
    ) -> Self {
        self.minimize_focus = minimize;
        self.maximize_focus = maximize;
        self.close_focus = close;
        self
    }

    /// Enable or disable the Close button (for example, while an in-flight save cannot be interrupted).
    pub fn close_enabled(mut self, enabled: bool) -> Self {
        self.close_enabled = enabled;
        self
    }

    /// Override the maximized visual and accessible state (defaults to [`Window::is_maximized`]).
    pub fn maximized(mut self, maximized: bool) -> Self {
        self.maximized = maximized;
        self
    }

    /// Override the Minimize activation handler (defaults to [`Window::minimize_window`]).
    pub fn on_minimize<F>(mut self, handler: F) -> Self
    where
        F: Fn(&mut Window, &mut App) + 'static,
    {
        self.on_minimize = Rc::new(handler);
        self
    }

    /// Override the Maximize/Restore activation handler (defaults to [`Window::zoom_window`]).
    pub fn on_maximize<F>(mut self, handler: F) -> Self
    where
        F: Fn(&mut Window, &mut App) + 'static,
    {
        self.on_maximize = Rc::new(handler);
        self
    }
}

impl RenderOnce for WindowControls {
    fn render(self, window: &mut Window, _: &mut App) -> impl IntoElement {
        let prefix = self.id_prefix;
        let max_label = if self.maximized { "Restore" } else { "Maximize" };
        let max_icon = if self.maximized {
            WindowControlIcon::Restore
        } else {
            WindowControlIcon::Maximize
        };
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(4.))
            .child(window_control_button(
                WindowControlButtonSpec {
                    id: ElementId::from(SharedString::from(format!("{prefix}-minimize"))),
                    label: "Minimize",
                    icon: WindowControlIcon::Minimize,
                    focus_handle: self.minimize_focus.as_ref(),
                    palette: self.palette,
                    enabled: true,
                    danger_hover: false,
                    on_activate: self.on_minimize,
                },
                window,
            ))
            .child(window_control_button(
                WindowControlButtonSpec {
                    id: ElementId::from(SharedString::from(format!("{prefix}-maximize"))),
                    label: max_label,
                    icon: max_icon,
                    focus_handle: self.maximize_focus.as_ref(),
                    palette: self.palette,
                    enabled: true,
                    danger_hover: false,
                    on_activate: self.on_maximize,
                },
                window,
            ))
            .child(window_control_button(
                WindowControlButtonSpec {
                    id: ElementId::from(SharedString::from(format!("{prefix}-close"))),
                    label: "Close",
                    icon: WindowControlIcon::Close,
                    focus_handle: self.close_focus.as_ref(),
                    palette: self.palette,
                    enabled: self.close_enabled,
                    danger_hover: true,
                    on_activate: self.on_close,
                },
                window,
            ))
    }
}

/// Build the standard Minimize, Maximize/Restore, and Close window controls (`DESIGN.md`).
///
/// Calls [`Window::minimize_window`] on Minimize, [`Window::zoom_window`] on Maximize/Restore
/// (reflecting [`Window::is_maximized`]), and `on_close` on Close.
pub fn window_controls<F>(palette: UiPalette, window: &Window, on_close: F) -> WindowControls
where
    F: Fn(&mut Window, &mut App) + 'static,
{
    WindowControls {
        id_prefix: "titlebar".into(),
        palette,
        maximized: window.is_maximized(),
        minimize_focus: None,
        maximize_focus: None,
        close_focus: None,
        close_enabled: true,
        on_minimize: Rc::new(|window, _| window.minimize_window()),
        on_maximize: Rc::new(|window, _| window.zoom_window()),
        on_close: Rc::new(on_close),
    }
}

/// Standard 48px native window titlebar (`DESIGN.md`) with single-click drag, double-click
/// maximize toggle, optional leading and trailing app content, and right-aligned window controls.
#[derive(IntoElement)]
pub struct Titlebar {
    title: SharedString,
    leading: Option<AnyElement>,
    title_content: Option<AnyElement>,
    trailing: Option<AnyElement>,
    controls: AnyElement,
    palette: UiPalette,
    on_drag: WindowCallback,
    on_double_click: WindowCallback,
}

impl Titlebar {
    /// Add interactive leading app content (such as navigation controls or breadcrumbs) to the
    /// left of the draggable region.
    pub fn leading(mut self, element: impl IntoElement) -> Self {
        self.leading = Some(element.into_any_element());
        self
    }

    /// Replace the plain title text inside the draggable, double-click-maximizable region with
    /// custom content (such as a non-interactive breadcrumb).
    pub fn title_content(mut self, element: impl IntoElement) -> Self {
        self.title_content = Some(element.into_any_element());
        self
    }

    /// Add optional app controls immediately left of the window controls, separated by a quiet
    /// vertical hairline divider.
    pub fn trailing(mut self, element: impl IntoElement) -> Self {
        self.trailing = Some(element.into_any_element());
        self
    }

    /// Override the single-click drag handler (defaults to [`Window::start_window_move`]).
    pub fn on_drag<F>(mut self, handler: F) -> Self
    where
        F: Fn(&mut Window, &mut App) + 'static,
    {
        self.on_drag = Rc::new(handler);
        self
    }

    /// Override the double-click handler (defaults to [`Window::zoom_window`]).
    pub fn on_double_click<F>(mut self, handler: F) -> Self
    where
        F: Fn(&mut Window, &mut App) + 'static,
    {
        self.on_double_click = Rc::new(handler);
        self
    }
}

impl RenderOnce for Titlebar {
    fn render(self, window: &mut Window, _: &mut App) -> impl IntoElement {
        let server = matches!(window.window_decorations(), gpui::Decorations::Server);
        if server && self.leading.is_none() && self.trailing.is_none() {
            return div().into_any_element();
        }
        let on_drag = self.on_drag;
        let on_double_click = self.on_double_click;
        let show_title = self.title_content.is_none() && !self.title.is_empty();
        let title = div()
            .id(if server { "toolbar-title" } else { "titlebar-drag" })
            .flex_1()
            .min_w(px(24.))
            .h_full()
            .flex()
            .items_center()
            .overflow_hidden()
            .text_size(self.palette.interface.px(TEXT_LABEL))
            .font_weight(self.palette.interface.emphasis())
            .text_color(rgb(self.palette.text))
            .when(!server, |d| {
                d.on_mouse_down(MouseButton::Left, move |event: &MouseDownEvent, window, cx| {
                    if event.click_count >= 2 {
                        on_double_click(window, cx);
                    } else {
                        on_drag(window, cx);
                    }
                })
            })
            .when_some(self.title_content, gpui::ParentElement::child)
            .when(show_title, |d| {
                d.child(div().min_w(px(0.)).truncate().child(self.title))
            });

        div()
            .id(if server { "app-toolbar" } else { "window-titlebar" })
            .h(titlebar_height(self.palette))
            .flex_shrink_0()
            .px(px(16.))
            .flex()
            .items_center()
            .gap(px(8.))
            .bg(rgb(self.palette.surface))
            .border_b_1()
            .border_color(rgb(self.palette.line))
            .when_some(self.leading, gpui::ParentElement::child)
            .child(title)
            .when_some(self.trailing, |d, trailing| {
                d.child(div().flex_none().flex().items_center().gap(px(8.)).child(trailing))
                    .when(!server, |d| {
                        d.child(
                            div()
                                .flex_none()
                                .mx(px(4.))
                                .w(px(1.))
                                .h(px(16.))
                                .bg(rgb(self.palette.line)),
                        )
                    })
            })
            .when(!server, |d| d.child(self.controls))
            .into_any_element()
    }
}

/// The height of [`titlebar`]: 48px (`DESIGN.md`), taller beside larger text.
pub fn titlebar_height(palette: UiPalette) -> gpui::Pixels {
    palette.grow(TITLEBAR_HEIGHT)
}

/// Standard 48px native window titlebar (`DESIGN.md`) with a single-click draggable,
/// double-click maximizable region and right-aligned window controls.
pub fn titlebar(title: impl Into<SharedString>, controls: impl IntoElement, palette: UiPalette) -> Titlebar {
    Titlebar {
        title: title.into(),
        leading: None,
        title_content: None,
        trailing: None,
        controls: controls.into_any_element(),
        palette,
        on_drag: Rc::new(|window, _| window.start_window_move()),
        on_double_click: Rc::new(|window, _| window.zoom_window()),
    }
}

/// Standard navigation sidebar (`DESIGN.md`: 176px width, surface fill, right 1px divider).
pub fn sidebar(width: f32, palette: UiPalette) -> Div {
    div()
        .w(px(width))
        .flex_shrink_0()
        .bg(rgb(palette.surface))
        .border_r_1()
        .border_color(rgb(palette.line))
        .p(px(16.))
        .flex()
        .flex_col()
        .gap(px(8.))
}

/// Standard surface card (`DESIGN.md`: 12px radius, surface fill, 1px hairline border, padding).
pub fn card(palette: UiPalette) -> Div {
    div()
        .p(px(16.))
        .rounded(px(RADIUS_CARD))
        .bg(rgb(palette.surface))
        .border_1()
        .border_color(rgb(palette.line))
        .flex()
        .flex_col()
        .gap(px(12.))
}

/// Section heading (`DESIGN.md`: 14px SemiBold title + optional 12px muted subtitle).
pub fn section_header(title: impl Into<SharedString>, subtitle: Option<&str>, palette: UiPalette) -> Div {
    let mut header = div().flex().flex_col().gap(px(4.)).child(
        div()
            .text_size(palette.interface.px(TEXT_SECTION))
            .font_weight(palette.interface.emphasis())
            .text_color(rgb(palette.text))
            .child(title.into()),
    );
    if let Some(sub) = subtitle {
        header = header.child(
            div()
                .text_size(palette.interface.px(TEXT_SUPPORTING))
                .text_color(rgb(palette.muted))
                .child(sub.to_string()),
        );
    }
    header
}

/// Compact status/category pill badge (`6px` radius, `11px` SemiBold).
pub fn badge(label: impl Into<SharedString>, palette: UiPalette, accent: bool) -> Div {
    div()
        .px(px(8.))
        .py(px(2.))
        .rounded(px(RADIUS_PREVIEW))
        .bg(rgb(if accent { palette.accent } else { palette.canvas }))
        .border_1()
        .border_color(rgb(if accent { palette.accent } else { palette.line }))
        .text_size(palette.interface.px(TEXT_TECHNICAL))
        .font_weight(palette.interface.emphasis())
        .text_color(rgb(if accent { palette.on_accent } else { palette.muted }))
        .child(label.into())
}

/// Full-width 1px hairline divider using the palette's line role.
pub fn divider(palette: UiPalette) -> Div {
    div().w_full().h(px(1.)).flex_shrink_0().bg(rgb(palette.line))
}

/// Stable bottom footer bar (`DESIGN.md`: `save-footer`, 24px × 16px padding, top divider,
/// left-aligned supporting status text). Append action buttons directly via `.child(...)`.
///
/// The default `palette.muted` text color is set on the outer container so callers can override
/// status text styling (e.g. `.text_color(rgb(p.danger))` for errors) while child buttons keep
/// their own explicit foreground colors.
pub fn status_footer(status_text: impl Into<SharedString>, palette: UiPalette) -> Div {
    div()
        .flex_shrink_0()
        .px(px(24.))
        .py(px(16.))
        .border_t_1()
        .border_color(rgb(palette.line))
        .bg(rgb(palette.canvas))
        .text_color(rgb(palette.muted))
        .flex()
        .items_center()
        .gap(px(12.))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .text_size(palette.interface.px(TEXT_SUPPORTING))
                .child(status_text.into()),
        )
}

/// Confirmation footer bar built on [`status_footer`] with left-aligned confirmation message
/// and caller-provided cancel and confirm buttons.
pub fn confirm_bar(
    message: impl Into<SharedString>,
    palette: UiPalette,
    cancel_button: impl IntoElement,
    confirm_button: impl IntoElement,
) -> Div {
    status_footer(message, palette)
        .child(cancel_button)
        .child(confirm_button)
}

/// Compact horizontal inline prompt bar (`surface_elevated` background, 1px hairline borders,
/// leading label, and caller-provided input/action children).
pub fn prompt_bar(label: impl Into<SharedString>, palette: UiPalette) -> Div {
    div()
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap(px(12.))
        .px(px(16.))
        .py(px(8.))
        .bg(rgb(palette.surface_elevated))
        .border_b_1()
        .border_color(rgb(palette.line))
        .text_size(palette.interface.px(TEXT_LABEL))
        .text_color(rgb(palette.text))
        .child(
            div()
                .flex_shrink_0()
                .font_weight(palette.interface.emphasis())
                .child(label.into()),
        )
}

/// Pill switch visual matching Studio Settings' toggle rows.
pub fn toggle_pill(value: bool, palette: UiPalette) -> Div {
    div()
        .w(px(34.))
        .h(px(20.))
        .border_1()
        .border_color(rgb(if value { palette.accent } else { palette.muted }))
        .px(px(1.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .rounded_full()
        .bg(rgb(if value { palette.accent } else { palette.canvas }))
        .when(value, gpui::Styled::justify_end)
        .child(
            div()
                .size(px(16.))
                .rounded_full()
                .bg(rgb(if value { palette.on_accent } else { palette.text })),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Context, Entity, KeyUpEvent, Keystroke, TestAppContext, VisualTestContext};
    use std::cell::Cell;

    #[test]
    fn switches_use_an_opaque_boundary_and_opposite_knob_positions() {
        for theme in crowbar_theme::builtin_themes() {
            let p = UiPalette::from_theme(&theme);
            let mut off = toggle_pill(false, p);
            let mut on = toggle_pill(true, p);
            assert_ne!(off.style().justify_content, on.style().justify_content);
            for (pill, boundary) in [(&mut off, p.muted), (&mut on, p.accent)] {
                assert_eq!(pill.style().border_color, Some(rgb(boundary).into()));
                for ground in [p.canvas, p.surface, p.surface_elevated] {
                    assert!(crowbar_theme::contrast_ratio(boundary, ground) >= 3.);
                }
            }
        }
    }

    #[test]
    fn primary_buttons_and_active_chips_keep_their_label_contrast_on_hover() {
        let hover = button_hover(gpui::StyleRefinement::default());
        let opacity = f64::from(hover.opacity.unwrap_or(1.0));
        for theme in crowbar_theme::builtin_themes() {
            let p = UiPalette::from_theme(&theme);
            for ground in [p.canvas, p.surface, p.surface_elevated] {
                let fill = crowbar_theme::mix(ground, p.accent, opacity);
                let ink = crowbar_theme::mix(ground, p.on_accent, opacity);
                let ratio = crowbar_theme::contrast_ratio(ink, fill);
                assert!(ratio >= 4.5, "{} on {ground:06x}: {ratio}", theme.id);
            }
        }
    }

    struct ButtonHost {
        enabled_handle: FocusHandle,
        disabled_handle: FocusHandle,
        shift_focus_handle: FocusHandle,
        target_handle: FocusHandle,
        enabled_hits: Rc<Cell<usize>>,
        disabled_hits: Rc<Cell<usize>>,
        shift_focus_hits: Rc<Cell<usize>>,
        target_hits: Rc<Cell<usize>>,
    }

    impl Render for ButtonHost {
        fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let p = UiPalette::default();
            let hits = self.enabled_hits.clone();
            let dhits = self.disabled_hits.clone();
            let sf_hits = self.shift_focus_hits.clone();
            let target_h = self.target_handle.clone();
            let thits = self.target_hits.clone();
            div()
                .child(action_button(
                    "enabled-btn",
                    &self.enabled_handle,
                    "Save",
                    p,
                    window,
                    ButtonVariant::Primary,
                    true,
                    move |_, _| hits.set(hits.get() + 1),
                ))
                .child(action_button(
                    "disabled-btn",
                    &self.disabled_handle,
                    "Disabled",
                    p,
                    window,
                    ButtonVariant::Secondary,
                    false,
                    move |_, _| dhits.set(dhits.get() + 1),
                ))
                .child(action_button(
                    "shift-focus-btn",
                    &self.shift_focus_handle,
                    "Close",
                    p,
                    window,
                    ButtonVariant::Secondary,
                    true,
                    move |window, cx| {
                        sf_hits.set(sf_hits.get() + 1);
                        window.focus(&target_h, cx);
                    },
                ))
                .child(action_button(
                    "target-btn",
                    &self.target_handle,
                    "Keep editing",
                    p,
                    window,
                    ButtonVariant::Primary,
                    true,
                    move |_, _| thits.set(thits.get() + 1),
                ))
        }
    }

    fn press_and_release(cx: &mut VisualTestContext, key: &'static str) {
        let keystroke = Keystroke::parse(key).unwrap();
        cx.simulate_event(KeyDownEvent {
            keystroke: keystroke.clone(),
            is_held: false,
            prefer_character_input: false,
        });
        cx.run_until_parked();
        cx.simulate_event(KeyUpEvent { keystroke });
        cx.run_until_parked();
    }

    #[gpui::test]
    fn action_button_activates_once_per_enter_or_space_and_ignores_modified_or_disabled(cx: &mut TestAppContext) {
        let enabled_hits = Rc::new(Cell::new(0));
        let disabled_hits = Rc::new(Cell::new(0));
        let shift_focus_hits = Rc::new(Cell::new(0));
        let target_hits = Rc::new(Cell::new(0));
        let eh = enabled_hits.clone();
        let dh = disabled_hits.clone();
        let sfh = shift_focus_hits.clone();
        let th = target_hits.clone();

        let (view, cx): (Entity<ButtonHost>, &mut VisualTestContext) = cx.add_window_view(|_, cx| ButtonHost {
            enabled_handle: cx.focus_handle().tab_stop(true),
            disabled_handle: cx.focus_handle().tab_stop(true),
            shift_focus_handle: cx.focus_handle().tab_stop(true),
            target_handle: cx.focus_handle().tab_stop(true),
            enabled_hits: eh,
            disabled_hits: dh,
            shift_focus_hits: sfh,
            target_hits: th,
        });

        cx.update(|window, cx| {
            let h = view.read(cx).enabled_handle.clone();
            window.focus(&h, cx);
        });
        cx.run_until_parked();

        press_and_release(cx, "enter");
        press_and_release(cx, "space");
        press_and_release(cx, "ctrl-enter");
        press_and_release(cx, "shift-enter");
        press_and_release(cx, "shift-space");
        assert_eq!(
            enabled_hits.get(),
            2,
            "enter and space each fire once; ctrl/shift modified keys ignored"
        );

        cx.update(|window, cx| {
            let h = view.read(cx).shift_focus_handle.clone();
            window.focus(&h, cx);
        });
        cx.run_until_parked();
        let enter = Keystroke::parse("enter").unwrap();
        cx.simulate_event(KeyDownEvent {
            keystroke: enter.clone(),
            is_held: false,
            prefer_character_input: false,
        });
        cx.run_until_parked();
        cx.simulate_event(KeyDownEvent {
            keystroke: enter.clone(),
            is_held: true,
            prefer_character_input: false,
        });
        cx.run_until_parked();
        cx.simulate_event(KeyUpEvent { keystroke: enter });
        cx.run_until_parked();
        assert_eq!(shift_focus_hits.get(), 1, "focused button fires once on key-down");
        assert_eq!(
            target_hits.get(),
            0,
            "newly focused button must not be activated by held Enter repeat or Enter key-up"
        );

        cx.update(|window, cx| {
            let h = view.read(cx).disabled_handle.clone();
            window.focus(&h, cx);
        });
        cx.run_until_parked();
        press_and_release(cx, "enter");
        press_and_release(cx, "space");
        assert_eq!(disabled_hits.get(), 0, "disabled button never activates");
    }

    struct TitlebarHost {
        focus: WindowControlFocus,
        maximized: bool,
        close_enabled: bool,
        minimize_hits: Rc<Cell<usize>>,
        maximize_hits: Rc<Cell<usize>>,
        close_hits: Rc<Cell<usize>>,
        drag_hits: Rc<Cell<usize>>,
        double_click_hits: Rc<Cell<usize>>,
        trailing_hits: Rc<Cell<usize>>,
    }

    impl Render for TitlebarHost {
        fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let p = UiPalette::default();
            let min_hits = self.minimize_hits.clone();
            let max_hits = self.maximize_hits.clone();
            let close_hits = self.close_hits.clone();
            let drag_hits = self.drag_hits.clone();
            let dbl_hits = self.double_click_hits.clone();
            let trailing_hits = self.trailing_hits.clone();
            let controls = window_controls(p, window, move |_, _| close_hits.set(close_hits.get() + 1))
                .focus(&self.focus)
                .maximized(self.maximized)
                .close_enabled(self.close_enabled)
                .on_minimize(move |_, _| min_hits.set(min_hits.get() + 1))
                .on_maximize(move |_, _| max_hits.set(max_hits.get() + 1));
            let refresh = action_button(
                "trailing-refresh",
                None,
                ButtonLabel::icon(crate::Icon::Refresh, "Refresh"),
                p,
                window,
                ButtonVariant::Secondary,
                true,
                move |_, _| {
                    trailing_hits.set(trailing_hits.get() + 1);
                },
            )
            .h(px(30.));
            div()
                .size_full()
                .flex()
                .flex_col()
                .when(matches!(window.window_decorations(), gpui::Decorations::Server), |d| {
                    d.child(titlebar("", div(), p).title_content(div().child("Page")))
                })
                .child(
                    titlebar("Sample App", controls, p)
                        .trailing(refresh)
                        .on_drag(move |_, _| drag_hits.set(drag_hits.get() + 1))
                        .on_double_click(move |_, _| dbl_hits.set(dbl_hits.get() + 1)),
                )
                .child(div().flex_1())
        }
    }

    #[gpui::test]
    fn titlebar_and_window_controls_publish_accesskit_names_and_handle_drag_zoom_and_activation(
        cx: &mut TestAppContext,
    ) {
        let minimize_hits = Rc::new(Cell::new(0));
        let maximize_hits = Rc::new(Cell::new(0));
        let close_hits = Rc::new(Cell::new(0));
        let drag_hits = Rc::new(Cell::new(0));
        let double_click_hits = Rc::new(Cell::new(0));
        let trailing_hits = Rc::new(Cell::new(0));
        let (view, cx): (Entity<TitlebarHost>, &mut VisualTestContext) = cx.add_window_view(|_, cx| TitlebarHost {
            focus: WindowControlFocus::new(cx),
            maximized: false,
            close_enabled: true,
            minimize_hits: minimize_hits.clone(),
            maximize_hits: maximize_hits.clone(),
            close_hits: close_hits.clone(),
            drag_hits: drag_hits.clone(),
            double_click_hits: double_click_hits.clone(),
            trailing_hits: trailing_hits.clone(),
        });

        let report = crate::assert_window_tree(cx);
        assert!(report.find(Role::Button, "Close").is_none());
        let refresh = report.find(Role::Button, "Refresh").unwrap();
        let server_scale = cx.update(|w, _| w.scale_factor());
        assert!(refresh.bounds.unwrap().y1 <= f64::from(server_scale) * f64::from(TITLEBAR_HEIGHT));
        let handle = cx.update(|w, _| w.window_handle());
        cx.simulate_window_decorations_change(
            handle,
            gpui::Decorations::Client {
                tiling: Default::default(),
            },
        );
        cx.update(|w, _| w.refresh());
        let report = crate::assert_window_tree(cx);
        let min_ctrl = report.find(Role::Button, "Minimize").expect("Minimize control");
        let max_ctrl = report.find(Role::Button, "Maximize").expect("Maximize control");
        let close_ctrl = report.find(Role::Button, "Close").expect("Close control");
        let refresh_ctrl = report.find(Role::Button, "Refresh").expect("Refresh trailing control");
        assert!(report.find(Role::Button, "Restore").is_none());
        assert!(!min_ctrl.disabled);
        assert!(!max_ctrl.disabled);
        assert!(!close_ctrl.disabled);

        let scale = cx.update(|w, _| w.scale_factor());
        let min_bounds = min_ctrl.bounds.expect("Minimize bounds");
        let max_bounds = max_ctrl.bounds.expect("Maximize bounds");
        let close_bounds = close_ctrl.bounds.expect("Close bounds");
        let refresh_bounds = refresh_ctrl.bounds.expect("Refresh bounds");
        assert!(
            refresh_bounds.x1 < min_bounds.x0,
            "trailing button sits left of window controls"
        );
        assert!(
            min_bounds.x1 < max_bounds.x0 && max_bounds.x1 < close_bounds.x0,
            "order is Minimize, Maximize, Close"
        );
        assert!(
            close_bounds.y1 / f64::from(scale) <= f64::from(TITLEBAR_HEIGHT),
            "controls stay within the 48px titlebar"
        );

        let min_center = min_ctrl.center_logical(scale).unwrap();
        let max_center = max_ctrl.center_logical(scale).unwrap();
        let close_center = close_ctrl.center_logical(scale).unwrap();
        cx.simulate_click(min_center, gpui::Modifiers::none());
        cx.simulate_click(max_center, gpui::Modifiers::none());
        cx.simulate_click(close_center, gpui::Modifiers::none());
        cx.run_until_parked();
        assert_eq!(minimize_hits.get(), 1);
        assert_eq!(maximize_hits.get(), 1);
        assert_eq!(close_hits.get(), 1);
        assert_eq!(
            drag_hits.get(),
            0,
            "clicking window controls must not start window drag"
        );

        let drag_point = point(px(36.), px(TITLEBAR_HEIGHT / 2.0));
        cx.simulate_event(MouseDownEvent {
            button: MouseButton::Left,
            position: drag_point,
            modifiers: gpui::Modifiers::none(),
            click_count: 1,
            first_mouse: false,
        });
        cx.simulate_event(MouseDownEvent {
            button: MouseButton::Left,
            position: drag_point,
            modifiers: gpui::Modifiers::none(),
            click_count: 2,
            first_mouse: false,
        });
        cx.run_until_parked();
        assert_eq!(drag_hits.get(), 1, "single-click on titlebar starts window drag");
        assert_eq!(double_click_hits.get(), 1, "double-click on titlebar toggles maximize");

        view.update(cx, |host, cx| {
            host.maximized = true;
            host.close_enabled = false;
            cx.notify();
        });
        let report_max = crate::assert_window_tree(cx);
        assert!(report_max.find(Role::Button, "Restore").is_some());
        assert!(report_max.find(Role::Button, "Maximize").is_none());
        assert!(report_max.find(Role::Button, "Close").unwrap().disabled);

        cx.update(|window, cx| {
            let h = view.read(cx).focus.minimize.clone();
            window.focus(&h, cx);
        });
        cx.run_until_parked();
        press_and_release(cx, "enter");
        assert_eq!(minimize_hits.get(), 2, "Enter activates focused Minimize button");

        cx.update(|window, cx| {
            let h = view.read(cx).focus.close.clone();
            window.focus(&h, cx);
        });
        cx.run_until_parked();
        press_and_release(cx, "enter");
        assert_eq!(close_hits.get(), 1, "disabled Close button does not activate");
    }

    struct SizedControls {
        palette: UiPalette,
        field: Entity<crate::TextInput>,
        search: Entity<crate::TextInput>,
    }

    impl Render for SizedControls {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let p = self.palette;
            let named = |id: &'static str| div().id(id).role(Role::Button).aria_label(id);
            div()
                .size_full()
                .flex()
                .flex_col()
                .items_start()
                .child(titlebar("Sample", div(), p).leading(div()))
                .child(button("save", None, "Save", p, window, ButtonVariant::Primary, true))
                .child(action_chip("chip", "Dark", p, false))
                .child(crate::compact::quiet_action(named("Quiet").child("Quiet"), p))
                .child(
                    div()
                        .id("search")
                        .role(Role::Group)
                        .aria_label("Search")
                        .w(px(240.))
                        .child(crate::compact::search_field(
                            &self.search,
                            Some(named("Clear").child("×")),
                            p,
                            window,
                            cx,
                        )),
                )
                .child(div().w(px(240.)).flex().child(self.field.clone()))
        }
    }

    #[gpui::test]
    fn controls_that_hold_text_grow_with_the_text_size_and_never_shrink(cx: &mut TestAppContext) {
        use crowbar_theme::typography::TextSize;

        let (view, cx): (Entity<SizedControls>, &mut VisualTestContext) = cx.add_window_view(|_, cx| SizedControls {
            palette: UiPalette::default(),
            field: cx.new(|cx| crate::TextInput::new("Name", 32, cx)),
            search: cx.new(|cx| {
                crate::TextInput::new("Search", 32, cx)
                    .with_style(crate::TextInputStyle::Bare)
                    .with_text_size(13.)
                    .with_line_height(20.)
            }),
        });
        cx.simulate_resize(gpui::size(px(480.), px(480.)));
        for text in [11, 13, 20] {
            let size = TextSize::new(text).unwrap();
            let p = UiPalette::default().with_text_size(size);
            view.update(cx, |sized, cx| {
                sized.palette = p;
                for input in [&sized.field, &sized.search] {
                    input.update(cx, |input, _| input.set_palette(p));
                }
                cx.notify();
            });
            let report = crate::assert_window_tree(cx);
            let scale = f64::from(cx.update(|w, _| w.scale_factor()));
            assert_eq!(report.crossings().len(), 0, "{text}px {:?}", report.crossings());
            let bounds = |role, name: &str| report.find(role, name).unwrap().bounds.unwrap();
            let save = bounds(Role::Button, "Save");
            assert_eq!(
                save.y0,
                f64::from(size.grow(TITLEBAR_HEIGHT)) * scale,
                "{text}px titlebar"
            );
            let mut top = save.y0;
            for (role, name, designed) in [
                (Role::Button, "Save", 40.),
                (Role::Button, "Dark", 32.),
                (Role::Button, "Quiet", 32.),
                (Role::Group, "Search", 34.),
                (Role::TextInput, "Name", 38.),
            ] {
                let control = bounds(role, name);
                assert_eq!(control.y0, top, "{text}px {name} sits below the control before it");
                assert_eq!(
                    control.height(),
                    f64::from(size.grow(designed)) * scale,
                    "{text}px {name}"
                );
                let line = f64::from((p.interface.px(TEXT_LABEL) * std::f32::consts::GOLDEN_RATIO).round()) * scale;
                assert!(control.height() >= line, "{text}px {name} holds a line of its text");
                top = control.y1;
            }
            let typed = bounds(Role::TextInput, "Search");
            assert_eq!(
                typed.height(),
                f64::from(p.interface.px(20.)) * scale,
                "{text}px search line"
            );
            let clear = bounds(Role::Button, "Clear");
            assert_eq!(clear.height(), f64::from(size.grow(28.)) * scale, "{text}px clear");
        }
    }
}
