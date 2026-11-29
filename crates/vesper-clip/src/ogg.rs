//! The Ogg Opus file of a clip (RFC 3533 pages, RFC 7845 Opus mapping), mono only. [`write`] makes one from Opus
//! packets; [`read`] gives them back with the pre-skip.

/// The Ogg CRC: polynomial 0x04c11db7, not reflected, starting at 0.
fn crc(data: &[u8]) -> u32 {
    let mut c: u32 = 0;
    for &b in data {
        c ^= u32::from(b) << 24;
        for _ in 0..8 {
            c = if c & 0x8000_0000 != 0 {
                (c << 1) ^ 0x04c1_1db7
            } else {
                c << 1
            };
        }
    }
    c
}

const SERIAL: u32 = 0x5653_4e44;

fn page(out: &mut Vec<u8>, packet: &[u8], flags: u8, granule: u64, seq: u32) {
    // One packet per page. A clip's packets are far below the 255 * 255 bytes a page holds.
    let mut lacing = vec![255u8; packet.len() / 255];
    lacing.push((packet.len() % 255) as u8);
    let start = out.len();
    out.extend_from_slice(b"OggS");
    out.push(0);
    out.push(flags);
    out.extend_from_slice(&granule.to_le_bytes());
    out.extend_from_slice(&SERIAL.to_le_bytes());
    out.extend_from_slice(&seq.to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.push(lacing.len() as u8);
    out.extend_from_slice(&lacing);
    out.extend_from_slice(packet);
    let sum = crc(&out[start..]);
    out[start + 22..start + 26].copy_from_slice(&sum.to_le_bytes());
}

/// An Ogg Opus file of mono 48 kHz `packets`, each [`crate::FRAME`] samples. `pre_skip` is the encoder's lookahead;
/// `samples` is the clip's real length, so the last page's granule cuts the padding off.
pub fn write(packets: &[Vec<u8>], pre_skip: u16, samples: u64) -> Vec<u8> {
    let mut out = Vec::new();
    let mut head = b"OpusHead".to_vec();
    head.push(1); // version
    head.push(1); // channels
    head.extend_from_slice(&pre_skip.to_le_bytes());
    head.extend_from_slice(&crate::RATE.to_le_bytes());
    head.extend_from_slice(&0i16.to_le_bytes()); // output gain
    head.push(0); // mapping family
    page(&mut out, &head, 0x02, 0, 0);
    let vendor = b"vesper";
    let mut tags = b"OpusTags".to_vec();
    tags.extend_from_slice(&(vendor.len() as u32).to_le_bytes());
    tags.extend_from_slice(vendor);
    tags.extend_from_slice(&0u32.to_le_bytes());
    page(&mut out, &tags, 0, 0, 1);
    let end = u64::from(pre_skip) + samples;
    for (i, p) in packets.iter().enumerate() {
        let last = i + 1 == packets.len();
        let granule = (u64::from(pre_skip) + (i as u64 + 1) * crate::FRAME as u64).min(end);
        page(
            &mut out,
            p,
            if last { 0x04 } else { 0 },
            if last { end } else { granule },
            i as u32 + 2,
        );
    }
    out
}

/// What [`read`] gives back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Clip {
    pub channels: u8,
    /// Samples (at 48 kHz) to drop from the start of the decoded audio.
    pub pre_skip: u16,
    /// Samples after the pre-skip, from the last page's granule.
    pub samples: u64,
    pub packets: Vec<Vec<u8>>,
}

/// The Opus packets of an Ogg Opus file with one stream, or `None` when it is not one. CRCs are checked.
pub fn read(b: &[u8]) -> Option<Clip> {
    let mut packets: Vec<Vec<u8>> = Vec::new();
    let mut partial: Vec<u8> = Vec::new();
    let mut granule = 0u64;
    let mut i = 0;
    while i < b.len() {
        let h = b.get(i..i + 27)?;
        if &h[..4] != b"OggS" || h[4] != 0 {
            return None;
        }
        let n = usize::from(h[26]);
        let lacing = b.get(i + 27..i + 27 + n)?;
        let body_len: usize = lacing.iter().map(|&l| usize::from(l)).sum();
        let total = 27 + n + body_len;
        let whole = b.get(i..i + total)?;
        let mut zeroed = whole.to_vec();
        zeroed[22..26].fill(0);
        if crc(&zeroed) != u32::from_le_bytes([h[22], h[23], h[24], h[25]]) {
            return None;
        }
        let g = u64::from_le_bytes(h[6..14].try_into().ok()?);
        if g != u64::MAX {
            granule = g;
        }
        let mut at = i + 27 + n;
        for &l in lacing {
            partial.extend_from_slice(&b[at..at + usize::from(l)]);
            at += usize::from(l);
            if l < 255 {
                packets.push(std::mem::take(&mut partial));
            }
        }
        i += total;
    }
    if packets.len() < 2 {
        return None;
    }
    let head = &packets[0];
    if head.len() < 19 || &head[..8] != b"OpusHead" || &packets[1].get(..8)? != b"OpusTags" {
        return None;
    }
    let channels = head[9];
    let pre_skip = u16::from_le_bytes([head[10], head[11]]);
    Some(Clip {
        channels,
        pre_skip,
        samples: granule.saturating_sub(u64::from(pre_skip)),
        packets: packets.split_off(2),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packets_round_trip() {
        let packets: Vec<Vec<u8>> = (0..5u8)
            .map(|i| vec![i; 100 + 200 * usize::from(i)])
            .collect();
        let file = write(&packets, 312, 4 * 960 + 10);
        let clip = read(&file).unwrap();
        assert_eq!(clip.packets, packets);
        assert_eq!(
            (clip.channels, clip.pre_skip, clip.samples),
            (1, 312, 4 * 960 + 10)
        );
    }

    #[test]
    fn a_damaged_file_is_refused() {
        let file = write(&[vec![1; 10]], 312, 960);
        let mut bad = file.clone();
        let last = bad.len() - 1;
        bad[last] ^= 1;
        assert_eq!(read(&bad), None);
        assert_eq!(read(&file[..file.len() - 3]), None);
        assert_eq!(read(b"RIFF...."), None);
    }
}
