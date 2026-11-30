//! The width and height of an uploaded image, read from its header without decoding it, so clients
//! can keep the exact box before the picture loads. Covers the types `uploads::sniff_image` keeps:
//! PNG, GIF, WebP and JPEG. A JPEG's EXIF orientation is applied (5 to 8 swap the sides), as
//! browsers draw it. Anything it cannot read is None; the client then keeps its default box.

/// How much of a file is read to find its size. A JPEG's size comes after its EXIF, ICC and other
/// segments, each at most 64 KiB; real photos keep it well within this.
pub const HEAD: u64 = 256 * 1024;

/// Larger sides are taken as a broken header.
const MAX_SIDE: u32 = 1 << 16;

/// The drawn size of the image `head` starts, or None.
pub fn image_size(head: &[u8]) -> Option<(u32, u32)> {
    let (w, h) = if head.starts_with(b"\x89PNG\r\n\x1a\n") {
        png(head)
    } else if head.starts_with(b"GIF87a") || head.starts_with(b"GIF89a") {
        Some((u32::from(le16(head, 6)?), u32::from(le16(head, 8)?)))
    } else if head.len() >= 12 && head.starts_with(b"RIFF") && &head[8..12] == b"WEBP" {
        webp(head)
    } else if head.starts_with(b"\xff\xd8\xff") {
        jpeg(head)
    } else {
        None
    }?;
    ((1..=MAX_SIDE).contains(&w) && (1..=MAX_SIDE).contains(&h)).then_some((w, h))
}

fn be16(b: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_be_bytes(b.get(i..i + 2)?.try_into().ok()?))
}

fn le16(b: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(i..i + 2)?.try_into().ok()?))
}

fn be32(b: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(i..i + 4)?.try_into().ok()?))
}

fn le24(b: &[u8], i: usize) -> Option<u32> {
    let s = b.get(i..i + 3)?;
    Some(u32::from(s[0]) | u32::from(s[1]) << 8 | u32::from(s[2]) << 16)
}

/// The first chunk is IHDR: width and height, big-endian.
fn png(b: &[u8]) -> Option<(u32, u32)> {
    (b.get(12..16)? == b"IHDR").then_some(())?;
    Some((be32(b, 16)?, be32(b, 20)?))
}

/// The first chunk after the RIFF header: lossy (`VP8 `), lossless (`VP8L`) or extended (`VP8X`,
/// which holds the canvas size).
fn webp(b: &[u8]) -> Option<(u32, u32)> {
    match b.get(12..16)? {
        b"VP8 " => {
            (b.get(23..26)? == [0x9d, 0x01, 0x2a]).then_some(())?;
            Some((
                u32::from(le16(b, 26)? & 0x3fff),
                u32::from(le16(b, 28)? & 0x3fff),
            ))
        }
        b"VP8L" => {
            (*b.get(20)? == 0x2f).then_some(())?;
            let bits = u32::from_le_bytes(b.get(21..25)?.try_into().ok()?);
            Some(((bits & 0x3fff) + 1, ((bits >> 14) & 0x3fff) + 1))
        }
        b"VP8X" => Some((le24(b, 24)? + 1, le24(b, 27)? + 1)),
        _ => None,
    }
}

/// Walks the segments to the first start-of-frame. An EXIF segment before it may say the picture
/// is turned a quarter (orientation 5 to 8): then the drawn width is the stored height.
fn jpeg(b: &[u8]) -> Option<(u32, u32)> {
    let mut i = 2;
    let mut turned = false;
    loop {
        // Markers may be padded with any number of 0xff.
        while *b.get(i)? == 0xff && *b.get(i + 1)? == 0xff {
            i += 1;
        }
        (*b.get(i)? == 0xff).then_some(())?;
        let m = *b.get(i + 1)?;
        i += 2;
        if m == 0x01 || (0xd0..=0xd7).contains(&m) {
            continue; // no length
        }
        if m == 0xd9 || m == 0xda {
            return None; // end of image, or scan data before any frame header
        }
        let len = usize::from(be16(b, i)?);
        (len >= 2).then_some(())?;
        let seg = b.get(i + 2..i + len);
        match m {
            0xc0..=0xcf if !matches!(m, 0xc4 | 0xc8 | 0xcc) => {
                let h = u32::from(be16(b, i + 3)?);
                let w = u32::from(be16(b, i + 5)?);
                return Some(if turned { (h, w) } else { (w, h) });
            }
            0xe1 => {
                if let Some(o) = seg.and_then(exif_orientation) {
                    turned = (5..=8).contains(&o);
                }
            }
            _ => {}
        }
        i += len;
    }
}

/// Tag 0x0112 of IFD0 in an APP1 `Exif\0\0` segment.
fn exif_orientation(seg: &[u8]) -> Option<u16> {
    let t = seg.strip_prefix(b"Exif\0\0")?;
    let little = match t.get(..4)? {
        b"II*\0" => true,
        b"MM\0*" => false,
        _ => return None,
    };
    let u16_at = |i: usize| -> Option<u16> {
        let s: [u8; 2] = t.get(i..i + 2)?.try_into().ok()?;
        Some(if little {
            u16::from_le_bytes(s)
        } else {
            u16::from_be_bytes(s)
        })
    };
    let u32_at = |i: usize| -> Option<u32> {
        let s: [u8; 4] = t.get(i..i + 4)?.try_into().ok()?;
        Some(if little {
            u32::from_le_bytes(s)
        } else {
            u32::from_be_bytes(s)
        })
    };
    let ifd = usize::try_from(u32_at(4)?).ok()?;
    let n = usize::from(u16_at(ifd)?);
    (0..n.min(256)).find_map(|k| {
        let e = ifd + 2 + k * 12;
        (u16_at(e)? == 0x0112).then(|| u16_at(e + 8)).flatten()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png_head(w: u32, h: u32) -> Vec<u8> {
        let mut b = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        b.extend(w.to_be_bytes());
        b.extend(h.to_be_bytes());
        b.extend([8, 6, 0, 0, 0]);
        b
    }

    /// A JPEG with an optional EXIF orientation, a filler APP2 and a baseline frame header.
    fn jpeg_head(w: u16, h: u16, orientation: Option<u16>, little: bool) -> Vec<u8> {
        let mut b = b"\xff\xd8".to_vec();
        if let Some(o) = orientation {
            let w16 = |n: u16| {
                if little {
                    n.to_le_bytes()
                } else {
                    n.to_be_bytes()
                }
            };
            let w32 = |n: u32| {
                if little {
                    n.to_le_bytes()
                } else {
                    n.to_be_bytes()
                }
            };
            let mut t = if little {
                b"II*\0".to_vec()
            } else {
                b"MM\0*".to_vec()
            };
            t.extend(w32(8));
            t.extend(w16(2)); // two entries: something else, then orientation
            t.extend(w16(0x010f));
            t.extend(w16(2));
            t.extend(w32(4));
            t.extend(w32(0));
            t.extend(w16(0x0112));
            t.extend(w16(3));
            t.extend(w32(1));
            t.extend(w16(o));
            t.extend([0, 0]);
            t.extend(w32(0));
            let mut seg = b"Exif\0\0".to_vec();
            seg.extend(t);
            b.extend([0xff, 0xe1]);
            b.extend(((seg.len() + 2) as u16).to_be_bytes());
            b.extend(seg);
        }
        b.extend([0xff, 0xe2, 0x00, 0x06, 1, 2, 3, 4]);
        b.extend([0xff, 0xff]); // fill byte before the marker
        b.extend([0xc0, 0x00, 0x11, 8]);
        b.extend(h.to_be_bytes());
        b.extend(w.to_be_bytes());
        b.extend([3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1]);
        b
    }

    #[test]
    fn png_gif_and_webp() {
        assert_eq!(image_size(&png_head(640, 480)), Some((640, 480)));
        assert_eq!(
            image_size(b"GIF89a\x40\x01\xf0\x00\xf7\0\0"),
            Some((320, 240))
        );
        // Lossy: start code, then 14-bit sides (scale bits ignored).
        let mut vp8 = b"RIFF\0\0\0\0WEBPVP8 \0\0\0\0\0\0\0\x9d\x01\x2a".to_vec();
        vp8.extend((0x4000u16 | 800).to_le_bytes());
        vp8.extend(600u16.to_le_bytes());
        assert_eq!(image_size(&vp8), Some((800, 600)));
        // Lossless: 14 bits each, stored minus one.
        let bits: u32 = 99 | (49 << 14);
        let mut vp8l = b"RIFF\0\0\0\0WEBPVP8L\0\0\0\0\x2f".to_vec();
        vp8l.extend(bits.to_le_bytes());
        assert_eq!(image_size(&vp8l), Some((100, 50)));
        // Extended: 24-bit canvas, minus one.
        let mut vp8x = b"RIFF\0\0\0\0WEBPVP8X\0\0\0\0\0\0\0\0".to_vec();
        vp8x.extend(&1999u32.to_le_bytes()[..3]);
        vp8x.extend(&999u32.to_le_bytes()[..3]);
        assert_eq!(image_size(&vp8x), Some((2000, 1000)));
    }

    #[test]
    fn jpeg_follows_exif_orientation() {
        assert_eq!(
            image_size(&jpeg_head(400, 300, None, false)),
            Some((400, 300))
        );
        for o in 1..=4 {
            assert_eq!(
                image_size(&jpeg_head(400, 300, Some(o), o % 2 == 0)),
                Some((400, 300)),
                "{o}"
            );
        }
        for o in 5..=8 {
            assert_eq!(
                image_size(&jpeg_head(400, 300, Some(o), o % 2 == 0)),
                Some((300, 400)),
                "{o}"
            );
        }
    }

    #[test]
    fn broken_or_cut_headers_are_none() {
        let png = png_head(640, 480);
        let jpeg = jpeg_head(400, 300, Some(6), true);
        for cut in 0..png.len() {
            let _ = image_size(&png[..cut]);
        }
        assert_eq!(image_size(&png[..23]), None);
        // The frame header's width ends 10 bytes before the end.
        for cut in 0..jpeg.len() - 10 {
            assert_eq!(image_size(&jpeg[..cut]), None, "{cut}");
        }
        assert_eq!(image_size(&png_head(0, 480)), None);
        assert_eq!(image_size(&png_head(640, 1 << 20)), None);
        assert_eq!(image_size(b"\xff\xd8\xff\xda\0\x02"), None);
        assert_eq!(image_size(b"\xff\xd8\xff\xe0\0\x01"), None);
        assert_eq!(image_size(b"<svg xmlns="), None);
        // A segment length that points past the end, and a bad EXIF offset.
        assert_eq!(image_size(b"\xff\xd8\xff\xe1\xff\xff"), None);
        let mut bad = b"\xff\xd8\xff\xe1\x00\x10Exif\0\0II*\0\xff\xff\xff\x7f".to_vec();
        bad.extend([0xff, 0xc0, 0x00, 0x11, 8, 0, 10, 0, 20]);
        assert_eq!(image_size(&bad), Some((20, 10)));
    }
}
