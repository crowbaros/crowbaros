// SPDX-License-Identifier: MIT
use super::{
    egl::{Context, Texture},
    error::Error,
    formats::{self, Format},
    gbm::{self, Memory},
};
use crate::picture::Size;
use std::{
    fs::{self, File},
    path::Path,
    rc::Rc,
};

pub(crate) use super::gbm::Plane;

/// A render node, opened to make buffers on and to draw with.
pub(crate) struct Gpu {
    pub(super) context: Rc<Context>,
    device: Rc<gbm::Device>,
}

impl Gpu {
    pub(crate) fn open(node: &Path) -> Result<Self, Error> {
        let file = File::options()
            .read(true)
            .write(true)
            .open(node)
            .map_err(|error| Error::failed("opening the render node", error))?;
        let device = gbm::Device::new(file)?;
        Ok(Self {
            context: Context::on(&device)?,
            device,
        })
    }

    /// Opens the render node of the device whose number `dmabuf_device` gives,
    /// which may be that of its display node.
    pub(crate) fn open_device(number: u64) -> Result<Self, Error> {
        let (major, minor) = (rustix::fs::major(number), rustix::fs::minor(number));
        let nodes = format!("/sys/dev/char/{major}:{minor}/device/drm");
        let name = fs::read_dir(&nodes)
            .map_err(|error| Error::failed("finding the render node", error))?
            .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
            .find(|name| name.starts_with("renderD"))
            .ok_or_else(|| Error::Unsupported("it has no render node".to_owned()))?;
        Self::open(&Path::new("/dev/dri").join(name))
    }

    /// What a compositor on this GPU could offer, in place of its offer.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn formats(&self) -> Vec<Format> {
        let mut formats: Vec<Format> = Vec::new();
        for (fourcc, modifier) in self.context.sampled() {
            match formats.iter_mut().find(|format| format.fourcc == fourcc) {
                Some(format) => format.modifiers.push(modifier),
                None => formats.push(Format {
                    fourcc,
                    modifiers: vec![modifier],
                }),
            }
        }
        formats
    }

    /// Makes a buffer for Fulcrum to draw into, in one of the formats a
    /// capture session offers.
    pub(crate) fn allocate(&self, size: Size, offered: &[Format]) -> Result<Buffer, Error> {
        self.context.enter()?;
        let mut why = Error::Unsupported("it can sample none of the formats Fulcrum draws".to_owned());
        for format in formats::choose(offered, &self.context.sampled()) {
            match self.allocate_in(size, &format) {
                Ok(buffer) => return Ok(buffer),
                Err(error) => why = error,
            }
        }
        Err(why)
    }

    fn allocate_in(&self, size: Size, format: &Format) -> Result<Buffer, Error> {
        let memory = Memory::new(&self.device, size, format.fourcc, &format.modifiers)?;
        let modifier = match format.modifiers.as_slice() {
            [formats::UNSPECIFIED] => formats::UNSPECIFIED,
            _ => memory.modifier(),
        };
        let texture = Texture::import(&self.context, size, format.fourcc, modifier, &memory.planes()?)?;
        Ok(Buffer {
            texture,
            memory,
            fourcc: format.fourcc,
            modifier,
        })
    }
}

/// A picture in the GPU's memory that Fulcrum draws and an encoder reads.
pub(crate) struct Buffer {
    pub(super) texture: Texture,
    memory: Memory,
    fourcc: u32,
    modifier: u64,
}

impl Buffer {
    pub(crate) fn fourcc(&self) -> u32 {
        self.fourcc
    }

    pub(crate) fn modifier(&self) -> u64 {
        self.modifier
    }

    /// The buffer's planes in order, for `zwp_linux_buffer_params_v1`.
    pub(crate) fn planes(&self) -> Result<Vec<Plane>, Error> {
        self.memory.planes()
    }

    /// Fills parts of the picture with colours, in place of a capture.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn paint(&mut self, parts: &[(super::Part, [f32; 3])]) -> Result<(), Error> {
        self.texture.paint(parts)
    }
}
