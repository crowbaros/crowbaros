// SPDX-License-Identifier: MIT
use super::{
    new_thread_before_inventory,
    projects::{control_bounds, deliver},
    text_size,
};
use crate::drawer::{AgentSurface, style};
use gpui::{Bounds, Focusable, Pixels, Role, TestAppContext, px, size};
use serde_json::json;

const WIDTH: f32 = 428.;
const HEIGHT: f32 = 900.;

fn overlap(a: Bounds<Pixels>, b: Bounds<Pixels>) -> bool {
    let shared = a.intersect(&b);
    shared.size.width > px(0.5) && shared.size.height > px(0.5)
}

fn assert_apart(what: &str, boxes: &[(String, Bounds<Pixels>)]) {
    for (index, (name, bounds)) in boxes.iter().enumerate() {
        assert!(
            bounds.size.width > px(0.) && bounds.size.height > px(0.),
            "{what}: {name} is empty"
        );
        for (other, beside) in &boxes[index + 1..] {
            assert!(
                !overlap(*bounds, *beside),
                "{what}: {name} {bounds:?} overlaps {other} {beside:?}"
            );
        }
    }
}

fn inside(inner: Bounds<Pixels>, outer: Bounds<Pixels>) -> bool {
    inner.left() + px(0.5) >= outer.left()
        && inner.right() <= outer.right() + px(0.5)
        && inner.top() + px(0.5) >= outer.top()
        && inner.bottom() <= outer.bottom() + px(0.5)
}

#[gpui::test]
fn the_turns_the_composer_and_the_thread_list_follow_the_text_size_without_overlap_or_clipping(
    cx: &mut TestAppContext,
) {
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    cx.update(crowbar_ui::bind_text_input_keys);
    let words = "Check `--version` before the next step and keep every note about the harbor in one place.\n\n```sh\nprintf HARBOR\n```";
    let threads = [
        ("first", "thread-title-first"),
        ("second", "thread-title-second"),
        ("third", "thread-title-third"),
    ];
    let mut smaller: Option<(Pixels, Pixels, Pixels)> = None;
    for stop in [11, 13, 20] {
        let text = text_size(stop);
        let model = new_thread_before_inventory(cx);
        model.update(cx, |m, _| {
            let mut catalog = crate::theme_catalog::fallback(false, None).saved.catalog;
            catalog.active = crate::theme::embedded(&m.preferences);
            catalog.active.text_size = text;
            m.themes = Some(catalog);
        });
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., WIDTH, false, cx));
        win.simulate_resize(size(px(WIDTH), px(HEIGHT)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        deliver(&view, win, json!({"reply":"sent","thread":"first","turn":1}));
        deliver(
            &view,
            win,
            json!({"event":"threads","threads":[
                {"thread":"first","title":"Plan the harbor crossing with the whole crew","cwd":"/work/Books","turns":2,"state":"done"},
                {"thread":"second","title":"Check the footnotes","cwd":"/work/Books","turns":1,"state":"done"},
                {"thread":"third","title":"Compare the two drafts of the last chapter","cwd":"/work/Books","turns":1,"state":"done"}
            ]}),
        );
        deliver(
            &view,
            win,
            json!({"reply":"resumed","thread":"first","title":"Plan the harbor crossing with the whole crew","turns":[
                {"turn":1,"state":"done","message":words,"answer":words},
                {"turn":2,"state":"done","message":words,"answer":words}
            ]}),
        );
        win.update(|_, cx| {
            view.read(cx).input.clone().update(cx, |input, cx| {
                input.set_text("The first line of a draft.\nAnd its second line.", cx);
            });
        });
        win.run_until_parked();
        let p = model.read_with(win, |m, _| m.palette());
        assert_eq!(p.text_size(), text);
        let window = Bounds::new(gpui::point(px(0.), px(0.)), size(px(WIDTH), px(HEIGHT)));

        let body = view.read_with(win, |v, _| {
            let area = v.frame.borrow().thread_area.unwrap();
            let frame = v.quotes.last_frame.borrow();
            let mut blocks = Vec::new();
            let mut body = None;
            for scope in ["turn-user-1", "md-1", "turn-user-2", "md-2"] {
                let pieces = frame.scope_segments(scope);
                assert_eq!(pieces.len(), 2, "{scope} at {stop}");
                let prose = &pieces[0].layout.line_layouts()[0].unwrapped_layout;
                let code = &pieces[1].layout.line_layouts()[0].unwrapped_layout;
                assert_eq!(prose.font_size, px(text.scale(style::BODY)), "{scope} at {stop}");
                assert_eq!(code.font_size, px(text.scale(style::SMALL)), "{scope} at {stop}");
                body = Some(prose.font_size);
                for piece in pieces {
                    let rows: usize = piece
                        .layout
                        .line_layouts()
                        .iter()
                        .map(|line| line.wrap_boundaries().len() + 1)
                        .sum();
                    let line = piece.layout.line_height();
                    assert!(
                        line >= prose.font_size.min(code.font_size),
                        "{scope} at {stop}: {line:?}"
                    );
                    assert!(
                        piece.bounds.size.height + px(0.5) >= line * rows as f32,
                        "{scope} at {stop}: {rows} lines of {line:?} in {:?}",
                        piece.bounds
                    );
                    assert!(
                        piece.bounds.left() + px(0.5) >= area.left() && piece.bounds.right() <= area.right() + px(0.5),
                        "{scope} at {stop}: {:?} outside {area:?}",
                        piece.bounds
                    );
                    blocks.push((format!("{scope}:{}", piece.segment_ix), piece.bounds));
                }
            }
            assert_apart(&format!("turns at {stop}"), &blocks);
            body.unwrap()
        });

        let surround = win.debug_bounds("composer-surround").unwrap();
        assert!(inside(surround, window), "{surround:?} at {stop}");
        let scale = win.update(|w, _| w.scale_factor());
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        let logical = |x0: f64, y0: f64, x1: f64, y1: f64| {
            Bounds::from_corners(
                gpui::point(px(x0 as f32 / scale), px(y0 as f32 / scale)),
                gpui::point(px(x1 as f32 / scale), px(y1 as f32 / scale)),
            )
        };
        let placed = tree.nodes.iter().filter_map(|(_, node)| {
            let rect = node.bounds()?;
            Some((node, logical(rect.x0, rect.y0, rect.x1, rect.y1)))
        });
        let field = placed
            .clone()
            .find(|(node, _)| node.role() == Role::MultilineTextInput)
            .unwrap()
            .1;
        assert!(inside(field, surround), "{field:?} outside {surround:?} at {stop}");
        assert!(
            field.size.height + px(0.5) >= crate::composer::box_height(2, p) - px(6.),
            "{field:?} at {stop}"
        );
        let mut parts = vec![("message".to_owned(), field)];
        parts.extend(
            placed
                .filter(|(node, bounds)| node.role() == Role::Button && inside(*bounds, surround))
                .map(|(node, bounds)| (node.label().unwrap_or_default().to_owned(), bounds)),
        );
        assert!(parts.len() > 3, "{parts:?}");
        assert_apart(&format!("composer at {stop}"), &parts);

        win.simulate_keystrokes("ctrl-l");
        win.run_until_parked();
        let list = view.read_with(win, |v, _| v.list_scroll().bounds());
        let mut rows = Vec::new();
        let mut row_height = px(0.);
        for (thread, title) in threads {
            let row = control_bounds(&view, win, &format!("thread:{thread}")).unwrap();
            let details = control_bounds(&view, win, &format!("thread-details:{thread}")).unwrap();
            let title = win.debug_bounds(title).unwrap();
            assert!(
                inside(row, list) && inside(details, list),
                "{thread} at {stop}: {row:?} {details:?}"
            );
            assert!(inside(title, row), "{thread} at {stop}: {title:?} outside {row:?}");
            assert!(
                title.size.height >= px(text.scale(style::UI)),
                "{thread} at {stop}: {title:?}"
            );
            row_height = row.size.height;
            rows.push((format!("thread:{thread}"), row));
            rows.push((format!("thread-details:{thread}"), details));
        }
        assert_apart(&format!("thread list at {stop}"), &rows);

        if let Some((font, row, composer)) = smaller.replace((body, row_height, field.size.height)) {
            assert!(body > font, "{stop}: {body:?} after {font:?}");
            assert!(row_height >= row && field.size.height >= composer, "{stop}");
            if stop == 20 {
                assert!(row_height > row && field.size.height > composer, "{stop}");
            }
        }
    }
}
