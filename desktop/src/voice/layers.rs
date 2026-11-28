//! My share's temporal layers on the wire. The encoder (`share.rs`) makes VP8 in three temporal layers (L1T3), and
//! each frame says its layer in the dependency descriptor (DD) header extension: str0m's VP8 packetizer cannot write
//! VP8's own layer field. The SFU reads it to send a viewer on a slow link fewer frames (ADR 0016,
//! `crates/vesper-sfu/src/layers.rs`; the SFU's test client sends the same structure, `vesper_sfu::testing`).

use str0m::rtp::dependency_descriptor::{
    DecodeTargetIndication, DependencyDescriptor, ParsedDependencyDescriptor, SharedStructure,
    SharedStructureTemplate,
};

/// The extension's id in my offer, the SFU's own.
pub const DD_EXTENSION_ID: u8 = 14;

/// Each frame's temporal layer, by its place since the last keyframe: 0, 2, 1, 2, again and again.
pub const PATTERN: [u8; 4] = [0, 2, 1, 2];

/// L1T3's dependency structure: decode targets for layer 0, layers 0 and 1, and all three. A layer 0 frame refers to
/// the layer 0 frame before it; the layer 1 frame and the first layer 2 frame to the layer 0 frame before them, so
/// they are switch points; the second layer 2 frame to the two frames before it.
pub fn structure() -> SharedStructure {
    use DecodeTargetIndication::{Discardable as D, NotPresent as N, Required as R, Switch as S};
    let t = |layer, dti: [DecodeTargetIndication; 3], diffs: &[u16]| SharedStructureTemplate {
        spatial_layer_id: 0,
        temporal_layer_id: layer,
        decode_target_indications: dti.to_vec(),
        frame_diffs: diffs.to_vec(),
        chain_diffs: vec![],
    };
    let templates = vec![
        t(0, [S, S, S], &[]),
        t(0, [S, S, S], &[4]),
        t(1, [N, S, R], &[2]),
        t(2, [N, N, S], &[1]),
        t(2, [N, N, D], &[1, 3]),
    ];
    SharedStructure::new(0, templates, &[], None).expect("a valid L1T3 structure")
}

/// The descriptor of frame `number` (counted over the whole share), `since_key` frames after the last keyframe. A
/// keyframe attaches the structure.
pub fn descriptor(
    structure: &SharedStructure,
    number: u16,
    since_key: u64,
) -> DependencyDescriptor {
    let template = match since_key % 4 {
        _ if since_key == 0 => 0,
        0 => 1,
        1 => 3,
        2 => 2,
        _ => 4,
    };
    let mut d = ParsedDependencyDescriptor::for_frame(
        structure,
        &structure.templates()[template],
        number,
        0b111,
    )
    .expect("a frame of the structure");
    if since_key == 0 {
        d.attached_structure = Some(structure.clone());
    }
    d.serialize(Some(structure)).expect("a valid descriptor")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_frame_says_its_layer() {
        let s = structure();
        let mut latest = None;
        for n in 0..12u64 {
            let d = descriptor(&s, 1000 + n as u16, n);
            let parsed = d.parse(latest.as_ref()).unwrap();
            if let Some(attached) = parsed.attached_structure.clone() {
                latest = Some(attached);
            }
            let template = s.template(parsed.template_id).unwrap();
            assert_eq!(
                template.temporal_layer_id,
                PATTERN[n as usize % 4],
                "frame {n}"
            );
            assert_eq!(parsed.attached_structure.is_some(), n == 0);
        }
    }
}
