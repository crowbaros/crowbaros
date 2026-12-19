// SPDX-License-Identifier: MIT
use super::export::Page;
use super::*;
use flate2::{Compression, write::ZlibEncoder};
use std::io::Write as IoWrite;
use tempfile::NamedTempFile;

pub(super) const MAX_INK_BYTES: usize = 24 * 1024 * 1024;

pub(super) fn build(pages: &BTreeMap<usize, Option<Page>>, items: &[Item]) -> Result<NamedTempFile, String> {
    let mut pdf = PdfBuilder::new();
    let parent = pdf.reserve();
    let mut kids = String::new();
    let mut images = Vec::<(&Arc<Signature>, usize)>::new();
    let mut remaining = MAX_INK_BYTES;
    let mut glyphs = BTreeMap::new();
    let font_id = pdf.reserve();
    let face = font()?;
    let map = face.charmap();
    for (&index, geometry) in pages {
        let page = geometry.as_ref().ok_or("Missing page size.")?;
        let (w, h) = (page.width, page.height);
        let (width, height, matrix) = match page.rotation {
            90 => (h, w, format!("0 1 -1 0 {w} 0")),
            180 => (w, h, format!("-1 0 0 -1 {w} {h}")),
            270 => (h, w, format!("0 -1 1 0 0 {h}")),
            _ => (w, h, "1 0 0 1 0 0".into()),
        };
        let mut resources = String::new();
        let mut content = format!("q {matrix} cm\n");
        for (n, item) in items.iter().filter(|i| i.page == index).enumerate() {
            let a = item.area;
            let x = f64::from(a.x) * width;
            let y = (1. - f64::from(a.y) - f64::from(a.height)) * height;
            let dw = f64::from(a.width) * width;
            let dh = f64::from(a.height) * height;
            match &item.mark {
                Mark::Ink(ink) => {
                    let id = if let Some((_, id)) = images.iter().find(|(other, _)| Arc::ptr_eq(other, ink)) {
                        *id
                    } else {
                        remaining = remaining
                            .checked_sub(ink.pixels.as_raw().len())
                            .ok_or("Too many distinct signature images for one copy.")?;
                        let id = pdf.add_image(&ink.pixels)?;
                        images.push((ink, id));
                        id
                    };
                    write!(resources, " /Im{n} {id} 0 R").map_err(|e| e.to_string())?;
                    writeln!(content, "q {dw:.6} 0 0 {dh:.6} {x:.6} {y:.6} cm /Im{n} Do Q")
                        .map_err(|e| e.to_string())?;
                }
                Mark::Text(text) | Mark::Date(text) => {
                    let size = (dw / f64::from(text_width(text)?)).min(dh / 1.4);
                    let baseline = y + 0.29 * dh;
                    write!(content, "BT /F1 {size:.6} Tf {x:.6} {baseline:.6} Td <").map_err(|e| e.to_string())?;
                    for c in text.chars() {
                        let id = map
                            .map(c)
                            .and_then(|gid| u16::try_from(gid.to_u32()).ok())
                            .ok_or("Unsupported character.")?;
                        glyphs.insert(id, c);
                        write!(content, "{id:04X}").map_err(|e| e.to_string())?;
                    }
                    content.push_str("> Tj ET\n");
                }
            }
        }
        content.push_str("Q\n");
        let stream = pdf.stream("", content.as_bytes());
        let object = format!(
            "<< /Type /Page /Parent {parent} 0 R /MediaBox [0 0 {w} {h}] \
             /Resources << /Font << /F1 {font_id} 0 R >> /XObject << {resources} >> >> \
             /Contents {stream} 0 R >>"
        );
        let id = pdf.add(object.into_bytes());
        write!(kids, " {id} 0 R").map_err(|e| e.to_string())?;
    }
    pdf.embed_font(font_id, &face, glyphs)?;
    let count = pages.len();
    pdf.set(
        parent,
        format!("<< /Type /Pages /Kids [{kids}] /Count {count} >>").into_bytes(),
    );
    let root = pdf.add(format!("<< /Type /Catalog /Pages {parent} 0 R >>").into_bytes());
    let file = NamedTempFile::new().map_err(|e| e.to_string())?;
    pdf.write(file.path(), root)?;
    Ok(file)
}

struct PdfBuilder {
    objects: Vec<Vec<u8>>,
}

impl PdfBuilder {
    fn new() -> Self {
        Self {
            objects: vec![Vec::new()],
        }
    }

    fn reserve(&mut self) -> usize {
        self.objects.push(Vec::new());
        self.objects.len() - 1
    }

    fn add(&mut self, object: Vec<u8>) -> usize {
        self.objects.push(object);
        self.objects.len() - 1
    }

    fn set(&mut self, id: usize, object: Vec<u8>) {
        self.objects[id] = object;
    }

    fn stream(&mut self, entries: &str, data: &[u8]) -> usize {
        let mut object = format!("<< {entries} /Length {} >>\nstream\n", data.len()).into_bytes();
        object.extend_from_slice(data);
        object.extend_from_slice(b"\nendstream");
        self.add(object)
    }

    fn embed_font(&mut self, id: usize, face: &FontRef<'_>, glyphs: BTreeMap<u16, char>) -> Result<(), String> {
        if glyphs.is_empty() {
            self.set(id, b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec());
            return Ok(());
        }
        let ttf = crowbar_ui::MANROPE_REGULAR_TTF;
        let file = self.stream(&format!("/Length1 {}", ttf.len()), ttf);
        let mut widths = String::new();
        let mut cmap = String::from(
            "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n\
             /CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n\
             /CMapName /Manrope-UCS def\n/CMapType 2 def\n\
             1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n",
        );
        let size = FontSize::new(1000.);
        let advances = face.glyph_metrics(size, LocationRef::default());
        for chunk in glyphs.into_iter().collect::<Vec<_>>().chunks(100) {
            writeln!(cmap, "{} beginbfchar", chunk.len()).map_err(|e| e.to_string())?;
            for &(gid, ch) in chunk {
                let width = advances
                    .advance_width(skrifa::GlyphId::new(u32::from(gid)))
                    .ok_or("Missing glyph width.")?;
                write!(widths, " {gid} [{width:.3}]").map_err(|e| e.to_string())?;
                write!(cmap, "<{gid:04X}> <").map_err(|e| e.to_string())?;
                for unit in ch.encode_utf16(&mut [0; 2]) {
                    write!(cmap, "{unit:04X}").map_err(|e| e.to_string())?;
                }
                cmap.push_str(">\n");
            }
            cmap.push_str("endbfchar\n");
        }
        cmap.push_str("endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend");
        let map = self.stream("", cmap.as_bytes());
        let metrics = face.metrics(size, LocationRef::default());
        let bbox = metrics.bounds.ok_or("Missing font bounds.")?;
        let [left, bottom, right, top, asc, desc, cap] = [
            bbox.x_min,
            bbox.y_min,
            bbox.x_max,
            bbox.y_max,
            metrics.ascent,
            metrics.descent,
            metrics.cap_height.unwrap_or(metrics.ascent),
        ]
        .map(f32::round);
        let descriptor = format!(
            "<< /Type /FontDescriptor /FontName /Manrope-Regular /Flags 32 \
             /FontBBox [{left} {bottom} {right} {top}] /Ascent {asc} /Descent {desc} \
             /CapHeight {cap} /ItalicAngle 0 /StemV 80 /FontFile2 {file} 0 R >>"
        );
        let descriptor_id = self.add(descriptor.into_bytes());
        let descendant = format!(
            "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /Manrope-Regular \
             /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> \
             /FontDescriptor {descriptor_id} 0 R /CIDToGIDMap /Identity /W [{widths}] >>"
        );
        let cid = self.add(descendant.into_bytes());
        let font = format!(
            "<< /Type /Font /Subtype /Type0 /BaseFont /Manrope-Regular /Encoding /Identity-H \
             /DescendantFonts [{cid} 0 R] /ToUnicode {map} 0 R >>"
        );
        self.set(id, font.into_bytes());
        Ok(())
    }

    fn add_image(&mut self, image: &RgbaImage) -> Result<usize, String> {
        let mut rgb = Vec::with_capacity(image.as_raw().len() / 4 * 3);
        let mut alpha = Vec::with_capacity(image.as_raw().len() / 4);
        for pixel in image.pixels() {
            rgb.extend_from_slice(&pixel.0[..3]);
            alpha.push(pixel[3]);
        }
        let attrs = format!(
            "/Type /XObject /Subtype /Image /Width {} /Height {} /BitsPerComponent 8 /Filter /FlateDecode",
            image.width(),
            image.height()
        );
        let mask = self.stream(&format!("{attrs} /ColorSpace /DeviceGray"), &zlib(&alpha)?);
        Ok(self.stream(
            &format!("{attrs} /ColorSpace /DeviceRGB /SMask {mask} 0 R"),
            &zlib(&rgb)?,
        ))
    }
    fn write(&self, path: &Path, root: usize) -> Result<(), String> {
        let mut output = b"%PDF-1.4\n%\xFF\xFF\xFF\xFF\n".to_vec();
        let mut offsets = vec![0usize; self.objects.len()];
        for (id, object) in self.objects.iter().enumerate().skip(1) {
            offsets[id] = output.len();
            output.extend_from_slice(format!("{id} 0 obj\n").as_bytes());
            output.extend_from_slice(object);
            output.extend_from_slice(b"\nendobj\n");
        }
        let xref = output.len();
        output.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", self.objects.len()).as_bytes());
        for offset in offsets.iter().skip(1) {
            output.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        output.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root {root} 0 R >>\nstartxref\n{xref}\n%%EOF\n",
                self.objects.len()
            )
            .as_bytes(),
        );
        std::fs::write(path, output).map_err(|error| format!("Cannot write overlay: {error}"))
    }
}

fn zlib(data: &[u8]) -> Result<Vec<u8>, String> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(data).map_err(|error| error.to_string())?;
    encoder.finish().map_err(|error| error.to_string())
}
