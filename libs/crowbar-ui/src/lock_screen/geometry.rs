// SPDX-License-Identifier: MIT

use crowbar_protocol::launcher::TimeFormat;
use crowbar_theme::lock_screen::LockScreenLayout;

const TIME_12_HOUR: f32 = 4.4;
const TIME_ONE_DIGIT: f32 = 3.96;
const TIME_24_HOUR: f32 = 2.92;
const DATE: f32 = 12.95;
const DATE_LINE: f32 = 1.35;
const ASCENT: f32 = 1.066;
const DESCENT: f32 = 0.3;
const TALLEST: f32 = 0.76;
const LOWEST: f32 = 0.27;
const BEARING: f32 = 0.05;
const FIELD_NARROW: f32 = 200.;

/// Part of a display, in logical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Area {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Area {
    pub fn right(self) -> f32 {
        self.x + self.width
    }

    pub fn bottom(self) -> f32 {
        self.y + self.height
    }

    pub(super) fn scaled(self, by: f32) -> Self {
        Self {
            x: self.x * by,
            y: self.y * by,
            width: self.width * by,
            height: self.height * by,
        }
    }
}

/// Where a line of text or a card stands across its area.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Along {
    Start,
    Middle,
    End,
}

/// One line of text, in an area that holds the widest it can say.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Line {
    pub area: Area,
    pub size: f32,
}

impl Line {
    /// The part of the area that letters and digits reach, from the tallest to a descender.
    pub fn ink(self) -> Area {
        let baseline = (self.area.height - (ASCENT + DESCENT) * self.size) / 2. + ASCENT * self.size;
        let top = baseline - TALLEST * self.size;
        Area {
            y: self.area.y + top,
            height: (TALLEST + LOWEST) * self.size,
            ..self.area
        }
    }
}

/// The measures inside the sign-in card, from its top to its foot.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Card {
    pub area: Area,
    pub padding: f32,
    /// The avatar's diameter, or 0 where it is left out.
    pub avatar: f32,
    /// Whether the avatar stands above the name and everything is centered.
    pub stacked: bool,
    pub centered: bool,
    pub name_size: f32,
    pub name_line: f32,
    pub name_gap: f32,
    pub field: f32,
    pub status_gap: f32,
    pub status_size: f32,
    /// The height of one of the two lines kept free for a message.
    pub status_line: f32,
}

/// Where everything on the lock screen of one display is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Geometry {
    pub display: (f32, f32),
    /// Where the clock and the date stand in their areas.
    pub along: Along,
    pub time: Line,
    pub date: Option<Line>,
    pub card: Card,
}

#[derive(Clone, Copy, PartialEq, PartialOrd)]
enum Room {
    Tight,
    Short,
    Compact,
    Full,
}

impl Room {
    fn of((width, height): (f32, f32)) -> Self {
        if height < 180. {
            Self::Tight
        } else if height < 256. {
            Self::Short
        } else if width < 640. || height < 500. {
            Self::Compact
        } else {
            Self::Full
        }
    }
}

fn clock_size(layout: LockScreenLayout, room: Room, (width, height): (f32, f32)) -> f32 {
    let small = layout == LockScreenLayout::Minimal;
    if room == Room::Full {
        let reach = height.min(width * 0.75);
        return if small {
            (reach * 0.075).clamp(44., 88.)
        } else {
            (reach * 0.13).clamp(64., 152.)
        };
    }
    if small {
        (height * 0.12).clamp(22., 44.).min(width * 0.12)
    } else {
        (height * 0.16).clamp(24., 64.).min(width * 0.14)
    }
}

fn date_size(layout: LockScreenLayout, room: Room, clock: f32, height: f32) -> Option<f32> {
    match room {
        Room::Tight => None,
        Room::Short | Room::Compact => Some((height * 0.04).clamp(12., 16.)),
        Room::Full if layout == LockScreenLayout::Minimal => Some((clock * 0.24).clamp(15., 20.)),
        Room::Full => Some((clock * 0.19).clamp(17., 28.)),
    }
}

impl Card {
    fn new(layout: LockScreenLayout, room: Room) -> Self {
        let minimal = layout == LockScreenLayout::Minimal;
        let stacked = layout == LockScreenLayout::Centered && room == Room::Full;
        let avatar = |size: f32| if minimal { 0. } else { size };
        let mut card = Self {
            area: Area {
                x: 0.,
                y: 0.,
                width: 0.,
                height: 0.,
            },
            padding: 24.,
            avatar: avatar(if stacked { 64. } else { 44. }),
            stacked,
            centered: matches!(layout, LockScreenLayout::Centered | LockScreenLayout::Minimal),
            name_size: 18.,
            name_line: 26.,
            name_gap: 16.,
            field: 48.,
            status_gap: 10.,
            status_size: 13.,
            status_line: 18.,
        };
        match room {
            Room::Full if minimal => {
                card.padding = 16.;
                card.name_size = 15.;
                card.name_line = 20.;
                card.name_gap = 10.;
                card.field = 44.;
                card.status_gap = 8.;
                card.status_size = 12.;
                card.status_line = 16.;
            }
            Room::Full => {}
            Room::Compact => {
                card.padding = 12.;
                card.avatar = avatar(32.);
                card.name_size = 15.;
                card.name_line = 20.;
                card.name_gap = 10.;
                card.field = 40.;
                card.status_gap = 6.;
                card.status_size = 12.;
                card.status_line = 15.;
            }
            Room::Short | Room::Tight => {
                let tight = room == Room::Tight;
                card.padding = if tight { 5. } else { 8. };
                card.avatar = if tight { 0. } else { avatar(24.) };
                card.name_size = 13.;
                card.name_line = 18.;
                card.name_gap = if tight { 3. } else { 6. };
                card.field = 32.;
                card.status_gap = if tight { 3. } else { 4. };
                card.status_size = 11.;
                card.status_line = 14.;
            }
        }
        card.area.height = card.height();
        card
    }

    fn person(self) -> f32 {
        if self.stacked {
            self.avatar + self.name_gap * 0.75 + self.name_line
        } else {
            self.avatar.max(self.name_line)
        }
    }

    fn height(self) -> f32 {
        self.padding * 1.5 + self.person() + self.name_gap + self.field + self.status_gap + 2. * self.status_line
    }

    /// The width of the password field.
    pub fn inside(self) -> f32 {
        self.area.width - 2. * self.padding
    }

    /// Whether the field is too narrow for a whole sentence below it.
    pub fn narrow(self) -> bool {
        self.inside() < FIELD_NARROW
    }

    fn scaled(self, by: f32) -> Self {
        Self {
            area: self.area.scaled(by),
            padding: self.padding * by,
            avatar: self.avatar * by,
            stacked: self.stacked,
            centered: self.centered,
            name_size: self.name_size * by,
            name_line: self.name_line * by,
            name_gap: self.name_gap * by,
            field: self.field * by,
            status_gap: self.status_gap * by,
            status_size: self.status_size * by,
            status_line: self.status_line * by,
        }
    }
}

impl Geometry {
    /// Lay the lock screen out on a display of this many logical pixels. The clock keeps room for
    /// the widest time and date, so nothing moves as they change.
    pub fn new(layout: LockScreenLayout, display: (f32, f32), format: TimeFormat) -> Self {
        let (width, height) = (display.0.max(1.), display.1.max(1.));
        let room = Room::of((width, height));
        let full = room == Room::Full;
        let edge = match room {
            Room::Full => ((width * 0.075).clamp(40., 144.), (height * 0.08).clamp(32., 112.)),
            Room::Compact => ((width * 0.055).clamp(8., 28.), (height * 0.06).clamp(12., 32.)),
            Room::Short | Room::Tight => ((width * 0.055).clamp(8., 28.), (height * 0.04).clamp(4., 10.)),
        };
        let mut card = Card::new(layout, room);
        let widest = match (full, layout) {
            (true, LockScreenLayout::Minimal) => 320.,
            (true, _) => 372.,
            (false, _) => 300.,
        };
        card.area.width = f32::min(widest, width - 2. * edge.0).max(1.);

        let along = match layout {
            LockScreenLayout::Centered | LockScreenLayout::Minimal => Along::Middle,
            LockScreenLayout::Left | LockScreenLayout::Split => Along::Start,
        };
        let place = |across: f32, along: Along| match along {
            Along::Start => edge.0,
            Along::Middle => (width - across) / 2.,
            Along::End => width - edge.0 - across,
        };
        let line = |size: f32, widest: f32, leading: f32| Line {
            area: Area {
                x: place(size * widest, along),
                y: 0.,
                width: size * widest,
                height: size * leading,
            },
            size,
        };
        let clock = clock_size(layout, room, (width, height));
        let widest_time = match format {
            TimeFormat::TwelveHour => TIME_12_HOUR,
            TimeFormat::TwentyFourHour => TIME_24_HOUR,
        };
        let mut time = line(clock, widest_time, 1.);
        if along == Along::Start {
            time.area.x -= clock * BEARING;
        }
        let most = (width - 2. * edge.0) / DATE;
        let mut date = date_size(layout, room, clock, height).map(|size| line(size.min(most), DATE, DATE_LINE));
        let date_gap = if full { clock * 0.05 } else { 2. };
        let words = clock + date.map_or(0., |date| date_gap + date.area.height);

        let free = height - words - card.area.height;
        let wanted = match layout {
            LockScreenLayout::Left => height * 0.075,
            _ => height * 0.055,
        };
        let gap = wanted.min(free / 3.).max(4.);
        let spare = (free - gap).max(0.);
        let (top, foot) = match layout {
            LockScreenLayout::Centered => (spare * 0.44, None),
            LockScreenLayout::Left => (spare * 0.4, None),
            LockScreenLayout::Split | LockScreenLayout::Minimal => {
                let top = edge.1.min(spare / 2.);
                (top, Some(height - top - card.area.height))
            }
        };
        time.area.y = top;
        if let Some(date) = &mut date {
            date.area.y = top + clock + date_gap;
        }
        card.area.x = place(
            card.area.width,
            if layout == LockScreenLayout::Split {
                Along::End
            } else {
                along
            },
        );
        card.area.y = foot.unwrap_or(top + words + gap);
        Self {
            display: (width, height),
            along,
            time,
            date,
            card,
        }
    }

    /// Keep only the room that a time with as many digits in its hour as `time` can need, where the
    /// clock starts at an edge. Nothing moves, and a shade stays off the picture beside the clock.
    pub fn saying(mut self, time: &str) -> Self {
        if self.along == Along::Start && time.find(':') == Some(1) {
            let widest = self.time.size * TIME_ONE_DIGIT;
            self.time.area.width = self.time.area.width.min(widest);
        }
        self
    }

    /// The same lock screen drawn at another size, for a preview of it.
    pub fn scaled(self, by: f32) -> Self {
        let line = |line: Line| Line {
            area: line.area.scaled(by),
            size: line.size * by,
        };
        Self {
            display: (self.display.0 * by, self.display.1 * by),
            along: self.along,
            time: line(self.time),
            date: self.date.map(line),
            card: self.card.scaled(by),
        }
    }
}

#[cfg(test)]
mod tests;
