//! How long it plays, counted in blocks.

use std::time::Duration;

/// So long it plays silence first, which is not written: what fades when a mixer
/// starts has come to rest by then, and the first sound is heard as it is set.
const SILENCE_MS: u64 = 50;
/// As many as a WAV file of one channel holds: it counts its bytes in 32 bits, and
/// the head of ours has 68.
const MOST_FRAMES: u64 = (u32::MAX as u64 - 100) / 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Length {
    pub silence: u64,
    pub sound: u64,
}

impl Length {
    /// For sound of so many frames and a tail in seconds behind it. `None` when that
    /// is more than a file holds.
    pub fn new(rate: u32, block: usize, frames: u64, tail: u32) -> Option<Self> {
        let blocks = |frames: u64| frames.div_ceil(block as u64);
        let sound = blocks(frames + u64::from(tail) * u64::from(rate));
        let holds = sound * block as u64 <= MOST_FRAMES;
        holds.then(|| Self {
            silence: blocks(u64::from(rate) * SILENCE_MS / 1000),
            sound,
        })
    }

    pub fn all(self) -> u64 {
        self.silence + self.sound
    }
}

/// How long a block is heard.
pub fn time(rate: u32, block: usize) -> Duration {
    Duration::from_secs_f64(block as f64 / f64::from(rate))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_begun_is_a_whole_block() {
        let length = Length::new(96_000, 128, 381, 1);
        // 4800 frames of silence, and 381 of sound with 96000 behind them.
        let (silence, sound) = (38, 753);
        assert_eq!(length, Some(Length { silence, sound }));
        assert_eq!(length.map(Length::all), Some(791));
    }

    #[test]
    fn it_is_not_more_than_a_file_holds() {
        let fits = |frames, tail| Length::new(96_000, 16, frames, tail).is_some();
        let most = MOST_FRAMES / 16 * 16;
        assert!(fits(most, 0) && !fits(most + 1, 0));
        assert!(fits(most - 96_000, 1) && !fits(most - 95_999, 1));
        // To the last frame, where a block fits exactly.
        assert!(Length::new(96_000, 1, MOST_FRAMES, 0).is_some());
        assert!(Length::new(96_000, 1, MOST_FRAMES + 1, 0).is_none());
        // With the head of a file of ours, in bytes, and ten more do not fit.
        let bytes = |frames| frames * 4 + 68;
        assert!(bytes(MOST_FRAMES) <= u64::from(u32::MAX));
        assert!(bytes(MOST_FRAMES + 10) > u64::from(u32::MAX));
    }

    #[test]
    fn a_block_has_its_time() {
        assert_eq!(time(96_000, 192), Duration::from_millis(2));
    }
}
