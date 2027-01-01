//! Moments that something waits for.

use std::time::{Duration, Instant};

pub fn after(wait: Duration) -> Instant {
    Instant::now() + wait
}

pub fn is_due(at: Instant) -> bool {
    at.saturating_duration_since(Instant::now()).is_zero()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_comes_later_is_not_due() {
        assert!(is_due(Instant::now()));
        assert!(!is_due(after(Duration::from_secs(100))));
    }
}
