//! How long the mixer has for a block, and how long it takes. What the card's driver does
//! with a block before and after that is not in it.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// Into how many parts a block's time is divided. What is over it is one more.
const PARTS: usize = 40;

/// Counted by the card's thread, which neither waits nor asks for memory, and read by
/// another one.
#[derive(Clone)]
pub(crate) struct Takes(Arc<Counted>);

struct Counted {
    block: Duration,
    parts: [AtomicU64; PARTS + 1],
    /// Since the last look, and since the start, in nanoseconds.
    newest: AtomicU64,
    longest: AtomicU64,
}

/// How long the blocks took since the last look, in microseconds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Took {
    pub blocks: u64,
    /// Half of them took no longer, and 999 of 1000: the end of the part in which that
    /// one is.
    pub half_us: u64,
    pub most_us: u64,
    pub longest_us: u64,
}

impl Takes {
    pub fn new(rate: u32, block: usize) -> Self {
        Self(Arc::new(Counted {
            block: Duration::from_secs_f64(block as f64 / f64::from(rate)),
            parts: std::array::from_fn(|_| AtomicU64::new(0)),
            newest: AtomicU64::new(0),
            longest: AtomicU64::new(0),
        }))
    }

    pub fn took(&self, long: Duration) {
        let part = long.as_secs_f64() / self.0.block.as_secs_f64() * PARTS as f64;
        // What is over it is in the last one.
        self.0.parts[(part as usize).min(PARTS)].fetch_add(1, Ordering::Relaxed);
        let long = long.as_nanos() as u64;
        self.0.newest.fetch_max(long, Ordering::Relaxed);
        self.0.longest.fetch_max(long, Ordering::Relaxed);
    }

    /// Since the start.
    pub fn longest_us(&self) -> u64 {
        self.0.longest.load(Ordering::Relaxed) / 1000
    }

    /// Begins to count anew.
    pub fn look(&self) -> Took {
        let parts = (self.0.parts)
            .each_ref()
            .map(|part| part.swap(0, Ordering::Relaxed));
        let longest_us = self.0.newest.swap(0, Ordering::Relaxed) / 1000;
        let blocks = parts.iter().sum::<u64>();
        // None of them took longer than the longest.
        let within = |of_1000: u64| {
            let wanted = (blocks * of_1000).div_ceil(1000);
            let mut sum = 0;
            let part = parts.iter().position(|part| {
                sum += part;
                sum >= wanted
            });
            match part {
                Some(part) if part < PARTS => {
                    let end = self.0.block.as_micros() as u64 * (part as u64 + 1);
                    (end / PARTS as u64).min(longest_us)
                }
                // Nobody knows more of those that were over the time.
                _ => longest_us,
            }
        };
        Took {
            blocks,
            half_us: within(500),
            most_us: within(999),
            longest_us,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_most_blocks_took_and_the_longest_are_told() {
        // A block is 1333 µs, and a part of it 33.3 µs.
        let takes = Takes::new(96_000, 128);
        assert_eq!(takes.look(), Took::default());
        for (blocks, us) in [(600, 300), (398, 700), (1, 1000), (1, 1500)] {
            for _ in 0..blocks {
                takes.took(Duration::from_micros(us));
            }
        }
        let wanted = Took {
            blocks: 1000,
            half_us: 333,
            most_us: 1033,
            longest_us: 1500,
        };
        assert_eq!(takes.look(), wanted);
        // What was is not counted again, but for the longest since the start.
        takes.took(Duration::from_micros(10));
        let wanted = Took {
            blocks: 1,
            half_us: 10,
            most_us: 10,
            longest_us: 10,
        };
        assert_eq!(takes.look(), wanted);
        assert_eq!(takes.longest_us(), 1500);
        // One in a hundred is over the time of a block.
        for (blocks, us) in [(99, 400), (1, 5000)] {
            for _ in 0..blocks {
                takes.took(Duration::from_micros(us));
            }
        }
        let wanted = Took {
            blocks: 100,
            half_us: 433,
            most_us: 5000,
            longest_us: 5000,
        };
        assert_eq!(takes.look(), wanted);
    }
}
