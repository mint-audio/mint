//! A download travels as frames: one byte that says what it is, the length of what follows as four
//! bytes (big endian), then that many bytes.

use bytes::{Buf, Bytes, BytesMut};

const HEAD: usize = 5;
/// Upper bound for what one frame carries.
pub(crate) const MAX_FRAME: usize = 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub(crate) enum Kind {
    /// Nothing new, still working.
    Alive = 0,
    Progress = 1,
    /// The next bytes of the audio, or of a video's picture.
    First = 2,
    /// The next bytes of a video's soundtrack.
    Second = 3,
    Done = 4,
    Failed = 5,
}

impl Kind {
    fn of(byte: u8) -> Option<Self> {
        use Kind::*;
        [Alive, Progress, First, Second, Done, Failed]
            .into_iter()
            .find(|kind| *kind as u8 == byte)
    }
}

pub(crate) fn frame(kind: Kind, payload: &[u8]) -> Bytes {
    debug_assert!(payload.len() <= MAX_FRAME);
    let mut bytes = Vec::with_capacity(HEAD + payload.len());
    bytes.push(kind as u8);
    bytes.extend((payload.len() as u32).to_be_bytes());
    bytes.extend(payload);
    bytes.into()
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct Garbage;

/// Puts frames back together from pieces cut anywhere.
#[derive(Default)]
pub(crate) struct Frames(BytesMut);

impl Frames {
    pub(crate) fn push(&mut self, piece: &[u8]) {
        self.0.extend_from_slice(piece);
    }

    /// The next whole frame, or None until more has arrived.
    pub(crate) fn next(&mut self) -> Result<Option<(Kind, Bytes)>, Garbage> {
        let Some((&first, rest)) = self.0.split_first() else {
            return Ok(None);
        };
        let kind = Kind::of(first).ok_or(Garbage)?;
        let Some(length) = rest.first_chunk::<4>() else {
            return Ok(None);
        };
        let length = u32::from_be_bytes(*length) as usize;
        if length > MAX_FRAME {
            return Err(Garbage);
        }
        if self.0.len() < HEAD + length {
            return Ok(None);
        }
        self.0.advance(HEAD);
        Ok(Some((kind, self.0.split_to(length).freeze())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_survive_being_cut_anywhere() {
        let sent = [
            (Kind::Alive, vec![]),
            (Kind::Progress, b"{}".to_vec()),
            (Kind::First, (0..=255).collect::<Vec<u8>>()),
            (Kind::Second, vec![7]),
            (Kind::Done, vec![]),
            (Kind::Failed, vec![1, 2, 3]),
        ];
        let stream: Vec<u8> = sent.iter().flat_map(|(kind, data)| frame(*kind, data)).collect();
        for size in [1, 2, 3, 4, 5, 6, 7, 64, stream.len()] {
            let mut frames = Frames::default();
            let mut arrived = Vec::new();
            for piece in stream.chunks(size) {
                frames.push(piece);
                while let Some((kind, data)) = frames.next().unwrap() {
                    arrived.push((kind, data.to_vec()));
                }
            }
            assert_eq!(arrived, sent, "pieces of {size}");
        }
    }

    #[test]
    fn a_cut_frame_waits_and_nonsense_is_refused() {
        let whole = frame(Kind::First, b"abc");
        for end in 0..whole.len() {
            let mut frames = Frames::default();
            frames.push(&whole[..end]);
            assert_eq!(frames.next(), Ok(None));
        }
        let mut large = vec![Kind::First as u8];
        large.extend((MAX_FRAME as u32 + 1).to_be_bytes());
        for garbage in [b"<html>".to_vec(), large] {
            let mut frames = Frames::default();
            frames.push(&garbage);
            assert_eq!(frames.next(), Err(Garbage));
        }
        let mut full = Frames::default();
        full.push(&frame(Kind::First, &vec![1; MAX_FRAME]));
        assert_eq!(full.next().unwrap().unwrap().1.len(), MAX_FRAME);
    }
}
