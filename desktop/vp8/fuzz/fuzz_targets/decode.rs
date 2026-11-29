#![no_main]
//! Any stream of frames through the libvpx decoder of a watched share: it must never crash, and every picture it
//! gives must be readable to the last pixel.

use libfuzzer_sys::fuzz_target;
use vesper_vp8::{Backend, Decoder};

fuzz_target!(|data: &[u8]| {
    let mut d = Decoder::new(Backend::Libvpx);
    for (reset, f) in vesper_vp8_fuzz::frames(data) {
        if reset {
            d.reset();
        }
        if let Ok(Some(p)) = d.decode(f) {
            // Reads every plane to its last byte (what the BGRA conversion reads).
            std::hint::black_box(p.to_i420());
        }
    }
});
