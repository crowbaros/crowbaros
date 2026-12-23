// SPDX-License-Identifier: MIT
//! The size of a HEIF still from the boxes at the start of its file (ISO/IEC 23008-12), so an
//! oversized photo is refused before anything decodes it.

const STILLS: [&[u8; 4]; 5] = [b"heic", b"heix", b"heim", b"heis", b"mif1"];
const SEQUENCES: [&[u8; 4]; 6] = [b"msf1", b"hevc", b"hevx", b"hevm", b"hevs", b"avis"];

type Size = (u32, u32);

pub(crate) fn still_size(head: &[u8]) -> Option<Size> {
    let mut file = Boxes(head);
    let (kind, brands) = file.next()?;
    if &kind != b"ftyp" || !holds_a_still(brands) {
        return None;
    }
    let (kind, meta) = file.find(|(kind, _)| matches!(kind, b"meta" | b"moov"))?;
    if &kind == b"moov" {
        return None;
    }
    let (_, meta) = full_box(meta)?;
    let primary = primary_item(child(meta, b"pitm")?)?;
    let properties = child(meta, b"iprp")?;
    let sizes: Vec<Option<Size>> = Boxes(child(properties, b"ipco")?)
        .map(|(kind, content)| (&kind == b"ispe").then(|| extent(content)).flatten())
        .collect();
    Boxes(properties)
        .filter(|(kind, _)| kind == b"ipma")
        .find_map(|(_, content)| stated_size(content, primary, &sizes))
        .filter(|&(width, height)| width > 0 && height > 0)
}

fn holds_a_still(ftyp: &[u8]) -> bool {
    let (brands, _) = ftyp.as_chunks::<4>();
    let mut stated = brands
        .iter()
        .enumerate()
        .filter(|(at, _)| *at != 1)
        .map(|(_, brand)| brand);
    stated.clone().any(|brand| STILLS.contains(&brand)) && !stated.any(|brand| SEQUENCES.contains(&brand))
}

fn child<'a>(parent: &'a [u8], wanted: &[u8; 4]) -> Option<&'a [u8]> {
    Boxes(parent)
        .find(|(kind, _)| kind == wanted)
        .map(|(_, content)| content)
}

fn primary_item(pitm: &[u8]) -> Option<u32> {
    let (header, mut rest) = full_box(pitm)?;
    item(&mut rest, header.version == 0)
}

fn extent(ispe: &[u8]) -> Option<Size> {
    let (_, mut rest) = full_box(ispe)?;
    Some((
        u32::from_be_bytes(take(&mut rest)?),
        u32::from_be_bytes(take(&mut rest)?),
    ))
}

fn stated_size(ipma: &[u8], primary: u32, sizes: &[Option<Size>]) -> Option<Size> {
    let (header, mut rest) = full_box(ipma)?;
    let entries = u32::from_be_bytes(take(&mut rest)?);
    for _ in 0..entries {
        let owner = item(&mut rest, header.version == 0)?;
        let [count] = take(&mut rest)?;
        for _ in 0..count {
            let property = if header.flags & 1 == 0 {
                u16::from(take::<1>(&mut rest)?[0] & 0x7f)
            } else {
                u16::from_be_bytes(take(&mut rest)?) & 0x7fff
            };
            let size = usize::from(property)
                .checked_sub(1)
                .and_then(|at| sizes.get(at).copied().flatten());
            if owner == primary && size.is_some() {
                return size;
            }
        }
    }
    None
}

fn item(rest: &mut &[u8], short: bool) -> Option<u32> {
    if short {
        take(rest).map(u16::from_be_bytes).map(u32::from)
    } else {
        take(rest).map(u32::from_be_bytes)
    }
}

struct FullHeader {
    version: u8,
    flags: u32,
}

fn full_box(content: &[u8]) -> Option<(FullHeader, &[u8])> {
    let mut rest = content;
    let [version, flags @ ..] = take::<4>(&mut rest)?;
    let flags = u32::from_be_bytes([0, flags[0], flags[1], flags[2]]);
    Some((FullHeader { version, flags }, rest))
}

fn take<const N: usize>(rest: &mut &[u8]) -> Option<[u8; N]> {
    let (taken, left) = rest.split_first_chunk::<N>()?;
    *rest = left;
    Some(*taken)
}

struct Boxes<'a>(&'a [u8]);

impl<'a> Iterator for Boxes<'a> {
    type Item = ([u8; 4], &'a [u8]);

    fn next(&mut self) -> Option<Self::Item> {
        let mut rest = self.0;
        let short = u32::from_be_bytes(take(&mut rest)?);
        let kind = take(&mut rest)?;
        let size = match short {
            0 => self.0.len(),
            1 => usize::try_from(u64::from_be_bytes(take(&mut rest)?)).ok()?,
            size => usize::try_from(size).ok()?,
        };
        let header = self.0.len() - rest.len();
        let content = self.0.get(header..size)?;
        self.0 = &self.0[size..];
        Some((kind, content))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const PHOTO: &[u8] = include_bytes!("../testdata/photo.heic");

    fn boxed(kind: &[u8; 4], content: &[u8], long: bool) -> Vec<u8> {
        let size = 8 + content.len() + if long { 8 } else { 0 };
        let mut out = if long { 1 } else { size as u32 }.to_be_bytes().to_vec();
        out.extend_from_slice(kind);
        if long {
            out.extend_from_slice(&(size as u64).to_be_bytes());
        }
        out.extend_from_slice(content);
        out
    }

    #[derive(Clone, Debug)]
    struct Group {
        size: Size,
        items: usize,
    }

    #[derive(Clone, Debug)]
    struct Shape {
        size: Size,
        before: Vec<Group>,
        after: Vec<Group>,
        wide_items: bool,
        wide_properties: bool,
        long_boxes: bool,
        filler: Vec<u8>,
    }

    fn file(shape: &Shape) -> Vec<u8> {
        let long = shape.long_boxes;
        let item = |id: usize| {
            if shape.wide_items {
                (id as u32 + 70_000).to_be_bytes().to_vec()
            } else {
                (id as u16 + 1).to_be_bytes().to_vec()
            }
        };
        let property = |index: usize| {
            if shape.wide_properties {
                (index as u16 | 0x8000).to_be_bytes().to_vec()
            } else {
                vec![index as u8 | 0x80]
            }
        };
        let version = u8::from(shape.wide_items);
        let own = Group {
            size: shape.size,
            items: 1,
        };
        let groups = || shape.before.iter().chain([&own]).chain(&shape.after);
        let owners: Vec<usize> = groups()
            .enumerate()
            .flat_map(|(at, group)| std::iter::repeat_n(at, group.items))
            .collect();
        let primary = shape.before.iter().map(|group| group.items).sum();

        let mut ipco = boxed(b"pixi", &[0; 8], long);
        let mut ipma = vec![version, 0, 0, u8::from(shape.wide_properties)];
        ipma.extend_from_slice(&(owners.len() as u32).to_be_bytes());
        for (width, height) in groups().map(|group| group.size) {
            let mut ispe = vec![0; 4];
            ispe.extend_from_slice(&width.to_be_bytes());
            ispe.extend_from_slice(&height.to_be_bytes());
            ipco.extend(boxed(b"ispe", &ispe, long));
        }
        for (id, group) in owners.into_iter().enumerate() {
            ipma.extend(item(id));
            ipma.push(2);
            ipma.extend(property(1));
            ipma.extend(property(group + 2));
        }
        let iprp = [boxed(b"ipco", &ipco, long), boxed(b"ipma", &ipma, long)].concat();
        let pitm = [vec![version, 0, 0, 0], item(primary)].concat();
        let meta = [
            vec![0; 4],
            boxed(b"hdlr", &shape.filler, false),
            boxed(b"pitm", &pitm, long),
            boxed(b"iprp", &iprp, long),
        ]
        .concat();
        [
            boxed(b"ftyp", b"heic\0\0\0\0mif1heic", false),
            boxed(b"free", &shape.filler, long),
            boxed(b"meta", &meta, long),
        ]
        .concat()
    }

    fn shape() -> impl Strategy<Value = Shape> {
        let size = || (1..=u32::MAX, 1..=u32::MAX);
        let groups = || {
            proptest::collection::vec(
                (size(), 1..50_usize).prop_map(|(size, items)| Group { size, items }),
                0..4,
            )
        };
        (
            size(),
            (groups(), groups()),
            any::<[bool; 3]>(),
            proptest::collection::vec(any::<u8>(), 0..40),
        )
            .prop_map(
                |(size, (before, after), [wide_items, wide_properties, long_boxes], filler)| Shape {
                    size,
                    before,
                    after,
                    wide_items,
                    wide_properties,
                    long_boxes,
                    filler,
                },
            )
    }

    proptest! {
        #[test]
        fn the_size_is_the_primary_pictures_and_only_once_its_boxes_are_whole(shape in shape(), cut in any::<proptest::sample::Index>()) {
            let mut file = file(&shape);
            prop_assert_eq!(still_size(&file[..cut.index(file.len())]), None);
            prop_assert_eq!(still_size(&file), Some(shape.size));
            file.extend_from_slice(b"\xff\xff\xff\xffmdat");
            prop_assert_eq!(still_size(&file), Some(shape.size));
        }

        #[test]
        fn damaged_boxes_never_panic_or_give_an_empty_size(
            shape in shape(),
            damage in proptest::collection::vec((any::<proptest::sample::Index>(), any::<u8>()), 1..8),
        ) {
            let mut file = file(&shape);
            for (at, byte) in damage {
                let at = at.index(file.len());
                file[at] = byte;
            }
            prop_assert!(still_size(&file).is_none_or(|(width, height)| width > 0 && height > 0));
        }

        #[test]
        fn any_bytes_after_a_file_type_never_panic(tail in proptest::collection::vec(any::<u8>(), 0..256)) {
            let _ = still_size(&tail);
            let _ = still_size(&[&PHOTO[..28], &tail].concat());
        }
    }

    #[test]
    fn a_photo_in_tiles_gives_its_own_size_and_not_a_tiles_or_a_thumbnails() {
        for size in [(4032, 3024), (9000, 9000)] {
            let photo = Shape {
                size,
                before: vec![Group {
                    size: (512, 512),
                    items: 48,
                }],
                after: vec![Group {
                    size: (320, 240),
                    items: 1,
                }],
                wide_items: false,
                wide_properties: false,
                long_boxes: false,
                filler: Vec::new(),
            };
            assert_eq!(still_size(&file(&photo)), Some(size));
        }
        assert_eq!(still_size(include_bytes!("../testdata/tiled.heic")), Some((1000, 760)));
    }

    #[test]
    fn a_photo_gives_its_stored_size_and_a_sequence_or_another_format_gives_none() {
        assert_eq!(still_size(PHOTO), Some((64, 64)));
        for brand in SEQUENCES {
            for at in [8, 20] {
                let mut sequence = PHOTO.to_vec();
                sequence[at..at + 4].copy_from_slice(brand);
                assert_eq!(still_size(&sequence), None, "{brand:?} at {at}");
            }
        }
        let mut movie = PHOTO.to_vec();
        movie[32..36].copy_from_slice(b"moov");
        assert_eq!(still_size(&movie), None);
        assert_eq!(still_size(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR"), None);
        assert_eq!(still_size(&boxed(b"ftyp", b"isom\0\0\0\0mp41", false)), None);
        assert_eq!(still_size(b""), None);
    }
}
