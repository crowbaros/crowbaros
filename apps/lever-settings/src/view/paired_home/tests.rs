use super::*;
use crate::tree_tests::{open, paired_home::inspect, press};
use crowbar_ui::assert_window_tree;
use gpui::TestAppContext;

#[gpui::test]
fn a_disconnect_either_side_of_the_save_reply_keeps_the_unconfirmed_path_until_dismissed(cx: &mut TestAppContext) {
    cx.update(crate::bind_settings_keys);
    let warning =
        "Could not confirm the save. Check the history of project/release/instructions/project.md before trying again.";
    for before_reply in [true, false] {
        let (view, window) = open("project-instructions", cx);
        inspect(window);
        press(window, "Review project/tide/instructions/project.md");
        let disconnect = |view: &mut View| {
            view.state.apply_disconnected("Lever stopped.".into());
            view.projects.invalidate();
        };
        window.update(|w, cx| {
            view.update(cx, |view, cx| {
                let comparison = view.paired_home.as_mut().unwrap().comparison.as_mut().unwrap();
                comparison.save = Box::new(move || Err(BackendError::Transport(warning.into())));
                view.save_home(w, cx);
                assert!(view.paired_home.as_ref().unwrap().saving());
                if before_reply {
                    disconnect(view);
                }
                cx.notify();
            });
        });
        window.run_until_parked();
        if !before_reply {
            window.update(|_, cx| {
                view.update(cx, |view, cx| {
                    disconnect(view);
                    cx.notify();
                });
            });
        }
        let check = |window: &mut gpui::VisualTestContext| {
            window.run_until_parked();
            let tree = assert_window_tree(window);
            tree.assert_visible(Role::Status, warning);
            assert!(tree.find(Role::Button, "Replace here").is_none());
        };
        check(window);
        window.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.state.apply_snapshot(view.state.snapshot().clone());
                cx.notify();
            });
        });
        check(window);
        window.simulate_keystrokes("escape");
        window.run_until_parked();
        assert!(assert_window_tree(window).find(Role::Status, warning).is_none());
        window.update(|w, _| w.remove_window());
    }
}
