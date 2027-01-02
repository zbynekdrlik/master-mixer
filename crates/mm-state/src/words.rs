//! What the page and the icon in the taskbar say of a state.

use std::borrow::Cow;

use serde::Serialize;

use crate::{Status, because};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    Plays,
    /// It is switched on and not heard.
    Silent,
    /// It was switched off, and its sound takes some seconds to end.
    Ends,
    Off,
    /// It is switched off, and its sound did not end.
    Stuck,
}

impl How {
    #[must_use]
    pub fn of(status: &Status) -> Self {
        match (status.on, status.plays) {
            (true, true) => Self::Plays,
            (true, false) => Self::Silent,
            (false, _) => match status.because.as_deref() {
                Some(because::OFF) => Self::Off,
                Some(because::STUCK) => Self::Stuck,
                _ => Self::Ends,
            },
        }
    }

    #[must_use]
    pub fn short(self) -> &'static str {
        match self {
            Self::Plays => "hrá",
            Self::Silent => "nehrá",
            Self::Ends => "vypína sa",
            Self::Off => "vypnutý",
            Self::Stuck => "vypnutý, ale zvuková karta nemusí byť voľná",
        }
    }
}

/// What is heard, or why nothing is.
#[must_use]
pub fn meaning(status: &Status) -> Cow<'static, str> {
    let known = match How::of(status) {
        How::Plays => "Zvuk do haly ide cez tento mixer.",
        How::Ends => {
            "Ešte pár sekúnd ho môže byť počuť. Ableton zapni, až keď tu bude, že mixer je vypnutý."
        }
        How::Off => "Zvuk do haly cez tento mixer nejde.",
        How::Stuck => {
            "Jeho zvuk sa neukončil a môže držať zvukovú kartu, takže by ju Ableton nedostal. \
             Vypni mixer znova cez ikonu vedľa hodín."
        }
        How::Silent => match status.because.as_deref() {
            Some(because::STARTS) => "Zapína sa, o chvíľu začne hrať.",
            Some(because::LOADS) => "Načítava pluginy, potom začne hrať.",
            Some(because::OPENS) => "Otvára zvukovú kartu, potom začne hrať.",
            Some(because::AGAIN) => "Zvuk spadol a práve sa spúšťa znova.",
            Some(why) => return silent(why).into(),
            None => "Je zapnutý, ale nič z neho nepočuť.",
        },
    };
    known.into()
}

/// What does not pass by itself, with what the computer says of it.
fn silent(why: &str) -> String {
    let known = [
        (because::NO_PLUGINS, "pluginy sa nedajú načítať"),
        (because::NO_SOUND, "zvuk sa nedá spustiť"),
    ];
    let mut known = known.iter();
    let known = known.find_map(|(begins, words)| Some((words, why.strip_prefix(begins)?)));
    match known {
        Some((words, more)) => format!("Je zapnutý, ale nič z neho nepočuť: {words}{more}"),
        None => format!("Je zapnutý, ale nič z neho nepočuť. Hlási: {why}"),
    }
}

/// How much somebody has to look after the mixer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Health {
    /// It plays well, or it is switched off.
    Ok,
    /// Something is not as it should be, or it is being switched off.
    Warn,
    /// It should be heard and is not, or it keeps the card from Ableton.
    Bad,
}

/// For whoever watches the mixer from elsewhere, with the reasons. One that is being started is as
/// bad as one that is silent for good: nobody knows from here whether it will be heard. Crashes are
/// not among the reasons, as each is over: else a single one would be a warning until the next
/// restart.
#[must_use]
pub fn health(status: &Status) -> (Health, Vec<String>) {
    let now = wrong(&Status {
        crashes: 0,
        ..status.clone()
    });
    let (health, is_said) = match How::of(status) {
        How::Plays | How::Off if now.is_empty() => (Health::Ok, false),
        How::Plays | How::Off => (Health::Warn, false),
        How::Ends => (Health::Warn, true),
        How::Silent | How::Stuck => (Health::Bad, true),
    };
    let first = is_said.then(|| meaning(status).into_owned());
    (health, first.into_iter().chain(now).collect())
}

/// What is not as it should be, each with what it means for the hall.
#[must_use]
pub fn wrong(status: &Status) -> Vec<String> {
    let mut all = Vec::new();
    // Until it plays nothing is heard of the others either.
    for strip in status.passed_by.iter().filter(|_| status.plays) {
        all.push(format!(
            "Pluginy alebo dfb stopy {strip} teraz nepočuť: načítavajú sa, nestíhajú, alebo \
             spadli. Stopa má zatiaľ náhradnú hlasitosť."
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
    if let Some(why) = &status.unused_network {
        all.push(format!(
            "dfb nemá sieť tejto haly, lebo sa nedá použiť, a spätnú väzbu môže tlmiť horšie: \
             {why}"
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
        all.push(format!(
            "{what}: vyšiel z neho pokazený zvuk a mixer ho stlmil. Počet blokov: {blocks}."
        ));
    }
    all
}

/// What may have been heard as a click, and how near it came to one. Nothing without a
/// sound.
#[must_use]
pub fn numbers(status: &Status) -> Vec<(&'static str, u64)> {
    let counts = status.counts.iter();
    let each = counts.flat_map(|counts| {
        [
            ("Bloky, ktoré prišli neskoro", counts.late),
            ("Meškania, ktoré hlásila karta", counts.overloads),
            ("Koľkokrát sa karta otvárala znova", counts.resets),
            ("Najdlhší výpočet bloku v mikrosekundách", counts.longest_us),
        ]
    });
    each.collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::{Begun, Counts};

    pub fn plays_well() -> Status {
        Status {
            version: "1.2.3".into(),
            on: true,
            plays: true,
            because: None,
            passed_by: BTreeSet::new(),
            unasked: BTreeSet::new(),
            unset: BTreeSet::new(),
            unsaved: None,
            unused_network: None,
            settings: Begun::default(),
            crashes: 0,
            counts: None,
        }
    }

    #[test]
    fn it_plays_or_says_why_not() {
        let is = |on, plays, because: Option<&str>| {
            let because = because.map(str::to_owned);
            let status = Status {
                on,
                plays,
                because,
                ..plays_well()
            };
            (How::of(&status), meaning(&status).into_owned())
        };
        let (how, says) = is(true, true, None);
        assert_eq!(how, How::Plays);
        assert!(says.contains("ide cez tento mixer"), "{says}");
        // It is off when its sound has ended, and not before.
        for (plays, why) in [(true, None), (false, Some(because::LOADS))] {
            assert_eq!(is(false, plays, why).0, How::Ends);
        }
        let (_, says) = is(false, true, None);
        assert!(
            says.contains("až keď tu bude, že mixer je vypnutý"),
            "{says}"
        );
        let (how, says) = is(false, false, Some(because::OFF));
        assert_eq!(how, How::Off);
        assert_eq!(says, "Zvuk do haly cez tento mixer nejde.");
        // Whoever goes back to Ableton must not take that for the same.
        let (how, says) = is(false, false, Some(because::STUCK));
        assert_eq!(how, How::Stuck);
        assert!(says.contains("môže držať zvukovú kartu"), "{says}");
        // What takes a moment has words of its own, and the card's reason is said as it is.
        let known = [
            because::STARTS,
            because::LOADS,
            because::OPENS,
            because::AGAIN,
        ];
        let said = known.map(|why| {
            let (how, says) = is(true, false, Some(why));
            assert!(how == How::Silent && !says.contains(why), "{says}");
            says
        });
        assert_eq!(BTreeSet::from(said).len(), known.len());
        let (_, says) = is(true, false, Some("no driver is called A"));
        assert!(says.ends_with("Hlási: no driver is called A"), "{says}");
        for (begins, words) in [
            (because::NO_PLUGINS, "pluginy sa nedajú načítať: a reason"),
            (because::NO_SOUND, "zvuk sa nedá spustiť: a reason"),
        ] {
            let (_, says) = is(true, false, Some(&format!("{begins}: a reason")));
            assert!(says.ends_with(words), "{says}");
        }
        assert!(is(true, false, None).1.ends_with("nepočuť."));
        let all = [How::Plays, How::Silent, How::Ends, How::Off, How::Stuck].map(How::short);
        assert_eq!(BTreeSet::from(all).len(), 5);
        assert!(all.iter().all(|short| short.len() > 2));
    }

    /// Whoever looks from elsewhere sees what the one before the page does.
    #[test]
    fn its_health_is_what_the_hall_has_of_it() {
        let is = |on, plays, because: Option<&str>| Status {
            on,
            plays,
            because: because.map(str::to_owned),
            ..plays_well()
        };
        for status in [is(true, true, None), is(false, false, Some(because::OFF))] {
            assert_eq!(health(&status), (Health::Ok, vec![]));
            let crashed = Status {
                crashes: 1,
                ..status.clone()
            };
            assert_eq!(health(&crashed), (Health::Ok, vec![]), "it is over");
            let unsaved = Status {
                unsaved: Some("d-disk".into()),
                ..status
            };
            let (how, why) = health(&unsaved);
            assert_eq!((how, why.len()), (Health::Warn, 1));
            assert!(why[0].contains("d-disk"), "{why:?}");
        }
        for (status, how) in [
            (is(false, true, None), Health::Warn),
            (is(true, false, Some(because::OPENS)), Health::Bad),
            (is(true, false, Some(because::AGAIN)), Health::Bad),
            (is(true, false, Some("no driver is called A")), Health::Bad),
            (is(true, false, None), Health::Bad),
            (is(false, false, Some(because::STUCK)), Health::Bad),
        ] {
            let because = status.because.clone();
            let says = meaning(&status).into_owned();
            assert_eq!(health(&status), (how, vec![says]), "{because:?}");
        }
        // That one may still go on.
        let broken = Status {
            counts: Some(Counts {
                late: 0,
                overloads: 0,
                resets: 0,
                longest_us: 1,
                broken: [("g-strip".into(), 9)].into(),
            }),
            ..plays_well()
        };
        let (how, why) = health(&broken);
        assert!(how == Health::Warn && why[0].contains("g-strip"), "{why:?}");
    }

    #[test]
    fn nothing_is_wrong_with_a_mixer_that_plays() {
        assert_eq!(wrong(&plays_well()), Vec::<String>::new());
        assert_eq!(numbers(&plays_well()), []);
    }

    /// Each thing that the mixer knows of is said, with its name or its reason.
    #[test]
    fn all_that_is_wrong_is_said() {
        let one = |name: &str| BTreeSet::from([name.to_owned()]);
        let mut status = Status {
            passed_by: one("a-strip"),
            unset: one("b-strip: it has no such title"),
            unasked: one("c-plug-in"),
            unsaved: Some("d-disk".into()),
            unused_network: Some("h-network".into()),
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
                longest_us: 4,
                broken: [("g-strip".into(), 9)].into(),
            }),
            ..plays_well()
        };
        let said = wrong(&status);
        let parts = [
            "a-strip",
            "b-strip: it has no such title",
            "c-plug-in",
            "d-disk",
            "h-network",
            "e-newer",
            "f-own",
            ": 7.",
            "g-strip",
        ];
        assert_eq!(said.len(), parts.len());
        for (said, part) in said.iter().zip(parts) {
            assert!(said.contains(part), "{said}");
        }
        assert!(said.last().is_some_and(|said| said.ends_with(": 9.")));
        let numbers = numbers(&status).into_iter().map(|(_, number)| number);
        assert_eq!(numbers.collect::<Vec<_>>(), [1, 2, 3, 4]);
        // While the plug-ins are loaded nothing is heard at all.
        status.plays = false;
        assert_eq!(wrong(&status), said[1..]);
    }
}
