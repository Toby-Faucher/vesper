//! Writes the seed corpus into the directory given: short streams of a moving picture at a few sizes, from the pure
//! Rust encoder, in the fuzz targets' format.

use vesper_vp8::Picture;

fn main() {
    let dir = std::env::args().nth(1).expect("usage: seed <dir>");
    std::fs::create_dir_all(&dir).unwrap();
    for (w, h, kbps) in [
        (16, 16, 100),
        (64, 48, 300),
        (99, 57, 500),
        (176, 144, 800),
        (320, 180, 2000),
    ] {
        let mut enc =
            vp8_encoder::Encoder::new(vp8_encoder::EncoderConfig::new(w, h, 30, kbps * 1000))
                .unwrap();
        let frames: Vec<Vec<u8>> = (0..6u32)
            .filter_map(|f| {
                let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
                let mut i420 = Vec::new();
                for (pw, ph, k) in [(w, h, 1), (cw, ch, 3), (cw, ch, 5)] {
                    for y in 0..ph {
                        for x in 0..pw {
                            i420.push(16 + ((x * k + y * 2 + f * 4) ^ (x * y / 7)) as u8 % 220);
                        }
                    }
                }
                let pic = Picture::from_i420(&i420, w, h).unwrap();
                enc.encode(&pic, false).unwrap().map(|f| f.data)
            })
            .collect();
        for n in [1, 2, frames.len()] {
            let path = format!("{dir}/{w}x{h}-{n}");
            std::fs::write(path, vesper_vp8_fuzz::stream(&frames[..n])).unwrap();
        }
    }
}
