//! Watching screen shares: the call engine hands each watched share's VP8 frames to a thread of that share's own
//! (`vesper-video`), which decodes them (`vesper-vp8`: libvpx behind input checks, or the pure Rust decoder with
//! `VESPER_VP8_DECODER=rust`) and turns each picture into BGRA, what GPUI draws. A thread and a decoder each, so
//! several shares decode side by side and a bad stream touches only its own decoder.
//!
//! Each picture comes at the size the UI draws it (`Video::size`), never larger than sent: a 1440p share in a smaller
//! tile is scaled down here, so the UI thread uploads only what it shows.
//!
//! Only the newest picture waits for the UI. The next one goes out once the UI has dropped the last, so a slow UI
//! skips pictures instead of queueing them. Compressed frames cannot be skipped (the next ones predict from them),
//! so when a decoder falls `QUEUE` frames behind, the engine drops frames and asks the sharer for a keyframe.

use std::collections::HashMap;
use std::fmt;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Weak};
use std::time::Duration;

use vesper_vp8::{Backend, Decoder, Error, Picture};

/// Compressed frames waiting for a decoder at most (half a second at 60 fps).
pub const QUEUE: usize = 30;

/// A decoded picture of `user_id`'s screen: BGRA, `width * height * 4` bytes, what GPUI's `RenderImage` holds.
#[derive(Clone, PartialEq, Eq)]
pub struct Frame {
    pub user_id: String,
    pub width: u32,
    pub height: u32,
    pub bgra: Arc<Vec<u8>>,
}

impl fmt::Debug for Frame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Frame({} {}x{})", self.user_id, self.width, self.height)
    }
}

/// From the engine to a share's decoder thread.
#[derive(Debug)]
enum In {
    /// One VP8 frame. `gap`: frames before it were lost or dropped, so only a keyframe decodes.
    Frame { data: Vec<u8>, gap: bool },
    /// The size the share is drawn at, in device pixels.
    Size(u32, u32),
}

/// From a decoder thread to the engine: ask `user_id` for a keyframe. `broken`: a frame did not decode, which
/// counts as the share struggling; otherwise the decoder only waits for its first keyframe.
#[derive(Debug, PartialEq, Eq)]
pub struct Need {
    pub user_id: String,
    pub broken: bool,
}

type Emit = Arc<dyn Fn(Frame) + Send + Sync>;

/// One watched share's decoder thread. Dropping it ends the thread.
struct Worker {
    tx: Sender<In>,
    /// Frames sent and not yet taken by the decoder.
    queued: Arc<AtomicUsize>,
}

/// The engine's end of the decoder threads. Dropping it ends them.
pub struct Video {
    emit: Emit,
    /// The decoder each share gets.
    backend: Backend,
    workers: HashMap<String, Worker>,
    /// The size each share is drawn at. It can come before the watch (the tile is drawn first).
    sizes: HashMap<String, (u32, u32)>,
    need_tx: Sender<Need>,
    pub needs: Receiver<Need>,
}

impl Video {
    /// `emit` gets each picture for the UI, from the share's own thread.
    pub fn start(emit: impl Fn(Frame) + Send + Sync + 'static) -> Video {
        Video::with(Backend::from_env(), emit)
    }

    /// As [`Video::start`], with each share decoded by `backend`.
    pub fn with(backend: Backend, emit: impl Fn(Frame) + Send + Sync + 'static) -> Video {
        let (need_tx, needs) = channel();
        let (a, b, c) = vesper_vp8::libvpx_version();
        log::info!("watching shares with the {backend:?} VP8 decoder (libvpx {a}.{b}.{c} linked)");
        Video {
            emit: Arc::new(emit),
            backend,
            workers: HashMap::new(),
            sizes: HashMap::new(),
            need_tx,
            needs,
        }
    }

    /// Queues a frame of a watched share (others are ignored). False when its decoder is `QUEUE` frames behind: the
    /// frame was dropped.
    pub fn frame(&self, user_id: String, data: Vec<u8>, gap: bool) -> bool {
        let Some(w) = self.workers.get(&user_id) else {
            return true;
        };
        if w.queued.load(Ordering::Relaxed) >= QUEUE {
            return false;
        }
        w.queued.fetch_add(1, Ordering::Relaxed);
        let _ = w.tx.send(In::Frame { data, gap });
        true
    }

    /// Start decoding a share (a fresh decoder on a thread of its own, waiting for a keyframe), or stop and forget it.
    pub fn watch(&mut self, user_id: String, on: bool) {
        if !on {
            self.workers.remove(&user_id);
            return;
        }
        let (tx, rx) = channel();
        if let Some(&(w, h)) = self.sizes.get(&user_id) {
            let _ = tx.send(In::Size(w, h));
        }
        let queued = Arc::new(AtomicUsize::new(0));
        let (q, need, emit, id, backend) = (
            queued.clone(),
            self.need_tx.clone(),
            self.emit.clone(),
            user_id.clone(),
            self.backend,
        );
        std::thread::Builder::new()
            .name("vesper-video".into())
            .spawn(move || run(&id, Decoder::new(backend), &rx, &q, &need, &*emit))
            .expect("the video thread starts");
        self.workers.insert(user_id, Worker { tx, queued });
    }

    pub fn size(&mut self, user_id: String, width: u32, height: u32) {
        if let Some(w) = self.workers.get(&user_id) {
            let _ = w.tx.send(In::Size(width, height));
        }
        self.sizes.insert(user_id, (width, height));
    }
}

fn run(
    user_id: &str,
    mut decoder: Decoder,
    rx: &Receiver<In>,
    queued: &AtomicUsize,
    need: &Sender<Need>,
    emit: &dyn Fn(Frame),
) {
    // The newest picture the UI has not had, as I420 with its size.
    let mut waiting: Option<(Vec<u8>, u32, u32)> = None;
    // The picture the UI holds. The next one goes once this is dropped.
    let mut shown: Weak<Vec<u8>> = Weak::new();
    // The size the UI draws it at; none until it says.
    let mut size = None;
    loop {
        match rx.recv_timeout(Duration::from_millis(10)) {
            Ok(In::Size(w, h)) => size = Some((w, h)),
            Ok(In::Frame { data, gap }) => {
                queued.fetch_sub(1, Ordering::Relaxed);
                if gap {
                    decoder.reset();
                }
                let broken = match decoder.decode(&data) {
                    Ok(Some(p)) => {
                        if shown.strong_count() == 0 {
                            shown = hand_over(user_id, &p, size, emit);
                            waiting = None;
                        } else {
                            waiting = Some((p.to_i420(), p.width, p.height));
                        }
                        continue;
                    }
                    Ok(None) => continue, // a hidden frame: references only
                    Err(Error::NeedKeyframe) => false,
                    Err(_) => true,
                };
                let user_id = user_id.into();
                let _ = need.send(Need { user_id, broken });
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        // A picture held back while the UI had the last one.
        if shown.strong_count() == 0
            && let Some((i420, w, h)) = waiting.take()
            && let Some(p) = Picture::from_i420(&i420, w, h)
        {
            shown = hand_over(user_id, &p, size, emit);
        }
    }
}

fn hand_over(
    user_id: &str,
    p: &Picture,
    size: Option<(u32, u32)>,
    emit: &dyn Fn(Frame),
) -> Weak<Vec<u8>> {
    let (width, height) = scaled(p.width, p.height, size);
    let bgra = Arc::new(bgra(p, width, height));
    let shown = Arc::downgrade(&bgra);
    emit(Frame {
        user_id: user_id.into(),
        width,
        height,
        bgra,
    });
    shown
}

/// A `w` x `h` picture's size inside a box of `size`, at its own aspect ratio, never larger than it is.
pub fn scaled(w: u32, h: u32, size: Option<(u32, u32)>) -> (u32, u32) {
    let Some((bw, bh)) = size.filter(|&(bw, bh)| bw > 0 && bh > 0) else {
        return (w, h);
    };
    let s = (f64::from(bw) / f64::from(w)).min(f64::from(bh) / f64::from(h));
    if s >= 1. {
        return (w, h);
    }
    let r = |n: u32| ((f64::from(n) * s).round() as u32).max(1);
    (r(w), r(h))
}

/// I420 to BGRA with BT.601 limited range, VP8's colour space (RFC 6386 section 9.2), at `w` x `h`, both steps in
/// SIMD. A smaller size scales the three planes down first, so the conversion follows the size drawn, not the size sent.
/// Luma is filtered (Hamming), or small text loses strokes and shimmers; colour takes the nearest source pixel, where
/// it does not show. The filter costs 1.2 ms a picture for a 1080p share in a tile of 1116x698, 2.6 ms for 1440p at 720p
/// (i7-12700). Black if the picture cannot be read.
pub fn bgra(p: &Picture, w: u32, h: u32) -> Vec<u8> {
    let mut out = vec![0u8; w as usize * h as usize * 4];
    if (w, h) == (p.width, p.height) {
        to_bgra(p, &mut out);
        return out;
    }
    // Kept between pictures (each decoder thread's): the scaled planes, a plane padded to whole rows, and the
    // resizer's buffers.
    thread_local!(static SCALED: std::cell::RefCell<(Vec<u8>, Vec<u8>, fr::Resizer)> =
        std::cell::RefCell::new((Vec::new(), Vec::new(), fr::Resizer::new())));
    SCALED.with_borrow_mut(|(buf, pad, resizer)| {
        let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
        let (yn, cn) = (w as usize * h as usize, cw as usize * ch as usize);
        buf.resize(yn + 2 * cn, 0);
        let (y, uv) = buf.split_at_mut(yn);
        let (u, v) = uv.split_at_mut(cn);
        let (sw, sh) = (p.width, p.height);
        let planes = [
            (p.y, p.y_stride, sw, sh, &mut *y, w, h),
            (
                p.u,
                p.uv_stride,
                p.chroma_width(),
                p.chroma_height(),
                &mut *u,
                cw,
                ch,
            ),
            (
                p.v,
                p.uv_stride,
                p.chroma_width(),
                p.chroma_height(),
                &mut *v,
                cw,
                ch,
            ),
        ];
        let luma = fr::ResizeAlg::Convolution(fr::FilterType::Hamming);
        let algs = [luma, fr::ResizeAlg::Nearest, fr::ResizeAlg::Nearest];
        for ((src, stride, sw, sh, dst, dw, dh), alg) in planes.into_iter().zip(algs) {
            if scale_plane(resizer, alg, pad, src, stride, sw, sh, dst, dw, dh).is_none() {
                return;
            }
        }
        let small = Picture {
            width: w,
            height: h,
            y,
            u,
            v,
            y_stride: w as usize,
            uv_stride: cw as usize,
        };
        to_bgra(&small, &mut out);
    });
    out
}

use fast_image_resize as fr;

/// One plane of `sw` x `sh` (rows `stride` apart) scaled into `dst` of `dw` x `dh`; none if either cannot be read.
/// A plane that ends at its last pixel (libvpx's do) is copied into `pad` with a whole last row first.
#[allow(clippy::too_many_arguments)]
fn scale_plane(
    r: &mut fr::Resizer,
    alg: fr::ResizeAlg,
    pad: &mut Vec<u8>,
    src: &[u8],
    stride: usize,
    sw: u32,
    sh: u32,
    dst: &mut [u8],
    dw: u32,
    dh: u32,
) -> Option<()> {
    // The rows' padding is read as pixels on the right, then cut off (the filter never reads past the cut). So the
    // image needs `stride` bytes for every row, the last one too.
    let whole = stride.checked_mul(sh as usize)?;
    let src: &[u8] = if src.len() < whole {
        pad.clear();
        pad.extend_from_slice(src);
        pad.resize(whole, 0);
        pad
    } else {
        src
    };
    let padded = fr::images::ImageRef::new(stride as u32, sh, src, fr::PixelType::U8).ok()?;
    let from = fr::images::CroppedImage::new(&padded, 0, 0, sw, sh).ok()?;
    let mut to = fr::images::Image::from_slice_u8(dw, dh, dst, fr::PixelType::U8).ok()?;
    let how = fr::ResizeOptions::new().resize_alg(alg);
    r.resize(&from, &mut to, &how).ok()
}

/// `p` into `out`, BGRA of its own size.
fn to_bgra(p: &Picture, out: &mut [u8]) {
    let planes = yuv::YuvPlanarImage {
        y_plane: p.y,
        y_stride: p.y_stride as u32,
        u_plane: p.u,
        u_stride: p.uv_stride as u32,
        v_plane: p.v,
        v_stride: p.uv_stride as u32,
        width: p.width,
        height: p.height,
    };
    let (range, matrix) = (yuv::YuvRange::Limited, yuv::YuvStandardMatrix::Bt601);
    let _ = yuv::yuv420_to_bgra(&planes, out, p.width * 4, range, matrix);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::time::Instant;

    /// `n` frames of one colour (Y, U, V), a keyframe then interframes, from the pure Rust encoder.
    fn solid(w: u32, h: u32, yuv: (u8, u8, u8), n: usize) -> Vec<Vec<u8>> {
        let (cw, ch) = (w.div_ceil(2) as usize, h.div_ceil(2) as usize);
        let mut i420 = vec![yuv.0; (w * h) as usize];
        i420.extend(std::iter::repeat_n(yuv.1, cw * ch));
        i420.extend(std::iter::repeat_n(yuv.2, cw * ch));
        let mut enc =
            vp8_encoder::Encoder::new(vp8_encoder::EncoderConfig::new(w, h, 30, 500_000)).unwrap();
        let pic = Picture::from_i420(&i420, w, h).unwrap();
        (0..n)
            .filter_map(|_| enc.encode(&pic, false).unwrap())
            .map(|f| f.data)
            .collect()
    }

    /// The mean of each BGRA channel.
    fn mean(f: &Frame) -> [u32; 3] {
        let n = (f.width * f.height) as u64;
        let sum = |c: usize| {
            f.bgra
                .as_chunks::<4>()
                .0
                .iter()
                .map(|p| u64::from(p[c]))
                .sum::<u64>()
        };
        [0, 1, 2].map(|c| (sum(c) / n) as u32)
    }

    #[test]
    fn bt601_colours() {
        // Limited-range white, black and red (Y 81, U 90, V 240), one 2x2 block each.
        for (yuv, want) in [
            ((235, 128, 128), [255, 255, 255]),
            ((16, 128, 128), [0, 0, 0]),
            ((81, 90, 240), [0, 0, 255]),
        ] {
            let i420 = [yuv.0, yuv.0, yuv.0, yuv.0, yuv.1, yuv.2];
            let out = bgra(&Picture::from_i420(&i420, 2, 2).unwrap(), 2, 2);
            for px in out.as_chunks::<4>().0 {
                for (got, want) in px[..3].iter().zip(want) {
                    assert!(got.abs_diff(want) <= 2, "{yuv:?}: {px:?}");
                }
                assert_eq!(px[3], 255);
            }
        }
    }

    #[test]
    fn simd_matches_the_formula() {
        // RFC 6386's BT.601 in integers, per pixel (the conversion before the SIMD one), on noise in the legal range
        // (Y 16 to 235): below it the SIMD one reads black, where the formula went on darker.
        let (w, h) = (98u32, 54u32);
        let n = (w * h + 2 * (w / 2) * (h / 2)) as usize;
        let data: Vec<u8> = (0..n).map(|i| 16 + (i * 7919 % 220) as u8).collect();
        let p = Picture::from_i420(&data, w, h).unwrap();
        let got = bgra(&p, w, h);
        let mut worst = 0;
        for (i, px) in got.as_chunks::<4>().0.iter().enumerate() {
            let (x, y) = (i % w as usize, i / w as usize);
            let c = 298 * (i32::from(p.y[y * p.y_stride + x]) - 16) + 128;
            let at = y / 2 * p.uv_stride + x / 2;
            let (d, e) = (i32::from(p.u[at]) - 128, i32::from(p.v[at]) - 128);
            let clip = |n: i32| (n >> 8).clamp(0, 255) as u8;
            let want = [
                clip(c + 516 * d),
                clip(c - 100 * d - 208 * e),
                clip(c + 409 * e),
                255,
            ];
            let m = (0..4).map(|k| px[k].abs_diff(want[k])).fold(0, u8::max);
            worst = worst.max(m);
        }
        assert!(worst <= 2, "off by {worst}");
    }

    #[test]
    fn pictures_come_at_the_size_drawn() {
        assert_eq!(scaled(2560, 1440, Some((1280, 900))), (1280, 720));
        assert_eq!(scaled(2560, 1440, Some((1920, 1080))), (1920, 1080));
        assert_eq!(
            scaled(1280, 720, Some((2560, 1440))),
            (1280, 720),
            "never larger"
        );
        assert_eq!(scaled(1280, 720, None), (1280, 720));
        assert_eq!(scaled(1000, 10, Some((10, 10))), (10, 1));
        // Black on the left, white on the right: halved, one pixel of each. The filter takes 4 % of the pixel next to it.
        let i420 = [16, 16, 235, 235, 16, 16, 235, 235, 128, 128, 128, 128];
        let out = bgra(&Picture::from_i420(&i420, 4, 2).unwrap(), 2, 1);
        let want = [0, 0, 0, 255, 255, 255, 255, 255];
        assert!(
            out.iter().zip(want).all(|(o, w)| o.abs_diff(w) <= 12),
            "{out:?}"
        );

        // The size can come before the watch, as the tile draws first.
        let got = Arc::new(Mutex::new(Vec::<Frame>::new()));
        let g = got.clone();
        let mut video = Video::start(move |f| g.lock().unwrap().push(f));
        video.size("ann".into(), 32, 32);
        video.watch("ann".into(), true);
        for f in solid(64, 48, (81, 90, 240), 2) {
            video.frame("ann".into(), f, false);
        }
        wait("a picture", || !got.lock().unwrap().is_empty());
        let f = got.lock().unwrap()[0].clone();
        assert_eq!((f.width, f.height, f.bgra.len()), (32, 24, 32 * 24 * 4));
    }

    #[test]
    fn fine_lines_are_averaged_in_a_smaller_tile() {
        // Black and white rows a pixel high, in a tile of half the size: grey, not one of the two (which rows would
        // show depended on the size, so thin strokes of text came and went).
        let (w, h) = (64u32, 48u32);
        let mut i420 = vec![128u8; (w * h * 3 / 2) as usize];
        for (y, row) in i420[..(w * h) as usize].chunks_mut(w as usize).enumerate() {
            row.fill(if y % 2 == 0 { 16 } else { 235 });
        }
        let small = bgra(&Picture::from_i420(&i420, w, h).unwrap(), w / 2, h / 2);
        for (i, px) in small.as_chunks::<4>().0.iter().enumerate() {
            assert!((100..=155).contains(&px[1]), "pixel {i}: {px:?}");
        }
    }

    #[test]
    fn a_scaled_down_picture_is_the_same_from_either_decoder() {
        // libvpx's planes end at the last visible pixel, not a whole stride after it. Scaled down from those, a
        // picture once came out all zero (transparent), and one that waited for the UI (packed again) did not: the
        // tile flickered between the share and nothing.
        let frames = solid(64, 48, (81, 90, 240), 3);
        for backend in [Backend::Libvpx, Backend::Rust] {
            let mut d = Decoder::new(backend);
            for (i, f) in frames.iter().enumerate() {
                let Some(p) = d.decode(f).unwrap() else {
                    continue;
                };
                let packed = p.to_i420();
                let again = Picture::from_i420(&packed, p.width, p.height).unwrap();
                let (direct, waited) = (bgra(&p, 32, 24), bgra(&again, 32, 24));
                assert_eq!(
                    direct, waited,
                    "{backend:?} frame {i}: as decoded and as held back"
                );
                let f = Frame {
                    user_id: "ann".into(),
                    width: 32,
                    height: 24,
                    bgra: Arc::new(direct),
                };
                let [b, g, r] = mean(&f);
                assert!(
                    r > 200 && g < 50 && b < 50,
                    "{backend:?} frame {i}: red, {r} {g} {b}"
                );
            }
        }
    }

    #[test]
    fn every_picture_shown_in_a_smaller_tile_is_the_share() {
        // The decoder thread as the UI sees it, with libvpx and a tile half the share's size: every picture handed
        // over is opaque red. Before, each one decoded straight to the UI was blank, and the tile flickered.
        let got = Arc::new(Mutex::new(Vec::<Frame>::new()));
        let g = got.clone();
        // A UI that takes each picture at once (a copy; the original drops, so the next one comes).
        let mut video = Video::with(Backend::Libvpx, move |f| {
            g.lock().unwrap().push(Frame {
                bgra: Arc::new((*f.bgra).clone()),
                ..f
            });
        });
        video.size("ann".into(), 32, 24);
        video.watch("ann".into(), true);
        let frames = solid(64, 48, (81, 90, 240), 12);
        let n = frames.len();
        for f in frames {
            assert!(video.frame("ann".into(), f, false));
        }
        wait("the pictures", || got.lock().unwrap().len() == n);
        for (i, f) in got.lock().unwrap().iter().enumerate() {
            assert_eq!((f.width, f.height), (32, 24));
            let [b, g, r] = mean(f);
            let opaque = f.bgra.as_chunks::<4>().0.iter().all(|p| p[3] == 255);
            assert!(
                opaque && r > 200 && g < 50 && b < 50,
                "picture {i}: red and opaque, {r} {g} {b} {opaque}"
            );
        }
    }

    fn wait(what: &str, done: impl Fn() -> bool) {
        let end = Instant::now() + Duration::from_secs(10);
        while !done() {
            assert!(Instant::now() < end, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn decodes_only_watched_shares_and_keeps_only_the_newest_picture() {
        let got = Arc::new(Mutex::new(Vec::<Frame>::new()));
        let g = got.clone();
        let mut video = Video::start(move |f| g.lock().unwrap().push(f));
        let frames = solid(64, 48, (81, 90, 240), 10);

        // Not watched: nothing is decoded.
        video.frame("ann".into(), frames[0].clone(), false);
        std::thread::sleep(Duration::from_millis(50));
        assert!(got.lock().unwrap().is_empty());

        // Watched: red pictures of the right size. The first is held by the "UI" here, so the rest wait.
        video.watch("ann".into(), true);
        for f in &frames {
            assert!(video.frame("ann".into(), f.clone(), false));
        }
        wait("the first picture", || !got.lock().unwrap().is_empty());
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(
            got.lock().unwrap().len(),
            1,
            "one picture while the UI holds it"
        );
        let first = got.lock().unwrap()[0].clone();
        assert_eq!((first.width, first.height), (64, 48));
        let [b, g, r] = mean(&first);
        assert!(r > 200 && g < 50 && b < 50, "red: {r} {g} {b}");

        // The UI drops it: the newest one comes, and only it.
        got.lock().unwrap().clear();
        drop(first);
        wait("the newest picture", || !got.lock().unwrap().is_empty());
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(got.lock().unwrap().len(), 1);

        // An interframe after a gap waits for a keyframe and asks for one.
        got.lock().unwrap().clear();
        video.frame("ann".into(), frames[5].clone(), true);
        let need = video.needs.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(
            need,
            Need {
                user_id: "ann".into(),
                broken: false
            }
        );
        video.frame("ann".into(), b"not vp8".to_vec(), false);
        assert!(
            video
                .needs
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .user_id
                == "ann"
        );

        // Unwatched: frames are ignored again.
        video.watch("ann".into(), false);
        video.frame("ann".into(), frames[0].clone(), false);
        std::thread::sleep(Duration::from_millis(50));
        assert!(got.lock().unwrap().is_empty());
    }

    #[test]
    fn a_full_queue_drops_frames() {
        // Nothing drains this queue: the thread is stuck in emit.
        let (stuck_tx, stuck) = std::sync::mpsc::channel::<()>();
        let stuck = Mutex::new(stuck);
        let mut video = Video::start(move |_| {
            let _ = stuck.lock().unwrap().recv();
        });
        let frames = solid(16, 16, (128, 128, 128), 1);
        video.watch("ann".into(), true);
        video.frame("ann".into(), frames[0].clone(), false);
        std::thread::sleep(Duration::from_millis(100));
        let taken = (0..QUEUE + 5)
            .filter(|_| video.frame("ann".into(), frames[0].clone(), false))
            .count();
        assert_eq!(taken, QUEUE);
        drop(stuck_tx);
    }
}
