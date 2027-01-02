//! How the mixer is, as an icon and a line.

use mm_state::Status;
use mm_state::words::{How, wrong};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Light {
    /// It plays, and nothing is wrong.
    Green,
    /// It plays, and something is not as it should be.
    Yellow,
    /// It is switched on and not heard.
    Red,
    /// It is switched off, or does not answer.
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

/// What is shown for `status`; `None` when the mixer does not answer.
#[must_use]
pub fn view(status: Option<&Status>) -> View {
    let Some(status) = status else {
        return View {
            light: Light::Grey,
            line: "master-mixer: neodpovedá".into(),
        };
    };
    let how = How::of(status);
    let is_well = wrong(status).is_empty();
    let light = match how {
        How::Plays if is_well => Light::Green,
        How::Plays => Light::Yellow,
        How::Silent => Light::Red,
        How::Off => Light::Grey,
    };
    let more = if is_well { "" } else { ", pozri stránku" };
    let line = format!("master-mixer {}: {}{more}", status.version, how.short());
    View { light, line }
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

    use super::*;

    fn status(on: bool, plays: bool, crashes: u64) -> Status {
        Status {
            version: "1.2.3".into(),
            on,
            plays,
            because: None,
            passed_by: BTreeSet::new(),
            unasked: BTreeSet::new(),
            unset: BTreeSet::new(),
            unsaved: None,
            settings: mm_state::Begun::default(),
            crashes,
            counts: None,
        }
    }

    #[test]
    fn the_light_and_the_line_say_how_it_is() {
        for (is, light, line) in [
            ((true, true, 0), Light::Green, "hrá"),
            ((true, true, 1), Light::Yellow, "hrá, pozri stránku"),
            ((true, false, 0), Light::Red, "nehrá"),
            ((true, false, 1), Light::Red, "nehrá, pozri stránku"),
            ((false, false, 0), Light::Grey, "vypnutý"),
        ] {
            let (on, plays, crashes) = is;
            let line = format!("master-mixer 1.2.3: {line}");
            let shown = view(Some(&status(on, plays, crashes)));
            assert_eq!(shown, View { light, line }, "{is:?}");
        }
        assert_eq!(view(None).light, Light::Grey);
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
