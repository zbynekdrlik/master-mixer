//! The set-up file as it is written, before anything is checked.

use serde::Deserialize;

use crate::{Device, Output, Own, Site, Sort, Source, Strip, StripKind, Tap};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct File {
    name: String,
    rate: u32,
    block: usize,
    #[serde(default, rename = "strip")]
    strips: Vec<StripLines>,
    #[serde(default, rename = "output")]
    outputs: Vec<OutputLines>,
    pilot: Option<Vec<u16>>,
    #[serde(default)]
    processors: Vec<Vec<u32>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StripLines {
    id: String,
    name: String,
    kind: KindWord,
    card: Option<Vec<u16>>,
    #[serde(default)]
    player: bool,
    strips: Option<Vec<Tap>>,
    #[serde(default)]
    devices: Vec<DeviceLine>,
    replaces: Option<String>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum KindWord {
    Input,
    Bus,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeviceLine {
    id: String,
    own: Option<Own>,
    plugin: Option<String>,
    key: Option<Tap>,
    without_db: Option<f64>,
    switch: Option<String>,
    mute: Option<String>,
    processors: Option<Vec<u32>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OutputLines {
    card: Vec<u16>,
    name: String,
    from: Tap,
}

impl File {
    /// The site, and what could not be said with its types. What is wrong is
    /// left out of it, so that the rest can still be checked.
    pub fn into_site(self) -> (Site, Vec<String>) {
        let mut problems = Vec::new();
        let strips = self
            .strips
            .into_iter()
            .map(|strip| strip.into_strip(&mut problems))
            .collect();
        let outputs = self
            .outputs
            .into_iter()
            .map(|OutputLines { card, name, from }| Output { card, name, from })
            .collect();
        let site = Site {
            name: self.name,
            rate: self.rate,
            block: self.block,
            strips,
            outputs,
            pilot: self.pilot,
            processors: self.processors,
        };
        (site, problems)
    }
}

impl StripLines {
    fn into_strip(self, problems: &mut Vec<String>) -> Strip {
        let id = self.id;
        let kind = match self.kind {
            KindWord::Input => StripKind::Input,
            KindWord::Bus => StripKind::Bus,
        };
        let player = self.player.then_some(Source::Player);
        let given = [
            self.card.map(Source::Card),
            player,
            self.strips.map(Source::Strips),
        ];
        let mut given = given.into_iter().flatten();
        let source = match (given.next(), given.next()) {
            (Some(source), None) => source,
            _ => {
                problems.push(format!(
                    "strip {id}: it needs one of card, player and strips"
                ));
                // One that fits, so that nothing is told twice.
                match kind {
                    StripKind::Input => Source::Player,
                    StripKind::Bus => Source::Strips(Vec::new()),
                }
            }
        };
        let mut devices = Vec::new();
        for line in self.devices {
            let sort = match (line.own, line.plugin) {
                (Some(own), None) => Sort::Own(own),
                (None, Some(plugin)) => Sort::Plugin(plugin),
                _ => {
                    problems.push(format!(
                        "strip {id}, device {}: it needs one of own and plugin",
                        line.id
                    ));
                    continue;
                }
            };
            let mut problem = |what: &str| {
                problems.push(format!("strip {id}, device {}: {what}", line.id));
            };
            let is_beside = match &sort {
                Sort::Plugin(_) => true,
                Sort::Own(own) => own.is_beside(),
            };
            match (line.without_db, kind) {
                (Some(_), _) if !is_beside => problem("only a plug-in or dfb may be gone"),
                (None, StripKind::Input) if is_beside => {
                    problem("no without_db, how loud an input is without it");
                }
                _ => {}
            }
            match (&line.processors, &sort) {
                (None, _) => {}
                (Some(all), Sort::Own(own)) if own.is_beside() => {
                    if all.is_empty() {
                        problem("the processors for its thread are none");
                    }
                }
                _ => problem("only dfb has a thread of its own with processors"),
            }
            devices.push(Device {
                id: line.id,
                sort,
                key: line.key,
                without_db: line.without_db.unwrap_or(0.0),
                processors: line.processors.unwrap_or_default(),
                switch: line.switch,
                mute: line.mute,
            });
        }
        Strip {
            id,
            name: self.name,
            kind,
            source,
            devices,
            replaces: self.replaces,
        }
    }
}
