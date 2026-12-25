// SPDX-License-Identifier: MIT

use super::{
    ColorPlan, Group, Link, Role, Vision,
    formats::{Hue, MAX_CHROMA, srgb},
    measurements,
    plan::{LinkedFocus, on_accent, terminal_ink},
};
use crate::{
    ThemeColors,
    color::{Rgb, luminance_ratio, selection_background},
    relative_luminance, rgb_components,
};
use std::{collections::HashMap, sync::Arc};

#[derive(Default)]
struct Links {
    button_text: Option<(u32, u32)>,
    focus: Option<FocusSample>,
    terminal: [Option<TerminalSample>; 16],
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct TerminalSample {
    ink: u32,
    unchanged: Option<(u32, u32)>,
}

impl TerminalSample {
    fn color(self, canvas: u32) -> u32 {
        match self.unchanged {
            Some((original, color)) if original == canvas => color,
            _ => terminal_ink(self.ink, canvas),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct FocusSample {
    palette: Arc<ThemeColors>,
    base: Arc<ThemeColors>,
    input: Role,
}

impl FocusSample {
    fn color(&self, candidate: u32, tints: &mut HashMap<u32, u32>) -> u32 {
        let mut colors = (*self.palette).clone();
        self.input.write(&mut colors, Rgb::from_color(candidate));
        let focus = LinkedFocus::of(&colors);
        if focus == LinkedFocus::of(&self.base) {
            return self.base.focus;
        }
        let tint = focus.tint(&self.base);
        let key = if self.input == Role::Text { tint } else { candidate };
        *tints.entry(key).or_insert_with(|| focus.resolve(tint, self.base.focus))
    }

    fn affects(&self, ink: Role) -> bool {
        match ink {
            Role::Focus => true,
            Role::Keyword => self.palette.details.keyword.is_none(),
            Role::Selection => self.palette.details.selection.is_none(),
            _ => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Sample {
    Fixed(f64),
    Candidate,
    TintOver(u32),
    Focus(FocusSample),
    FocusOver {
        ground: Option<u32>,
        focus: FocusSample,
    },
    Terminal(TerminalSample),
    GroundUnder(u32),
    LinkedInk {
        original: u32,
        ink: u32,
    },
    LinkedFill {
        palette: Box<ThemeColors>,
        input: Role,
        fill: Role,
    },
}

impl Sample {
    fn partner(colors: &ThemeColors, input: Role, partner: Role, rgb: u32, vision: Vision) -> Self {
        let automatic = match partner {
            Role::Hover => colors.details.hover.is_none(),
            Role::Pressed => colors.details.pressed.is_none(),
            _ => false,
        };
        if automatic {
            let mut palette = Box::new(colors.clone());
            input.write(&mut palette, Rgb::from_color(0));
            Self::LinkedFill {
                palette,
                input,
                fill: partner,
            }
        } else {
            Self::Fixed(relative_luminance(vision.show(rgb)))
        }
    }

    fn luminance(&self, candidate: u32, luminance: f64, vision: Vision, tints: &mut HashMap<u32, u32>) -> f64 {
        let color = match *self {
            Self::Fixed(value) => return value,
            Self::Candidate => return luminance,
            Self::TintOver(ground) => selection_background(ground, candidate),
            Self::Focus(ref focus) => focus.color(candidate, tints),
            Self::FocusOver { ground, ref focus } => {
                selection_background(ground.unwrap_or(candidate), focus.color(candidate, tints))
            }
            Self::Terminal(ink) => ink.color(candidate),
            Self::GroundUnder(tint) => selection_background(candidate, tint),
            Self::LinkedFill {
                ref palette,
                input,
                fill,
            } => {
                let mut colors = (**palette).clone();
                input.write(&mut colors, Rgb::from_color(candidate));
                fill.rgb(&colors)
            }
            Self::LinkedInk { original, ink } => {
                if candidate == original {
                    ink
                } else {
                    on_accent(candidate)
                }
            }
        };
        relative_luminance(vision.show(color))
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Target {
    ground: Sample,
    inks: Vec<(Sample, f64)>,
}

/// The WCAG pairs affected by a pick. An empty set accepts every color.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ContrastTargets {
    vision: Vision,
    targets: Vec<Target>,
}

impl ContrastTargets {
    /// Compare a starting accent with the same surfaces as the display repair.
    pub fn accent(colors: &ThemeColors) -> Self {
        let surfaces = [colors.canvas, colors.surface, colors.surface_elevated];
        Self::against(surfaces.map(|ground| (ground, 4.5)), Vision::Standard)
    }

    /// Compare a candidate with each sRGB background and its minimum ratio.
    pub fn against(backgrounds: impl IntoIterator<Item = (u32, f64)>, vision: Vision) -> Self {
        let targets = backgrounds
            .into_iter()
            .map(|(bg, minimum)| Target {
                ground: Sample::Fixed(relative_luminance(vision.show(bg))),
                inks: vec![(Sample::Candidate, minimum)],
            })
            .collect();
        Self { vision, targets }
    }

    /// Use the selected role's measured pairs, including the tint composited over selected rows.
    pub fn role(colors: &ThemeColors, role: Role, vision: Vision) -> Self {
        Self::role_pairs(colors, role, vision, Links::default())
    }

    fn role_pairs(colors: &ThemeColors, role: Role, vision: Vision, links: Links) -> Self {
        let partner = |other, rgb| Sample::partner(colors, role, other, rgb, vision);
        let tint = role == Role::Selection || (role == Role::Focus && colors.details.selection.is_none());
        let mut targets: Vec<Target> = Vec::new();
        for pair in measurements(colors).into_iter().filter(|pair| pair.uses(role)) {
            let ink = if pair.ink == role {
                Sample::Candidate
            } else if let Some((original, ink)) = links.button_text
                && pair.ink == Role::OnAccent
            {
                Sample::LinkedInk { original, ink }
            } else if let Some(focus) = &links.focus
                && focus.affects(pair.ink)
            {
                Sample::Focus(focus.clone())
            } else if let Some(ink) = pair.ink.ansi_index().and_then(|slot| links.terminal[slot]) {
                Sample::Terminal(ink)
            } else {
                partner(pair.ink, pair.contrast.foreground)
            };
            let ground = if let Some(focus) = &links.focus
                && pair.selected
                && colors.details.selection.is_none()
            {
                Sample::FocusOver {
                    ground: (pair.ground != role).then(|| pair.ground.rgb(colors)),
                    focus: focus.clone(),
                }
            } else if pair.selected && tint {
                Sample::TintOver(pair.ground.rgb(colors))
            } else if pair.ground != role {
                partner(pair.ground, pair.contrast.background)
            } else if pair.selected {
                Sample::GroundUnder(colors.selection_tint())
            } else {
                Sample::Candidate
            };
            let requirement = (ink, pair.contrast.minimum);
            if let Some(target) = targets.iter_mut().find(|target| target.ground == ground) {
                target.inks.push(requirement);
            } else {
                targets.push(Target {
                    ground,
                    inks: vec![requirement],
                });
            }
        }
        Self { vision, targets }
    }

    pub fn passes(&self, candidate: u32) -> bool {
        self.check(candidate, &mut HashMap::new())
    }

    fn check(&self, candidate: u32, tints: &mut HashMap<u32, u32>) -> bool {
        let value = relative_luminance(self.vision.show(candidate));
        let mut luma = |sample: &Sample| sample.luminance(candidate, value, self.vision, tints);
        self.targets.iter().all(|target| {
            let ground = luma(&target.ground);
            target
                .inks
                .iter()
                .all(|(ink, minimum)| luminance_ratio(luma(ink), ground) >= *minimum)
        })
    }
}

impl ColorPlan {
    /// Measure an edit of one role together with every color that follows it.
    pub fn contrast_targets(&self, base: &ThemeColors, role: Role, vision: Vision) -> ContrastTargets {
        let mut source = self.clone();
        source.set(role, Rgb::from_color(0));
        let colors = source.resolve(base);
        let mut links = Links::default();
        if role == Role::Accent && self.link(Role::OnAccent) == Link::Linked {
            links.button_text = Some((base.accent, base.on_accent));
        }
        if self.link(Role::Focus) == Link::Linked
            && (role.group() == Group::Surfaces
                || role == Role::Selection
                || (role == Role::Text && colors.details.selection.is_none()))
        {
            links.focus = Some(FocusSample {
                palette: Arc::new(colors.clone()),
                base: Arc::new(base.clone()),
                input: role,
            });
        }
        if role == Role::Canvas {
            for slot in Group::Terminal.roles() {
                if let (Some(index), Some(source)) = (slot.ansi_index(), self.follows(slot)) {
                    let ink = source.rgb(&colors);
                    links.terminal[index] = Some(TerminalSample {
                        ink,
                        unchanged: (ink == source.rgb(base)).then(|| (base.canvas, slot.rgb(base))),
                    });
                }
            }
        }
        ContrastTargets::role_pairs(&colors, role, vision, links)
    }
}

/// Row-major sRGB pixels and masks. The top left is white, the bottom left black.
/// Outside sRGB each row repeats the nearest selectable color.
pub struct ColorPlane {
    pub rgba: Vec<u8>,
    pub in_gamut: Vec<bool>,
    pub passes: Vec<bool>,
    pub boundary: Vec<bool>,
}

impl ColorPlane {
    /// Sample both endpoints of each axis and mark passing pixels next to an in-gamut failure.
    pub fn render(width: u16, height: u16, hue: f64, targets: &ContrastTargets) -> Self {
        Self::sample(width, height, hue, targets, None)
    }

    /// Trace the second gamut interval and its contrast crossings even where it narrows to less than a pixel.
    /// The width spans chroma from zero to `reach`.
    pub fn for_display(width: u16, height: u16, hue: f64, targets: &ContrastTargets, reach: f64) -> Self {
        Self::sample(width, height, hue, targets, Some(reach))
    }

    fn sample(width: u16, height: u16, hue: f64, targets: &ContrastTargets, trace: Option<f64>) -> Self {
        let reach = trace.unwrap_or(MAX_CHROMA);
        let width = usize::from(width);
        let height = usize::from(height);
        let len = width * height;
        let mut plane = Self {
            rgba: Vec::with_capacity(len * 4),
            in_gamut: Vec::with_capacity(len),
            passes: Vec::with_capacity(len),
            boundary: vec![false; len],
        };
        let hue = Hue::new(hue);
        let mut tints = HashMap::new();
        let mut previous = None;
        for y in 0..height {
            let lightness = 1. - y as f64 / height.saturating_sub(1).max(1) as f64;
            let gamut = hue.gamut(lightness);
            let mut edge = None;
            let mut sample = |c| {
                let rgb = srgb(hue.linear(lightness, c));
                (rgb, targets.check(rgb, &mut tints))
            };
            for x in 0..width {
                let chroma = reach * x as f64 / width.saturating_sub(1).max(1) as f64;
                let fits = gamut.contains(chroma);
                let (color, passes) = if fits {
                    sample(chroma)
                } else {
                    let c = gamut.clamp(chroma);
                    match edge {
                        Some((key, value)) if key == c.to_bits() => value,
                        _ => {
                            let value = sample(c);
                            edge = Some((c.to_bits(), value));
                            value
                        }
                    }
                };
                let (r, g, b) = rgb_components(color);
                let i = plane.passes.len();
                plane.rgba.extend_from_slice(&[r, g, b, 255]);
                plane.in_gamut.push(fits);
                plane.passes.push(passes);
                if fits {
                    if x > 0 {
                        plane.mark_edge(i, i - 1);
                    }
                    if y > 0 {
                        plane.mark_edge(i, i - width);
                    }
                }
            }
            if trace.is_some() {
                let current = gamut.second_interval_center(width, reach).map(|x| y * width + x);
                if let Some(i) = current {
                    plane.in_gamut[i] = true;
                    if let Some(above) = previous {
                        plane.mark_edge(i, above);
                    }
                }
                previous = current;
            }
        }
        plane
    }

    fn mark_edge(&mut self, here: usize, neighbor: usize) {
        if self.in_gamut[neighbor] && self.passes[here] != self.passes[neighbor] {
            self.boundary[if self.passes[here] { here } else { neighbor }] = true;
        }
    }
}
