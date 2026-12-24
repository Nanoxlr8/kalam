use crate::types::{Frame, FRAME_SAMPLES};
use std::collections::VecDeque;
use std::time::Duration;

/// Cuts a stream of 16 kHz samples into exact 20 ms frames.
#[derive(Clone, Debug, Default)]
pub struct FrameSlicer {
    rest: Vec<i16>,
}

impl FrameSlicer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Calls `emit` for every frame that is now complete. What is left waits for the next call.
    pub fn push(&mut self, mut samples: &[i16], mut emit: impl FnMut(Frame)) {
        if !self.rest.is_empty() {
            let take = samples.len().min(FRAME_SAMPLES - self.rest.len());
            self.rest.extend_from_slice(&samples[..take]);
            samples = &samples[take..];
            if self.rest.len() < FRAME_SAMPLES {
                return;
            }
            emit(Frame::from(self.rest.as_slice()));
            self.rest.clear();
        }
        let whole = samples.chunks_exact(FRAME_SAMPLES);
        self.rest.extend_from_slice(whole.remainder());
        whole.for_each(|frame| emit(Frame::from(frame)));
    }

    /// End of the recording: the last, incomplete frame filled up with silence, so the final syllable is kept.
    pub fn finish(&mut self) -> Option<Frame> {
        if self.rest.is_empty() {
            return None;
        }
        self.rest.resize(FRAME_SAMPLES, 0);
        let last = Frame::from(self.rest.as_slice());
        self.rest.clear();
        Some(last)
    }
}

/// The last half second of a warm microphone, put in front of a recording so the first syllable is never lost (R28).
/// Lives in memory only.
#[derive(Clone, Debug, Default)]
pub struct PreRoll {
    frames: VecDeque<Frame>,
}

impl PreRoll {
    pub const LENGTH: Duration = Duration::from_millis(500);
    const FRAMES: usize = 25;

    pub fn new() -> Self {
        PreRoll { frames: VecDeque::with_capacity(Self::FRAMES) }
    }

    pub fn push(&mut self, frame: Frame) {
        if self.frames.len() == Self::FRAMES {
            self.frames.pop_front();
        }
        self.frames.push_back(frame);
    }

    /// Hands over what was heard, oldest first, and forgets it.
    pub fn take(&mut self) -> impl Iterator<Item = Frame> + '_ {
        self.frames.drain(..)
    }

    pub fn clear(&mut self) {
        self.frames.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ramp(len: usize) -> Vec<i16> {
        (0..len).map(|i| i as i16).collect()
    }

    #[test]
    fn frames_are_exact_and_lose_nothing_whatever_the_block_size() {
        let input = ramp(320 * 7 + 123);
        for block in [1, 2, 7, 160, 319, 320, 321, 480, 641, 5000] {
            let mut slicer = FrameSlicer::new();
            let mut frames = vec![];
            input.chunks(block).for_each(|b| slicer.push(b, |f| frames.push(f)));
            assert_eq!(frames.len(), 7, "block {block}");
            frames.extend(slicer.finish());
            assert!(frames.iter().all(|f| f.len() == FRAME_SAMPLES));
            let joined: Vec<i16> = frames.iter().flat_map(|f| f.iter().copied()).collect();
            assert_eq!(joined[..input.len()], input[..], "block {block}");
            assert!(joined[input.len()..].iter().all(|s| *s == 0));
        }
    }

    #[test]
    fn empty_input_makes_no_frames() {
        let mut slicer = FrameSlicer::new();
        slicer.push(&[], |_| panic!("no frame expected"));
        assert!(slicer.finish().is_none());
        slicer.push(&ramp(320), |f| assert_eq!(f.len(), 320));
        assert!(slicer.finish().is_none(), "nothing left over");
    }

    #[test]
    fn r28_pre_roll_keeps_only_the_last_half_second_in_order() {
        let mut ring = PreRoll::new();
        assert_eq!(PreRoll::LENGTH.as_millis() as usize, PreRoll::FRAMES * 20);
        for i in 0..100i16 {
            ring.push(Frame::from(vec![i; FRAME_SAMPLES]));
        }
        let kept: Vec<i16> = ring.take().map(|f| f[0]).collect();
        assert_eq!(kept, (75..100).collect::<Vec<i16>>());
        assert_eq!(ring.take().count(), 0, "handed over once");
        ring.push(Frame::from(vec![1; FRAME_SAMPLES]));
        ring.clear();
        assert_eq!(ring.take().count(), 0);
    }
}
