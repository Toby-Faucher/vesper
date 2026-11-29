//! The fuzz inputs' format: a stream of frames, each a little-endian u16 length and that many bytes. A first byte
//! with its low bit set resets the decoder before the frame (a gap, as the call engine sends).

/// The frames of `data`, each with whether a reset comes before it.
pub fn frames(mut data: &[u8]) -> Vec<(bool, &[u8])> {
    let mut out = Vec::new();
    while data.len() >= 3 && out.len() < 64 {
        let reset = data[0] & 1 == 1;
        let len = usize::from(u16::from_le_bytes([data[1], data[2]]));
        data = &data[3..];
        let n = len.min(data.len());
        out.push((reset, &data[..n]));
        data = &data[n..];
    }
    out
}

/// `frames` in the format [`frames`] reads.
pub fn stream(frames: &[Vec<u8>]) -> Vec<u8> {
    let mut out = Vec::new();
    for f in frames {
        let len = u16::try_from(f.len()).expect("a seed frame under 64 KB");
        out.push(0);
        out.extend(len.to_le_bytes());
        out.extend(f);
    }
    out
}
