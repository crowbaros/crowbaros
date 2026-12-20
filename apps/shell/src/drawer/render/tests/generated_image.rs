use super::{click_drawer_control, drawer_test_model, focus_button};
use crate::{
    agent::{AgentEvent, AgentIntent, ThreadAction, connected_controller, types::ImageLaunch, wire::parse_agent_event},
    drawer::{AgentSurface, controls_on_display, selection::generated_thumbnail},
};
use base64::Engine as _;
use crowbar_protocol::lever::{GeneratedImageLaunchStatus, MAX_THUMBNAIL_PNG_BYTES, THUMBNAIL_MAX_EDGE};
use gpui::{Focusable, Role, TestAppContext, VisualTestContext, px, size};
use serde_json::json;

fn png(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = Vec::new();
    image::RgbaImage::new(width, height)
        .write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png)
        .unwrap();
    bytes
}

#[test]
fn generated_image_decoder_accepts_only_compact_pngs() {
    let edge = THUMBNAIL_MAX_EDGE;
    let decode = |bytes: &[u8]| generated_thumbnail(&base64::engine::general_purpose::STANDARD.encode(bytes));
    assert!(decode(&png(edge, edge)).is_some());
    assert!(decode(&png(1, edge + 1)).is_none());
    assert!(decode(&png(edge + 1, 1)).is_none());
    assert!(decode(b"not an image").is_none());
    assert!(generated_thumbnail("%%%").is_none());
    let mut bytes = png(1, 1);
    for excess in [1, 3, 4000] {
        bytes.resize(MAX_THUMBNAIL_PNG_BYTES + excess, 0);
        assert!(decode(&bytes).is_none());
    }
}

#[gpui::test]
fn generated_image_buttons_are_named_focusable_and_report_missing_files_in_place(cx: &mut TestAppContext) {
    use crowbar_theme::typography::{FontEdits, Size};
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    let mut compact = None;
    for (width, popped, paragraphs, scale) in [
        (360., false, 45, Size::Small),
        (360., false, 45, Size::Medium),
        (360., false, 45, Size::Large),
        (880., false, 1, Size::Large),
        (1024., true, 1, Size::Large),
    ] {
        let answer = "A paragraph about the sunset.\n\n".repeat(paragraphs);
        let model = drawer_test_model(cx);
        model.update(cx, |m, _| {
            let mut catalog = crate::theme_catalog::fallback(false, None).saved.catalog;
            catalog.active = crate::theme::embedded(&m.preferences);
            FontEdits {
                interface_size: Some(scale),
                ..Default::default()
            }
            .apply(&mut catalog.active.typography);
            m.themes = Some(catalog);
            m.agent = connected_controller();
            m.agent.handle_intent(AgentIntent::DrawerOpened);
            m.agent.handle_event(
                parse_agent_event(&json!({
                    "event":"threads","threads":[{"thread":"thread","title":"Sunset"}]
                }))
                .unwrap(),
            );
            m.agent
                .handle_intent(AgentIntent::Action(ThreadAction::Open("thread".into())));
            let thumbnail = base64::engine::general_purpose::STANDARD.encode(png(240, 160));
            m.agent.handle_event(
                parse_agent_event(&json!({
                    "reply":"resumed", "thread":"thread","title":"Sunset",
                    "turns":[{"turn":1,"state":"done","ended":2,"message":"Draw a sunset.","answer":answer,"acts":[{
                        "act":"act-picture", "kind":"generate_image", "title":"Generate image", "state":"done", "at":0,
                        "generated_image":{"id":"image-sunset","mime_type":"image/png","width":1200,"height":800,
                            "source":{"harness":"Studio"},"model":"landscape","thumbnail_base64":thumbnail}
                    }]}]
                }))
                .unwrap(),
            );
        });
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., width, popped, cx));
        win.simulate_resize(size(px(width), px(920.)));
        win.run_until_parked();
        win.update(|w, cx| {
            let drawer = view.read(cx);
            drawer.scroll.active.handle.scroll_to_bottom();
            w.focus(&drawer.input.focus_handle(cx), cx);
            w.refresh();
        });
        win.run_until_parked();
        let visible = |win: &mut VisualTestContext, id: &str| {
            view.read_with(win, |v, _| {
                controls_on_display(&v.frame.borrow(), 0.)
                    .into_iter()
                    .find(|b| b.id == id)
            })
        };
        if paragraphs > 1 {
            assert!(visible(win, "image-viewer:image-sunset").is_none());
        }
        let viewer = "Open in Viewer, generated image, 1200 by 800 pixels, Model landscape, Harness · Studio";
        let files = "Reveal in Files, generated image, 1200 by 800 pixels, Model landscape, Harness · Studio";
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        for label in [viewer, files] {
            let nodes = tree
                .nodes
                .iter()
                .filter(|(_, n)| n.role() == Role::Button && n.label() == Some(label))
                .count();
            assert_eq!(nodes, 1, "{width} {label}");
        }
        let launch = |win: &mut VisualTestContext, status| {
            model.update(win, |m, _| {
                let card = m.agent.state().turns()[0].acts[0].generated_image.as_ref().unwrap();
                let ImageLaunch::Opening(started) = card.launch else {
                    panic!("No image launch at {width}")
                };
                m.agent.handle_event(AgentEvent::GeneratedImageLaunch {
                    thread: "thread".into(),
                    id: "image-sunset".into(),
                    started,
                    status,
                });
                assert!(m.agent.state().error().is_none());
            });
            view.update(win, |_, cx| cx.notify());
            win.run_until_parked();
        };
        let missing = |win: &mut VisualTestContext| {
            crowbar_ui::capture_window_tree(win)
                .unwrap()
                .nodes
                .iter()
                .any(|(_, node)| {
                    node.role() == Role::Status && node.label() == Some("The original image was moved or deleted.")
                })
        };
        assert_eq!(focus_button(win, files), 3, "{width}");
        let file_width = visible(win, "image-files:image-sunset").unwrap().w;
        assert_eq!(focus_button(win, viewer), 1);
        let height = visible(win, "image-viewer:image-sunset").unwrap().h;
        if paragraphs > 1 {
            if let Some((files, image)) = compact {
                assert!(
                    file_width > files && height > image,
                    "{scale:?}: {file_width} × {height} after {files} × {image}"
                );
            }
            compact = Some((file_width, height));
        }
        win.simulate_keystrokes("enter");
        launch(win, GeneratedImageLaunchStatus::Missing);
        assert!(missing(win));
        focus_button(win, files);
        assert!(visible(win, "image-files:image-sunset").is_some());
        win.simulate_keystrokes("space");
        launch(win, GeneratedImageLaunchStatus::Opened);
        assert!(!missing(win));
        assert_eq!(focus_button(win, viewer), 1);
        for control in ["image-viewer:image-sunset", "image-files:image-sunset"] {
            assert!(visible(win, control).is_some(), "{control} at {width}");
            click_drawer_control(&view, win, control);
            launch(win, GeneratedImageLaunchStatus::Opened);
        }
    }
}

#[gpui::test]
fn viewer_offer_is_a_single_keyboard_target_and_arrival_keeps_composer_focus(cx: &mut TestAppContext) {
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    let model = drawer_test_model(cx);
    model.update(cx, |m, _| {
        m.agent = connected_controller();
        m.agent.handle_intent(AgentIntent::DrawerOpened);
        m.agent
            .handle_intent(AgentIntent::Action(ThreadAction::Open("thread".into())));
        m.agent.handle_event(
            parse_agent_event(&json!({
                "reply":"resumed","thread":"thread","title":"Proof",
                "turns":[{"turn":1,"state":"working","message":"Check a page."}]
            }))
            .unwrap(),
        );
    });
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(920.)));
    win.run_until_parked();
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    use super::super::viewer::Launch;
    let launch = std::rc::Rc::new(std::cell::OnceCell::new());
    let _state = win.update(|_, cx| {
        let launch = launch.clone();
        cx.observe_new::<Launch>(move |_, _, cx| {
            let _ = launch.set(cx.entity());
        })
    });
    model.update(win, |m, cx| {
        m.agent.handle_event(
            parse_agent_event(&json!({
                "event":"act","thread":"thread","turn":1,"act":"card",
                "kind":crowbar_protocol::viewer::INSPECT,"title":"Inspect in Viewer",
                "state":"done","at":0,"detail":json!({"jump":{"citation":{"window":"0x2","page":4},"instance":vec![7;32]}}).to_string()
            }))
            .unwrap(),
        );
        cx.notify();
    });
    view.update(win, |_, cx| cx.notify());
    win.run_until_parked();
    win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
    let label = "Inspect in Viewer, Window 0x2 · Page 4";
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    assert_eq!(
        tree.nodes
            .iter()
            .filter(|(_, node)| node.role() == Role::Button && node.label() == Some(label))
            .count(),
        1
    );
    focus_button(win, label);
    let launch = launch.get().unwrap();
    launch.update(win, |state, cx| {
        *state = Launch::Opening;
        cx.notify();
    });
    win.run_until_parked();
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    assert!(
        tree.nodes
            .iter()
            .any(|(id, node)| *id == tree.focus && node.label() == Some(label) && node.is_disabled())
    );
    win.update(|_, cx| {
        cx.on_action(|_: &crate::ui::SendMessage, _| panic!("Enter escaped the opening Viewer card"));
    });
    let _keys = win.update(|_, cx| {
        cx.observe_keystrokes(|event, _, _| {
            assert_ne!(event.keystroke.key, "space", "Space escaped the opening Viewer card");
        })
    });
    win.simulate_keystrokes("enter space");
    win.update(|_, cx| assert!(matches!(launch.read(cx), Launch::Opening)));
}
