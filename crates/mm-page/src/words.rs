//! What the page says of a state.

use mm_state::Status;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    Plays,
    /// Somebody switched it off.
    Off,
    /// It is switched on and not heard.
    Silent,
}

impl How {
    pub fn of(status: &Status) -> Self {
        match (status.on, status.plays) {
            (false, _) => Self::Off,
            (true, true) => Self::Plays,
            (true, false) => Self::Silent,
        }
    }

    pub fn class(self) -> &'static str {
        match self {
            Self::Plays => "plays",
            Self::Off => "off",
            Self::Silent => "silent",
        }
    }

    pub fn head(self) -> &'static str {
        match self {
            Self::Plays => "Mixer hrá",
            Self::Off => "Mixer je vypnutý",
            Self::Silent => "Mixer nehrá",
        }
    }
}

/// What is heard, or why nothing is.
pub fn meaning(status: &Status) -> String {
    match (How::of(status), &status.because) {
        (How::Plays, _) => "Zvuk do haly ide cez tento mixer.".into(),
        (How::Off, _) => "Zvuk do haly cez tento mixer nejde.".into(),
        (How::Silent, Some(why)) => format!("Je zapnutý, ale nič z neho nepočuť: {why}"),
        (How::Silent, None) => "Je zapnutý, ale nič z neho nepočuť.".into(),
    }
}

/// What is not as it should be, each with what it means for the hall.
pub fn wrong(status: &Status) -> Vec<String> {
    let mut all = Vec::new();
    for strip in &status.passed_by {
        all.push(format!(
            "Stopa {strip} hrá bez svojich pluginov: načítavajú sa, alebo spadli."
        ));
    }
    for unset in &status.unset {
        all.push(format!(
            "Plugin neprevzal vypínač alebo stlmenie stopy: {unset}"
        ));
    }
    for plugin in &status.unasked {
        all.push(format!(
            "Čo sa naposledy zmenilo v okne pluginu {plugin}, sa po reštarte stratí."
        ));
    }
    if let Some(why) = &status.unsaved {
        all.push(format!(
            "Zmeny sa nedajú uložiť, po reštarte by hala znela ako predtým: {why}"
        ));
    }
    if let Some(newer) = &status.settings.newer {
        all.push(format!(
            "Mixer začal so staršími nastaveniami, novšie sa nedajú použiť: {newer}"
        ));
    }
    if let Some(own) = &status.settings.own {
        all.push(format!(
            "Nastavenia v súbore {own} sa nepoužili, lebo iná verzia písala neskôr."
        ));
    }
    if status.crashes > 0 {
        all.push(format!(
            "Zvuk od spustenia mixera spadol a sám sa znova spustil, počet: {}.",
            status.crashes
        ));
    }
    let broken = status.counts.iter().flat_map(|counts| &counts.broken);
    for (what, blocks) in broken {
        all.push(format!("{what} robí pokazený zvuk, blokov: {blocks}."));
    }
    all
}

/// What may have been heard as a click, since the card was opened. Nothing without a sound.
pub fn numbers(status: &Status) -> Vec<(&'static str, u64)> {
    let counts = status.counts.iter();
    let each = counts.flat_map(|counts| {
        [
            ("Bloky, ktoré prišli neskoro", counts.late),
            ("Meškania, ktoré hlásila karta", counts.overloads),
            ("Karta sa otvárala znova", counts.resets),
        ]
    });
    each.collect()
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use mm_state::{Begun, Counts};

    use super::*;

    fn plays() -> Status {
        Status {
            version: "1.2.3".into(),
            on: true,
            plays: true,
            because: None,
            passed_by: BTreeSet::new(),
            unasked: BTreeSet::new(),
            unset: BTreeSet::new(),
            unsaved: None,
            settings: Begun::default(),
            crashes: 0,
            counts: None,
        }
    }

    #[test]
    fn it_plays_or_says_why_not() {
        let mut status = plays();
        assert_eq!(How::of(&status), How::Plays);
        assert!(meaning(&status).contains("ide cez tento mixer"));
        status.plays = false;
        status.because = Some("the card is opened".into());
        assert_eq!(How::of(&status), How::Silent);
        assert!(meaning(&status).ends_with(": the card is opened"));
        status.because = None;
        assert!(meaning(&status).ends_with("nepočuť."));
        // That nothing is heard is as it should be then, whatever there is as a reason.
        status.on = false;
        status.because = Some("it is switched off".into());
        assert_eq!(How::of(&status), How::Off);
        assert_eq!(meaning(&status), "Zvuk do haly cez tento mixer nejde.");
        let heads = [How::Plays, How::Off, How::Silent].map(|how| (how.head(), how.class()));
        assert_eq!(BTreeMap::from(heads).len(), 3);
    }

    #[test]
    fn nothing_is_wrong_with_a_mixer_that_plays() {
        assert_eq!(wrong(&plays()), Vec::<String>::new());
        assert_eq!(numbers(&plays()), []);
    }

    /// Each thing that the mixer knows of is said, with its name or its reason.
    #[test]
    fn all_that_is_wrong_is_said() {
        let one = |name: &str| BTreeSet::from([name.to_owned()]);
        let status = Status {
            passed_by: one("a-strip"),
            unset: one("b-strip: it has no such title"),
            unasked: one("c-plug-in"),
            unsaved: Some("d-disk".into()),
            settings: Begun {
                newer: Some("e-newer".into()),
                own: Some("f-own".into()),
                ..Begun::default()
            },
            crashes: 7,
            counts: Some(Counts {
                late: 1,
                overloads: 2,
                resets: 3,
                broken: [("g-strip".into(), 9)].into(),
            }),
            ..plays()
        };
        let wrong = wrong(&status);
        let parts = [
            "a-strip",
            "b-strip: it has no such title",
            "c-plug-in",
            "d-disk",
            "e-newer",
            "f-own",
            ": 7.",
            "g-strip",
        ];
        assert_eq!(wrong.len(), parts.len());
        for (said, part) in wrong.iter().zip(parts) {
            assert!(said.contains(part), "{said}");
        }
        assert!(wrong.last().is_some_and(|said| said.ends_with(": 9.")));
        let numbers = numbers(&status).into_iter().map(|(_, number)| number);
        assert_eq!(numbers.collect::<Vec<_>>(), [1, 2, 3]);
    }
}
