// SPDX-License-Identifier: MIT
//! The camera's round picture over a frame of NV12, and what of the frame it
//! covers.

use super::{
    egl::{Context, GL_R8, GL_RG8, GL_TEXTURE_2D, Program, Texture, signed},
    error::Error,
};
use crate::bubble::{Disc, Face, SIDE};
use std::rc::Rc;

const GL_TRIANGLES: u32 = 4;
const GL_BLEND: u32 = 0x0BE2;
const GL_ONE_MINUS_SRC_ALPHA: u32 = 0x0303;
const GL_SRC_ALPHA: u32 = 0x0302;

/// `disc` is the top left and the side of the square around the bubble, in
/// luma pixels, as are all points.
const COMMON: &str = "#version 300 es
precision highp float;
uniform sampler2D camera;
uniform vec4 disc;
out vec4 result;
vec3 seen(vec2 point) {
    return texture(camera, (point - disc.xy) / disc.z).bgr;
}
float covered(vec2 point) {
    return clamp(disc.z * 0.5 - distance(point, disc.xy + disc.z * 0.5) + 0.5, 0.0, 1.0);
}
";

const LUMA: &str = "
void main() {
    vec2 point = gl_FragCoord.xy;
    float luma = dot(seen(point), vec3(0.2126, 0.7152, 0.0722));
    result = vec4((16.0 + 219.0 * luma) / 255.0, 0.0, 0.0, covered(point));
}
";

const CHROMA: &str = "
void main() {
    vec2 point = gl_FragCoord.xy * 2.0;
    vec3 colour = 0.5 * (seen(point - vec2(1.0, 0.0)) + seen(point));
    float luma = dot(colour, vec3(0.2126, 0.7152, 0.0722));
    vec2 difference = vec2((colour.b - luma) / 1.8556, (colour.r - luma) / 1.5748);
    result = vec4((128.0 + 224.0 * difference) / 255.0, 0.0, covered(point));
}
";

/// A plane of the frame: how the bubble is drawn in it, and what is below.
struct Plane {
    program: Program,
    disc: i32,
    format: u32,
    /// How many luma pixels a pixel of this plane covers each way.
    step: u32,
    below: Option<Texture>,
}

impl Plane {
    fn new(context: &Rc<Context>, vertex: &str, shader: &str, format: u32, step: u32) -> Result<Self, Error> {
        let program = Program::new(context, vertex, &format!("{COMMON}{shader}"))?;
        Ok(Self {
            disc: program.uniform(c"disc"),
            program,
            format,
            step,
            below: None,
        })
    }

    /// The texture that what is below a bubble of `side` fits in.
    fn room(&mut self, context: &Rc<Context>, side: u32) -> Result<&Texture, Error> {
        let side = side / self.step;
        let below = match self.below.take().filter(|below| below.width >= side) {
            Some(below) => below,
            None => Texture::new(context, self.format, side, side)?,
        };
        Ok(self.below.insert(below))
    }
}

/// The bubble, and where it is drawn.
pub(super) struct Overlay {
    context: Rc<Context>,
    vertices: u32,
    camera: Texture,
    serial: Option<u64>,
    planes: [Plane; 2],
    drawn: Option<Disc>,
}

impl Overlay {
    /// `vertices` is an empty vertex array, which outlives this.
    pub(super) fn new(context: &Rc<Context>, vertex: &str, vertices: u32) -> Result<Self, Error> {
        Ok(Self {
            context: context.clone(),
            vertices,
            camera: Texture::shrinking(context, SIDE, SIDE)?,
            serial: None,
            planes: [
                Plane::new(context, vertex, LUMA, GL_R8, 1)?,
                Plane::new(context, vertex, CHROMA, GL_RG8, 2)?,
            ],
            drawn: None,
        })
    }

    /// Forget where it is drawn, as a new picture took the frame's place.
    pub(super) fn covered(&mut self) {
        self.drawn = None;
    }

    /// Take the bubble out of the frame. The context is current.
    pub(super) fn lift(&mut self, targets: [&Texture; 2]) -> Result<(), Error> {
        let Some(disc) = self.drawn.take() else { return Ok(()) };
        for (plane, target) in self.planes.iter().zip(targets) {
            let [x, y, side] = [disc.x, disc.y, disc.side].map(|length| length / plane.step);
            if let Some(below) = &plane.below {
                target.copy_from(below, (x, y), (0, 0), side)?;
            }
        }
        Ok(())
    }

    /// Draw the bubble at `disc`, in place of where it was. The context is
    /// current.
    pub(super) fn lay(&mut self, face: &Face, disc: Disc, targets: [&Texture; 2]) -> Result<(), Error> {
        self.lift(targets)?;
        if self.serial != Some(face.serial) {
            self.camera.fill(&face.pixels)?;
            self.serial = Some(face.serial);
        }
        let gl = self.context.gl;
        for (plane, target) in self.planes.iter_mut().zip(targets) {
            let [x, y, side] = [disc.x, disc.y, disc.side].map(|length| length / plane.step);
            plane
                .room(&self.context, disc.side)?
                .copy_from(target, (0, 0), (x, y), side)?;
            target.bind_target();
            // SAFETY: the context is current, and every name is live and its
            // own.
            unsafe {
                (gl.viewport)(signed(x)?, signed(y)?, signed(side)?, signed(side)?);
                (gl.use_program)(plane.program.program);
                (gl.uniform_four)(plane.disc, disc.x as f32, disc.y as f32, disc.side as f32, 0.);
                (gl.bind_texture)(GL_TEXTURE_2D, self.camera.texture);
                (gl.bind_vertex_array)(self.vertices);
                (gl.enable)(GL_BLEND);
                (gl.blend)(GL_SRC_ALPHA, GL_ONE_MINUS_SRC_ALPHA);
                (gl.draw)(GL_TRIANGLES, 0, 3);
                (gl.disable)(GL_BLEND);
            }
        }
        self.drawn = Some(disc);
        self.context.check("drawing the camera")
    }
}
