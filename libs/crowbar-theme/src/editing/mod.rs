// SPDX-License-Identifier: MIT
//! Authoring tools for editable theme palettes.

mod comparison;
mod contrast;
mod formats;
mod plan;
mod plane;
mod roles;
mod vision;

pub use crate::color::oklch as rgb_to_oklch;
pub use comparison::{Difference, differences};
pub use contrast::{Measurement, measurements};
pub use formats::{
    ColorFormat, MAX_CHROMA, SrgbGamut, Swatch, chroma_reach, from_oklch as oklch_to_rgb, look_alike, max_srgb_chroma,
    ramp,
};
pub use plan::{ColorPlan, Link, counterpart};
pub use plane::{ColorPlane, ContrastTargets};
pub use roles::{Group, Role};
pub use vision::Vision;

#[cfg(test)]
mod tests;
