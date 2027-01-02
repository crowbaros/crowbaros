// SPDX-License-Identifier: MIT
use super::retry::Drawer;
use super::{child_drawer, focus_button, large_text_drawer, press_and_hold, text_size};
use crate::agent::types::AgentCommand;
use crowbar_protocol::lever::GROUP_STOP_SCOPE;
use gpui::{Role, px, size};
use serde_json::json;

#[test]
fn a_narrow_group_has_one_scoped_keyboard_stop_in_both_themes() {
    for (dark, key) in [(true, "enter"), (false, "space")] {
        let (mut cx, model) = large_text_drawer(child_drawer);
        cx.update(crate::ui::bind_keys);
        cx.update(crate::composer::bind);
        let theme = crowbar_theme::builtin_themes()
            .into_iter()
            .find(|t| crate::theme::Palette::from_colors(&t.colors).is_dark() == dark)
            .unwrap();
        model.update(&mut cx, |m, _| {
            let mut catalog = crate::theme_catalog::showing(&theme);
            catalog.active.text_size = text_size(20);
            m.themes = Some(catalog);
        });
        let mut drawer = Drawer::with_model(&mut cx, 360., model);
        drawer.win.simulate_resize(size(px(360.), px(1000.)));
        let tasks = [
            json!({"access":"parent","mode":"ask-first","id":"test","group":"check","report":"each","turn":1,"position":0,
                "purpose":"Check the tests","state":"done","instance":"work","model":"example",
                "started":1,"ended":4,"return_pending":true,"child":{"thread":"child","turn":1}}),
            json!({"access":"parent","mode":"ask-first","id":"review","group":"check","report":"each","turn":1,"position":1,
                "purpose":"Review the files","state":"working","instance":"work","model":"example",
                "started":1,"waiting":true,"child":{"thread":"reviewer","turn":1}}),
            json!({"access":"parent","mode":"ask-first","id":"summary","group":"check","report":"each","turn":1,"position":2,
                "purpose":"Write the summary","state":"starting","instance":"work","model":"example",
                "started":1,"project_limit":2}),
        ];
        drawer.hear(&json!({"reply":"resumed","thread":"parent",
            "turns":[{"turn":1,"message":"Check the change","state":"done","tasks":tasks}]}));
        let tree = crowbar_ui::capture_window_tree(drawer.win).unwrap();
        let controls = tree
            .nodes
            .iter()
            .map(|(_, node)| node)
            .filter(|node| {
                node.role() == Role::Button && node.label().is_some_and(|name| name.ends_with(" group check"))
            })
            .collect::<Vec<_>>();
        assert_eq!(controls.len(), 1, "{:?}", drawer.labels());
        let stop = controls[0];
        assert_eq!(stop.label(), Some("Stop group check"));
        assert_eq!(stop.description(), Some(GROUP_STOP_SCOPE));
        let bounds = stop.bounds().unwrap();
        let scale = drawer.win.update(|w, _| f64::from(w.scale_factor()));
        assert!(
            bounds.width() > 0. && bounds.x0 >= 0. && bounds.x1 <= 360. * scale,
            "{bounds:?}"
        );
        for label in ["Reports each result", "Return pending"] {
            let line = tree
                .nodes
                .iter()
                .find(|(_, node)| node.role() == Role::Label && node.label() == Some(label))
                .unwrap()
                .1
                .bounds()
                .unwrap();
            assert!(
                line.width() >= 120. * scale && line.x1 <= bounds.x0,
                "{label} {line:?} {bounds:?}"
            );
        }
        focus_button(drawer.win, "Stop group check");
        press_and_hold(drawer.win, key);
        assert!(drawer.composer_focused());
        let commands = drawer
            .commands
            .try_iter()
            .filter(|cmd| {
                matches!(
                    cmd,
                    AgentCommand::StopGroup { .. }
                        | AgentCommand::Stop { .. }
                        | AgentCommand::WithdrawTask { .. }
                        | AgentCommand::StopAll
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(
            commands,
            [AgentCommand::StopGroup {
                thread: "parent".into(),
                group: "check".into(),
            }]
        );
    }
}
