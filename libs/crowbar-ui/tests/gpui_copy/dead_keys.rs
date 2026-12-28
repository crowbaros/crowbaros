use xkbcommon::xkb::{self, Keysym, compose, keysyms};

#[path = "../../../../third_party/gpui/gpui-source/gpui_linux/src/linux/wayland/composition.rs"]
#[rustfmt::skip]
mod composition;

#[test]
fn discarding_a_dead_key_leaves_the_next_character_alone_and_later_keys_still_compose() {
    let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
    let table = compose::Table::new_from_buffer(
        &context,
        "<dead_acute> <e> : \"é\" eacute\n",
        "C",
        compose::FORMAT_TEXT_V1,
        compose::COMPILE_NO_FLAGS,
    )
    .unwrap();
    let mut state = compose::State::new(&table, compose::STATE_NO_FLAGS);
    let accent = Keysym::new(keysyms::KEY_dead_acute);
    let letter = Keysym::new(keysyms::KEY_e);
    state.feed(accent);
    assert_eq!(state.status(), compose::Status::Composing);
    let mut pre_edit = Some("´".to_owned());
    composition::reset(Some(&mut state), &mut pre_edit);
    assert_eq!(pre_edit, None);
    state.feed(letter);
    assert_eq!(state.status(), compose::Status::Nothing);
    state.feed(accent);
    state.feed(letter);
    assert_eq!(state.status(), compose::Status::Composed);
    assert_eq!(state.utf8().as_deref(), Some("é"));
}
