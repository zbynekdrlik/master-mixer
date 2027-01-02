//! dfb on a strip: what is told of it, and where its sound goes.

use mm_mix::{Filter, Plan};
use mm_settings::{Change, DfbSettings, Values, What};
use mm_site::Site;

use crate::{REST, Stand, close, device, hall, heard, plain, play};

/// Two microphones with dfb, of which the first has plug-ins on both sides of it.
fn site() -> Site {
    hall(
        r#"
        [[strip]]
        id = "one"
        name = "One"
        kind = "input"
        card = [1]
        devices = [
          { id = "eq", plugin = "Eq", without_db = 0 },
          { id = "dfb", own = "dfb", key = "hall@after-mute", without_db = -12, processors = [8, 9] },
          { id = "more", plugin = "More", without_db = 0 },
        ]

        [[strip]]
        id = "two"
        name = "Two"
        kind = "input"
        card = [2]
        devices = [{ id = "dfb", own = "dfb", key = "hall@after-mute", without_db = -6 }]

        [[strip]]
        id = "hall"
        name = "Hall"
        kind = "bus"
        strips = ["one@after-mute", "two@after-mute"]

        [[output]]
        name = "One"
        card = [1]
        from = "one@after-mute"

        [[output]]
        name = "Two"
        card = [2]
        from = "two@behind dfb"
        "#,
    )
}

#[test]
fn a_filter_is_told_with_all_it_needs() {
    let site = site();
    let mut settings = plain(&site);
    let set = DfbSettings {
        pa_after_ms: 7.5,
        quieter_there: true,
    };
    let second = device(&mut settings, "two", "dfb");
    (second.on, second.values) = (false, Values::Dfb(set));
    settings.strips.get_mut("two").unwrap().muted = true;
    let plan = Plan::new(&site, &settings, &[]).unwrap();
    let first = Filter {
        strip: "one".into(),
        device: "dfb".into(),
        set: DfbSettings {
            pa_after_ms: 5.0,
            quieter_there: false,
        },
        on: true,
        is_muted: false,
        without_db: -12.0,
        processors: vec![8, 9],
    };
    let second = Filter {
        strip: "two".into(),
        device: "dfb".into(),
        set,
        on: false,
        is_muted: true,
        without_db: -6.0,
        processors: Vec::new(),
    };
    assert_eq!(first.to_string(), "one: dfb");
    assert_eq!(plan.filters(), [first, second]);
    // It is no plug-in, so it parts those on its two sides.
    let chains: Vec<_> = plan.chains().iter().map(ToString::to_string).collect();
    assert_eq!(chains, ["one: Eq", "one: More"]);
}

#[test]
fn each_filter_hears_its_strip_and_the_loudspeakers() {
    let site = site();
    let mut settings = plain(&site);
    // So quiet that it does not ring.
    settings.strips.get_mut("hall").unwrap().fader_db = Some(20.0 * 0.25_f64.log10());
    let plan = Plan::new(&site, &settings, &[]).unwrap();
    // They take their key from the sound.
    let chains = vec![Stand::new(2.0), Stand::new(0.5)];
    let filters = vec![Stand::new(0.5), Stand::new(0.25)];
    let mut mixer = plan.build(chains, filters).unwrap();
    play(&mut mixer, 0, REST, &[("one", [0.1; 2]), ("two", [0.2; 2])]);
    // With h in the hall it is one = (0.1 * 2 * 0.5 - h) * 0.5, two = 0.2 * 0.25 - h and
    // h = (one + two) / 4.
    let hall = 0.1 / 5.5;
    let heard = heard(&mixer);
    let wanted = [(1, 0.05 - hall / 2.0), (2, 0.05 - hall)];
    assert!(
        (heard.iter().zip(wanted)).all(|(is, wanted)| is.0 == wanted.0 && close(is.1, wanted.1)),
        "{heard:?} and not {wanted:?}"
    );
    // Whoever keeps it sets it: for the graph it is no change, and nothing wrong.
    let mut set = settings.strips["one"].devices["dfb"].clone();
    set.on = false;
    let change = Change {
        strip: "one".into(),
        what: What::Device {
            id: "dfb".into(),
            set,
        },
    };
    mixer.controls.change(&[change]).unwrap();
    assert!(mixer.controls.broken().is_empty());
    play(&mut mixer, REST, 1, &[("one", [f64::NAN; 2])]);
    assert!(!mixer.controls.broken().is_empty());
}
