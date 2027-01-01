//! Hands out the blocks no faster than they are heard.

use std::time::{Duration, Instant};

/// A sleep ends a moment too late, and so much is made up for. What was missed
/// beyond that is not: nobody hears a file, and blocks in a hurry are what a
/// plug-in that computes beside the sound cannot follow.
const MADE_UP: Duration = Duration::from_millis(10);

pub struct Pace {
    block: Duration,
    due: Instant,
}

impl Pace {
    /// For blocks of this time; of no time when nobody has to wait.
    pub fn new(block: Duration) -> Self {
        Self {
            block,
            due: Instant::now(),
        }
    }

    /// Returns when the next block is due.
    pub fn wait(&mut self) {
        let now = Instant::now();
        std::thread::sleep(self.due.saturating_duration_since(now));
        let missed = now.saturating_duration_since(self.due);
        self.due += missed.saturating_sub(MADE_UP) + self.block;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BLOCK: Duration = Duration::from_millis(2);

    fn forty(pace: &mut Pace) {
        (0..40).for_each(|_| pace.wait());
    }

    #[test]
    fn a_block_waits_for_the_one_before_to_be_heard() {
        let began = Instant::now();
        // The first one is due at once.
        forty(&mut Pace::new(BLOCK));
        assert!(began.elapsed() >= 39 * BLOCK);
    }

    #[test]
    fn what_was_missed_is_not_hurried_after() {
        let mut pace = Pace::new(BLOCK);
        pace.wait();
        std::thread::sleep(60 * BLOCK);
        let began = Instant::now();
        forty(&mut pace);
        assert!(began.elapsed() >= 30 * BLOCK);
    }
}
