// SPDX-License-Identifier: MIT

use crate::{ThemeColors, color::Rgb};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub enum Group {
    Surfaces,
    Text,
    Interaction,
    Structure,
    Status,
    Syntax,
    Terminal,
}

impl Group {
    pub const ALL: [Self; 7] = [
        Self::Surfaces,
        Self::Text,
        Self::Interaction,
        Self::Structure,
        Self::Status,
        Self::Syntax,
        Self::Terminal,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Surfaces => "Surfaces",
            Self::Text => "Text",
            Self::Interaction => "Interaction",
            Self::Structure => "Structure",
            Self::Status => "Status",
            Self::Syntax => "Syntax",
            Self::Terminal => "Terminal",
        }
    }

    pub fn roles(self) -> impl Iterator<Item = Role> {
        Role::ALL.iter().copied().filter(move |role| role.group() == self)
    }
}

/// The name the role has in an action's arguments, such as `on-accent`.
impl std::fmt::Display for Role {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.serialize(f)
    }
}

macro_rules! roles {
    (
        base { $( $base:ident $field:ident $group:ident $name:literal $usage:literal; )+ }
        details { $( $detail:ident $slot:ident $section:ident $title:literal $place:literal; )+ }
        terminal { $( $ansi:ident $index:literal $color:literal; )+ }
    ) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(rename_all = "kebab-case")]
        pub enum Role {
            $($base,)+
            $($detail,)+
            $($ansi,)+
        }

        impl Role {
            pub const ALL: &'static [Self] = &[
                $(Self::$base,)+
                $(Self::$detail,)+
                $(Self::$ansi,)+
            ];

            pub fn group(self) -> Group {
                match self {
                    $(Self::$base => Group::$group,)+
                    $(Self::$detail => Group::$section,)+
                    $(Self::$ansi => Group::Terminal,)+
                }
            }

            pub fn label(self) -> &'static str {
                match self {
                    $(Self::$base => $name,)+
                    $(Self::$detail => $title,)+
                    $(Self::$ansi => concat!($index, " · ", $color),)+
                }
            }

            pub fn usage(self) -> &'static str {
                match self {
                    $(Self::$base => $usage,)+
                    $(Self::$detail => $place,)+
                    $(Self::$ansi => concat!("Terminal text · ANSI ", $index),)+
                }
            }

            pub fn rgb(self, colors: &ThemeColors) -> u32 {
                match self {
                    $(Self::$base => colors.$field,)+
                    $(Self::$detail => colors.inks().$slot,)+
                    $(Self::$ansi => colors.ansi[$index],)+
                }
            }

            pub(super) fn write(self, colors: &mut ThemeColors, color: Rgb) {
                match self {
                    $(Self::$base => colors.$field = color.rgb(),)+
                    $(Self::$detail => colors.details.$slot = Some(color),)+
                    $(Self::$ansi => colors.ansi[$index] = color.rgb(),)+
                }
            }

            /// The explicit choice for a role that may be left to follow another, or `None` for
            /// a role every palette names.
            pub(super) fn detail(self, colors: &ThemeColors) -> Option<Option<Rgb>> {
                match self {
                    $(Self::$detail => Some(colors.details.$slot),)+
                    _ => None,
                }
            }

            pub(super) fn take_detail(self, colors: &mut ThemeColors) -> Option<Rgb> {
                match self {
                    $(Self::$detail => colors.details.$slot.take(),)+
                    _ => None,
                }
            }

            pub fn ansi_index(self) -> Option<usize> {
                match self {
                    $(Self::$ansi => Some($index),)+
                    _ => None,
                }
            }
        }
    };
}

roles! {
    base {
        Canvas canvas Surfaces "Canvas" "Window and terminal backgrounds";
        Surface surface Surfaces "Surface" "Panels and the active line of code";
        Elevated surface_elevated Surfaces "Elevated" "Menus, dialogs and notifications";
        Text text Text "Text" "Labels, documents and plain code";
        Muted muted Text "Muted" "Hints, line numbers and comments";
        Accent accent Interaction "Accent" "Primary buttons, switches and progress";
        OnAccent on_accent Interaction "On accent" "Labels and icons on filled controls";
        Focus focus Interaction "Focus" "Keyboard outlines, caret and active line number";
        Line line Structure "Line" "Control edges, tracks and terminal selection";
        Danger danger Status "Danger" "Errors and destructive actions";
        Warning warning Status "Warning" "Warnings and caution messages";
        Success success Status "Success" "Completions and positive status";
    }
    details {
        Hover hover Interaction "Hover" "Primary button under the pointer";
        Pressed pressed Interaction "Pressed" "Primary button held down";
        Selection selection Interaction "Selection" "Selected rows and the edge under selected text";
        Keyword keyword Syntax "Keyword" "Keywords, functions, titles and types";
        Comment comment Syntax "Comment" "Comments and documentation";
        String string Syntax "String" "String literals in code";
        Number number Syntax "Number" "Numbers, booleans and constants";
        Punctuation punctuation Syntax "Punctuation" "Separators, brackets and operators";
    }
    terminal {
        Ansi0 0 "Black";
        Ansi1 1 "Red";
        Ansi2 2 "Green";
        Ansi3 3 "Yellow";
        Ansi4 4 "Blue";
        Ansi5 5 "Magenta";
        Ansi6 6 "Cyan";
        Ansi7 7 "White";
        Ansi8 8 "Bright black";
        Ansi9 9 "Bright red";
        Ansi10 10 "Bright green";
        Ansi11 11 "Bright yellow";
        Ansi12 12 "Bright blue";
        Ansi13 13 "Bright magenta";
        Ansi14 14 "Bright cyan";
        Ansi15 15 "Bright white";
    }
}
