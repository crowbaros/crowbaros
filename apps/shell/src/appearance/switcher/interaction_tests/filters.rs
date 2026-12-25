// SPDX-License-Identifier: MIT

use super::{
    super::{Filter, SwitcherControl, ThemeSwitcher, ThemeView, browse::TONES},
    Reply, Switcher,
};
use crowbar_actions::appearance::catalog_fingerprint;
use crowbar_protocol::launcher::{ThemeGuide, ThemeHint};
use crowbar_theme::{Appearance, builtin::builtin_themes};
use crowbar_ui::{TreeControl, assert_window_tree, audit_tree, capture_window_tree};
use gpui::{Role, TestAppContext, Toggled, px, size};

fn resize(ui: &mut Switcher, width: f32, height: f32) {
    ui.window.simulate_resize(size(px(width), px(height)));
    ui.window.run_until_parked();
}

fn focused(ui: &mut Switcher) -> TreeControl {
    let tree = capture_window_tree(&mut ui.window).unwrap();
    let report = audit_tree(Some(&tree)).unwrap();
    report.controls.into_iter().find(|c| c.id == tree.focus).unwrap()
}

fn cards(ui: &mut Switcher) -> Vec<String> {
    let report = assert_window_tree(&mut ui.window);
    super::cards(&report).into_iter().map(|c| c.name.clone()).collect()
}

fn tone(ui: &mut Switcher) -> String {
    let report = assert_window_tree(&mut ui.window);
    assert!(report.find(Role::RadioGroup, "Tone").is_some());
    let chosen: Vec<_> = report
        .controls
        .iter()
        .filter(|c| ["All", "Dark", "Light"].contains(&c.name.as_str()) && c.toggled == Some(Toggled::True))
        .map(|c| c.name.clone())
        .collect();
    assert_eq!(chosen.len(), 1);
    chosen[0].clone()
}

fn says(ui: &mut Switcher, text: &str) -> bool {
    assert_window_tree(&mut ui.window).find(Role::Status, text).is_some()
}

fn desktop_changed(ui: &mut Switcher) {
    ui.published(3);
    ui.window.update(|_, cx| {
        ui.model.update(cx, |m, _| {
            m.themes.as_mut().unwrap().active = crowbar_theme::ActiveTheme::from_theme(&super::nullkeel_light(), None);
        });
        cx.refresh_windows();
    });
    ui.window.run_until_parked();
}

#[gpui::test]
fn every_filter_lists_exactly_the_themes_it_names_in_the_order_of_the_whole_list(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    ui.window.update(|w, cx| {
        let view = w.root::<ThemeSwitcher>().unwrap().unwrap();
        view.update(cx, |this, _| {
            let browser = &mut this.browser;
            browser.themes = builtin_themes();
            let count = browser.themes.len();
            let choices: Vec<_> = browser
                .themes
                .iter()
                .enumerate()
                .map(|(i, theme)| ThemeHint {
                    id: theme.id.clone(),
                    design: catalog_fingerprint(theme).unwrap(),
                    favorite: (i % 5 != 4).then_some(i % 2 == 0),
                    recent_rank: (i % 3 == 0).then(|| count - i),
                    background: None,
                })
                .collect();
            assert!(browser.install(ThemeGuide {
                revision: browser.revision,
                choices: choices.clone(),
            }));
            for query in ["", "  ", "Nullkeel", "LIGHT", "contrast", "nord", "zzz"] {
                browser.query = query.into();
                for filter in [Filter::All, Filter::Favorites, Filter::Recent] {
                    browser.filter = filter;
                    browser.tone = None;
                    let whole = browser.results();
                    for tone in TONES {
                        browser.tone = tone;
                        let results = browser.results();
                        let expected: Vec<_> = whole
                            .iter()
                            .copied()
                            .filter(|&i| tone.is_none_or(|tone| browser.themes[i].appearance == tone))
                            .collect();
                        assert_eq!(results, expected, "{query:?} {filter:?} {tone:?}");
                        for i in 0..count {
                            let search = query.trim().to_lowercase();
                            let theme = &browser.themes[i];
                            let listed = match filter {
                                Filter::All => true,
                                Filter::Favorites => choices[i].favorite == Some(true),
                                Filter::Recent => choices[i].recent_rank.is_some(),
                            } && tone.is_none_or(|tone| theme.appearance == tone)
                                && (theme.name.to_lowercase().contains(&search) || theme.id.contains(&search));
                            assert_eq!(
                                results.contains(&i),
                                listed,
                                "{query:?} {filter:?} {tone:?} {}",
                                theme.id
                            );
                        }
                        let elsewhere = browser.hides_matches();
                        (browser.filter, browser.tone) = (Filter::All, None);
                        let anywhere = !browser.results().is_empty();
                        (browser.filter, browser.tone) = (filter, tone);
                        assert_eq!(
                            elsewhere,
                            results.is_empty() && anywhere && !query.trim().is_empty(),
                            "{query:?} {filter:?} {tone:?}"
                        );
                    }
                }
            }
        });
    });
}

#[gpui::test]
fn tone_and_favorites_combine_from_the_keyboard_and_start_at_all(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    resize(&mut ui, 1024., 768.);
    assert_eq!(tone(&mut ui), "All");
    assert_eq!(cards(&mut ui).len(), 3);
    for (keys, chosen, tab, listed) in [
        ("ctrl-t", "Dark", "Themes", &["nullkeel-dark", "nord"][..]),
        ("ctrl-2", "Dark", "Favorites", &["nord"]),
        ("ctrl-3", "Dark", "Recent", &["nullkeel-dark", "nord"]),
        ("ctrl-t", "Light", "Recent", &["nullkeel-light"]),
        ("ctrl-1", "Light", "Themes", &["nullkeel-light"]),
        ("ctrl-t", "All", "Themes", &["nullkeel-dark", "nullkeel-light", "nord"]),
        ("ctrl-3", "All", "Recent", &["nullkeel-light", "nullkeel-dark", "nord"]),
        ("ctrl-2", "All", "Favorites", &["nord"]),
    ] {
        ui.keys(keys);
        assert_eq!(tone(&mut ui), chosen, "{keys}");
        assert!(
            assert_window_tree(&mut ui.window).find(Role::Tab, tab).is_some(),
            "{keys}"
        );
        let shown = cards(&mut ui);
        assert_eq!(shown.len(), listed.len(), "{keys}: {shown:?}");
        for (card, id) in shown.iter().zip(listed) {
            assert!(card.contains(&format!("· {id}")), "{keys}: {shown:?}");
        }
        assert!(focused(&mut ui).name.starts_with("Theme:"), "{keys}");
    }
    ui.keys("ctrl-t escape");
    cx.update(|cx| super::toggle(ui.model.clone(), cx));
    cx.run_until_parked();
    let handle = ui.model.read_with(cx, |m, _| m.popover::<ThemeSwitcher>().unwrap());
    ui.window = gpui::VisualTestContext::from_window(*handle, cx);
    resize(&mut ui, 1024., 768.);
    assert_eq!(tone(&mut ui), "All");
    assert_eq!(cards(&mut ui).len(), 3);
    assert!(ui.trials().is_empty());
}

#[gpui::test]
fn arrows_walk_the_tones_and_enter_goes_to_the_themes(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    resize(&mut ui, 1024., 768.);
    ui.keys("ctrl-f shift-tab");
    assert_eq!(focused(&mut ui).name, "All");
    assert!(says(&mut ui, "← → Change tone   Enter Themes   Ctrl+T From anywhere"));
    for (key, expected, count) in [
        ("right", "Dark", 2),
        ("right", "Light", 1),
        ("right", "All", 3),
        ("left", "Light", 1),
        ("home", "All", 3),
        ("end", "Light", 1),
    ] {
        ui.keys(key);
        assert_eq!(focused(&mut ui).name, expected);
        assert_eq!(tone(&mut ui), expected);
        assert_eq!(cards(&mut ui).len(), count);
    }
    assert!(ui.trials().is_empty());
    ui.keys("tab");
    assert_eq!(focused(&mut ui).role, Role::TextInput);
    ui.keys("shift-tab");
    assert_eq!(focused(&mut ui).name, "Light");
    ui.keys("shift-tab");
    assert_eq!(focused(&mut ui).name, "Themes");
    ui.keys("tab");
    assert_eq!(focused(&mut ui).name, "Light");
    ui.keys("left enter");
    assert_eq!(tone(&mut ui), "Dark");
    assert!(focused(&mut ui).name.contains("nullkeel-dark"));
    ui.keys("right");
    assert_eq!(ui.trials()[0]["id"], "nord");
    ui.observe(1);
    ui.click_radio("Light");
    assert_eq!(tone(&mut ui), "Light");
    assert!(focused(&mut ui).name.contains("nullkeel-light"));
    let report = assert_window_tree(&mut ui.window);
    assert!(report.find(Role::Button, "Keep").is_some());
    assert_eq!(ui.trials().len(), 1);
    ui.keys("escape");
}

#[gpui::test]
fn the_filter_and_the_search_stay_when_the_desktop_changes(cx: &mut TestAppContext) {
    use gpui::Focusable;
    let mut ui = Switcher::open(false, cx);
    resize(&mut ui, 1024., 768.);
    ui.keys("ctrl-2 ctrl-t");
    ui.keys("right");
    assert!(focused(&mut ui).name.contains("nord"));
    desktop_changed(&mut ui);
    assert!(says(&mut ui, "The desktop changed. Review the current choice."));
    assert_eq!(tone(&mut ui), "Dark");
    assert!(
        assert_window_tree(&mut ui.window)
            .find(Role::Tab, "Favorites")
            .is_some()
    );
    assert!(focused(&mut ui).name.contains("nord"));
    ui.keys("ctrl-1 o r d");
    ui.published(3);
    ui.window.update(|_, cx| {
        ui.model
            .update(cx, |m, _| m.themes.as_mut().unwrap().active_in_catalog = false);
        cx.refresh_windows();
    });
    ui.window.run_until_parked();
    ui.window.update(|w, cx| {
        let view = w.root::<ThemeSwitcher>().unwrap().unwrap();
        let this = view.read(cx);
        assert_eq!(this.input.read(cx).text(), "ord");
        assert_eq!(this.browser.query, "ord");
        assert!(this.input.focus_handle(cx).is_focused(w));
    });
    assert_eq!(cards(&mut ui).len(), 1);
}

#[gpui::test]
fn a_search_that_only_the_filter_hides_widens_in_one_step_and_keeps_its_words(cx: &mut TestAppContext) {
    for (width, height) in [(1024., 768.), (320., 200.)] {
        let mut ui = Switcher::open(false, cx);
        resize(&mut ui, width, height);
        ui.keys("ctrl-t ctrl-t ctrl-2");
        assert!(says(&mut ui, "No light favorites yet"));
        assert!(
            assert_window_tree(&mut ui.window)
                .find(Role::Button, "Show all themes")
                .is_some()
        );
        ui.keys("n o r d");
        assert!(says(
            &mut ui,
            if width > 600. {
                "No light favorites match “nord”"
            } else {
                "No matching light favorites"
            }
        ));
        if width > 600. {
            assert!(says(&mut ui, "Enter Search all themes"));
        }
        assert!(
            assert_window_tree(&mut ui.window)
                .find(Role::Button, "Search all themes")
                .is_some()
        );
        ui.keys("enter");
        assert_eq!(cards(&mut ui).len(), 1);
        assert!(focused(&mut ui).name.contains("nord"));
        ui.keys("z z");
        assert!(
            assert_window_tree(&mut ui.window)
                .find(Role::Button, "Search all themes")
                .is_none()
        );
        ui.keys("enter");
        assert!(!cards(&mut ui).is_empty());
        ui.window.update(|w, cx| {
            let view = w.root::<ThemeSwitcher>().unwrap().unwrap();
            assert!(view.read(cx).browser.query.is_empty());
            assert_eq!(view.read(cx).browser.results().len(), 3);
        });
        assert!(ui.trials().is_empty());
        ui.keys("escape");
    }
}

#[gpui::test]
fn clearing_the_search_leaves_the_tone_and_clearing_filters_leaves_nothing(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    resize(&mut ui, 1024., 768.);
    let has = |ui: &mut Switcher, name: &str| assert_window_tree(&mut ui.window).find(Role::Button, name).is_some();
    ui.keys("ctrl-t");
    assert!(!has(&mut ui, "Clear search") && !has(&mut ui, "Clear filters"));
    ui.keys("n o r d");
    ui.click_button("Clear search");
    assert_eq!(tone(&mut ui), "Dark");
    assert_eq!(cards(&mut ui).len(), 2);
    resize(&mut ui, 320., 200.);
    assert!(says(&mut ui, "Dark · 1/2"));
    ui.click_button("Clear filters");
    assert!(says(&mut ui, "Saved · 1/3"));
    ui.keys("ctrl-2 ctrl-t");
    assert!(says(&mut ui, "Dark favorites · 1/1"));
    ui.keys("n ctrl-l");
    assert!(says(&mut ui, "Saved · 1/3"));
}

#[gpui::test]
fn a_small_desktop_offers_the_tone_in_the_menu(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    for (width, height) in [(213., 133.), (320., 200.), (480., 340.)] {
        resize(&mut ui, width, height);
        assert!(
            assert_window_tree(&mut ui.window)
                .find(Role::RadioGroup, "Tone")
                .is_none()
        );
        ui.click_button("Theme options");
        let report = assert_window_tree(&mut ui.window);
        let row: Vec<_> = ["All tones", "Dark", "Light"]
            .into_iter()
            .map(|name| report.find(Role::Button, name).unwrap())
            .collect();
        assert!(
            row.iter()
                .all(|c| (c.bounds.unwrap().y0 - row[0].bounds.unwrap().y0).abs() < 0.5)
        );
        assert_eq!(
            row.iter().map(|c| c.toggled).collect::<Vec<_>>(),
            [Some(Toggled::True), Some(Toggled::False), Some(Toggled::False)]
        );
        ui.keys("down down down down");
        assert_eq!(focused(&mut ui).name, "Dark");
        ui.keys("right enter");
        assert!(focused(&mut ui).name.contains("nullkeel-light"));
        assert!(says(&mut ui, "Light · 1/1"));
        ui.keys("ctrl-t");
    }
    resize(&mut ui, 800., 600.);
    ui.click_button("Theme options");
    let report = assert_window_tree(&mut ui.window);
    assert!(report.find(Role::Button, "All tones").is_none());
    assert_eq!(tone(&mut ui), "All");
    assert!(ui.trials().is_empty());
}

#[gpui::test]
fn favorites_still_loading_are_not_reported_as_missing(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    let handle = cx.update(|cx| {
        super::toggle(ui.model.clone(), cx);
        super::toggle(ui.model.clone(), cx);
        let handle = ui.model.read(cx).popover::<ThemeSwitcher>().unwrap();
        handle
            .update(cx, |this, w, cx| {
                this.activate(SwitcherControl::Filter(Filter::Favorites), w, cx);
                this.activate(SwitcherControl::Tone(Some(Appearance::Dark)), w, cx);
                assert_eq!(this.empty_message(false), "Loading dark favorites…");
                this.browser.refresh(cx);
                this.browser.load_guide(w, cx);
                assert_eq!(this.empty_message(false), "Loading dark favorites…");
            })
            .unwrap();
        handle
    });
    cx.run_until_parked();
    ui.window = gpui::VisualTestContext::from_window(*handle, cx);
    assert_eq!(cards(&mut ui).len(), 1);
}

#[test]
fn a_family_told_apart_by_its_last_word_keeps_its_whole_name_at_every_text_size() {
    use crate::ui::text_sizes;
    use crowbar_theme::typography::TextSize;
    use gpui::{Font, TestDispatcher};
    let platform = gpui_platform::current_platform(true);
    let mut cx = TestAppContext::build_with_text_system(TestDispatcher::new(0), None, platform.text_system());
    cx.update(crowbar_ui::load_fonts);
    let mut ui = Switcher::open(false, &mut cx);
    let scale = f64::from(ui.window.update(|w, _| w.scale_factor()));
    for pixels in TextSize::STOPS.map(TextSize::px) {
        let p = text_sizes::set(&ui.model, pixels, &mut ui.window);
        let font = Font {
            weight: p.interface.emphasis(),
            ..p.interface.font()
        };
        let name = text_sizes::shaped(&mut ui.window, "High Contrast Light", font, p.interface.px(13.));
        for width in [640., 1280., 2560.] {
            resize(&mut ui, width, 800.);
            let report = assert_window_tree(&mut ui.window);
            let card = super::cards(&report)[0].bounds.unwrap();
            let beside = (14. + 16. + 6. + 8. + 15.) * scale;
            assert!(card.width() >= name + beside, "{pixels} at {width}: {name} in {card:?}");
        }
    }
    ui.keys("escape");
}

#[gpui::test]
fn customize_opens_an_edited_theme_and_waits_when_the_saved_one_is_gone(cx: &mut TestAppContext) {
    for gone in [false, true] {
        let mut ui = Switcher::fixture(false, Reply::Ready, cx);
        resize(&mut ui, 1024., 768.);
        ui.window.update(|_, cx| {
            ui.model.update(cx, |m, _| {
                let catalog = m.themes.as_mut().unwrap();
                if gone {
                    catalog.themes.retain(|theme| theme.id != "nullkeel-dark");
                    catalog.active_in_catalog = false;
                } else {
                    catalog.themes[0].colors.accent = 0x7ec8e3;
                }
            });
            cx.refresh_windows();
        });
        ui.window.run_until_parked();
        let report = assert_window_tree(&mut ui.window);
        assert_eq!(report.find(Role::Button, "Customize").unwrap().disabled, gone);
        assert_eq!(report.find(Role::Status, "No longer in the library").is_some(), gone);
        ui.keys("ctrl-e");
        if gone {
            assert!(ui.calls("launch").is_empty());
        } else {
            ui.assert_customized("nullkeel-dark");
        }
    }
}

#[gpui::test]
fn a_theme_deleted_during_its_preview_gives_customize_back_to_the_saved_one(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    resize(&mut ui, 1024., 768.);
    ui.keys("right");
    ui.observe(1);
    let saved = crowbar_theme::ActiveTheme::from_theme(&super::nullkeel_dark(), Some("signal-feather.png"));
    ui.window.update(|_, cx| {
        ui.model.update(cx, |m, _| {
            m.trial_sequence = None;
            let catalog = m.themes.as_mut().unwrap();
            catalog.active = saved;
            catalog.themes.retain(|theme| theme.id != "nullkeel-light");
        });
        cx.refresh_windows();
    });
    ui.window.run_until_parked();
    ui.assert_disconnected();
    assert_eq!(cards(&mut ui).len(), 2);
    assert!(says(&mut ui, "The desktop changed. Review the current choice."));
    ui.click_button("Customize");
    ui.assert_customized("nullkeel-dark");
}

#[gpui::test]
fn a_slow_save_keeps_showing_the_theme_it_saves(cx: &mut TestAppContext) {
    for (width, height) in [(1024., 768.), (320., 200.)] {
        let mut ui = Switcher::open(false, cx);
        resize(&mut ui, width, height);
        ui.keys("right");
        ui.observe(1);
        ui.window.update(|w, cx| {
            let view = w.root::<ThemeSwitcher>().unwrap().unwrap();
            view.update(cx, |this, cx| {
                this.activate(SwitcherControl::Keep, w, cx);
                assert!(this.browser.busy);
            });
            ui.model.update(cx, |m, _| {
                m.trial_sequence = None;
                m.appearance_revision = 4;
            });
            w.refresh();
            w.draw(cx).clear(cx);
            let this = view.read(cx);
            assert_eq!(
                this.displayed(cx).map(|live| live.owner.info().theme_id.as_str()),
                Some("nullkeel-light")
            );
        });
        ui.window.run_until_parked();
        assert_eq!(ui.trials()[1]["action"], "apply");
        assert!(ui.model.read_with(cx, |m, _| m.active_popover.is_none()));
    }
}

fn guide(ui: &mut Switcher, favorites: &[&str]) {
    ui.window.update(|w, cx| {
        let view = w.root::<ThemeSwitcher>().unwrap().unwrap();
        view.update(cx, |this, cx| {
            let choices = this
                .browser
                .themes
                .iter()
                .enumerate()
                .map(|(i, theme)| ThemeHint {
                    id: theme.id.clone(),
                    design: catalog_fingerprint(theme).unwrap(),
                    favorite: Some(favorites.contains(&theme.id.as_str())),
                    recent_rank: Some(i),
                    background: theme.backgrounds.first().cloned(),
                })
                .collect();
            assert!(this.browser.install(ThemeGuide {
                revision: this.browser.revision,
                choices,
            }));
            ThemeView::guide_loaded(this, w, cx);
            cx.notify();
        });
    });
    ui.window.run_until_parked();
}

#[gpui::test]
fn a_fresh_guide_that_drops_the_chosen_theme_moves_the_keyboard_to_one_on_screen(cx: &mut TestAppContext) {
    for (keys, left, lands) in [
        ("ctrl-2", &["nord"][..], "nord"),
        ("ctrl-2", &[], "Search themes"),
        ("ctrl-2 down", &["nord"], "nord"),
        ("ctrl-2 ctrl-f", &["nord"], "Search themes"),
    ] {
        let mut ui = Switcher::open(false, cx);
        resize(&mut ui, 1024., 768.);
        guide(&mut ui, &["nullkeel-dark", "nord"]);
        ui.keys(keys);
        guide(&mut ui, left);
        assert_eq!(cards(&mut ui).len(), left.len(), "{keys}");
        assert!(focused(&mut ui).name.contains(lands), "{keys}");
        if lands == "nord" {
            assert!(says(&mut ui, "Press Enter to preview Nord"), "{keys}");
        }
        ui.keys("escape");
        assert!(ui.model.read_with(cx, |m, _| m.active_popover.is_none()), "{keys}");
        assert!(ui.trials().is_empty(), "{keys}");
    }
}

#[gpui::test]
fn a_favorite_cannot_be_changed_while_an_older_answer_may_still_replace_it(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    resize(&mut ui, 1024., 768.);
    ui.window.update(|w, cx| {
        let view = w.root::<ThemeSwitcher>().unwrap().unwrap();
        view.update(cx, |this, cx| {
            this.browser.load_guide(w, cx);
            assert!(this.browser.loading.is_some());
            this.activate(SwitcherControl::Favorite, w, cx);
            assert!(!this.browser.busy);
        });
    });
    ui.window.run_until_parked();
    assert!(ui.calls("favorite_theme").is_empty());
    ui.keys("ctrl-d");
    assert_eq!(ui.calls("favorite_theme").len(), 1);
}

#[gpui::test]
fn a_small_desktop_names_the_filter_before_a_pinned_picture(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(true, cx);
    resize(&mut ui, 320., 200.);
    assert!(says(&mut ui, "Picture pinned"));
    ui.keys("ctrl-t n");
    assert!(says(&mut ui, "Dark · 1/2"));
    let tree = capture_window_tree(&mut ui.window).unwrap();
    let status = tree.nodes.iter().find(|(_, node)| node.label() == Some("Dark · 1/2"));
    assert_eq!(status.unwrap().1.description(), Some("Picture pinned"));
}

fn real_fonts() -> TestAppContext {
    let platform = gpui_platform::current_platform(true);
    let cx = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    cx.update(crowbar_ui::load_fonts);
    cx
}

fn panel(ui: &mut Switcher) -> (f64, f64) {
    let report = assert_window_tree(&mut ui.window);
    let bounds = report.find(Role::Dialog, "Quick Theme Switcher").unwrap().bounds;
    let scale = ui.window.update(|w, _| f64::from(w.scale_factor()));
    let bounds = bounds.unwrap();
    (bounds.y0 / scale, bounds.y1 / scale)
}

#[test]
fn the_strip_stays_wherever_it_fits_under_the_bar() {
    use crate::ui::{BAR_HEIGHT, text_sizes};
    use crowbar_theme::typography::TextSize;
    let mut cx = real_fonts();
    for pinned in [false, true] {
        let mut ui = Switcher::open(pinned, &mut cx);
        for size in TextSize::STOPS {
            text_sizes::set(&ui.model, size.px(), &mut ui.window);
            let least = (300..700)
                .map(|height| height as f32)
                .find(|&height| {
                    ui.window.simulate_resize(gpui::size(px(760.), px(height)));
                    !ui.window.update(|w, _| super::super::compact(w, size))
                })
                .unwrap();
            ui.window.run_until_parked();
            let (top, _) = panel(&mut ui);
            let bar = f64::from(size.grow(BAR_HEIGHT));
            assert!(top >= bar + 4., "{size:?}: {top} at {least}, under {bar}");
            if pinned {
                assert!(top <= bar + 9., "{size:?}: {top} at {least}, under {bar}");
            }
        }
        for (width, height) in [(760., 560.), (853., 533.)] {
            resize(&mut ui, width, height);
            assert_eq!(tone(&mut ui), "All");
        }
        ui.keys("escape");
    }
}

#[test]
fn a_preview_never_moves_the_strip() {
    use crate::ui::text_sizes;
    let mut cx = real_fonts();
    for pixels in text_sizes::WALK {
        for (width, height) in [(640., 560.), (760., 560.), (1000., 700.), (1440., 900.)] {
            let mut ui = Switcher::open(false, &mut cx);
            text_sizes::set(&ui.model, pixels, &mut ui.window);
            resize(&mut ui, width, height);
            let before = panel(&mut ui);
            let still = |ui: &mut Switcher, step: &str| {
                assert_eq!(panel(ui), before, "{pixels} {width} {step}");
            };
            ui.keys("n o r d");
            still(&mut ui, "search");
            ui.keys("enter");
            still(&mut ui, "loading");
            ui.observe(1);
            text_sizes::set(&ui.model, pixels, &mut ui.window);
            assert!(says(&mut ui, "Cancel returns to Nullkeel Dark"));
            still(&mut ui, "preview");
            for keys in ["ctrl-f", "ctrl-l", "ctrl-t", "ctrl-2", "ctrl-f z", "ctrl-l down", "up"] {
                ui.keys(keys);
                still(&mut ui, keys);
            }
            ui.keys("escape");
        }
    }
}

#[test]
fn the_heading_fits_every_font_filter_and_text_size() {
    use crate::ui::text_sizes;
    use crowbar_theme::typography::{Pairing, Weight};
    let mut cx = real_fonts();
    let mut ui = Switcher::open(false, &mut cx);
    let scale = f64::from(ui.window.update(|w, _| w.scale_factor()));
    for pairing in Pairing::ALL {
        ui.window.update(|_, cx| {
            ui.model.update(cx, |m, _| {
                let font = &mut m.themes.as_mut().unwrap().active.typography.interface;
                font.family = pairing.families().0;
                font.weight = Weight::Bold;
            });
        });
        for pixels in [11, 13, 16, 20] {
            let p = text_sizes::set(&ui.model, pixels, &mut ui.window);
            for width in (600..1280).step_by(40).map(|w| w as f32) {
                resize(&mut ui, width, 800.);
                for filter in [Filter::All, Filter::Favorites, Filter::Recent] {
                    ui.window.update(|w, cx| {
                        let view = w.root::<ThemeSwitcher>().unwrap().unwrap();
                        view.update(cx, |this, cx| {
                            this.browser.filter = filter;
                            this.browser.tone = Some(Appearance::Light);
                            this.narrow(w, cx);
                        });
                    });
                    ui.window.run_until_parked();
                    let at = format!("{pairing:?} {pixels} at {width}, {filter:?}");
                    let report = assert_window_tree(&mut ui.window);
                    let find = |role, name| report.find(role, name).and_then(|c| c.bounds);
                    let edge = find(Role::Dialog, "Quick Theme Switcher").unwrap().x1 - 16. * scale;
                    let more = find(Role::Button, "Theme options").unwrap();
                    let field = find(Role::TextInput, "Search themes").unwrap();
                    let tabs = find(Role::Tab, "Wallpapers").unwrap();
                    let group = find(Role::RadioGroup, "Tone").unwrap_or(field);
                    assert!(more.x1 <= edge, "{at}: {more:?} past {edge}");
                    assert!(tabs.x1 + 8. * scale <= group.x0, "{at}: {tabs:?} {group:?}");
                    let words =
                        text_sizes::shaped(&mut ui.window, "Search themes", p.interface.font(), p.interface.px(13.));
                    let room = if filter == Filter::All {
                        words
                    } else {
                        f64::from(p.text_size().grow(60.)) * scale
                    };
                    assert!(field.width() >= room, "{at}: {field:?} needs {room}");
                }
            }
        }
    }
    ui.keys("escape");
}

#[gpui::test]
fn filtering_leaves_the_first_tile_where_it_was(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    for width in [640., 760., 1440.] {
        resize(&mut ui, width, 700.);
        let first = |ui: &mut Switcher| super::cards(&assert_window_tree(&mut ui.window))[0].bounds.unwrap().x0;
        let whole = first(&mut ui);
        for keys in ["ctrl-t", "ctrl-t", "ctrl-2 ctrl-t", "down", "ctrl-l"] {
            ui.keys(keys);
            assert_eq!(first(&mut ui), whole, "{keys} at {width}");
        }
    }
}

#[gpui::test]
fn a_filter_chosen_while_a_preview_loads_keeps_that_theme_chosen(cx: &mut TestAppContext) {
    for (width, height) in [(1024., 768.), (320., 200.)] {
        for filter in ["ctrl-t", "ctrl-2", "ctrl-3"] {
            let mut ui = Switcher::open(false, cx);
            resize(&mut ui, width, height);
            ui.keys(&format!("end {filter}"));
            ui.observe(1);
            assert!(focused(&mut ui).name.starts_with("Theme: Nord"), "{width} {filter}");
            ui.keys("enter");
            let trials = ui.trials();
            assert_eq!(trials.len(), 2, "{width} {filter}");
            assert_eq!(
                (&trials[1]["id"], &trials[1]["action"]),
                (&"nord".into(), &"apply".into())
            );
        }
    }
}

#[gpui::test]
fn choosing_a_filter_or_searching_puts_an_old_notice_away(cx: &mut TestAppContext) {
    let notice = "The desktop changed. Review the current choice.";
    for (keys, status) in [
        ("ctrl-t", "Dark · 1/2"),
        ("ctrl-2", "Favorites · 1/1"),
        ("n o r d", "1/1"),
    ] {
        let mut ui = Switcher::open(false, cx);
        resize(&mut ui, 320., 200.);
        desktop_changed(&mut ui);
        assert!(says(&mut ui, notice), "{keys}");
        ui.keys(keys);
        assert!(!says(&mut ui, notice), "{keys}");
        assert!(says(&mut ui, status), "{keys}");
    }
}

#[gpui::test]
fn the_footer_teaches_the_tone_keys_only_outside_the_menu(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    let teaches = |ui: &mut Switcher| {
        assert_window_tree(&mut ui.window)
            .controls
            .iter()
            .any(|c| c.role == Role::Status && c.name.contains("Change tone"))
    };
    resize(&mut ui, 1024., 768.);
    ui.click(Role::RadioButton, "Dark");
    let handle = focus_tone(&mut ui, Some(Appearance::Dark));
    assert!(handle && teaches(&mut ui));
    ui.window.update(|w, cx| {
        let view = w.root::<ThemeSwitcher>().unwrap().unwrap();
        view.update(cx, |this, cx| {
            this.menu_open = true;
            cx.notify();
        });
    });
    ui.window.run_until_parked();
    assert!(!teaches(&mut ui));
}

fn focus_tone(ui: &mut Switcher, tone: Option<Appearance>) -> bool {
    let focused = ui.window.update(|w, cx| {
        let view = w.root::<ThemeSwitcher>().unwrap().unwrap();
        view.update(cx, |this, cx| {
            let handle = this.controls.handle(SwitcherControl::Tone(tone), cx);
            w.focus(&handle, cx);
            cx.notify();
            this.tone_focused(w)
        })
    });
    ui.window.run_until_parked();
    focused
}

#[gpui::test]
fn escape_works_after_the_search_field_gives_way_to_the_wallpapers(cx: &mut TestAppContext) {
    for (width, height) in [(1024., 768.), (320., 200.)] {
        let mut ui = Switcher::open(false, cx);
        let saved = ui.model.read_with(cx, |m, _| m.themes.clone());
        cx.update(|cx| {
            super::toggle(ui.model.clone(), cx);
            ui.model.update(cx, |m, _| {
                m.trial_sequence = Some(71);
                m.themes.as_mut().unwrap().active = crowbar_theme::ActiveTheme::from_theme(&super::nord(), None);
            });
            super::super::open_backgrounds(ui.model.clone(), cx);
        });
        cx.run_until_parked();
        let handle = ui.model.read_with(cx, |m, _| m.popover::<ThemeSwitcher>().unwrap());
        ui.window = gpui::VisualTestContext::from_window(*handle, cx);
        resize(&mut ui, width, height);
        focus_search(&mut ui);
        ui.window.update(|_, cx| {
            ui.model.update(cx, |m, _| {
                m.trial_sequence = None;
                m.themes = saved;
            });
            cx.refresh_windows();
        });
        ui.window.run_until_parked();
        assert_eq!(focused(&mut ui).name, "Wallpaper: Signal Feather", "{width}");
        ui.keys("escape");
        assert!(ui.model.read_with(cx, |m, _| m.active_popover.is_none()), "{width}");
    }
}

#[gpui::test]
fn an_edited_favorite_is_loading_until_its_fresh_mark_arrives(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    resize(&mut ui, 1024., 768.);
    ui.keys("ctrl-2");
    assert_eq!(cards(&mut ui).len(), 1);
    ui.window.update(|w, cx| {
        let view = w.root::<ThemeSwitcher>().unwrap().unwrap();
        view.update(cx, |this, cx| {
            let browser = &mut this.browser;
            let mut themes = browser.model.read(cx).themes.as_ref().unwrap().themes.clone();
            themes
                .iter_mut()
                .find(|theme| theme.id == "nord")
                .unwrap()
                .colors
                .accent ^= 1;
            browser
                .model
                .update(cx, |m, _| m.themes.as_mut().unwrap().themes = themes);
            browser.refresh(cx);
            browser.loading = Some(gpui::Task::ready(()));
            assert!(browser.results().is_empty());
            assert!(browser.loading_marks() && !this.offers_more());
            this.browser.loading = None;
            assert!(!this.browser.loading_marks() && this.offers_more());
        });
    });
}

#[gpui::test]
fn favorites_that_arrive_late_leave_the_keyboard_where_the_person_put_it(cx: &mut TestAppContext) {
    for searching in [true, false] {
        let mut ui = Switcher::open(false, cx);
        resize(&mut ui, 1024., 768.);
        guide(&mut ui, &[]);
        ui.keys("ctrl-2");
        assert!(cards(&mut ui).is_empty());
        if !searching {
            assert!(focus_tone(&mut ui, None));
        }
        guide(&mut ui, &["nord"]);
        let expected = if searching { "Theme: Nord" } else { "All" };
        assert!(focused(&mut ui).name.starts_with(expected), "{searching}");
    }
}

fn focus_search(ui: &mut Switcher) {
    ui.window.update(|w, cx| {
        let view = w.root::<ThemeSwitcher>().unwrap().unwrap();
        let handle = gpui::Focusable::focus_handle(view.read(cx).input.read(cx), cx);
        w.focus(&handle, cx);
    });
    ui.window.run_until_parked();
}
