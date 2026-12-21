// SPDX-License-Identifier: MIT
use crowbar_markup::{Arrow, Canvas, Font, Point, Redaction, Shape, Spotlight};
pub(super) use crowbar_markup::{COLORS, TOOLS, Tool, Viewport, color_for_key, times};
use crowbar_theme::typography::TextSize;
use crowbar_ui::TextInput;
use gpui::Entity;

pub(super) const FONT: Font = Font {
    family: crowbar_ui::FONT_UI,
    bytes: crowbar_ui::MANROPE_REGULAR_TTF,
};

pub(super) struct LabelInput {
    pub field: Entity<TextInput>,
    pub _changes: gpui::Subscription,
}

pub(super) type Editor = crowbar_markup::Editor<LabelInput>;

pub(super) fn canvas(window: Point, text: TextSize) -> Canvas {
    let layout = EditorLayout::new(window, text);
    Canvas {
        center: layout.center(window),
        area: layout.area(window),
    }
}

#[derive(Clone, Copy)]
pub(super) struct EditorLayout {
    pub single: bool,
    pub inline: bool,
    pub row: f32,
    pub icon: f32,
    pub inset: f32,
    pub padding: f32,
    pub gap: f32,
}

impl EditorLayout {
    pub(super) fn new(window: Point, text: TextSize) -> Self {
        let grow = |designed| text.grow(designed);
        let inline = window.x >= grow(640.) && window.y >= grow(192.);
        let single = !inline && (window.x < grow(360.) || window.y < grow(250.));
        let (row, inset, padding, gap) = if single {
            (24., 4., 3., 2.)
        } else if !inline {
            (28., 6., 4., 4.)
        } else if window.x < grow(760.) || window.y < grow(500.) {
            (24., 2., 2., 2.)
        } else if window.x < grow(900.) || window.y < grow(840.) {
            (28., 4., 3., 2.)
        } else {
            (32., 12., 5., 4.)
        };
        Self {
            single,
            inline,
            row: grow(row),
            icon: row,
            inset,
            padding,
            gap,
        }
    }

    pub(super) fn strip_height(self) -> f32 {
        self.inset + self.row + 2. * (self.padding + 1.)
    }

    fn center(self, window: Point) -> Point {
        let offset = if self.single { self.strip_height() } else { 0. };
        times(window - Point::from_xy(0., offset), 0.5)
    }

    fn area(self, window: Point) -> Point {
        let reserved = if self.inline {
            2. * (self.strip_height() + self.row + self.gap + 4.)
        } else {
            self.strip_height() * if self.single { 1. } else { 2. } + 28.
        };
        Point::from_xy((window.x - 32.).max(1.), (window.y - reserved).max(1.))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ToolStyle {
    Stroke,
    Arrow(Arrow),
    Filled(bool),
    Redact(Redaction),
    Pill(bool),
    Spotlight(Spotlight),
    Insert(bool),
}

impl ToolStyle {
    pub(super) fn current(editor: &Editor) -> Option<Self> {
        if let Some(label) = &editor.label {
            return Some(Self::Pill(label.pill));
        }
        if let Some(mark) = editor.selected.and_then(|i| editor.picture().layers.get(i)) {
            return Some(match mark.shape {
                Shape::Arrow(arrow) => Self::Arrow(arrow),
                Shape::Rectangle { filled } | Shape::Ellipse { filled } => Self::Filled(filled),
                Shape::Redact(style) => Self::Redact(style),
                Shape::Text { pill, .. } => Self::Pill(pill),
                Shape::Spotlight(spot) => Self::Spotlight(spot),
                Shape::Line | Shape::Pen(_) | Shape::Highlighter(_) | Shape::Number(_) => Self::Stroke,
            });
        }
        Some(match editor.tool {
            Tool::Select | Tool::Crop | Tool::Sample => return None,
            Tool::Arrow => Self::Arrow(editor.arrow),
            Tool::Rectangle | Tool::Ellipse => Self::Filled(editor.filled),
            Tool::Redact => Self::Redact(editor.redaction),
            Tool::Text => Self::Pill(editor.pill),
            Tool::Spotlight => Self::Spotlight(editor.spotlight),
            Tool::Cut => Self::Insert(editor.insert),
            Tool::Line | Tool::Pen | Tool::Highlighter | Tool::Number => Self::Stroke,
        })
    }

    pub(super) fn choices(self) -> &'static [(&'static str, Self)] {
        match self {
            Self::Stroke => &[],
            Self::Arrow(_) => &[
                ("Standard", Self::Arrow(Arrow::Standard)),
                ("Pointed", Self::Arrow(Arrow::Pointed)),
                ("Curved", Self::Arrow(Arrow::Curved)),
                ("Double", Self::Arrow(Arrow::Double)),
            ],
            Self::Filled(_) => &[("Outline", Self::Filled(false)), ("Filled", Self::Filled(true))],
            Self::Redact(_) => &[
                ("Solid", Self::Redact(Redaction::Solid)),
                ("Mosaic", Self::Redact(Redaction::Mosaic)),
                ("Blur", Self::Redact(Redaction::Blur)),
            ],
            Self::Pill(_) => &[("Pill", Self::Pill(true)), ("Plain", Self::Pill(false))],
            Self::Spotlight(_) => &[
                ("Oval", Self::Spotlight(Spotlight::Ellipse)),
                ("Box", Self::Spotlight(Spotlight::Rectangle)),
                ("Round", Self::Spotlight(Spotlight::Rounded)),
            ],
            Self::Insert(_) => &[("Cut", Self::Insert(false)), ("Insert", Self::Insert(true))],
        }
    }

    pub(super) fn step(self, reverse: bool) -> Option<Self> {
        let choices = self.choices();
        let index = choices.iter().position(|(_, option)| *option == self)?;
        let delta = if reverse { choices.len() - 1 } else { 1 };
        Some(choices[(index + delta) % choices.len()].1)
    }

    pub(super) fn has_ink(self) -> bool {
        !matches!(self, Self::Redact(_) | Self::Insert(_))
    }

    pub(super) fn has_width(self) -> bool {
        self.has_ink() && self != Self::Filled(true)
    }

    pub(super) fn apply(self, editor: &mut Editor) {
        let Some(current) = Self::current(editor) else { return };
        if current == self || !current.choices().iter().any(|(_, choice)| *choice == self) {
            return;
        }
        if let Some(label) = &mut editor.label {
            label.pill = self == Self::Pill(true);
        } else if let Some(i) = editor.selected {
            let mut picture = editor.document.picture.clone();
            let shape = &mut picture.layers[i].shape;
            match (shape, self) {
                (Shape::Arrow(style), Self::Arrow(next)) => *style = next,
                (Shape::Rectangle { filled } | Shape::Ellipse { filled }, Self::Filled(next)) => *filled = next,
                (Shape::Text { pill, .. }, Self::Pill(next)) => *pill = next,
                (Shape::Spotlight(style), Self::Spotlight(next)) => *style = next,
                (Shape::Redact(style), Self::Redact(next)) => *style = next,
                _ => return,
            }
            editor.document.commit(picture);
        } else {
            match self {
                Self::Stroke => {}
                Self::Arrow(arrow) => editor.arrow = arrow,
                Self::Filled(filled) => editor.filled = filled,
                Self::Redact(redaction) => editor.redaction = redaction,
                Self::Pill(pill) => editor.pill = pill,
                Self::Spotlight(spot) => editor.spotlight = spot,
                Self::Insert(insert) => editor.insert = insert,
            }
        }
    }
}

pub(super) fn stroke_width(editor: &Editor) -> f32 {
    if let Some(label) = &editor.label {
        label.width
    } else if let Some(i) = editor.selected {
        editor.picture().layers[i].width
    } else {
        editor.width
    }
}

pub(super) fn step_size(editor: &mut Editor, up: bool) -> Option<f32> {
    let Some(i) = editor
        .selected
        .filter(|_| ToolStyle::current(editor).is_some_and(ToolStyle::has_width))
    else {
        editor.change_size(up, None);
        return (editor.selected.is_none() && editor.label.is_none()).then_some(editor.width);
    };
    let original = &editor.document.picture.layers[i];
    if (up && original.width >= 48.) || (!up && original.width <= 1.) {
        return None;
    }
    let mut picture = editor.document.picture.clone();
    let mark = &mut picture.layers[i];
    let step = editor.document.scale;
    let width = (mark.width + if up { step } else { -step }).clamp(1., 48.);
    if matches!(mark.shape, Shape::Text { .. }) {
        let ratio = width / mark.width;
        mark.scale(mark.start, Point::from_xy(ratio, ratio), FONT);
        if mark == original {
            return None;
        }
    } else {
        mark.width = width;
    }
    editor.width = mark.width;
    editor.document.commit(picture);
    Some(editor.width)
}
