//! Moments that something waits for.

use std::time::{Duration, Instant};

pub fn after(wait: Duration) -> Instant {
    Instant::now() + wait
}

pub fn is_due(at: Instant) -> bool {
    at.saturating_duration_since(Instant::now()).is_zero()
}

/// What is done again and again, from when it is begun.
#[derive(Default)]
pub struct Beat(Option<Instant>);

impl Beat {
    /// The next time is at once.
    pub fn begin(&mut self, now: Instant) {
        self.0 = Some(now);
    }

    pub fn next(&self) -> Option<Instant> {
        self.0
    }

    /// Whether it is time. Then the next time is `every` later.
    pub fn is_now(&mut self, now: Instant, every: Duration) -> bool {
        let is_now = self.0.is_some_and(|next| next <= now);
        if is_now {
            self.0 = Some(now + every);
        }
        is_now
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_beat_comes_when_it_is_time_and_not_before() {
        let (began, step) = (Instant::now(), Duration::from_millis(20));
        let mut beat = Beat::default();
        assert!(!beat.is_now(began, step));
        beat.begin(began);
        assert!(beat.is_now(began, step));
        assert_eq!(beat.next(), Some(began + step));
        assert!(!beat.is_now(began + step / 2, step));
        // A late one moves those behind it.
        assert!(beat.is_now(began + step * 3, step));
        assert_eq!(beat.next(), Some(began + step * 4));
    }

    #[test]
    fn what_comes_later_is_not_due() {
        assert!(is_due(Instant::now()));
        assert!(!is_due(after(Duration::from_secs(100))));
    }
}
