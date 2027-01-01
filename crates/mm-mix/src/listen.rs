//! The sound of places, for a thread beside the one with the sound.

use astack_graph::{Change, Ears, Layout, ListenerId, StripId};
use mm_site::Place;

/// Where the loudness of each strip is measured.
pub const LOUDNESS: [Place; 2] = [Place::BeforeFader, Place::AfterMute];
/// So many places can be listened to at once, whatever they are.
pub const SOUNDS: usize = 8;
/// How long the sound waits for whoever listens.
const WAITS_MS: u32 = 200;

/// The half of whoever listens. It has to take the sound as it comes.
pub struct Listeners {
    /// The sound at each place of [`LOUDNESS`] of the first strip, then of the next.
    pub loudness: Vec<Ears>,
    /// What [`Controls::listen`](crate::Controls::listen) gives them.
    pub sounds: Vec<Ears>,
}

/// Makes them, and what turns their ears.
pub(crate) struct Listening {
    pub listeners: Listeners,
    loudness: Vec<(ListenerId, StripId, Place)>,
    pub sounds: Vec<ListenerId>,
}

impl Listening {
    pub fn new(layout: &mut Layout, rate: u32, strips: impl Iterator<Item = StripId>) -> Self {
        let frames = (rate * WAITS_MS / 1000) as usize;
        let places = strips.flat_map(|strip| LOUDNESS.map(|place| (strip, place)));
        let (mut loudness, mut ears) = (Vec::new(), Vec::new());
        for (strip, place) in places {
            let (id, far) = layout.listener(frames);
            loudness.push((id, strip, place));
            ears.push(far);
        }
        let sounds = (0..SOUNDS).map(|_| layout.listener(frames));
        let (ids, sounds) = sounds.unzip();
        Self {
            listeners: Listeners {
                loudness: ears,
                sounds,
            },
            loudness,
            sounds: ids,
        }
    }

    pub fn begin<'a>(&self, change: Change<'a>) -> Change<'a> {
        let all = self.loudness.iter();
        all.fold(change, |change, (listener, strip, place)| {
            change.listen(*listener, fixed(place).map(|place| strip.at(place)))
        })
    }
}

/// A place that every strip has. `None` for one behind a device.
pub(crate) fn fixed(place: &Place) -> Option<astack_graph::Place> {
    match place {
        Place::In => Some(astack_graph::Place::In),
        Place::Behind(_) => None,
        Place::BeforeFader => Some(astack_graph::Place::BeforeFader),
        Place::AfterFader => Some(astack_graph::Place::AfterFader),
        Place::AfterMute => Some(astack_graph::Place::AfterMute),
    }
}
