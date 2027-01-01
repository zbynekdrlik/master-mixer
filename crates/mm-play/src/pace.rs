//! Hands out the blocks no faster than they are heard.

use std::time::{Duration, Instant};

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
        std::thread::sleep(self.due.saturating_duration_since(Instant::now()));
        self.due += self.block;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BLOCK: Duration = Duration::from_millis(2);

    /// How long 40 blocks take.
    fn forty(pace: &mut Pace) -> Duration {
        let began = Instant::now();
        (0..40).for_each(|_| pace.wait());
        began.elapsed()
    }

    #[test]
    fn a_block_waits_for_the_one_before_to_be_heard() {
        // The first one is due at once.
        assert!(forty(&mut Pace::new(BLOCK)) >= 39 * BLOCK);
    }

    #[test]
    fn what_was_missed_is_not_hurried_after() {
        let mut pace = Pace::new(BLOCK);
        pace.wait();
        std::thread::sleep(60 * BLOCK);
        assert!(forty(&mut pace) >= 30 * BLOCK);
    }
}
