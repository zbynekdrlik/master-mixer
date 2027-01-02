//! How a filter is to be set, from whoever sets it to its own thread.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use dfb_mic::channel::Channel;
use mm_mix::Filter;
use mm_settings::DfbSettings;

/// Each word stands for itself, so the thread may see one of them a block before another.
#[derive(Debug)]
pub(crate) struct Wanted {
    on: AtomicBool,
    is_muted: AtomicBool,
    quieter_there: AtomicBool,
    /// The bits of milliseconds.
    pa_after: AtomicU32,
}

impl Wanted {
    pub fn new(filter: &Filter) -> Self {
        let wanted = Self {
            on: AtomicBool::default(),
            is_muted: AtomicBool::new(filter.is_muted),
            quieter_there: AtomicBool::default(),
            pa_after: AtomicU32::default(),
        };
        wanted.set(&filter.set, filter.on);
        wanted
    }

    pub fn set(&self, set: &DfbSettings, on: bool) {
        let after = (set.pa_after_ms as f32).to_bits();
        self.pa_after.store(after, Ordering::Relaxed);
        (self.quieter_there).store(set.quieter_there, Ordering::Relaxed);
        self.on.store(on, Ordering::Relaxed);
    }

    pub fn mute(&self, is_muted: bool) {
        self.is_muted.store(is_muted, Ordering::Relaxed);
    }

    /// In the filter's thread. While its network gives no sound the microphone goes out
    /// `lower_db` quieter.
    pub fn tell(&self, channel: &mut Channel, lower_db: f32) {
        let is = |word: &AtomicBool| word.load(Ordering::Relaxed);
        // Off, the microphone is as loud as it came in: its gate does the filter's work then.
        let amount = if is(&self.on) { 1.0 } else { 0.0 };
        channel.set(amount, false, lower_db);
        channel.heard_after(f32::from_bits(self.pa_after.load(Ordering::Relaxed)));
        channel.quieter_there(is(&self.quieter_there));
        channel.mute(is(&self.is_muted));
    }
}
