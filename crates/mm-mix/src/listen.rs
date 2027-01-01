//! The sound of places, for a thread beside the one with the sound.

use astack_graph::{Change, Ears, Layout, ListenerId, StripId};
use mm_site::{Place, Tap};

/// Where the loudness of each strip is measured.
pub const LOUDNESS: [Place; 2] = [Place::BeforeFader, Place::AfterMute];
/// Where each strip can be heard.
pub const SOUNDS: [Place; 4] = [
    Place::In,
    Place::BeforeFader,
    Place::AfterFader,
    Place::AfterMute,
];
/// How long the sound waits for whoever listens.
const WAITS_MS: u32 = 200;

/// The half of whoever listens. It has to take the sound as it comes.
pub struct Listeners {
    /// The sound at each place of [`LOUDNESS`] of the first strip, then of the next.
    pub loudness: Vec<Ears>,
    /// The same for [`SOUNDS`]. Each one hears its place and no other, and only as long
    /// as [`Controls::listen`](crate::Controls::listen) wants it.
    pub sounds: Vec<(Tap, Ears)>,
}

/// Makes them, and what turns their ears.
pub(crate) struct Listening {
    pub listeners: Listeners,
    loudness: Vec<Listener>,
    pub sounds: Vec<Listener>,
}

/// The near end of one, and the place it is for.
pub(crate) struct Listener {
    pub id: ListenerId,
    pub at: astack_graph::Tap,
}

impl Listening {
    /// Of each strip its id in the set-up file and the one in the graph.
    pub fn new(layout: &mut Layout, rate: u32, strips: &[(&str, StripId)]) -> Self {
        let frames = (rate * WAITS_MS / 1000) as usize;
        let mut all = |places: &[Place]| -> (Vec<Listener>, Vec<(Tap, Ears)>) {
            let places = strips.iter().flat_map(|strip| {
                let fixed = |place: &Place| Some((*strip, place.clone(), fixed(place)?));
                places.iter().filter_map(fixed).collect::<Vec<_>>()
            });
            let listeners = places.map(|((name, strip), place, at)| {
                let (id, ears) = layout.listener(frames);
                let tap = Tap {
                    strip: name.to_owned(),
                    place,
                };
                let at = strip.at(at);
                (Listener { id, at }, (tap, ears))
            });
            listeners.unzip()
        };
        let (loudness, loud) = all(&LOUDNESS);
        let (sounds, ears) = all(&SOUNDS);
        Self {
            listeners: Listeners {
                loudness: loud.into_iter().map(|(_, ears)| ears).collect(),
                sounds: ears,
            },
            loudness,
            sounds,
        }
    }

    pub fn begin<'a>(&self, change: Change<'a>) -> Change<'a> {
        (self.loudness.iter()).fold(change, |change, listener| {
            change.listen(listener.id, Some(listener.at))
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
