// SPDX-License-Identifier: MIT
mod workflow;
use crowbar_ui::{
    ButtonVariant, FocusPool, UiPalette, WindowControlFocus, action_button, bootstrap_component_app, titlebar,
    watch_component_theme, window_controls,
};
use crowbaros_software::transactions::{Operation, PACKAGES_VENDOR_APPS_LINK};
use crowbaros_software::{Filter, Package, installed};
use gpui::{
    Bounds, Context, Entity, Focusable, KeyBinding, ScrollStrategy, Subscription, UniformListScrollHandle, Window,
    WindowBounds, WindowOptions, actions, div, prelude::*, px, rgb, size, uniform_list,
};
use gpui_component::{
    Root,
    input::{InputEvent, InputState},
};
use workflow::{Page, Workflow};

actions!(packages, [Find, Quit, Tab, BackTab]);

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Control {
    Filter(Filter),
    Refresh,
}

enum Inventory {
    Loading,
    Ready(Vec<Package>),
    Error(String),
}

struct Packages {
    workflow: Workflow,
    inventory: Inventory,
    filter: Filter,
    visible: Vec<usize>,
    scroll: UniformListScrollHandle,
    input: Entity<InputState>,
    palette: UiPalette,
    window_controls_focus: WindowControlFocus,
    controls: FocusPool<Control>,
    _input: Subscription,
}

impl Packages {
    fn new(open_on: Opening, w: &mut Window, cx: &mut Context<Self>) -> Self {
        w.set_window_title("Packages");
        let (_, palette) = watch_component_theme(cx, |this, _, palette, cx| {
            this.palette = palette;
            cx.notify();
        });
        let input = cx.new(|cx| InputState::new(w, cx).placeholder("Filter by name or description"));
        let subscription = cx.subscribe(&input, |this: &mut Self, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.refilter(cx);
            }
        });
        input.read(cx).focus_handle(cx).focus(w, cx);
        let mut app = Self {
            workflow: Workflow::new(w, cx),
            inventory: Inventory::Loading,
            filter: Filter::All,
            visible: Vec::new(),
            scroll: UniformListScrollHandle::default(),
            input,
            palette,
            window_controls_focus: WindowControlFocus::new(cx),
            controls: FocusPool::new(),
            _input: subscription,
        };
        app.load(cx);
        if open_on == Opening::VendorApps {
            app.vendor_apps(w, cx);
        }
        app
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.inventory = Inventory::Loading;
        self.visible.clear();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async { installed() }).await;
            let _ = this.update(cx, |app, cx| {
                app.inventory = match result {
                    Ok(packages) => {
                        if std::env::var_os("CROWBAR_PACKAGES_CHECK").is_some() {
                            eprintln!("PACKAGES loaded={}", packages.len());
                        }
                        Inventory::Ready(packages)
                    }
                    Err(error) => Inventory::Error(error),
                };
                app.refilter(cx);
            });
        })
        .detach();
    }

    fn refilter(&mut self, cx: &mut Context<Self>) {
        if let Inventory::Ready(packages) = &self.inventory {
            let query = self.input.read(cx).value().trim().to_lowercase();
            self.visible = packages
                .iter()
                .enumerate()
                .filter(|(_, p)| p.matches(self.filter, &query))
                .map(|(i, _)| i)
                .collect();
            if !self.visible.is_empty() {
                self.scroll.scroll_to_item(0, ScrollStrategy::Top);
            }
        }
        cx.notify();
    }

    fn control(&mut self, action: Control, w: &Window, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let label = match action {
            Control::Filter(f) => f.label(),
            Control::Refresh if matches!(self.inventory, Inventory::Error(_)) => "Retry",
            Control::Refresh => "Refresh",
        };
        let variant = if action == Control::Filter(self.filter) {
            ButtonVariant::Primary
        } else {
            ButtonVariant::Secondary
        };
        let handle = self.controls.handle(action, cx);
        let entity = cx.weak_entity();
        let enabled = action != Control::Refresh || !matches!(self.inventory, Inventory::Loading);
        action_button(
            label,
            &handle,
            label,
            self.palette,
            w,
            variant,
            enabled,
            move |_, cx| {
                let _ = entity.update(cx, |app, cx| match action {
                    Control::Refresh if !matches!(app.inventory, Inventory::Loading) => app.load(cx),
                    Control::Refresh => (),
                    Control::Filter(filter) => {
                        app.filter = filter;
                        app.refilter(cx);
                    }
                });
            },
        )
    }
}

impl Render for Packages {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let frame = div()
            .size_full()
            .flex()
            .flex_col()
            .key_context("Packages")
            .bg(rgb(p.canvas))
            .text_color(rgb(p.text))
            .font(p.interface.font())
            .text_size(p.interface.px(16.))
            .on_action(cx.listener(|app, _: &Find, w, cx| app.focus_search(w, cx)))
            .on_action(|_: &Quit, w, _| w.remove_window())
            .on_action(|_: &Tab, w, cx| w.focus_next(cx))
            .on_action(|_: &BackTab, w, cx| w.focus_prev(cx))
            .child(titlebar(
                "Packages",
                window_controls(p, w, |w, _| w.remove_window()).focus(&self.window_controls_focus),
                p,
            ));
        if !matches!(self.workflow.page, Page::Installed) {
            return frame.child(self.workflow_body(w, cx));
        }
        let entity = cx.entity();
        let list = uniform_list("installed-rows", self.visible.len(), move |range, w, cx| {
            entity.update(cx, |app, cx| {
                range
                    .map(|i| {
                        let Inventory::Ready(packages) = &app.inventory else {
                            unreachable!()
                        };
                        let package = &packages[app.visible[i]];
                        let target = package.name.clone();
                        let reason = if package.manual { "Manual" } else { "Dependency" };
                        div()
                            .w_full()
                            .h(px(64.))
                            .px_4()
                            .flex()
                            .items_center()
                            .gap_3()
                            .border_b_1()
                            .border_color(rgb(p.line))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .child(div().truncate().child(package.name.clone()))
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(p.interface.px(14.))
                                            .text_color(rgb(p.muted))
                                            .child(package.description.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .font(p.mono.font())
                                    .text_size(p.mono.px(12.))
                                    .child(package.version.clone()),
                            )
                            .child(
                                div()
                                    .w(px(100.))
                                    .text_right()
                                    .text_size(p.interface.px(14.))
                                    .text_color(rgb(p.muted))
                                    .child(reason)
                                    .when(package.state != "Installed", |d| d.child(div().child(package.state))),
                            )
                            .child(app.workflow_button(
                                format!("remove-{target}"),
                                "Remove…",
                                true,
                                w,
                                cx,
                                move |app, _, cx| app.preview(Operation::Remove(target.clone()), cx),
                            ))
                    })
                    .collect::<Vec<_>>()
            })
        })
        .track_scroll(&self.scroll)
        .w_full()
        .flex_1()
        .min_h_0();
        let summary = match &self.inventory {
            Inventory::Loading => "Reading installed packages…".into(),
            Inventory::Error(error) => error.clone(),
            Inventory::Ready(rows) if rows.is_empty() => "No packages are registered in XBPS.".into(),
            Inventory::Ready(_) if self.visible.is_empty() => "No matching packages.".into(),
            Inventory::Ready(rows) => format!("Showing {} of {} packages", self.visible.len(), rows.len()),
        };
        let filters =
            [Filter::All, Filter::Manual, Filter::Dependencies].map(|f| self.control(Control::Filter(f), w, cx));
        frame
            .child(
                div()
                    .flex()
                    .px_4()
                    .pt_2()
                    .gap_2()
                    .child(self.workflow_button("repositories".into(), "Repositories", true, w, cx, Self::repository))
                    .child(
                        self.workflow_button("updates".into(), "Check updates", true, w, cx, |app, _, cx| {
                            app.preview(Operation::Updates, cx);
                        }),
                    )
                    .child(self.workflow_button("vendor-apps".into(), "Vendor apps", true, w, cx, Self::vendor_apps)),
            )
            .child(
                div()
                    .p_4()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(div().text_size(p.interface.px(20.)).child("Installed packages"))
                            .child(self.control(Control::Refresh, w, cx)),
                    )
                    .child(crowbar_ui::component_input(&self.input, w, cx))
                    .child(div().flex().gap_2().children(filters)),
            )
            .child(
                div()
                    .px_4()
                    .pb_2()
                    .text_size(p.interface.px(14.))
                    .text_color(rgb(p.muted))
                    .child(summary),
            )
            .child(list)
    }
}

/// The view Packages opens on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opening {
    Installed,
    VendorApps,
}

/// The view the arguments ask for: Vendor apps for its link, and the
/// installed packages for none. Anything else is refused.
fn opening(args: &[String]) -> Result<Opening, String> {
    match args {
        [] => Ok(Opening::Installed),
        [link] if link.trim_end_matches('/') == PACKAGES_VENDOR_APPS_LINK => Ok(Opening::VendorApps),
        _ => Err(format!(
            "usage: crowbaros-software [--version] [{PACKAGES_VENDOR_APPS_LINK}]"
        )),
    }
}

fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--version") {
        println!("crowbaros-software {}", env!("CARGO_PKG_VERSION"));
        return std::process::ExitCode::SUCCESS;
    }
    let open_on = match opening(&args) {
        Ok(open_on) => open_on,
        Err(usage) => {
            eprintln!("{usage}");
            return std::process::ExitCode::FAILURE;
        }
    };
    if rustix::process::geteuid().is_root() {
        eprintln!("Open Packages as the person's account.");
        return std::process::ExitCode::FAILURE;
    }
    gpui_platform::application()
        .with_assets(gpui_kit_assets::Assets)
        .run(crowbar_ui::with_user_theme(move |cx| {
            bootstrap_component_app(cx);
            cx.bind_keys([
                KeyBinding::new("ctrl-l", Find, Some("Packages")),
                KeyBinding::new("ctrl-q", Quit, Some("Packages")),
                KeyBinding::new("tab", Tab, Some("Packages")),
                KeyBinding::new("shift-tab", BackTab, Some("Packages")),
            ]);
            let bounds = Bounds::centered(None, size(px(760.), px(580.)), cx);
            #[expect(clippy::expect_used, reason = "startup window creation cannot recover on failure")]
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(440.), px(340.))),
                    app_id: Some("com.crowbaros.Software".into()),
                    ..Default::default()
                },
                |w, cx| {
                    let packages = cx.new(|cx| Packages::new(open_on, w, cx));
                    cx.new(|cx| Root::new(packages, w, cx))
                },
            )
            .expect("open Packages window");
        }));
    std::process::ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_vendor_apps_link_opens_vendor_apps_and_anything_else_is_refused() {
        assert_eq!(opening(&[]), Ok(Opening::Installed));
        assert_eq!(opening(&[PACKAGES_VENDOR_APPS_LINK.into()]), Ok(Opening::VendorApps));
        assert_eq!(
            opening(&[format!("{PACKAGES_VENDOR_APPS_LINK}/")]),
            Ok(Opening::VendorApps)
        );
        assert!(opening(&["crowbar-packages://elsewhere".into()]).is_err());
        assert!(opening(&["a".into(), "b".into()]).is_err());
    }
}
