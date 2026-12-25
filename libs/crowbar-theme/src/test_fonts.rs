// SPDX-License-Identifier: MIT

const UNITS: u16 = 1000;
const WIDTH: u16 = 600;
const HEIGHT: u16 = 700;
const FIRST: u16 = 0x20;
const LAST: u16 = 0x17f;
const GLYPHS: u16 = LAST - FIRST + 2;
const ENGLISH: u16 = 0x409;
const GERMAN: u16 = 0x407;

/// A regular TrueType font of plain boxes for Latin text, made for a test. It bears the first name
/// in English and any other in German. Its glyphs are all as wide when `even`.
pub fn font(names: &[&str], even: bool) -> Vec<u8> {
    let glyph = box_glyph();
    let glyphs = usize::from(GLYPHS);
    let locations = (0..=glyphs).map(|at| (at * glyph.len() / 2) as u16);
    let widths = (0..GLYPHS).flat_map(|at| [if even || at % 2 == 0 { WIDTH } else { WIDTH / 2 }, 50]);
    let tables = [
        (b"OS/2", os2(even)),
        (b"cmap", character_map()),
        (b"glyf", glyph.repeat(glyphs)),
        (b"head", head()),
        (b"hhea", horizontal_header()),
        (b"hmtx", bytes(widths)),
        (b"loca", bytes(locations)),
        (b"maxp", bytes([1, 0, GLYPHS, 4, 1, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0])),
        (b"name", names_table(names)),
        (
            b"post",
            bytes([3, 0, 0, 0, 0, 0, 0, even.into(), 0, 0, 0, 0, 0, 0, 0, 0]),
        ),
    ];
    let mut directory = bytes([1, 0, tables.len() as u16, 128, 3, 32]);
    let mut body = Vec::new();
    let start = directory.len() + 16 * tables.len();
    for (tag, table) in tables {
        directory.extend_from_slice(tag);
        for value in [0, start + body.len(), table.len()] {
            directory.extend_from_slice(&(value as u32).to_be_bytes());
        }
        body.extend_from_slice(&table);
        body.resize(body.len().next_multiple_of(4), 0);
    }
    directory.extend_from_slice(&body);
    directory
}

fn bytes(values: impl IntoIterator<Item = u16>) -> Vec<u8> {
    values.into_iter().flat_map(u16::to_be_bytes).collect()
}

fn box_glyph() -> Vec<u8> {
    let down = 0u16.wrapping_sub(HEIGHT);
    let mut glyph = bytes([1, 50, 0, 250, HEIGHT, 3, 0]);
    glyph.extend_from_slice(&[1; 4]);
    glyph.extend(bytes([50, 0, 200, 0, 0, HEIGHT, 0, down]));
    glyph
}

fn head() -> Vec<u8> {
    let mut head = bytes([1, 0, 1, 0, 0, 0, 0x5f0f, 0x3cf5, 0, UNITS]);
    head.extend_from_slice(&[0; 16]);
    head.extend(bytes([50, 0, 250, HEIGHT, 0, 8, 2, 0, 0]));
    head
}

fn horizontal_header() -> Vec<u8> {
    let below = 0u16.wrapping_sub(200);
    bytes([1, 0, 800, below, 0, WIDTH, 50, 50, 250, 1, 0, 0, 0, 0, 0, 0, 0, GLYPHS])
}

fn os2(even: bool) -> Vec<u8> {
    let mut table = vec![0; 96];
    let mut put = |at: usize, value: u16| table[at..at + 2].copy_from_slice(&value.to_be_bytes());
    put(0, 4);
    put(2, WIDTH);
    put(4, 400);
    put(6, 5);
    put(32, 0x020b);
    put(34, if even { 0x0509 } else { 0x0503 });
    put(62, 0x40);
    put(64, FIRST);
    put(66, LAST);
    put(68, 800);
    put(70, 0u16.wrapping_sub(200));
    put(74, 800);
    put(76, 200);
    put(86, 500);
    put(88, HEIGHT);
    table
}

fn character_map() -> Vec<u8> {
    let shift = 1u16.wrapping_sub(FIRST);
    let segments = [4, 32, 0, 4, 4, 1, 0, LAST, 0xffff, 0, FIRST, 0xffff, shift, 1, 0, 0];
    bytes([0, 1, 3, 1, 0, 12].into_iter().chain(segments))
}

fn names_table(names: &[&str]) -> Vec<u8> {
    const FAMILY: u16 = 1;
    const FACE: u16 = 2;
    const WHOLE: u16 = 4;
    let english = names[0];
    let mut records: Vec<(u16, u16, &str)> = names[1..].iter().map(|name| (GERMAN, FAMILY, *name)).collect();
    records.extend([(FAMILY, english), (FACE, "Regular"), (WHOLE, english)].map(|(id, text)| (ENGLISH, id, text)));
    let mut table = bytes([0, records.len() as u16, 6 + 12 * records.len() as u16]);
    let mut texts = Vec::new();
    for (language, id, text) in records {
        let text = bytes(text.encode_utf16());
        table.extend(bytes([3, 1, language, id, text.len() as u16, texts.len() as u16]));
        texts.extend(text);
    }
    table.extend(texts);
    table
}
