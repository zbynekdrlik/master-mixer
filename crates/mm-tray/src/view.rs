//! How the mixer is, as an icon and a line.

use mm_state::Status;
use mm_state::words::{How, wrong};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Light {
    /// It plays, and nothing is wrong.
    Green,
    /// It plays, and something is not as it should be.
    Yellow,
    /// It should be heard and is not, or keeps the card from Ableton, or nobody knows.
    Red,
    /// It is switched off.
    Grey,
}

impl Light {
    fn colour(self) -> [u8; 3] {
        match self {
            Self::Green => [0x36, 0xd6, 0x7a],
            Self::Yellow => [0xf5, 0xa6, 0x23],
            Self::Red => [0xff, 0x47, 0x57],
            Self::Grey => [0x9a, 0x9a, 0xb4],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct View {
    pub light: Light,
    pub line: String,
}

/// What the menu offers to switch. What it means is in a line of its own behind it: one click too
/// many must not silence the hall.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Switch {
    pub words: &'static str,
    pub sure: &'static str,
    pub on: bool,
}

/// What is known of the mixer. One that does not answer may be silence in the hall, or still have
/// the card, and must not look like one that is switched off: unless it said so before.
#[derive(Debug, Default)]
pub struct Watch {
    last: Option<How>,
}

impl Watch {
    /// Before it was asked.
    #[must_use]
    pub fn first() -> View {
        View {
            light: Light::Grey,
            line: "master-mixer".into(),
        }
    }

    /// What is shown for `status`; `None` when the mixer does not answer.
    pub fn view(&mut self, status: Option<&Status>) -> View {
        let Some(status) = status else {
            let (light, more) = match self.last {
                Some(How::Off) => (Light::Grey, ", a bol vypnutý"),
                _ => (Light::Red, ""),
            };
            let line = format!("master-mixer: neodpovedá{more}");
            return View { light, line };
        };
        let how = How::of(status);
        self.last = Some(how);
        let is_well = wrong(status).is_empty();
        let light = match how {
            How::Plays if is_well => Light::Green,
            How::Plays => Light::Yellow,
            How::Silent | How::Stuck => Light::Red,
            How::Ends | How::Off => Light::Grey,
        };
        let more = if is_well { "" } else { ", pozri stránku" };
        let line = format!("master-mixer {}: {}{more}", status.version, how.short());
        View { light, line }
    }
}

/// Nothing while it does not answer, or is at it already.
#[must_use]
pub fn switch(status: Option<&Status>) -> Option<Switch> {
    Some(match How::of(status?) {
        How::Plays | How::Silent => Switch {
            words: "Vypnúť mixer",
            sure: "Áno, hala stíchne",
            on: false,
        },
        How::Off => Switch {
            words: "Zapnúť mixer",
            sure: "Áno, master Ableton je zatvorený",
            on: true,
        },
        How::Stuck => Switch {
            words: "Vypnúť mixer znova",
            sure: "Áno, uvoľniť zvukovú kartu",
            on: false,
        },
        How::Ends => return None,
    })
}

/// The icon is as wide and high as this.
pub const SIZE: u32 = 32;

/// The colour of the pixel at `x` and `y` from the top left: an M in the light's colour.
#[must_use]
pub fn picture(light: Light, x: u32, y: u32) -> Option<[u8; 3]> {
    let is_leg = (4..28).contains(&y) && ((3..8).contains(&x) || (24..29).contains(&x));
    // The two strokes meet in the middle of the letter.
    let down = x.min(SIZE - 1 - x);
    let is_stroke = (8..16).contains(&down) && (down..down + 6).contains(&(y + 4));
    (is_leg || is_stroke).then(|| light.colour())
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use mm_state::because;

    use super::*;

    fn status(on: bool, plays: bool, crashes: u64) -> Status {
        Status {
            version: "1.2.3".into(),
            on,
            plays,
            because: (!on && !plays).then(|| because::OFF.into()),
            passed_by: BTreeSet::new(),
            unasked: BTreeSet::new(),
            unset: BTreeSet::new(),
            unsaved: None,
            unused_network: None,
            settings: mm_state::Begun::default(),
            crashes,
            counts: None,
        }
    }

    #[test]
    fn the_light_and_the_line_say_how_it_is() {
        let mut watch = Watch::default();
        // It may have been on before the computer was started.
        assert_eq!(watch.view(None).light, Light::Red);
        for (is, light, line) in [
            ((true, true, 0), Light::Green, "hrá"),
            ((true, true, 1), Light::Yellow, "hrá, pozri stránku"),
            ((true, false, 0), Light::Red, "nehrá"),
            ((true, false, 1), Light::Red, "nehrá, pozri stránku"),
            ((false, true, 0), Light::Grey, "vypína sa"),
            ((false, false, 0), Light::Grey, "vypnutý"),
        ] {
            let (on, plays, crashes) = is;
            let line = format!("master-mixer 1.2.3: {line}");
            let shown = watch.view(Some(&status(on, plays, crashes)));
            assert_eq!(shown, View { light, line }, "{is:?}");
            // Only one that has ended its sound is nothing for the hall when it goes.
            let light = if on || plays { Light::Red } else { Light::Grey };
            assert_eq!(watch.view(None).light, light, "{is:?}");
        }
        let mut stuck = status(false, false, 0);
        stuck.because = Some(because::STUCK.into());
        assert_eq!(watch.view(Some(&stuck)).light, Light::Red);
        assert_eq!(watch.view(None).light, Light::Red);
    }

    #[test]
    fn what_is_offered_to_switch_is_what_it_says() {
        let offered = |on, plays, why: Option<&str>| {
            let because = why.map(str::to_owned);
            let status = Status {
                because,
                ..status(on, plays, 0)
            };
            switch(Some(&status)).map(|switch| (switch.words, switch.sure, switch.on))
        };
        let off = Some(("Vypnúť mixer", "Áno, hala stíchne", false));
        assert_eq!(offered(true, true, None), off);
        assert_eq!(offered(true, false, Some("no card")), off);
        let on = ("Zapnúť mixer", "Áno, master Ableton je zatvorený", true);
        assert_eq!(offered(false, false, Some(because::OFF)), Some(on));
        let again = offered(false, false, Some(because::STUCK));
        assert!(again.is_some_and(|(words, _, on)| words.contains("znova") && !on));
        assert_eq!(offered(false, true, None), None);
        assert_eq!(switch(None), None);
    }

    #[test]
    fn the_picture_is_an_m_in_the_light_s_colour() {
        let lights = [Light::Green, Light::Yellow, Light::Red, Light::Grey];
        assert_eq!(BTreeMap::from(lights.map(|l| (l.colour(), l))).len(), 4);
        let row = |y| -> String {
            let pixels = (0..SIZE).map(|x| picture(Light::Red, x, y));
            pixels
                .map(|p| if p.is_some() { '#' } else { '.' })
                .collect()
        };
        assert_eq!(row(3), "................................");
        assert_eq!(row(4), "...######..............######...");
        assert_eq!(row(9), "...###########....###########...");
        assert_eq!(row(14), "...#####.....######.....#####...");
        assert_eq!(row(17), "...#####................#####...");
        assert_eq!(row(27), "...#####................#####...");
        assert_eq!(row(28), "................................");
        assert_eq!(picture(Light::Red, 4, 5), Some(Light::Red.colour()));
    }
}
