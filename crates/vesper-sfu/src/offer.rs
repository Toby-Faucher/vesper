//! What a client's join offer may look like ([ADR 0021](../../../docs/decisions/0021-share-sound.md)). Untrusted input.

use str0m::change::SdpOffer;
use str0m::media::{MediaKind, Mid};

use crate::JoinError;

/// What one of a client's own tracks is for. Decided from the offer, once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Role {
    Voice,
    Screen,
    /// The sound of what is on the screen: stereo, and only for the people who watch it.
    ShareSound,
}

impl Role {
    pub fn kind(self) -> MediaKind {
        match self {
            Role::Voice | Role::ShareSound => MediaKind::Audio,
            Role::Screen => MediaKind::Video,
        }
    }

    /// Part of a screen share: forwarded only while the sender shares, and only to its watchers.
    pub fn shared(self) -> bool {
        self != Role::Voice
    }
}

#[derive(Debug)]
pub(crate) struct Offer {
    pub sdp: SdpOffer,
    /// The offer had a video m-line, so the client can be offered others' screens.
    pub video: bool,
    /// The m-line of the client's share sound. A client with one can be offered others' share sound.
    pub sound: Option<Mid>,
    /// The offer had a data channel, for a gamepad.
    pub channel: bool,
}

/// A client needs one audio m-line (its voice) and may have one video m-line (its screen), and with that a second audio
/// m-line (the screen's sound). More would let one client make the SFU hold (and offer others) arbitrarily many tracks.
/// The two audio m-lines are told apart by their order in the offer, so each m-line of such an offer needs a mid of its own.
/// `game`: there may be one m-line for data channels too (`game.rs`).
pub(crate) fn parse(offer: &str, game: bool) -> Result<Offer, JoinError> {
    // Each m-line with its `a=mid`.
    let mut m_lines: Vec<(&str, Option<&str>)> = vec![];
    for line in offer.lines() {
        if line.starts_with("m=") {
            m_lines.push((line, None));
        } else if let (Some(mid), Some(last)) = (line.strip_prefix("a=mid:"), m_lines.last_mut()) {
            last.1.get_or_insert(mid.trim());
        }
    }
    let count = |kind: &str| m_lines.iter().filter(|(l, _)| l.starts_with(kind)).count();
    let (audio, video) = (count("m=audio "), count("m=video "));
    let shape = matches!((audio, video), (1, 0 | 1) | (2, 1));
    let channels = if game { count("m=application ") } else { 0 };
    if !shape || channels > 1 || m_lines.len() != audio + video + channels {
        return Err(JoinError::BadOffer(format!(
            "expected one audio and at most one video m-line, or two audio and one video, got {audio} audio and {video} \
             video of {} (first: {:?})",
            m_lines.len(),
            m_lines.first().map(|(l, _)| l)
        )));
    }
    let sound = if audio == 2 {
        let mids: Vec<&str> = m_lines.iter().filter_map(|(_, mid)| *mid).collect();
        let distinct = mids.iter().enumerate().all(|(i, m)| !mids[..i].contains(m));
        // `Mid` cuts a longer one short, and then two could be equal.
        if mids.len() != m_lines.len()
            || !distinct
            || mids.iter().any(|m| m.is_empty() || m.len() > 16)
        {
            return Err(JoinError::BadOffer(
                "each m-line of an offer with share sound needs a mid of its own".into(),
            ));
        }
        m_lines
            .iter()
            .filter(|(l, _)| l.starts_with("m=audio "))
            .nth(1)
            .and_then(|(_, mid)| mid.map(Mid::from))
    } else {
        None
    };
    let sdp = SdpOffer::from_sdp_string(offer).map_err(|e| JoinError::BadOffer(e.to_string()))?;
    Ok(Offer {
        sdp,
        video: video == 1,
        sound,
        channel: channels == 1,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;
    use str0m::Rtc;
    use str0m::media::Direction;

    fn offer(kinds: &[MediaKind]) -> String {
        let mut rtc = Rtc::builder().build(Instant::now());
        let mut change = rtc.sdp_api();
        for k in kinds {
            change.add_media(*k, Direction::SendOnly, None, None, None);
        }
        change.apply().unwrap().0.to_sdp_string()
    }

    const A: MediaKind = MediaKind::Audio;
    const V: MediaKind = MediaKind::Video;

    fn mids(sdp: &str) -> Vec<&str> {
        sdp.lines()
            .filter_map(|l| l.strip_prefix("a=mid:"))
            .collect()
    }

    #[test]
    fn the_second_audio_line_is_the_share_sound() {
        for (kinds, at) in [([A, V, A], 2), ([A, A, V], 1), ([V, A, A], 2)] {
            let sdp = offer(&kinds);
            let o = parse(&sdp, false).unwrap();
            assert!(o.video);
            assert_eq!(o.sound, Some(Mid::from(mids(&sdp)[at])), "{kinds:?}");
        }
        for kinds in [vec![A], vec![A, V], vec![V, A]] {
            assert_eq!(
                parse(&offer(&kinds), false).unwrap().sound,
                None,
                "{kinds:?}"
            );
        }
    }

    #[test]
    fn other_shapes_are_refused() {
        for kinds in [
            vec![V],
            vec![A, A],
            vec![A, A, A],
            vec![A, V, V],
            vec![A, A, A, V],
            vec![A, A, V, V],
        ] {
            let JoinError::BadOffer(why) = parse(&offer(&kinds), false).unwrap_err() else {
                panic!("{kinds:?}: not a bad offer");
            };
            assert!(why.starts_with("expected one audio"), "{kinds:?}: {why}");
        }
    }

    #[test]
    fn the_m_lines_need_mids_that_tell_them_apart() {
        let sdp = offer(&[A, V, A]);
        let m = mids(&sdp);
        let line = |mid: &str| format!("a=mid:{mid}\r\n");
        for bad in [
            sdp.replace(&line(m[2]), ""),
            sdp.replace(&line(m[2]), &line(m[0])),
            sdp.replace(&line(m[2]), &line(&"x".repeat(17))),
        ] {
            assert_ne!(bad, sdp);
            assert_eq!(
                parse(&bad, false).unwrap_err(),
                JoinError::BadOffer(
                    "each m-line of an offer with share sound needs a mid of its own".into()
                )
            );
        }
    }

    #[test]
    fn a_data_channel_only_where_games_are_on() {
        let mut rtc = Rtc::builder().build(Instant::now());
        let mut change = rtc.sdp_api();
        for k in [A, V, A] {
            change.add_media(k, Direction::SendOnly, None, None, None);
        }
        change.add_channel("pad".into());
        let sdp = change.apply().unwrap().0.to_sdp_string();
        let JoinError::BadOffer(why) = parse(&sdp, false).unwrap_err() else {
            panic!("not a bad offer");
        };
        assert!(why.starts_with("expected one audio"), "{why}");
        let o = parse(&sdp, true).unwrap();
        assert!(o.channel && o.video && o.sound == Some(Mid::from(mids(&sdp)[2])));
        assert!(!parse(&offer(&[A, V, A]), true).unwrap().channel);
        let app = &sdp[sdp.find("m=application").unwrap()..];
        let two = parse(&format!("{sdp}{app}"), true).unwrap_err();
        assert!(matches!(two, JoinError::BadOffer(_)), "{two:?}");
    }
}
