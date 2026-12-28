//! The picture: Xvfb keeps its screen in a file (`-fbdir`), and one read of that file is one frame. X's damage events say
//! when there is something new, and the pointer, which is not in the screen's memory, is drawn in.

use std::fs::File;
use std::os::unix::fs::FileExt;

use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::damage::{ConnectionExt as _, ReportLevel};
use x11rb::protocol::xfixes::{ConnectionExt as _, CursorNotifyMask};
use x11rb::protocol::xproto::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;

use crate::{DISPLAY, HEIGHT, WIDTH, shared_dir};

type Error = Box<dyn std::error::Error + Send + Sync>;

struct Cursor {
    width: usize,
    height: usize,
    hot: (i32, i32),
    /// ARGB, with the colours already multiplied by alpha.
    pixels: Vec<u32>,
}

pub struct Screen {
    x: RustConnection,
    root: u32,
    damage: u32,
    file: File,
    /// Where the pixels start in the file, and the bytes of one line.
    start: u64,
    stride: usize,
    bgra: Vec<u8>,
    i420: Vec<u8>,
    cursor: Option<Cursor>,
    pointer: (i16, i16),
}

/// The start of the pixels and the bytes per line of an XWD file with this header: 32-bit big-endian words, the header's
/// size first, the line's bytes at word 12 and the number of 12-byte colours at word 19.
fn xwd(header: &[u8; 100], file: u64) -> Option<(u64, usize)> {
    let word = |i: usize| u32::from_be_bytes([0, 1, 2, 3].map(|b| header[4 * i + b]));
    let (width, height, bits, stride) = (word(4), word(5), word(11), word(12));
    let start = u64::from(word(0)) + 12 * u64::from(word(19));
    let fits = start + u64::from(stride) * u64::from(height) <= file;
    let ok = (width, height, bits) == (u32::from(WIDTH), u32::from(HEIGHT), 32)
        && stride == 4 * u32::from(WIDTH)
        && fits;
    ok.then_some((start, stride as usize))
}

impl Screen {
    pub fn open() -> Result<Screen, Error> {
        let (x, n) = x11rb::connect(Some(DISPLAY))?;
        let root = x.setup().roots[n].root;
        x.damage_query_version(1, 1)?.reply()?;
        x.xfixes_query_version(5, 0)?.reply()?;
        let damage = x.generate_id()?;
        x.damage_create(damage, root, ReportLevel::NON_EMPTY)?;
        x.xfixes_select_cursor_input(root, CursorNotifyMask::DISPLAY_CURSOR)?;
        x.flush()?;
        let file = File::open(shared_dir().join("Xvfb_screen0"))?;
        let mut header = [0; 100];
        file.read_exact_at(&mut header, 0)?;
        let (start, stride) =
            xwd(&header, file.metadata()?.len()).ok_or("not the screen that was asked for")?;
        let mut s = Screen {
            x,
            root,
            damage,
            file,
            start,
            stride,
            bgra: vec![0; stride * usize::from(HEIGHT)],
            i420: vec![0; usize::from(WIDTH) * usize::from(HEIGHT) * 3 / 2],
            cursor: None,
            pointer: (0, 0),
        };
        s.read_cursor()?;
        Ok(s)
    }

    fn read_cursor(&mut self) -> Result<(), Error> {
        let c = self.x.xfixes_get_cursor_image()?.reply()?;
        self.cursor = Some(Cursor {
            width: usize::from(c.width),
            height: usize::from(c.height),
            hot: (i32::from(c.xhot), i32::from(c.yhot)),
            pixels: c.cursor_image,
        });
        Ok(())
    }

    /// Whether the picture changed since the last call.
    pub fn changed(&mut self) -> Result<bool, Error> {
        let mut changed = false;
        while let Some(e) = self.x.poll_for_event()? {
            match e {
                Event::DamageNotify(_) => {
                    self.x.damage_subtract(self.damage, 0u32, 0u32)?;
                    changed = true;
                }
                Event::XfixesCursorNotify(_) => {
                    self.read_cursor()?;
                    changed = true;
                }
                _ => {}
            }
        }
        let p = self.x.query_pointer(self.root)?.reply()?;
        let at = (p.root_x, p.root_y);
        changed |= std::mem::replace(&mut self.pointer, at) != at;
        self.x.flush()?;
        Ok(changed)
    }

    /// The screen now, as I420 (BT.601, limited range: what the viewers' VP8 decoders turn back into RGB).
    pub fn shot(&mut self) -> Result<&[u8], Error> {
        self.file.read_exact_at(&mut self.bgra, self.start)?;
        if let Some(c) = &self.cursor {
            draw(&mut self.bgra, self.stride, c, self.pointer);
        }
        let (w, h) = (usize::from(WIDTH), usize::from(HEIGHT));
        let (y, uv) = self.i420.split_at_mut(w * h);
        let (u, v) = uv.split_at_mut(w * h / 4);
        use yuv::BufferStoreMut::Borrowed;
        let mut out = yuv::YuvPlanarImageMut {
            y_plane: Borrowed(y),
            y_stride: w as u32,
            u_plane: Borrowed(u),
            u_stride: w as u32 / 2,
            v_plane: Borrowed(v),
            v_stride: w as u32 / 2,
            width: w as u32,
            height: h as u32,
        };
        yuv::bgra_to_yuv420(
            &mut out,
            &self.bgra,
            self.stride as u32,
            yuv::YuvRange::Limited,
            yuv::YuvStandardMatrix::Bt601,
            yuv::YuvConversionMode::Balanced,
        )?;
        Ok(&self.i420)
    }
}

/// Draws the pointer into the picture.
fn draw(bgra: &mut [u8], stride: usize, c: &Cursor, at: (i16, i16)) {
    let (left, top) = (i32::from(at.0) - c.hot.0, i32::from(at.1) - c.hot.1);
    for (i, p) in c.pixels.iter().take(c.width * c.height).enumerate() {
        let (x, y) = (left + (i % c.width) as i32, top + (i / c.width) as i32);
        if x < 0 || y < 0 || x >= i32::from(WIDTH) || y >= i32::from(HEIGHT) {
            continue;
        }
        let to = y as usize * stride + 4 * x as usize;
        let [b, g, r, a] = p.to_le_bytes();
        for (k, over) in [b, g, r].into_iter().enumerate() {
            let under = u32::from(bgra[to + k]) * u32::from(255 - a) / 255;
            bgra[to + k] = (under + u32::from(over)).min(255) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pointer_is_cut_at_the_edges() {
        let stride = 4 * usize::from(WIDTH);
        let mut p = vec![100u8; stride * usize::from(HEIGHT)];
        let c = Cursor {
            width: 2,
            height: 2,
            hot: (1, 1),
            pixels: vec![0xff00_00ff, 0, 0x8000_0000, 0xffff_ffff],
        };
        draw(&mut p, stride, &c, (0, 0)); // three of its pixels are outside
        assert_eq!(p[..5], [255, 255, 255, 100, 100]);
        draw(&mut p, stride, &c, (11, 1));
        assert_eq!(p[40..44], [255, 0, 0, 100], "blue");
        assert_eq!(p[44..47], [100, 100, 100], "clear");
        assert_eq!(p[stride + 40..stride + 43], [49, 49, 49], "half black");
        draw(&mut p, stride, &c, (WIDTH as i16, HEIGHT as i16));
    }

    #[test]
    fn a_header_of_another_size_is_refused() {
        let mut h = [0u8; 100];
        let mut set = |i: usize, v: u32| h[4 * i..4 * i + 4].copy_from_slice(&v.to_be_bytes());
        for (i, v) in [
            (0, 160),
            (4, 1920),
            (5, 1080),
            (11, 32),
            (12, 7680),
            (19, 256),
        ] {
            set(i, v);
        }
        let size = 160 + 12 * 256 + 7680 * 1080;
        assert_eq!(xwd(&h, size), Some((160 + 12 * 256, 7680)));
        assert_eq!(xwd(&h, size - 1), None, "a short file");
        h[4 * 5 + 3] ^= 1;
        assert_eq!(xwd(&h, size), None);
    }
}
