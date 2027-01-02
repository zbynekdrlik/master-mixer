//! What a set-up file says, and what is refused with words that help.

#![allow(clippy::unwrap_used, reason = "a test may fail this way")]

use mm_site::{Own, Place, Site, Sort, Source, StripKind, Tap};

const SMALL: &str = include_str!("data/small.toml");

/// The problems of the small hall with this put in another's place.
fn problems(from: &str, to: &str) -> Vec<String> {
    assert_eq!(SMALL.matches(from).count(), 1, "{from}");
    let error = Site::parse(&SMALL.replace(from, to)).unwrap_err();
    error.problems().to_vec()
}

fn tap(strip: &str, place: Place) -> Tap {
    Tap {
        strip: strip.to_owned(),
        place,
    }
}

#[test]
fn the_small_hall_is_read_as_it_is_written() {
    let site = Site::parse(SMALL).unwrap();
    assert_eq!(
        (site.name.as_str(), site.rate, site.block),
        ("Small hall", 96_000, 128)
    );
    let ids: Vec<&str> = site.strips.iter().map(|strip| strip.id.as_str()).collect();
    assert_eq!(ids, ["voice", "band", "review", "hall", "room", "ceiling"]);
    let voice = &site.strips[0];
    assert_eq!(
        (voice.name.as_str(), voice.kind),
        ("Voice", StripKind::Input)
    );
    assert_eq!(voice.source, Source::Card(vec![1]));
    assert_eq!(voice.replaces.as_deref(), Some("tracks 0"));
    assert_eq!(voice.devices[0].sort, Sort::Plugin("dfb".to_owned()));
    assert_eq!(voice.devices[0].key, Some(tap("room", Place::AfterMute)));
    assert_eq!(voice.devices[2].sort, Sort::Own(Own::Gate));
    assert_eq!(site.strips[2].source, Source::Player);
    assert_eq!(
        site.strips[5].source,
        Source::Strips(vec![tap("hall", Place::BeforeFader)])
    );
    assert_eq!(
        site.outputs[1].from,
        tap("voice", Place::Behind("eq".to_owned()))
    );
    assert_eq!(site.pilot, Some(vec![7, 8]));
    assert!(site.processors.is_empty());
}

#[test]
fn chains_have_processors_that_can_be_there() {
    let with = |lists: &str| format!("pilot = [7, 8]\nprocessors = {lists}");
    let text = SMALL.replace("pilot = [7, 8]", &with("[[8, 9], [0, 63]]"));
    let site = Site::parse(&text).unwrap();
    assert_eq!(site.processors, [[8, 9], [0, 63]]);
    assert_eq!(
        problems("pilot = [7, 8]", &with("[[8], [], [9, 64]]")),
        [
            "the processors for a chain are none",
            "there is no processor 64: they count from 0 to 63"
        ]
    );
}

#[test]
fn a_strip_has_as_many_channels_as_what_comes_in() {
    let site = Site::parse(SMALL).unwrap();
    let of = |id: &str| site.channels(site.strip(id).unwrap());
    assert_eq!((of("voice"), of("band")), (1, 2));
    // What plays a file or sums others is stereo.
    assert_eq!((of("review"), of("hall")), (2, 2));
}

#[test]
fn every_place_has_its_word() {
    for (words, place) in [
        ("a@in", Place::In),
        ("a@behind eq", Place::Behind("eq".to_owned())),
        ("a@before-fader", Place::BeforeFader),
        ("a@after-fader", Place::AfterFader),
        ("a@after-mute", Place::AfterMute),
    ] {
        assert_eq!(words.parse::<Tap>().unwrap(), tap("a", place));
        assert_eq!(words.parse::<Tap>().unwrap().to_string(), words);
    }
    for wrong in ["a", "@in", "a@", "a@behind", "a@behind ", "a@fader"] {
        assert!(wrong.parse::<Tap>().is_err(), "{wrong}");
    }
}

#[test]
fn what_names_nothing_is_refused() {
    assert_eq!(
        problems("from = \"room@after-mute\"", "from = \"rom@after-mute\""),
        ["output Loudspeakers: there is no strip rom"]
    );
    assert_eq!(
        problems("voice@behind eq", "voice@behind eqq"),
        ["output Voice alone: strip voice has no device eqq"]
    );
    assert_eq!(
        problems("[\"hall@before-fader\"]", "[\"hal@before-fader\"]"),
        ["strip ceiling: there is no strip hal"]
    );
    assert_eq!(
        problems("key = \"room@after-mute\"", "key = \"roof@after-mute\""),
        ["strip voice, device noise: there is no strip roof"]
    );
}

#[test]
fn nothing_is_there_twice() {
    assert_eq!(
        problems("id = \"band\"", "id = \"voice\""),
        [
            "there are two strips voice",
            "strip hall: there is no strip band"
        ]
    );
    assert_eq!(
        problems("id = \"comp\"", "id = \"gate\""),
        ["strip voice: there are two devices gate"]
    );
    assert_eq!(
        problems("card = [5, 6]", "card = [2, 6]"),
        ["output Ceiling: channel 2 of the card has another output already"]
    );
    assert_eq!(
        problems("pilot = [7, 8]", "pilot = [2, 8]"),
        ["the pilot: channel 2 of the card has another output already"]
    );
    assert_eq!(
        problems("\"return_tracks 0\"", "\"tracks 0\""),
        ["strip hall: tracks 0 is replaced by another strip already"]
    );
}

#[test]
fn two_strips_may_hear_one_channel() {
    // The stream's feed takes the same microphone as the hall.
    assert!(Site::parse(&SMALL.replace("card = [3, 4]", "card = [1, 4]")).is_ok());
}

#[test]
fn channels_are_one_or_two_and_counted_from_one() {
    assert_eq!(
        problems("card = [3, 4]", "card = [3, 4, 5]"),
        ["strip band: it has 3 channels, and one or two are possible"]
    );
    assert_eq!(
        problems("card = [1]", "card = [0]"),
        ["strip voice: the channels of the card are counted from 1"]
    );
    assert_eq!(
        problems("card = [3]\n", "card = []\n"),
        ["output Voice alone: it has 0 channels, and one or two are possible"]
    );
}

#[test]
fn a_strip_has_one_beginning_that_fits_its_kind() {
    assert_eq!(
        problems("player = true", "player = true\ncard = [7]"),
        ["strip review: it needs one of card, player and strips"]
    );
    assert_eq!(
        problems("player = true", ""),
        ["strip review: it needs one of card, player and strips"]
    );
    assert_eq!(
        problems("strips = [\"hall@after-mute\"]", "card = [9]"),
        ["strip room: a bus takes its sound from strips"]
    );
    assert_eq!(
        problems("strips = [\"hall@after-mute\"]", "player = true"),
        ["strip room: a bus takes its sound from strips"]
    );
    // What is missing is told once.
    assert_eq!(
        problems("strips = [\"hall@after-mute\"]", ""),
        ["strip room: it needs one of card, player and strips"]
    );
    assert_eq!(
        problems("card = [3, 4]", "strips = [\"voice@in\"]"),
        ["strip band: an input takes its sound from the card or a player"]
    );
}

#[test]
fn a_device_is_a_plug_in_or_one_of_ours() {
    assert_eq!(
        problems("own = \"gate\"", "own = \"gate\", plugin = \"Gate\""),
        ["strip voice, device gate: it needs one of own and plugin"]
    );
}

#[test]
fn only_a_plug_in_may_be_gone_and_nothing_gets_louder_then() {
    let eq = "devices = [{ id = \"eq\", plugin = \"Pro-Q 4\" }]";
    let at = |db: &str| eq.replace(" }]", &format!(", without_db = {db} }}]"));
    for db in ["0.1", "-100.1", "nan", "-inf"] {
        let words = "strip room, device eq: without_db goes from -100 to 0";
        assert_eq!(problems(eq, &at(db)), [words], "{db}");
    }
    let site = Site::parse(&SMALL.replace(eq, &at("-12"))).unwrap();
    let room = site.strips.iter().find(|strip| strip.id == "room").unwrap();
    assert_eq!(room.devices[0].without_db, -12.0);
    assert_eq!(
        problems("own = \"limiter\"", "own = \"limiter\", without_db = -3"),
        ["strip ceiling, device limit: only a plug-in or dfb may be gone"]
    );
}

#[test]
fn a_plug_in_may_have_settings_for_its_switch_and_for_the_mute() {
    let eq = "devices = [{ id = \"eq\", plugin = \"Pro-Q 4\" }]";
    let with = |words: &str| eq.replace(" }]", &format!(", {words} }}]"));
    let settings = |words: &str| {
        let site = Site::parse(&SMALL.replace(eq, &with(words))).unwrap();
        let eq = site.strip("room").unwrap().devices[0].clone();
        (eq.switch, eq.mute)
    };
    let title = |title: &str| Some(title.to_owned());
    assert_eq!(settings("without_db = 0"), (None, None));
    assert_eq!(settings("switch = \"Amount\""), (title("Amount"), None));
    let both = "switch = \"Amount\", mute = \"Muted\"";
    assert_eq!(settings(both), (title("Amount"), title("Muted")));
    assert_eq!(
        problems(eq, &with("switch = \"Muted\", mute = \"Muted\"")),
        ["strip room, device eq: switch and mute are the same setting"]
    );
    for word in ["switch", "mute"] {
        let limiter = "own = \"limiter\"";
        assert_eq!(
            problems(limiter, &format!("{limiter}, {word} = \"On\"")),
            ["strip ceiling, device limit: only a plug-in has settings for switch and mute"]
        );
    }
}

/// Else a microphone would be at full gain without its filter, and nobody had thought of it.
#[test]
fn an_input_says_how_loud_it_is_without_its_plug_ins() {
    let words = "strip voice, device eq: no without_db, how loud an input is without it";
    assert_eq!(problems(", without_db = 0 }", " }"), [words]);
}

#[test]
fn a_key_needs_a_second_input() {
    let none = ["gain", "limiter", "compressor", "glue", "multiband"];
    for (own, told) in none.map(|own| (own, 1)).into_iter().chain([("gate", 0)]) {
        let site = format!(
            "name = \"One\"\nrate = 96000\nblock = 128\n\
             [[strip]]\nid = \"a\"\nname = \"A\"\nkind = \"input\"\ncard = [1]\n\
             devices = [{{ id = \"d\", own = \"{own}\", key = \"a@in\" }}]\n"
        );
        let problems = match Site::parse(&site) {
            Ok(_) => String::new(),
            Err(error) => error.to_string(),
        };
        let words = "strip a, device d: it has no second input for its key";
        assert_eq!(problems.matches(words).count(), told, "{own}: {problems}");
    }
}

#[test]
fn dfb_has_a_key_and_a_thread_of_its_own() {
    let plugin = "plugin = \"dfb\", key = \"room@after-mute\", without_db = -12";
    let own = plugin.replace("plugin", "own");
    let site = Site::parse(&SMALL.replace(plugin, &own)).unwrap();
    let device = &site.strips[0].devices[0];
    assert_eq!(device.sort, Sort::Own(Own::Dfb));
    assert_eq!(device.key, Some(tap("room", Place::AfterMute)));
    assert_eq!((device.without_db, device.processors.len()), (-12.0, 0));

    let with = |list: &str| format!("{own}, processors = {list}");
    let site = Site::parse(&SMALL.replace(plugin, &with("[8, 63]"))).unwrap();
    assert_eq!(site.strips[0].devices[0].processors, [8, 63]);
    assert_eq!(
        problems(plugin, &with("[8, 64]")),
        ["there is no processor 64: they count from 0 to 63"]
    );
    assert_eq!(
        problems(plugin, &with("[]")),
        ["strip voice, device noise: the processors for its thread are none"]
    );
    for other in [plugin, "own = \"gate\""] {
        let device = if other == plugin { "noise" } else { "gate" };
        assert_eq!(
            problems(other, &format!("{other}, processors = [8]")),
            [format!(
                "strip voice, device {device}: only dfb has a thread of its own with processors"
            )]
        );
    }

    assert_eq!(
        problems(plugin, "own = \"dfb\", without_db = -12"),
        ["strip voice, device noise: no key, what the loudspeakers play"]
    );
    assert_eq!(
        problems(plugin, "own = \"dfb\", key = \"room@after-mute\""),
        ["strip voice, device noise: no without_db, how loud an input is without it"]
    );
}

#[test]
fn the_form_of_the_sound_has_bounds() {
    assert_eq!(
        problems("rate = 96000", "rate = 44100"),
        ["the rate is 44100, and 48000 and 96000 are possible"]
    );
    assert_eq!(
        problems("block = 128", "block = 100"),
        ["the block is 100, and 16, 32, 64, 128 and 256 are possible"]
    );
}

#[test]
fn a_setting_has_no_place_in_it() {
    // A level in this file would say something else than what is set.
    let problems = problems("card = [3, 4]", "card = [3, 4]\nfader = -3.0");
    assert!(problems[0].contains("fader"), "{problems:?}");
}

#[test]
fn an_id_is_short_and_plain() {
    assert_eq!(
        problems("id = \"review\"", "id = \"Re view\""),
        [
            "strip \"Re view\": an id has small letters, digits and hyphens only",
            "strip hall: there is no strip review"
        ]
    );
}

#[test]
fn all_problems_are_told_at_once() {
    let broken = SMALL
        .replace("rate = 96000", "rate = 1")
        .replace("card = [1]", "card = [0]");
    let error = Site::parse(&broken).unwrap_err();
    assert_eq!(error.problems().len(), 2);
    let words = error.to_string();
    assert!(
        words.contains("the rate is 1") && words.contains("counted from 1"),
        "{words}"
    );
}
