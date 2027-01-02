//! dfb's filter on the microphones of the mixer, each in a thread of its own beside the
//! sound. They share the weights of one network, which is why they are no processes.
//!
//! The mixer says which of them it needs ([`Plan::filters`](mm_mix::Plan::filters)), [`open`]
//! makes them, and [`Filters`] is how they are set and looked at from then on. The graph knows
//! nothing of either.

#![cfg_attr(not(test), deny(clippy::indexing_slicing))]

mod microphone;
mod wanted;

use std::path::Path;
use std::sync::Arc;

use astack_beside::{Aside, AsideError, Look, Rank, Seat};
use dfb_mic::again::Again;
use dfb_mic::beside::Beside;
use dfb_mic::channel::{Channel, UnknownRate};
use dfb_mic::{Network, watch, weights};
use mm_mix::Filter;
use mm_settings::{Change, Values, What};

use microphone::Microphone;
use wanted::Wanted;

/// Why there is no filter.
#[derive(Debug, thiserror::Error)]
pub enum FilterError {
    #[error("{0}: {1}")]
    Rate(String, UnknownRate),
    #[error("{0}: {1}")]
    Thread(String, std::io::Error),
    #[error("{0}: {1}")]
    Beside(String, AsideError),
}

/// Looks after the filters; without it they no longer learn the hall.
#[derive(Default)]
pub struct Filters {
    all: Vec<Kept>,
}

struct Kept {
    /// What it is called in the log.
    name: String,
    strip: String,
    device: String,
    wanted: Arc<Wanted>,
    does: Arc<watch::Watch>,
    thread: astack_beside::Watch,
    /// How that stood at the last look.
    seen: Look,
    again: Again,
    /// It ends with this.
    _search: Beside,
}

/// What a filter does now.
#[derive(Clone, Debug, PartialEq)]
pub struct Does<'a> {
    pub strip: &'a str,
    pub device: &'a str,
    /// `off`, `waits` for sound of the loudspeakers, `looks` for the way through the hall, or
    /// `knows` it. Only then it takes something away.
    pub word: String,
    /// How much quieter the microphone goes out than it came in.
    pub takes_db: f32,
    /// Why the sound went past it since the last look.
    pub past: Option<String>,
    /// It broke down, and the sound goes past it until it is made anew.
    pub is_gone: bool,
}

/// The network in `folder`, or dfb's own when there is none.
fn network(folder: &Path) -> Network {
    let (network, which) = weights::network(Some(folder));
    tracing::info!(which, "dfb's network");
    network
}

/// Makes the filters, with everything set before their first block, which has up to `block`
/// frames. The hall's own network, `voice.dfnn`, may lie in `folder`.
///
/// # Errors
///
/// Fails at a rate that dfb does not know, when there is no thread to be had, and for
/// processors that a thread cannot have.
pub fn open(
    filters: &[Filter],
    (rate, block): (u32, usize),
    folder: &Path,
) -> Result<(Vec<Aside>, Filters), FilterError> {
    let mut all = Filters::default();
    let mut asides = Vec::new();
    if filters.is_empty() {
        return Ok((asides, all));
    }
    let network = network(folder);
    for filter in filters {
        let name = filter.to_string();
        let does = Arc::new(watch::Watch::default());
        let mut channel = Channel::new(rate as f32, network.clone(), Arc::clone(&does))
            .map_err(|error| FilterError::Rate(name.clone(), error))?;
        let search = channel.beside();
        let search = search.map_err(|error| FilterError::Thread(name.clone(), error))?;
        let wanted = Arc::new(Wanted::new(filter));
        let microphone = Microphone::new(channel, Arc::clone(&wanted), filter.without_db, block);
        let seat = Seat {
            processors: (!filter.processors.is_empty()).then(|| filter.processors.clone()),
            rank: Rank::Sound,
        };
        let (mut aside, thread) = Aside::new(microphone, rate, block, &seat)
            .map_err(|error| FilterError::Beside(name.clone(), error))?;
        aside.stand_in_at(astack_core::setting::gain(filter.without_db));
        let seen = thread.look();
        if let Some(why) = &seen.refused {
            tracing::warn!(filter = name, why, "its thread has not the rank of sound");
        }
        asides.push(aside);
        all.all.push(Kept {
            name,
            strip: filter.strip.clone(),
            device: filter.device.clone(),
            wanted,
            does,
            thread,
            seen,
            again: Again::default(),
            _search: search,
        });
    }
    Ok((asides, all))
}

impl Filters {
    /// Takes of these changes what is for a filter: its own settings, and whether its strip
    /// is muted.
    pub fn change(&self, changes: &[Change]) {
        for change in changes {
            let mut of = self.all.iter().filter(|kept| kept.strip == change.strip);
            match &change.what {
                What::Muted(is_muted) => of.for_each(|kept| kept.wanted.mute(*is_muted)),
                What::Device { id, set } => {
                    if let (Some(kept), Values::Dfb(values)) =
                        (of.find(|kept| kept.device == *id), &set.values)
                    {
                        kept.wanted.set(values, set.on);
                    }
                }
                _ => {}
            }
        }
    }

    /// What each does, and what it did since the last call. About once a second.
    pub fn look(&mut self) -> impl Iterator<Item = Does<'_>> {
        self.all.iter_mut().map(|kept| {
            let moment = kept.does.moment();
            let now = kept.thread.look();
            let before = std::mem::replace(&mut kept.seen, now);
            let past = past(&before, &kept.seen);
            if kept.seen.panic != before.panic {
                tracing::error!(filter = kept.name, panic = kept.seen.panic, "it broke down");
            }
            let fault =
                || (moment.faults > 0).then(|| "it heard or made what is no sound".to_owned());
            Does {
                strip: &kept.strip,
                device: &kept.device,
                word: moment.state().to_string(),
                takes_db: moment.takes_db(),
                past: past.or_else(fault),
                is_gone: kept.seen.panic.is_some(),
            }
        })
    }

    /// What the log is to be told of them since the last time, in dfb's own words, by which
    /// it is judged. About every ten seconds: dfb counts in looks as long as that. Those that
    /// had nothing to do say nothing.
    pub fn report(&mut self) -> Vec<String> {
        let mut lines = Vec::new();
        for kept in &mut self.all {
            let name = &kept.name;
            let report = kept.does.read();
            lines.extend((kept.again.look(&report)).map(|again| format!("{name}: {again}")));
            let troubles = std::iter::from_fn(|| kept.does.take_trouble());
            lines.extend(troubles.map(|trouble| format!("{name}: {trouble}")));
            if report.steps > 0 && report.slept.is_none_or(|share| share < ASLEEP) {
                let Look {
                    blocks,
                    dry,
                    missed,
                    ..
                } = kept.seen;
                lines.push(format!(
                    "{name}: {report}; of {blocks} blocks since the start {dry} went past it, \
                     {missed} of them as it was late"
                ));
            }
        }
        lines
    }

    /// What kept a filter from being heard in some block since they were made.
    #[must_use]
    pub fn problems(&self) -> Vec<String> {
        let all = self.all.iter().filter_map(|kept| {
            let why = past(&Look::default(), &kept.thread.look())?;
            Some(format!("{}: {why}", kept.name))
        });
        all.collect()
    }
}

/// Of ten seconds in which this share was slept through there is nothing to tell.
const ASLEEP: f32 = 0.999;

/// Why the sound went past a filter between two looks. Blocks after the start and after a
/// switch are dry too, and no fault.
fn past(before: &Look, now: &Look) -> Option<String> {
    let blocks = |now: u64, before: u64| (now > before).then(|| now - before);
    let missed = blocks(now.missed, before.missed);
    let missed = missed.map(|blocks| format!("it was late (blocks: {blocks})"));
    let unusable = || {
        let blocks = blocks(now.unusable, before.unusable)?;
        Some(format!(
            "what came out of it was no sound (blocks: {blocks})"
        ))
    };
    let panic = now
        .panic
        .as_ref()
        .map(|words| format!("it broke down: {words}"));
    panic.or_else(unusable).or(missed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn why_the_sound_went_past_it_is_told_once() {
        let before = Look {
            blocks: 100,
            dry: 20,
            missed: 3,
            unusable: 1,
            ..Look::default()
        };
        // After a switch it is dry too.
        let well = Look {
            blocks: 200,
            dry: 30,
            ..before.clone()
        };
        assert_eq!(past(&before, &well), None);
        let late = Look {
            missed: 5,
            ..well.clone()
        };
        let told = |now: &Look| past(&before, now).unwrap_or_default();
        assert_eq!(told(&late), "it was late (blocks: 2)");
        let broken = Look {
            unusable: 4,
            ..late
        };
        assert_eq!(
            told(&broken),
            "what came out of it was no sound (blocks: 3)"
        );
        let gone = Look {
            panic: Some("no such bin".into()),
            ..broken
        };
        assert_eq!(told(&gone), "it broke down: no such bin");
        // It stays so.
        assert_eq!(past(&gone, &gone), Some(told(&gone)));
    }
}
