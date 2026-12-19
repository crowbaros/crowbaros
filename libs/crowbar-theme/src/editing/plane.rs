// SPDX-License-Identifier: MIT

use super::{
    ColorPlan, Link, Role, Vision,
    formats::{Hue, MAX_CHROMA, srgb},
    measurements,
    plan::LinkedFocus,
};
use crate::{
    Appearance, ThemeColors,
    color::{Rgb, luminance_ratio, selection_background},
    personalization::{ACCENT_MINIMUM, accent_surfaces},
    relative_luminance, rgb_components,
};
use std::collections::HashMap;

enum LinkTarget {
    None,
    ButtonText,
    SelectionTint(LinkedFocus),
}

#[derive(Clone, Debug, PartialEq)]
enum Sample {
    Fixed(f64),
    Candidate,
    TintOver(u32),
    FocusOver {
        ground: u32,
        focus: LinkedFocus,
    },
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
            Self::FocusOver { ground, focus } => {
                let initial = focus.initial(candidate);
                let tint = tints.entry(initial).or_insert_with(|| focus.resolve(initial));
                selection_background(ground, *tint)
            }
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
                    super::plan::on_accent(candidate)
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
    /// Compare a starting or personal accent with the same surfaces as the display resolver.
    pub fn accent(colors: &ThemeColors) -> Self {
        Self::against(accent_surfaces(colors).map(|bg| (bg, ACCENT_MINIMUM)), Vision::Standard)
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
        Self::role_pairs(colors, role, vision, LinkTarget::None)
    }

    fn role_pairs(colors: &ThemeColors, role: Role, vision: Vision, link: LinkTarget) -> Self {
        let partner = |other, rgb| Sample::partner(colors, role, other, rgb, vision);
        let tint = role == Role::Selection || (role == Role::Focus && colors.details.selection.is_none());
        let mut targets: Vec<Target> = Vec::new();
        for pair in measurements(colors).into_iter().filter(|pair| pair.uses(role)) {
            let ink = if pair.ink == role {
                Sample::Candidate
            } else if matches!(link, LinkTarget::ButtonText) && pair.ink == Role::OnAccent {
                Sample::LinkedInk {
                    original: colors.accent,
                    ink: colors.on_accent,
                }
            } else {
                partner(pair.ink, pair.contrast.foreground)
            };
            let ground = if let LinkTarget::SelectionTint(focus) = link
                && pair.selected
            {
                Sample::FocusOver {
                    ground: pair.ground.rgb(colors),
                    focus,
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
    /// Measure a pick against the colors the plan will use, including automatically chosen button text.
    pub fn contrast_targets(
        &self,
        tone: Appearance,
        role: Role,
        vision: Vision,
        resolve: impl Fn(&Self) -> ThemeColors,
    ) -> ContrastTargets {
        let follows = |role| self.link(tone, role) == Link::Linked && self.companion_source(tone, role).is_none();
        if role == Role::Accent && follows(Role::OnAccent) {
            let mut source = self.clone();
            if source.relink(tone, role).is_ok() {
                return ContrastTargets::role_pairs(&resolve(&source), role, vision, LinkTarget::ButtonText);
            }
        }
        let colors = resolve(self);
        if role == Role::Text
            && colors.details.selection.is_none()
            && follows(Role::Focus)
            && self.link(tone, Role::Accent) != Link::Linked
        {
            let mut source = self.clone();
            source.unlock(Role::Accent);
            if source.relink(tone, Role::Accent).is_ok() {
                let base = resolve(&source);
                if colors.accent != base.accent {
                    let focus = LinkedFocus::new(&colors, base.focus);
                    return ContrastTargets::role_pairs(&colors, role, vision, LinkTarget::SelectionTint(focus));
                }
            }
        }
        ContrastTargets::role(&colors, role, vision)
    }
}

/// Row-major sRGB pixels and masks. The top left is white, the bottom left black.
/// Beyond the gamut edge each row repeats its last selectable color.
pub struct ColorPlane {
    pub rgba: Vec<u8>,
    pub in_gamut: Vec<bool>,
    pub passes: Vec<bool>,
    pub boundary: Vec<bool>,
}

impl ColorPlane {
    /// Sample both endpoints of each axis and mark passing pixels next to an in-gamut failure.
    pub fn render(width: u16, height: u16, hue: f64, targets: &ContrastTargets) -> Self {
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
        for y in 0..height {
            let lightness = 1. - y as f64 / height.saturating_sub(1).max(1) as f64;
            let limit = hue.limit(lightness);
            let edge = srgb(hue.linear(lightness, limit));
            let edge_passes = targets.check(edge, &mut tints);
            for x in 0..width {
                let chroma = MAX_CHROMA * x as f64 / width.saturating_sub(1).max(1) as f64;
                let fits = chroma <= limit;
                let (color, passes) = if fits {
                    let rgb = srgb(hue.linear(lightness, chroma));
                    (rgb, targets.check(rgb, &mut tints))
                } else {
                    (edge, edge_passes)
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
        }
        plane
    }

    fn mark_edge(&mut self, here: usize, neighbor: usize) {
        if self.in_gamut[neighbor] && self.passes[here] != self.passes[neighbor] {
            self.boundary[if self.passes[here] { here } else { neighbor }] = true;
        }
    }
}
