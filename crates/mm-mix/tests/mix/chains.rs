//! Which plug-ins are hosted together.

use mm_mix::{Chain, Plan};
use mm_settings::Settings;
use mm_site::{Site, Tap};

use crate::{device, hall, plain};

/// A voice with this row of devices, and a bus that hears it.
fn voice(devices: &str) -> Site {
    hall(&format!(
        r#"
        [[strip]]
        id = "voice"
        name = "Voice"
        kind = "input"
        card = [1]
        devices = [{devices}]

        [[strip]]
        id = "hall"
        name = "Hall"
        kind = "bus"
        strips = ["voice@after-mute"]
        "#
    ))
}

fn chains(site: &Site, settings: &Settings, also: &[Tap]) -> Vec<Chain> {
    Plan::new(site, settings, also).unwrap().chains()
}

/// The chains as text, with the key's place.
fn said(site: &Site, settings: &Settings, also: &[Tap]) -> Vec<(String, Option<usize>)> {
    let chains = chains(site, settings, also);
    chains
        .iter()
        .map(|chain| (chain.to_string(), chain.key))
        .collect()
}

const FILTER: &str =
    r#"{ id = "filter", plugin = "Filter", key = "hall@after-mute", without_db = 0 }"#;
const EQ: &str = r#"{ id = "eq", plugin = "Eq", without_db = 0 }"#;
const MORE: &str = r#"{ id = "more", plugin = "More", without_db = 0 }"#;
const GATE: &str = r#"{ id = "gate", own = "gate" }"#;

#[test]
fn a_chain_knows_what_its_plug_ins_are_told_and_whether_the_strip_is_muted() {
    let filter = FILTER.replace(" }", ", switch = \"Amount\", mute = \"Muted\" }");
    let site = voice(&format!("{EQ}, {filter}, {GATE}, {MORE}"));
    let mut settings = plain(&site);
    for is_muted in [false, true] {
        settings.strips.get_mut("voice").unwrap().muted = is_muted;
        let chains = chains(&site, &settings, &[]);
        assert!(chains.iter().all(|chain| chain.is_muted == is_muted));
        let told = chains.iter().flat_map(|chain| &chain.plugins);
        let told: Vec<_> = told
            .map(|plugin| (plugin.switch.as_deref(), plugin.mute.as_deref()))
            .collect();
        let filter = (Some("Amount"), Some("Muted"));
        assert_eq!(told, [(None, None), filter, (None, None)]);
    }
}

#[test]
fn plug_ins_that_follow_each_other_are_one_chain() {
    let site = voice(&format!("{EQ}, {FILTER}, {GATE}, {MORE}"));
    let settings = plain(&site);
    let chains = chains(&site, &settings, &[]);
    let plugins = |chain: &Chain| -> Vec<(String, String, Vec<u8>)> {
        let plugins = chain.plugins.iter();
        let plugins = plugins.map(|plugin| {
            (
                plugin.device.clone(),
                plugin.name.clone(),
                plugin.state.0.clone(),
            )
        });
        plugins.collect()
    };
    let plugin = |id: &str, name: &str| (id.to_owned(), name.to_owned(), id.as_bytes().to_vec());
    assert_eq!(chains.len(), 2);
    assert!(chains.iter().all(|chain| chain.strip == "voice"));
    assert_eq!(
        plugins(&chains[0]),
        [plugin("eq", "Eq"), plugin("filter", "Filter")]
    );
    assert_eq!(chains[0].key, Some(1));
    assert_eq!(plugins(&chains[1]), [plugin("more", "More")]);
    assert_eq!(chains[1].key, None);
}

#[test]
fn a_chain_ends_where_the_set_up_file_takes_sound_from() {
    let more = r#"
        [[output]]
        name = "Dry"
        card = [1]
        from = "voice@behind eq"
    "#;
    let strip = |devices: &str, more: &str| {
        hall(&format!(
            "[[strip]]\nid = \"voice\"\nname = \"Voice\"\nkind = \"input\"\ncard = [1]\n\
             devices = [{devices}]\n{more}"
        ))
    };
    let devices = format!("{EQ}, {MORE}");
    for (more, wanted) in [
        ("", vec![("voice: Eq, More".to_owned(), None)]),
        (
            more,
            vec![
                ("voice: Eq".to_owned(), None),
                ("voice: More".to_owned(), None),
            ],
        ),
    ] {
        let site = strip(&devices, more);
        assert_eq!(said(&site, &plain(&site), &[]), wanted);
    }
}

#[test]
fn a_chain_is_passed_by_at_the_lowest_level_of_its_plug_ins() {
    let at = |id: &str, db: &str| format!(r#"{{ id = "{id}", plugin = "P", without_db = {db} }}"#);
    let site = voice(
        &[&at("a", "-3"), &at("b", "-12"), &at("c", "-6"), GATE, EQ]
            .map(|d| d as &str)
            .join(", "),
    );
    let chains = chains(&site, &plain(&site), &[]);
    let levels: Vec<f64> = chains.iter().map(|chain| chain.without_db).collect();
    assert_eq!(levels, [-12.0, 0.0]);
}

#[test]
fn a_chain_has_one_key() {
    let other = r#"{ id = "other", plugin = "Other", key = "hall@in", without_db = 0 }"#;
    let site = voice(&format!("{FILTER}, {EQ}, {other}, {MORE}"));
    assert_eq!(
        said(&site, &plain(&site), &[]),
        [
            ("voice: Filter, Eq".to_owned(), Some(0)),
            ("voice: Other, More".to_owned(), Some(0)),
        ]
    );
}

#[test]
fn a_chain_ends_where_somebody_takes_its_sound() {
    let site = voice(&format!("{FILTER}, {EQ}, {MORE}"));
    let settings = plain(&site);
    let also = ["voice@behind eq".parse().unwrap()];
    assert_eq!(
        said(&site, &settings, &also),
        [
            ("voice: Filter, Eq".to_owned(), Some(0)),
            ("voice: More".to_owned(), None),
        ]
    );
}

#[test]
fn a_plug_in_that_is_off_is_hosted_so_that_it_can_be_switched_on() {
    let site = voice(&format!("{FILTER}, {EQ}, {MORE}"));
    let mut settings = plain(&site);
    device(&mut settings, "voice", "eq").on = false;
    let chains = chains(&site, &settings, &[]);
    let plugins: Vec<_> = (chains.iter().flat_map(|chain| &chain.plugins))
        .map(|plugin| (plugin.device.as_str(), plugin.on))
        .collect();
    assert_eq!(chains.len(), 1);
    assert_eq!(plugins, [("filter", true), ("eq", false), ("more", true)]);
}
