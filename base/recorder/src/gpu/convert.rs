// SPDX-License-Identifier: MIT
//! Drawing a picture into a frame of NV12: BT.709 in limited range, with the
//! chroma samples level with the left column of each pair, as H.264 takes
//! them to be when it is told nothing else.

use super::{
    egl::{Context, Fence, GL_COLOR_BUFFER_BIT, GL_R8, GL_RG8, GL_TEXTURE_2D, Program, Texture, signed},
    error::Error,
    overlay::Overlay,
};
use crate::bubble::{Worn, disc};
use crate::picture::{Place, Size};
use std::rc::Rc;

const GL_TRIANGLES: u32 = 4;

const VERTEX: &str = "#version 300 es
void main() {
    gl_Position = vec4(gl_VertexID == 1 ? 3.0 : -1.0, gl_VertexID == 2 ? 3.0 : -1.0, 0.0, 1.0);
}
";

/// `at` takes a point of the drawn picture in luma pixels.
const COMMON: &str = "#version 300 es
precision highp float;
uniform sampler2D picture;
uniform vec2 source;
uniform vec4 destination;
out vec4 result;
vec3 at(vec2 point) {
    vec2 position = clamp(point * source / destination.zw, vec2(0.5), source - 0.5);
    return texture(picture, position / vec2(textureSize(picture, 0))).rgb;
}
";

const LUMA: &str = "
void main() {
    vec3 colour = at(gl_FragCoord.xy - destination.xy);
    result = vec4((16.0 + 219.0 * dot(colour, vec3(0.2126, 0.7152, 0.0722))) / 255.0);
}
";

const CHROMA: &str = "
void main() {
    vec2 point = gl_FragCoord.xy * 2.0 - destination.xy;
    vec3 colour = 0.5 * (at(point - vec2(1.0, 0.0)) + at(point));
    float luma = dot(colour, vec3(0.2126, 0.7152, 0.0722));
    vec2 difference = vec2((colour.b - luma) / 1.8556, (colour.r - luma) / 1.5748);
    result = vec4((128.0 + 224.0 * difference) / 255.0, 0.0, 0.0);
}
";

struct Plane {
    program: Program,
    source: i32,
    destination: i32,
    target: Texture,
    /// How many luma pixels a pixel of this plane covers each way.
    step: u32,
    black: f32,
}

impl Plane {
    fn new(
        context: &Rc<Context>,
        shader: &str,
        format: u32,
        frame: Size,
        step: u32,
        black: f32,
    ) -> Result<Self, Error> {
        let program = Program::new(context, VERTEX, &format!("{COMMON}{shader}"))?;
        Ok(Self {
            source: program.uniform(c"source"),
            destination: program.uniform(c"destination"),
            program,
            target: Texture::new(context, format, frame.width / step, frame.height / step)?,
            step,
            black,
        })
    }
}

/// The two planes of a frame, and the programs that draw them.
pub(super) struct Converter {
    context: Rc<Context>,
    frame: Size,
    luma: Plane,
    chroma: Plane,
    vertices: u32,
    /// The bubble to be in the frame, and whether it is drawn as it is.
    worn: Option<Worn>,
    dressed: bool,
    /// Made with the first bubble.
    overlay: Option<Overlay>,
    /// Where the picture drawn last is.
    place: Option<Place>,
}

impl Converter {
    pub(super) fn new(context: &Rc<Context>, frame: Size) -> Result<Self, Error> {
        if frame.width < 2 || frame.height < 2 || !frame.width.is_multiple_of(2) || !frame.height.is_multiple_of(2) {
            return Err(Error::Unsupported(format!(
                "a frame of {}x{}",
                frame.width, frame.height
            )));
        }
        let largest = context.largest_texture()?;
        if frame.width > largest || frame.height > largest {
            return Err(Error::Unsupported(format!("it draws at most {largest} pixels across")));
        }
        let luma = Plane::new(context, LUMA, GL_R8, frame, 1, 16. / 255.)?;
        let chroma = Plane::new(context, CHROMA, GL_RG8, frame, 2, 128. / 255.)?;
        let mut vertices = 0;
        // SAFETY: the context is current and the out-pointer is live.
        unsafe { (context.gl.gen_vertex_arrays)(1, &raw mut vertices) };
        Ok(Self {
            context: context.clone(),
            frame,
            luma,
            chroma,
            vertices,
            worn: None,
            dressed: true,
            overlay: None,
            place: None,
        })
    }

    /// Has the camera's bubble in what is drawn from here on, or none.
    pub(super) fn wear(&mut self, bubble: Option<Worn>) {
        if Worn::differs(self.worn.as_ref(), bubble.as_ref()) {
            self.worn = bubble;
            self.dressed = false;
        }
    }

    /// Draws the bubble as it is to be over the last picture. False means it
    /// was already.
    pub(super) fn dress(&mut self) -> Result<bool, Error> {
        let Some(place) = self.place.filter(|_| !self.dressed) else {
            return Ok(false);
        };
        self.context.enter()?;
        self.dressed = true;
        let targets = [&self.luma.target, &self.chroma.target];
        match (&self.worn, &mut self.overlay) {
            (None, None) => return Ok(false),
            (None, Some(overlay)) => overlay.lift(targets)?,
            (Some(worn), overlay) => {
                let overlay = match overlay {
                    Some(overlay) => overlay,
                    none => none.insert(Overlay::new(&self.context, VERTEX, self.vertices)?),
                };
                overlay.lay(&worn.face, disc(worn.bubble, place), targets)?;
            }
        }
        Ok(true)
    }

    pub(super) fn luma(&self) -> &Texture {
        &self.luma.target
    }

    pub(super) fn chroma(&self) -> &Texture {
        &self.chroma.target
    }

    /// Draws a picture in the middle of the frame, scaled down if it is larger.
    /// The context is current when this returns.
    pub(super) fn draw(&mut self, picture: &Texture) -> Result<Reading, Error> {
        self.context.enter()?;
        let from = Size {
            width: picture.width,
            height: picture.height,
        };
        let place = from.placed_in(self.frame);
        for plane in [&self.luma, &self.chroma] {
            self.draw_plane(plane, picture, drawn(from, place.size), place)?;
        }
        self.place = Some(place);
        if let Some(overlay) = &mut self.overlay {
            overlay.covered();
        }
        self.dressed = self.worn.is_none();
        self.dress()?;
        let fence = Fence::after_work(&self.context)?;
        self.context.check("drawing a frame")?;
        Ok(Reading(fence))
    }

    fn draw_plane(&self, plane: &Plane, picture: &Texture, source: Size, place: Place) -> Result<(), Error> {
        let gl = self.context.gl;
        let Place { x, y, size } = place;
        plane.target.bind_target();
        // SAFETY: the context is current, and every name is live and its own.
        unsafe {
            if size != self.frame {
                (gl.clear_color)(plane.black, plane.black, 0., 1.);
                (gl.clear)(GL_COLOR_BUFFER_BIT);
            }
            (gl.viewport)(
                signed(x / plane.step)?,
                signed(y / plane.step)?,
                signed(size.width / plane.step)?,
                signed(size.height / plane.step)?,
            );
            (gl.use_program)(plane.program.program);
            (gl.uniform_two)(plane.source, pixels(source.width), pixels(source.height));
            (gl.uniform_four)(
                plane.destination,
                pixels(x),
                pixels(y),
                pixels(size.width),
                pixels(size.height),
            );
            (gl.bind_texture)(GL_TEXTURE_2D, picture.texture);
            (gl.bind_vertex_array)(self.vertices);
            (gl.draw)(GL_TRIANGLES, 0, 3);
        }
        Ok(())
    }
}

/// The part of a picture that is drawn, from its top left: all of it, but for
/// an odd last row or column that would blur the rest by a scale of almost one.
fn drawn(from: Size, to: Size) -> Size {
    if from.width.abs_diff(to.width) <= 1 && from.height.abs_diff(to.height) <= 1 {
        Size {
            width: from.width.min(to.width),
            height: from.height.min(to.height),
        }
    } else {
        from
    }
}

impl Drop for Converter {
    fn drop(&mut self) {
        self.overlay = None;
        if self.context.enter().is_ok() {
            // SAFETY: the context is current and the name is this one's.
            unsafe { (self.context.gl.delete_vertex_arrays)(1, &raw const self.vertices) };
        }
    }
}

/// A count of pixels, which is far below where `f32` stops being exact.
fn pixels(count: u32) -> f32 {
    count as f32
}

/// The GPU's reading of a buffer. Fulcrum may draw into the buffer again once
/// it is done. Dropping this waits for nothing.
#[must_use = "the buffer is given back only once this is done"]
pub(crate) struct Reading(Fence);

impl Reading {
    pub(crate) fn wait(self) -> Result<(), Error> {
        self.0.wait()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn a_picture_that_fits_is_drawn_pixel_for_pixel_and_any_other_whole(
            width in 2u32..=8192, height in 2u32..=8192, frame_width in 1u32..=1920, frame_height in 1u32..=1080,
        ) {
            let from = Size { width, height };
            let frame = Size { width: frame_width * 2, height: frame_height * 2 };
            let to = from.placed_in(frame).size;
            let drawn = drawn(from, to);
            if width <= frame.width && height <= frame.height {
                prop_assert_eq!(drawn, to);
                prop_assert!(width - drawn.width <= 1 && height - drawn.height <= 1);
            } else {
                prop_assert!(drawn == from || drawn == to);
            }
        }
    }
}
