// SPDX-License-Identifier: MIT
use crowbar_calc::{Error, Value};
use crowbar_ui::{
    ButtonVariant, FocusPool, UiPalette, WindowControlFocus, action_button, bootstrap_component_app,
    watch_component_theme, window_controls,
};
use crowbaros_calc::{Calculator, Page};
use gpui::{
    App, Bounds, ClipboardItem, Context, Entity, FocusHandle, Focusable, KeyBinding, Role, Subscription, Window,
    WindowBounds, WindowOptions, actions, div, prelude::*, px, rgb, size,
};
use gpui_component::{
    Root,
    input::{InputEvent, InputState},
};

actions!(
    calc,
    [
        Standard, Scientific, Programmer, Evaluate, CopyResult, Clear, Expression, Quit, Tab, BackTab
    ]
);
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Control {
    Page(Page),
    Width(u8),
    Insert(&'static str),
    Evaluate,
    Copy,
    Clear,
    ClearHistory,
    Reuse(usize),
    Close,
}
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum FocusKey {
    Page(Page),
    Width(u8),
    Keypad(usize, usize),
    Clear,
    Copy,
    ClearHistory,
    Reuse(usize),
}
struct Calc {
    calculator: Calculator,
    input: Entity<InputState>,
    result: Option<Result<Value, Error>>,
    palette: UiPalette,
    message: String,
    focus: FocusHandle,
    window_controls_focus: WindowControlFocus,
    controls: FocusPool<FocusKey>,
    _input: Subscription,
}
impl Calc {
    fn new(w: &mut Window, cx: &mut Context<Self>) -> Self {
        w.set_window_title("Calculator");
        let (_, palette) = watch_component_theme(cx, |this, _, palette, cx| {
            this.palette = palette;
            cx.notify();
        });
        let input = cx.new(|cx| {
            InputState::new(w, cx)
                .placeholder("Type an expression")
                .validate(|s, _| s.len() <= 4096)
        });
        let subscription = cx.subscribe_in(&input, w, |this, _, event, w, cx| match event {
            InputEvent::Change => this.refresh(cx),
            InputEvent::PressEnter { .. } => this.execute(Control::Evaluate, w, cx),
            _ => (),
        });
        input.read(cx).focus_handle(cx).focus(w, cx);
        Self {
            calculator: Calculator::default(),
            input,
            result: None,
            palette,
            message: String::new(),
            focus: cx.focus_handle(),
            window_controls_focus: WindowControlFocus::new(cx),
            controls: FocusPool::new(),
            _input: subscription,
        }
    }
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value();
        self.result = (!text.trim().is_empty()).then(|| self.calculator.evaluate(&text));
        self.message.clear();
        cx.notify();
    }
    fn execute(&mut self, action: Control, w: &mut Window, cx: &mut Context<Self>) {
        match action {
            Control::Page(page) => {
                self.calculator.page = page;
                self.refresh(cx);
            }
            Control::Width(width) => {
                self.calculator.width = width;
                self.refresh(cx);
            }
            Control::Insert(text) => {
                self.input.update(cx, |i, cx| i.replace(text, w, cx));
                self.refresh(cx);
            }
            Control::Clear => {
                self.input.update(cx, |i, cx| i.set_value("", w, cx));
                self.refresh(cx);
            }
            Control::Evaluate => {
                let text = self.input.read(cx).value();
                if !text.trim().is_empty() {
                    self.result = Some(self.calculator.commit(&text));
                    if let Some(Ok(value)) = self.result {
                        self.message = "Added to history".into();
                        if std::env::var_os("CROWBAR_CALC_CHECK").is_some() {
                            eprintln!(
                                "CALC mode={} width={} result={value}",
                                self.calculator.page.label(),
                                self.calculator.width
                            );
                        }
                    }
                }
            }
            Control::Copy => {
                if let Some(Ok(value)) = self.result {
                    cx.write_to_clipboard(ClipboardItem::new_string(value.to_string()));
                    self.message = "Result copied".into();
                }
            }
            Control::ClearHistory => {
                self.calculator.history.clear();
                self.message = "History cleared".into();
            }
            Control::Reuse(index) => {
                if let Some(text) = self.calculator.reuse(index) {
                    self.input.update(cx, |i, cx| i.set_value(text, w, cx));
                    self.refresh(cx);
                }
            }
            Control::Close => {
                w.remove_window();
                return;
            }
        }
        self.input.read(cx).focus_handle(cx).focus(w, cx);
        cx.notify();
    }
    fn control(&mut self, spec: ControlSpec, w: &Window, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let selected = match spec.action {
            Control::Page(page) => Some(page == self.calculator.page),
            Control::Width(width) => Some(width == self.calculator.width),
            _ => None,
        };
        let focus = self.controls.handle(spec.key, cx);
        let entity = cx.entity().downgrade();
        let action = spec.action;
        action_button(
            spec.id,
            &focus,
            spec.label,
            self.palette,
            w,
            if selected == Some(true) || matches!(action, Control::Evaluate) {
                ButtonVariant::Primary
            } else {
                ButtonVariant::Secondary
            },
            spec.enabled,
            move |w, cx| {
                let _ = entity.update(cx, |m, cx| m.execute(action, w, cx));
            },
        )
        .when_some(selected, |button, selected| button.aria_selected(selected))
        .when(action == Control::Clear, |button| button.aria_label("Clear expression"))
        .when(action == Control::Copy, |button| button.aria_label("Copy result"))
        .when(action == Control::ClearHistory, |button| {
            button.aria_label("Clear history")
        })
    }
}
struct ControlSpec {
    id: gpui::ElementId,
    key: FocusKey,
    label: gpui::SharedString,
    action: Control,
    enabled: bool,
}
impl ControlSpec {
    fn new(
        id: impl Into<gpui::ElementId>,
        key: FocusKey,
        label: impl Into<gpui::SharedString>,
        action: Control,
    ) -> Self {
        Self {
            id: id.into(),
            key,
            label: label.into(),
            action,
            enabled: true,
        }
    }
    fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
}
impl Focusable for Calc {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl Render for Calc {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let valid = matches!(self.result, Some(Ok(_)));
        let (result, role) = match &self.result {
            Some(Ok(v)) => (v.to_string(), Role::Status),
            Some(Err(e)) => (e.to_string(), Role::Alert),
            None => ("0".into(), Role::Status),
        };
        let mut rows: Vec<&[&'static str]> = Vec::new();
        if self.calculator.page == Page::Programmer {
            rows.extend([
                &["A", "B", "C", "D", "E", "F"][..],
                &[" AND ", " OR ", " XOR ", "NOT ", " << ", " >> "][..],
                &["0x", "0o", "0b", "(", ")", "%"][..],
                &["7", "8", "9", "/", "^", "Clear"][..],
                &["4", "5", "6", "*", "-", "Copy"][..],
                &["1", "2", "3", "0", "+", "="][..],
            ]);
        } else {
            if self.calculator.page == Page::Scientific {
                rows.extend([
                    &["sin(", "cos(", "tan(", "ln(", "log(", "sqrt("][..],
                    &["asin(", "acos(", "atan(", "exp(", "pi", "e"][..],
                ]);
            }
            rows.extend([
                &["(", ")", "%", "^"][..],
                &["7", "8", "9", "/"][..],
                &["4", "5", "6", "*"][..],
                &["1", "2", "3", "-"][..],
                &["0", ".", "=", "+"][..],
            ]);
        }
        let mut keys = div().flex().flex_col().gap(px(8.));
        for (row, group) in rows.iter().enumerate() {
            let mut row_div = div().flex().gap(px(8.));
            for (col, &s) in group.iter().enumerate() {
                let action = match s {
                    "=" => Control::Evaluate,
                    "Clear" => Control::Clear,
                    "Copy" => Control::Copy,
                    _ => Control::Insert(s),
                };
                row_div = row_div.child(
                    self.control(
                        ControlSpec::new(
                            ("calc-key", row * 6 + col),
                            FocusKey::Keypad(row, col),
                            s.trim(),
                            action,
                        )
                        .enabled(!matches!(action, Control::Evaluate | Control::Copy) || valid),
                        w,
                        cx,
                    )
                    .flex_1()
                    .min_w_0()
                    .px(px(4.)),
                );
            }
            keys = keys.child(row_div);
        }
        let mut display = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .pb(px(12.))
            .child(
                div()
                    .text_color(rgb(p.muted))
                    .text_size(p.interface.px(12.))
                    .child("Expression"),
            )
            .child(
                div()
                    .font(p.mono.font())
                    .text_size(p.mono.px(13.))
                    .child(crowbar_ui::component_input(&self.input, w, cx).aria_label("Expression")),
            )
            .child(
                div()
                    .id("result")
                    .role(role)
                    .aria_label(if role == Role::Alert {
                        result.clone()
                    } else {
                        format!("Result {result}")
                    })
                    .min_h(px(48.))
                    .overflow_x_scroll()
                    .font(p.mono.font())
                    .text_size(p.mono.px(if valid || self.result.is_none() { 28. } else { 13. }))
                    .text_color(rgb(if matches!(self.result, Some(Err(_))) {
                        p.danger
                    } else {
                        p.text
                    }))
                    .child(result),
            );
        if self.calculator.page == Page::Programmer {
            let mut widths = div().flex().gap(px(8.));
            for n in [8, 16, 32, 64] {
                widths = widths.child(
                    self.control(
                        ControlSpec::new(
                            ("calc-width", n as usize),
                            FocusKey::Width(n),
                            format!("{n}-bit"),
                            Control::Width(n),
                        ),
                        w,
                        cx,
                    )
                    .flex_1()
                    .px(px(4.))
                    .h(p.grow(32.)),
                );
            }
            display = display.child(widths);
            let bases = self
                .result
                .as_ref()
                .and_then(|r| r.as_ref().ok())
                .and_then(|v| v.bases());
            display = display.child(div().flex().flex_col().gap(px(4.)).children(
                ["HEX", "DEC", "OCT", "BIN"].into_iter().enumerate().map(|(i, label)| {
                    let value = bases.as_ref().map_or_else(|| "—".into(), |b| b[i].clone());
                    div()
                        .flex()
                        .gap(px(12.))
                        .text_size(p.interface.px(12.))
                        .child(div().w(p.grow(32.)).text_color(rgb(p.muted)).child(label))
                        .child(
                            div()
                                .id(("base", i))
                                .role(Role::Status)
                                .aria_label(format!("{label} {value}"))
                                .flex_1()
                                .min_w_0()
                                .overflow_x_scroll()
                                .font(p.mono.font())
                                .text_size(p.mono.px(12.))
                                .child(value),
                        )
                }),
            ));
        }
        let history_items: Vec<_> = self
            .calculator
            .history
            .iter()
            .enumerate()
            .map(|(i, e)| (i, e.expression.clone(), e.page, e.width, e.value.to_string()))
            .collect();
        let clear_history_btn = self
            .control(
                ControlSpec::new(
                    "calc-clear-history",
                    FocusKey::ClearHistory,
                    "Clear",
                    Control::ClearHistory,
                )
                .enabled(!history_items.is_empty()),
                w,
                cx,
            )
            .h(p.grow(30.));
        let mut history_list = div()
            .id("history")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(8.))
            .when(history_items.is_empty(), |d| {
                d.child(
                    div()
                        .text_color(rgb(p.muted))
                        .text_size(p.interface.px(12.))
                        .child("Press Enter to keep a calculation here. Select an entry to use it again."),
                )
            });
        for (i, expr, page, width, val) in history_items {
            let mode = if page == Page::Programmer {
                format!("Programmer · {width}-bit")
            } else {
                page.label().into()
            };
            let name = format!("{expr} = {val} · {mode}");
            history_list = history_list.child(
                self.control(
                    ControlSpec::new(("calc-history", i), FocusKey::Reuse(i), expr, Control::Reuse(i)),
                    w,
                    cx,
                )
                .aria_label(name)
                .h_auto()
                .p(px(12.))
                .flex_col()
                .items_start()
                .gap(px(4.))
                .font(p.mono.font())
                .text_size(p.mono.px(13.))
                .text_ellipsis()
                .child(
                    div()
                        .font(p.interface.font())
                        .text_size(p.interface.px(11.))
                        .text_color(rgb(p.muted))
                        .child(mode),
                )
                .child(
                    div()
                        .w_full()
                        .font(p.mono.font())
                        .text_size(p.mono.px(13.))
                        .text_ellipsis()
                        .child(format!("= {val}")),
                ),
            );
        }
        let history = div()
            .w(px(250.))
            .flex_shrink_0()
            .border_l_1()
            .border_color(rgb(p.line))
            .flex()
            .flex_col()
            .p(px(16.))
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .child("History")
                    .child(clear_history_btn),
            )
            .child(history_list);
        let mut mode_bar = div()
            .flex()
            .gap(px(8.))
            .px(px(16.))
            .py(px(12.))
            .border_b_1()
            .border_color(rgb(p.line));
        for (i, page) in [Page::Standard, Page::Scientific, Page::Programmer]
            .into_iter()
            .enumerate()
        {
            mode_bar = mode_bar.child(self.control(
                ControlSpec::new(
                    ("calc-page", i),
                    FocusKey::Page(page),
                    page.label(),
                    Control::Page(page),
                ),
                w,
                cx,
            ));
        }
        let non_prog_actions = if self.calculator.page != Page::Programmer {
            let clear_btn = self
                .control(
                    ControlSpec::new("calc-clear", FocusKey::Clear, "Clear expression", Control::Clear),
                    w,
                    cx,
                )
                .flex_1();
            let copy_btn = self
                .control(
                    ControlSpec::new("calc-copy", FocusKey::Copy, "Copy result", Control::Copy).enabled(valid),
                    w,
                    cx,
                )
                .flex_1();
            Some(div().flex().gap(px(8.)).mt(px(12.)).child(clear_btn).child(copy_btn))
        } else {
            None
        };
        let status = if self.message.is_empty() {
            "Alt+1 / 2 / 3 changes mode · Ctrl+L focuses the expression".into()
        } else {
            self.message.clone()
        };
        div()
            .key_context("Calculator")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(p.canvas))
            .text_color(rgb(p.text))
            .font(p.interface.font())
            .text_size(p.interface.px(13.))
            .on_action(cx.listener(|m, _: &Standard, w, cx| m.execute(Control::Page(Page::Standard), w, cx)))
            .on_action(cx.listener(|m, _: &Scientific, w, cx| m.execute(Control::Page(Page::Scientific), w, cx)))
            .on_action(cx.listener(|m, _: &Programmer, w, cx| m.execute(Control::Page(Page::Programmer), w, cx)))
            .on_action(cx.listener(|m, _: &Evaluate, w, cx| m.execute(Control::Evaluate, w, cx)))
            .capture_action(cx.listener(|m, _: &CopyResult, w, cx| m.execute(Control::Copy, w, cx)))
            .capture_action(cx.listener(|m, _: &gpui_component::input::Copy, w, cx| m.execute(Control::Copy, w, cx)))
            .on_action(cx.listener(|m, _: &Clear, w, cx| m.execute(Control::Clear, w, cx)))
            .on_action(cx.listener(|m, _: &Expression, w, cx| m.input.read(cx).focus_handle(cx).focus(w, cx)))
            .on_action(cx.listener(|m, _: &Quit, w, cx| m.execute(Control::Close, w, cx)))
            .on_action(|_: &Tab, w, cx| w.focus_next(cx))
            .on_action(|_: &BackTab, w, cx| w.focus_prev(cx))
            .child(crowbar_ui::titlebar(
                "Calculator",
                window_controls(p, w, {
                    let entity = cx.weak_entity();
                    move |w, cx| {
                        let _ = entity.update(cx, |m, cx| m.execute(Control::Close, w, cx));
                    }
                })
                .focus(&self.window_controls_focus),
                p,
            ))
            .child(mode_bar)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .id("calculator-body")
                            .flex_1()
                            .min_w_0()
                            .p(px(16.))
                            .overflow_y_scroll()
                            .child(display)
                            .child(keys)
                            .children(non_prog_actions)
                            .child(
                                div()
                                    .mt(px(12.))
                                    .text_size(p.interface.px(12.))
                                    .text_color(rgb(p.muted))
                                    .child(match self.calculator.page {
                                        Page::Standard => "Type freely · Enter keeps the result · Ctrl+C copies",
                                        Page::Scientific => "Radians · log is base 10 · ^ raises to a power",
                                        Page::Programmer => "Unsigned words · NOT and shifts stay within the width",
                                    }),
                            ),
                    )
                    .child(history),
            )
            .child(
                div()
                    .id("calculator-status")
                    .role(Role::Status)
                    .aria_label(status.clone())
                    .h(p.grow(32.))
                    .flex_shrink_0()
                    .px(px(16.))
                    .flex()
                    .items_center()
                    .border_t_1()
                    .border_color(rgb(p.line))
                    .text_size(p.interface.px(12.))
                    .text_color(rgb(p.muted))
                    .child(status),
            )
    }
}
fn init(cx: &mut App) {
    bootstrap_component_app(cx);
    cx.bind_keys([
        KeyBinding::new("alt-1", Standard, Some("Calculator")),
        KeyBinding::new("alt-2", Scientific, Some("Calculator")),
        KeyBinding::new("alt-3", Programmer, Some("Calculator")),
        KeyBinding::new("ctrl-enter", Evaluate, Some("Calculator")),
        KeyBinding::new("ctrl-c", CopyResult, Some("Calculator")),
        KeyBinding::new("escape", Clear, Some("Calculator")),
        KeyBinding::new("ctrl-l", Expression, Some("Calculator")),
        KeyBinding::new("ctrl-q", Quit, Some("Calculator")),
        KeyBinding::new("tab", Tab, Some("Calculator")),
        KeyBinding::new("shift-tab", BackTab, Some("Calculator")),
    ]);
}

fn main() {
    if std::env::args().any(|a| a == "--version") {
        println!("crowbaros-calc {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    gpui_platform::application()
        .with_assets(gpui_kit_assets::Assets)
        .run(crowbar_ui::with_user_theme(|cx| {
            init(cx);
            let bounds = Bounds::centered(None, size(px(900.), px(760.)), cx);
            #[expect(clippy::expect_used, reason = "startup window creation cannot recover on failure")]
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(780.), px(620.))),
                    app_id: Some("com.crowbaros.Calc".into()),
                    ..Default::default()
                },
                |w, cx| {
                    let calc = cx.new(|cx| Calc::new(w, cx));
                    cx.new(|cx| Root::new(calc, w, cx))
                },
            )
            .expect("open Calculator window");
        }));
}

#[cfg(test)]
mod tree_tests;
