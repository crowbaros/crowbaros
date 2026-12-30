//! AT-SPI's roles, states, and acts, in AccessKit's vocabulary.
//!
//! The accessibility bus names a role by number and its states as bits of
//! two words, as `at-spi2-core` numbers them. A control's acts are names the
//! toolkit chose: GTK 4 says `click` and `activate`, Qt 6 `Press`, `Toggle`,
//! and `SetFocus`, and Chromium `press`, `click`, `open`, and `doDefault`.

use accesskit::{Action, Role};
use fulcrum_wire::protocol::crowbar_agent_v1::crowbar_agent_tree_v1::{action, state};

/// AT-SPI's state bits, by their place in the two words `GetState` gives.
pub mod atspi_state {
    pub const CHECKED: u32 = 4;
    pub const COLLAPSED: u32 = 5;
    pub const EDITABLE: u32 = 7;
    pub const ENABLED: u32 = 8;
    pub const EXPANDABLE: u32 = 9;
    pub const EXPANDED: u32 = 10;
    pub const FOCUSABLE: u32 = 11;
    pub const FOCUSED: u32 = 12;
    pub const MODAL: u32 = 16;
    pub const MULTI_LINE: u32 = 17;
    pub const PRESSED: u32 = 20;
    pub const SELECTED: u32 = 23;
    pub const SENSITIVE: u32 = 24;
    pub const SHOWING: u32 = 25;
    pub const VISIBLE: u32 = 30;
    pub const INDETERMINATE: u32 = 32;
    pub const REQUIRED: u32 = 33;
    pub const INVALID_ENTRY: u32 = 36;
    #[cfg(test)]
    pub(crate) const CHECKABLE: u32 = 41;
    pub const READ_ONLY: u32 = 43;
}

/// AT-SPI's states as one number: the two words of `GetState`, low first.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AtspiStates(pub u64);

impl AtspiStates {
    pub fn from_words(words: &[u32]) -> Self {
        let low = u64::from(words.first().copied().unwrap_or(0));
        let high = u64::from(words.get(1).copied().unwrap_or(0));
        Self(low | (high << 32))
    }

    fn has(self, bit: u32) -> bool {
        self.0 & (1u64 << bit) != 0
    }

    /// Whether the control is drawn: showing and visible.
    pub fn showing(self) -> bool {
        self.has(atspi_state::SHOWING) && self.has(atspi_state::VISIBLE)
    }

    pub fn editable(self) -> bool {
        self.has(atspi_state::EDITABLE)
    }

    pub fn focusable(self) -> bool {
        self.has(atspi_state::FOCUSABLE)
    }

    pub fn focused(self) -> bool {
        self.has(atspi_state::FOCUSED)
    }

    /// For tests: these AT-SPI states, by bit.
    #[cfg(any(test, feature = "test-support"))]
    pub fn of(bits: &[u32]) -> Self {
        Self(bits.iter().fold(0, |all, bit| all | (1u64 << bit)))
    }
}

/// The AccessKit role for an AT-SPI role number. A text role is a text
/// input when it takes typing, and a label when it does not.
pub fn role(atspi: u32, states: AtspiStates) -> Role {
    let text = || {
        if !states.editable() {
            Role::Label
        } else if states.has(atspi_state::MULTI_LINE) {
            Role::MultilineTextInput
        } else {
            Role::TextInput
        }
    };
    match atspi {
        1 | 29 | 116 => Role::Label,
        2 => Role::Alert,
        3 | 4 | 13 | 26 | 27 | 100 => Role::Image,
        5 => Role::Grid,
        6 | 18 => Role::Canvas,
        7 => Role::CheckBox,
        8 => Role::MenuItemCheckBox,
        9 => Role::ColorWell,
        10 | 57 => Role::ColumnHeader,
        11 | 76 => Role::ComboBox,
        12 => Role::DateInput,
        14 | 23 | 28 | 69 | 89 => Role::Window,
        15 | 51 | 114 => Role::Slider,
        16 | 19 | 22 => Role::Dialog,
        17 | 24 | 30 | 36 | 46 | 53 => Role::Pane,
        20 | 21 | 25 | 39 | 86 | 119 | 120 => Role::GenericContainer,
        31 => Role::List,
        32 => Role::ListItem,
        33 | 41 => Role::Menu,
        34 => Role::MenuBar,
        35 | 59 => Role::MenuItem,
        37 => Role::Tab,
        38 => Role::TabList,
        40 => Role::PasswordInput,
        42 => Role::ProgressIndicator,
        43 | 62 | 129 => Role::Button,
        44 => Role::RadioButton,
        45 => Role::MenuItemRadio,
        47 | 58 => Role::RowHeader,
        48 => Role::ScrollBar,
        49 | 68 => Role::ScrollView,
        50 => Role::Splitter,
        52 => Role::SpinButton,
        54 | 101 | 102 => Role::Status,
        55 => Role::Table,
        56 => Role::Cell,
        60 => Role::Terminal,
        61 | 77 | 79 => text(),
        63 => Role::Toolbar,
        64 => Role::Tooltip,
        65 => Role::Tree,
        66 => Role::TreeGrid,
        71 => Role::Header,
        72 => Role::Footer,
        73 => Role::Paragraph,
        75 => Role::Application,
        78 => Role::EmbeddedObject,
        80 => Role::Figure,
        81 => Role::Caption,
        82 | 84 | 92..=96 => Role::Document,
        83 => Role::Heading,
        85 => Role::Section,
        87 => Role::Form,
        88 => Role::Link,
        90 => Role::Row,
        91 => Role::TreeItem,
        97 => Role::Comment,
        98 => Role::ListBox,
        99 => Role::Group,
        103 => Role::Meter,
        104 => Role::TitleBar,
        105 => Role::Blockquote,
        106 => Role::Audio,
        107 => Role::Video,
        108 | 123 => Role::Definition,
        109 => Role::Article,
        110 => Role::Region,
        111 => Role::Log,
        112 => Role::Marquee,
        113 | 117 | 118 => Role::Math,
        115 => Role::Timer,
        121 => Role::DescriptionList,
        122 => Role::Term,
        124 => Role::DocFootnote,
        125 => Role::ContentDeletion,
        126 => Role::ContentInsertion,
        127 => Role::Mark,
        128 => Role::Suggestion,
        _ => Role::Unknown,
    }
}

/// AccessKit's name for a role, in snake case, as Fulcrum's tree carries it.
pub fn role_name(role: Role) -> String {
    snake(&format!("{role:?}"))
}

/// AccessKit's name for an act, in snake case.
pub fn action_name(act: Action) -> String {
    snake(&format!("{act:?}"))
}

fn snake(camel: &str) -> String {
    let mut out = String::with_capacity(camel.len() + 4);
    for (i, c) in camel.chars().enumerate() {
        if c.is_ascii_uppercase() {
            if i > 0 {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

/// The tree's state bits for these AT-SPI states.
pub fn states(atspi: AtspiStates) -> u32 {
    let mut out = 0;
    // GTK says sensitive and not enabled; Qt and Chromium say both.
    if !atspi.has(atspi_state::SENSITIVE) && !atspi.has(atspi_state::ENABLED) {
        out |= state::DISABLED;
    }
    let pairs = [
        (atspi_state::FOCUSED, state::FOCUSED),
        (atspi_state::FOCUSABLE, state::FOCUSABLE),
        (atspi_state::SELECTED, state::SELECTED),
        (atspi_state::EDITABLE, state::EDITABLE),
        (atspi_state::READ_ONLY, state::READ_ONLY),
        (atspi_state::PRESSED, state::PRESSED),
        (atspi_state::MULTI_LINE, state::MULTILINE),
        (atspi_state::MODAL, state::MODAL),
        (atspi_state::REQUIRED, state::REQUIRED),
        (atspi_state::INVALID_ENTRY, state::INVALID),
    ];
    for (from, to) in pairs {
        if atspi.has(from) {
            out |= to;
        }
    }
    if atspi.has(atspi_state::INDETERMINATE) {
        out |= state::MIXED;
    } else if atspi.has(atspi_state::CHECKED) {
        out |= state::CHECKED;
    }
    if atspi.has(atspi_state::EXPANDED) {
        out |= state::EXPANDED;
    } else if atspi.has(atspi_state::COLLAPSED) || atspi.has(atspi_state::EXPANDABLE) {
        out |= state::COLLAPSED;
    }
    out
}

/// The tree's act bits for the acts the bus names for a control, and what
/// its interfaces say: a control with an editable text or a value takes a
/// new value.
///
/// Chromium names `doDefault` for every node it has, a heading or a run of
/// text as well as a button, so it counts as a click only on a control that
/// takes the keyboard.
pub fn actions(names: &[String], current: AtspiStates, takes_value: bool) -> u32 {
    let mut out = 0;
    for name in names {
        let name = name.to_ascii_lowercase();
        out |= match name.as_str() {
            "click" | "press" | "activate" | "jump" | "open" | "toggle" | "default.activate" => action::CLICK,
            "dodefault" if current.focusable() => action::CLICK,
            "setfocus" | "focus" | "grab focus" => action::FOCUS,
            "showcontextmenu" | "showmenu" | "menu.popup" | "show menu" => action::SHOW_CONTEXT_MENU,
            "expand" => action::EXPAND,
            "collapse" => action::COLLAPSE,
            "expand or contract" | "expand or collapse" => {
                match (current.has(atspi_state::EXPANDED), current.has(atspi_state::COLLAPSED)) {
                    (true, false) => action::COLLAPSE,
                    (false, true) => action::EXPAND,
                    (false, false) if current.has(atspi_state::EXPANDABLE) => action::EXPAND,
                    _ => 0,
                }
            }
            "increase" | "increment" => action::INCREMENT,
            "decrease" | "decrement" => action::DECREMENT,
            "scrolltomakevisible" | "scroll into view" => action::SCROLL_INTO_VIEW,
            _ => 0,
        };
    }
    if takes_value {
        out |= action::SET_VALUE;
    }
    out
}

pub const INVOKABLE: u32 = action::CLICK
    | action::FOCUS
    | action::EXPAND
    | action::COLLAPSE
    | action::INCREMENT
    | action::DECREMENT
    | action::SHOW_CONTEXT_MENU
    | action::SCROLL_INTO_VIEW
    | action::BLUR
    | action::HIDE_TOOLTIP
    | action::SHOW_TOOLTIP
    | action::SCROLL_DOWN
    | action::SCROLL_LEFT
    | action::SCROLL_RIGHT
    | action::SCROLL_UP;

const ACTIONS: [(u32, Action); 22] = [
    (action::CLICK, Action::Click),
    (action::FOCUS, Action::Focus),
    (action::SET_VALUE, Action::SetValue),
    (action::EXPAND, Action::Expand),
    (action::COLLAPSE, Action::Collapse),
    (action::INCREMENT, Action::Increment),
    (action::DECREMENT, Action::Decrement),
    (action::SHOW_CONTEXT_MENU, Action::ShowContextMenu),
    (action::REPLACE_SELECTED_TEXT, Action::ReplaceSelectedText),
    (action::SCROLL_INTO_VIEW, Action::ScrollIntoView),
    (action::BLUR, Action::Blur),
    (action::CUSTOM_ACTION, Action::CustomAction),
    (action::HIDE_TOOLTIP, Action::HideTooltip),
    (action::SHOW_TOOLTIP, Action::ShowTooltip),
    (action::SCROLL_DOWN, Action::ScrollDown),
    (action::SCROLL_LEFT, Action::ScrollLeft),
    (action::SCROLL_RIGHT, Action::ScrollRight),
    (action::SCROLL_UP, Action::ScrollUp),
    (action::SCROLL_TO_POINT, Action::ScrollToPoint),
    (action::SET_SCROLL_OFFSET, Action::SetScrollOffset),
    (action::SET_TEXT_SELECTION, Action::SetTextSelection),
    (
        action::SET_SEQUENTIAL_FOCUS_NAVIGATION_STARTING_POINT,
        Action::SetSequentialFocusNavigationStartingPoint,
    ),
];

pub fn action_bit(name: &str) -> Option<u32> {
    ACTIONS
        .into_iter()
        .find_map(|(bit, action)| (bit & INVOKABLE != 0 && action_name(action) == name).then_some(bit))
}

/// AccessKit's names for the act bits, for the tree tool.
pub fn action_names(bits: u32) -> Vec<String> {
    ACTIONS
        .into_iter()
        .filter(|(bit, _)| bits & bit != 0)
        .map(|(_, act)| action_name(act))
        .collect()
}

/// Names for the state bits, for the tree tool.
pub fn state_names(bits: u32) -> Vec<&'static str> {
    [
        (state::DISABLED, "disabled"),
        (state::FOCUSED, "focused"),
        (state::FOCUSABLE, "focusable"),
        (state::CHECKED, "checked"),
        (state::MIXED, "mixed"),
        (state::SELECTED, "selected"),
        (state::EXPANDED, "expanded"),
        (state::COLLAPSED, "collapsed"),
        (state::EDITABLE, "editable"),
        (state::READ_ONLY, "read_only"),
        (state::PRESSED, "pressed"),
        (state::MULTILINE, "multiline"),
        (state::MODAL, "modal"),
        (state::REQUIRED, "required"),
        (state::INVALID, "invalid"),
    ]
    .into_iter()
    .filter(|(bit, _)| bits & bit != 0)
    .map(|(_, name)| name)
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roles_are_accesskits_by_name() {
        let none = AtspiStates::default();
        assert_eq!(role_name(role(43, none)), "button");
        assert_eq!(role_name(role(7, none)), "check_box");
        assert_eq!(role_name(role(23, none)), "window");
        assert_eq!(role_name(role(20, none)), "generic_container");
        assert_eq!(role_name(role(95, none)), "document");
        assert_eq!(role_name(role(116, none)), "label");
        assert_eq!(role_name(role(37, none)), "tab");
        assert_eq!(role_name(role(63, none)), "toolbar");
        assert_eq!(role_name(role(9999, none)), "unknown");
        let entry = AtspiStates::of(&[atspi_state::EDITABLE]);
        assert_eq!(role_name(role(61, entry)), "text_input");
        assert_eq!(role_name(role(79, entry)), "text_input");
        let area = AtspiStates::of(&[atspi_state::EDITABLE, atspi_state::MULTI_LINE]);
        assert_eq!(role_name(role(61, area)), "multiline_text_input");
        assert_eq!(role_name(role(61, none)), "label");
        assert_eq!(action_name(Action::ShowContextMenu), "show_context_menu");
    }

    #[test]
    fn states_map_to_the_trees_bits() {
        let gtk = AtspiStates::of(&[
            atspi_state::CHECKED,
            atspi_state::FOCUSABLE,
            atspi_state::SENSITIVE,
            atspi_state::SHOWING,
            atspi_state::VISIBLE,
            atspi_state::CHECKABLE,
        ]);
        assert!(gtk.showing());
        assert_eq!(states(gtk), state::CHECKED | state::FOCUSABLE);
        assert_eq!(states(AtspiStates::of(&[atspi_state::SHOWING])), state::DISABLED);
        let mixed = AtspiStates::of(&[atspi_state::ENABLED, atspi_state::CHECKED, atspi_state::INDETERMINATE]);
        assert_eq!(states(mixed), state::MIXED);
        let menu = AtspiStates::of(&[atspi_state::ENABLED, atspi_state::EXPANDABLE]);
        assert_eq!(states(menu), state::COLLAPSED);
        let words = AtspiStates::from_words(&[1 << atspi_state::ENABLED, 1 << (atspi_state::READ_ONLY - 32)]);
        assert_eq!(states(words), state::READ_ONLY);
        assert!(!AtspiStates::of(&[atspi_state::SHOWING]).showing());
    }

    #[test]
    fn a_toolkit_toggle_can_only_move_in_the_direction_the_live_state_allows() {
        use atspi_state::{COLLAPSED, EXPANDABLE, EXPANDED};

        for name in ["expand or contract", "Expand or Collapse"] {
            for (bits, expected) in [
                (&[][..], 0),
                (&[EXPANDABLE], action::EXPAND),
                (&[COLLAPSED], action::EXPAND),
                (&[EXPANDABLE, COLLAPSED], action::EXPAND),
                (&[EXPANDED], action::COLLAPSE),
                (&[EXPANDABLE, EXPANDED], action::COLLAPSE),
                (&[EXPANDED, COLLAPSED], 0),
                (&[EXPANDABLE, EXPANDED, COLLAPSED], 0),
            ] {
                assert_eq!(actions(&[name.to_owned()], AtspiStates::of(bits), false), expected);
            }
        }
    }

    #[test]
    fn acts_are_what_the_bus_names_for_each_toolkit() {
        let focusable = AtspiStates::of(&[atspi_state::FOCUSABLE]);
        let other = AtspiStates::default();
        let names = |n: &[&str]| n.iter().map(ToString::to_string).collect::<Vec<_>>();
        assert_eq!(actions(&names(&["click"]), focusable, false), action::CLICK);
        assert_eq!(
            actions(&names(&["activate"]), focusable, true),
            action::CLICK | action::SET_VALUE
        );
        assert_eq!(actions(&[], focusable, false), 0);
        assert_eq!(
            actions(&names(&["Toggle", "Press", "SetFocus"]), focusable, false),
            action::CLICK | action::FOCUS
        );
        assert_eq!(
            actions(&names(&["doDefault", "showContextMenu"]), focusable, false),
            action::CLICK | action::SHOW_CONTEXT_MENU
        );
        assert_eq!(
            actions(&names(&["doDefault", "showContextMenu"]), other, false),
            action::SHOW_CONTEXT_MENU
        );
        assert_eq!(actions(&names(&["clipboard.copy", "link.open"]), other, false), 0);
        assert_eq!(
            action_names(action::CLICK | action::SET_VALUE),
            vec!["click".to_string(), "set_value".to_string()]
        );
        assert_eq!(
            state_names(state::CHECKED | state::FOCUSABLE),
            vec!["focusable", "checked"]
        );
    }
}
