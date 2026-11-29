//! Decoding a watched screen share's VP8 frames, which come from other people in the call: untrusted input.
//!
//! libvpx decodes them (about 3 times faster than the pure Rust `vp8-decoder`), behind checks made in Rust first:
//! a frame's size in bytes, its header, a keyframe's width times height, and that an interframe follows a keyframe
//! this decoder took. libvpx only sees frames that pass. After any error the libvpx decoder is dropped and the next
//! keyframe starts a fresh one, as does a keyframe of a new size, so a bad stream never leaves state behind and
//! libvpx's resize paths are never used. One [`Decoder`] per share. ADR 0019 says why and what is left.
//!
//! `VESPER_VP8_DECODER=rust` picks the pure Rust decoder instead, for one release (v2.6), in case libvpx shows a
//! problem. A libvpx older than [`MIN_LIBVPX`] also falls back to it.

use std::fmt;

pub use vp8_decoder::Picture;

/// The largest keyframe accepted, width times height: 4096x2304 or the same area. The pure Rust decoder's own limit,
/// so both take the same streams.
pub const MAX_PIXELS: u64 = vp8_decoder::DEFAULT_MAX_PIXELS;

/// The largest frame accepted, in bytes. A 1440p keyframe of sharp text is about 300 KB.
pub const MAX_BYTES: usize = 8 << 20;

/// The oldest libvpx used to decode: 1.17.0 fixed the VP8 decoder's known bugs (a hang on a corrupt partition size,
/// interframes taken on a resize before a keyframe). scripts/build-libvpx.sh pins it.
pub const MIN_LIBVPX: (u32, u32, u32) = (1, 17, 0);

/// Which decoder runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    Libvpx,
    Rust,
}

impl Backend {
    /// `VESPER_VP8_DECODER`: `rust` for the pure Rust decoder; unset or anything else for libvpx.
    pub fn from_env() -> Backend {
        Backend::parse(std::env::var("VESPER_VP8_DECODER").ok().as_deref())
    }

    pub fn parse(v: Option<&str>) -> Backend {
        match v.map(str::trim) {
            Some(s) if s.eq_ignore_ascii_case("rust") => Backend::Rust,
            _ if libvpx_version() < MIN_LIBVPX => Backend::Rust,
            _ => Backend::Libvpx,
        }
    }
}

/// The libvpx linked, as (major, minor, patch).
pub fn libvpx_version() -> (u32, u32, u32) {
    vpx_rs::libvpx_version()
}

/// Why a frame gave no picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// An interframe before any keyframe, or after an error: drop frames until the next keyframe (ask for one).
    NeedKeyframe,
    /// More than [`MAX_BYTES`], or a keyframe of more than [`MAX_PIXELS`].
    TooLarge,
    /// A header that is not VP8's.
    Invalid,
    /// The decoder refused the frame.
    Corrupt,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Error::NeedKeyframe => "need a keyframe",
            Error::TooLarge => "frame too large",
            Error::Invalid => "not a VP8 frame",
            Error::Corrupt => "corrupt frame",
        })
    }
}

impl std::error::Error for Error {}

enum Inner {
    /// None until a keyframe, and again after an error.
    Libvpx(Option<vpx_rs::Decoder>),
    Rust(Box<vp8_decoder::Decoder>),
}

/// One share's decoder.
pub struct Decoder {
    inner: Inner,
    /// The size of the last keyframe taken; none until one is, and again after an error.
    size: Option<(u32, u32)>,
    /// The last frame failed: the next call drops the decoder's state first. (The failed call cannot: the picture it
    /// would have returned keeps the decoder borrowed.)
    broken: bool,
}

impl Decoder {
    pub fn new(backend: Backend) -> Decoder {
        let inner = match backend {
            Backend::Libvpx => Inner::Libvpx(None),
            Backend::Rust => Inner::Rust(Box::new(vp8_decoder::Decoder::new())),
        };
        Decoder {
            inner,
            size: None,
            broken: false,
        }
    }

    pub fn backend(&self) -> Backend {
        match self.inner {
            Inner::Libvpx(_) => Backend::Libvpx,
            Inner::Rust(_) => Backend::Rust,
        }
    }

    /// Forgets the stream: the next frame must be a keyframe.
    pub fn reset(&mut self) {
        self.size = None;
        self.broken = false;
        match &mut self.inner {
            Inner::Libvpx(d) => *d = None,
            Inner::Rust(d) => d.reset(),
        }
    }

    /// Decodes one frame: the picture to show, or none for a frame that only updates references. The picture borrows
    /// the decoder until the next call. After an error the decoder waits for a keyframe.
    pub fn decode(&mut self, data: &[u8]) -> Result<Option<Picture<'_>>, Error> {
        if self.broken {
            self.reset();
        }
        let (keyframe, size) = match self.check(data) {
            Ok(k) => k,
            Err(Error::NeedKeyframe) => return Err(Error::NeedKeyframe),
            Err(e) => {
                self.reset();
                return Err(e);
            }
        };
        let Decoder {
            inner,
            size: taken,
            broken,
        } = self;
        let got = match inner {
            Inner::Rust(d) => match d.decode(data) {
                Ok(p) => Ok(p),
                Err(vp8_decoder::DecodeError::NeedKeyframe) => return Err(Error::NeedKeyframe),
                Err(_) => Err(Error::Corrupt),
            },
            Inner::Libvpx(slot) => {
                // A fresh libvpx decoder for the first keyframe and for each keyframe of a new size, so it never
                // resizes and keeps nothing from before.
                if keyframe && (slot.is_none() || *taken != Some(size)) {
                    let cfg = vpx_rs::DecoderConfig::new(vpx_rs::dec::CodecId::VP8, size.0, size.1);
                    *slot = vpx_rs::Decoder::new(cfg).ok();
                }
                match slot {
                    Some(d) => libvpx_decode(d, data, size),
                    None => Err(Error::Corrupt),
                }
            }
        };
        match got {
            Ok(_) => *taken = Some(size),
            Err(_) => (*taken, *broken) = (None, true),
        }
        got
    }

    /// The checks before any decoder sees `data`: its size and header. Whether it is a keyframe, and the size of the
    /// picture it gives.
    fn check(&self, data: &[u8]) -> Result<(bool, (u32, u32)), Error> {
        if data.len() > MAX_BYTES {
            return Err(Error::TooLarge);
        }
        let info = vp8_decoder::frame_info(data).map_err(|_| Error::Invalid)?;
        let header = if info.keyframe { 10 } else { 3 };
        if info.first_partition_size as usize > data.len() - header {
            return Err(Error::Invalid);
        }
        match info.dimensions {
            Some(d) => {
                let (w, h) = (u32::from(d.width), u32::from(d.height));
                if u64::from(w) * u64::from(h) > MAX_PIXELS {
                    return Err(Error::TooLarge);
                }
                Ok((true, (w, h)))
            }
            None => self.size.map(|s| (false, s)).ok_or(Error::NeedKeyframe),
        }
    }
}

/// One checked frame through libvpx. An error when libvpx refuses it, a shown frame gives no picture (or a hidden one
/// gives one), or the picture is not 8-bit I420 of `size`.
fn libvpx_decode<'a>(
    d: &'a mut vpx_rs::Decoder,
    data: &[u8],
    size: (u32, u32),
) -> Result<Option<Picture<'a>>, Error> {
    let show = data[0] & 0x10 != 0;
    let mut images = d.decode(data).map_err(|_| Error::Corrupt)?;
    // libvpx gives at most one picture for a VP8 frame, none for a frame not shown.
    match (images.next(), show) {
        (None, false) => Ok(None),
        (Some(img), true) => plane_view(&img, size).map(Some).ok_or(Error::Corrupt),
        _ => Err(Error::Corrupt),
    }
}

/// `img`'s planes as a [`Picture`], when it is 8-bit I420 of `size` with planes long enough for its strides.
fn plane_view<'a>(img: &vpx_rs::DecodedImage<'a>, size: (u32, u32)) -> Option<Picture<'a>> {
    let vpx_rs::DecodedImageData::Data8b(data) = img.data() else {
        return None;
    };
    if data.format() != vpx_rs::ImageFormat::I420 || (img.width(), img.height()) != size {
        return None;
    }
    let p = data.planes();
    let vpx_rs::image::UVImagePlanes::Separate(uv) = &p.uv else {
        return None;
    };
    let (w, h) = (size.0 as usize, size.1 as usize);
    let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
    let fits = |len: usize, stride: usize, rows: usize, row: usize| {
        stride >= row && len >= stride * (rows - 1) + row
    };
    let ok = uv.u_stride() == uv.v_stride()
        && fits(p.y.len(), p.y_stride(), h, w)
        && fits(uv.u.len(), uv.u_stride(), ch, cw)
        && fits(uv.v.len(), uv.v_stride(), ch, cw);
    ok.then_some(Picture {
        width: size.0,
        height: size.1,
        y: p.y,
        u: uv.u,
        v: uv.v,
        y_stride: p.y_stride(),
        uv_stride: uv.u_stride(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `n` frames of a `w` x `h` picture that moves, a keyframe then interframes, from the pure Rust encoder.
    fn stream(w: u32, h: u32, n: usize) -> Vec<Vec<u8>> {
        let mut enc =
            vp8_encoder::Encoder::new(vp8_encoder::EncoderConfig::new(w, h, 30, 800_000)).unwrap();
        (0..n)
            .filter_map(|f| {
                let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
                let mut i420 = Vec::new();
                for (pw, ph, k) in [(w, h, 1), (cw, ch, 3), (cw, ch, 5)] {
                    for y in 0..ph {
                        for x in 0..pw {
                            let v = (x * k + y * 2 + f as u32 * 4) ^ (x * y / 7);
                            i420.push(16 + (v % 220) as u8);
                        }
                    }
                }
                let pic = Picture::from_i420(&i420, w, h).unwrap();
                enc.encode(&pic, false).unwrap()
            })
            .map(|f| f.data)
            .collect()
    }

    /// Each shown picture as I420, packed.
    fn decode_all(backend: Backend, frames: &[Vec<u8>]) -> Vec<Vec<u8>> {
        let mut d = Decoder::new(backend);
        assert_eq!(d.backend(), backend);
        frames
            .iter()
            .filter_map(|f| d.decode(f).unwrap().map(|p| p.to_i420()))
            .collect()
    }

    #[test]
    fn the_pinned_libvpx_is_linked() {
        // scripts/build-libvpx.sh pins it on Linux and Windows; a bump changes both and this.
        assert_eq!(libvpx_version(), (1, 17, 0));
        assert_eq!(Backend::parse(None), Backend::Libvpx);
        assert_eq!(Backend::parse(Some("libvpx")), Backend::Libvpx);
        assert_eq!(Backend::parse(Some(" Rust ")), Backend::Rust);
    }

    #[test]
    fn both_decoders_give_the_same_picture() {
        // Odd sizes too: the last chroma column and row are half outside the picture.
        for (w, h) in [(64, 48), (99, 57), (321, 179)] {
            let frames = stream(w, h, 12);
            let ours = decode_all(Backend::Libvpx, &frames);
            assert!(frames.len() > 2, "{w}x{h}: the encoder dropped too many");
            assert_eq!(ours.len(), frames.len(), "{w}x{h}");
            assert_eq!(ours, decode_all(Backend::Rust, &frames), "{w}x{h}");
        }
    }

    #[test]
    fn a_keyframe_of_a_new_size_starts_over() {
        for backend in [Backend::Libvpx, Backend::Rust] {
            let mut d = Decoder::new(backend);
            for (w, h) in [(64, 48), (130, 66), (64, 48)] {
                for f in stream(w, h, 3) {
                    let p = d.decode(&f).unwrap().unwrap();
                    assert_eq!((p.width, p.height), (w, h), "{backend:?}");
                }
            }
        }
    }

    /// A keyframe header of `w` x `h` and nothing after it.
    fn keyframe_header(w: u16, h: u16, body: usize) -> Vec<u8> {
        let tag = (body as u32) << 5 | 1 << 4; // keyframe, version 0, shown, first partition `body` bytes
        let mut f = tag.to_le_bytes()[..3].to_vec();
        f.extend([0x9d, 0x01, 0x2a]);
        f.extend(w.to_le_bytes());
        f.extend(h.to_le_bytes());
        f.resize(10 + body, 0);
        f
    }

    #[test]
    fn frames_out_of_bounds_never_reach_a_decoder() {
        for backend in [Backend::Libvpx, Backend::Rust] {
            let mut d = Decoder::new(backend);
            let e = |d: &mut Decoder, f: &[u8]| d.decode(f).map(|_| ()).unwrap_err();
            // Larger than 4096x2304 in area, though each side fits VP8's 14 bits.
            assert_eq!(e(&mut d, &keyframe_header(5000, 5000, 64)), Error::TooLarge);
            assert_eq!(
                e(&mut d, &keyframe_header(16383, 1000, 64)),
                Error::TooLarge
            );
            assert_eq!(e(&mut d, &vec![0; MAX_BYTES + 1]), Error::TooLarge);
            // Not VP8: no start code, a version above 3, too short, zero size, a first partition past the end.
            assert_eq!(e(&mut d, b"not vp8 at all"), Error::Invalid);
            assert_eq!(
                e(&mut d, &[0x0e, 0, 0, 0x9d, 1, 0x2a, 64, 0, 48, 0]),
                Error::Invalid
            );
            assert_eq!(e(&mut d, &[0, 0]), Error::Invalid);
            assert_eq!(e(&mut d, &[]), Error::Invalid);
            assert_eq!(e(&mut d, &keyframe_header(0, 48, 64)), Error::Invalid);
            let mut long = keyframe_header(64, 48, 64);
            long.truncate(40);
            assert_eq!(e(&mut d, &long), Error::Invalid);
        }
    }

    #[test]
    fn a_broken_frame_waits_for_the_next_keyframe() {
        let frames = stream(64, 48, 6);
        for backend in [Backend::Libvpx, Backend::Rust] {
            let mut d = Decoder::new(backend);
            let e = |d: &mut Decoder, f: &[u8]| d.decode(f).map(|_| ()).unwrap_err();
            // An interframe first.
            assert_eq!(e(&mut d, &frames[1]), Error::NeedKeyframe);
            d.decode(&frames[0]).unwrap().unwrap();
            d.decode(&frames[1]).unwrap().unwrap();
            // A keyframe of noise after a valid header: refused, and the stream is forgotten.
            let mut noise = keyframe_header(64, 48, 200);
            for (i, b) in noise[10..].iter_mut().enumerate() {
                *b = (i * 7919 % 251) as u8;
            }
            assert_eq!(e(&mut d, &noise), Error::Corrupt, "{backend:?}");
            assert_eq!(e(&mut d, &frames[2]), Error::NeedKeyframe, "{backend:?}");
            // A reset does the same; a keyframe starts again.
            d.decode(&frames[0]).unwrap().unwrap();
            d.reset();
            assert_eq!(e(&mut d, &frames[1]), Error::NeedKeyframe);
            d.decode(&frames[0]).unwrap().unwrap();
            d.decode(&frames[1]).unwrap().unwrap();
        }
    }
}
