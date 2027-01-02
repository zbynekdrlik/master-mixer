//! Reads what a copy of an Ableton Live set says: its tracks with their ways and
//! levels, the devices with their values, and the states of its plug-ins.
//!
//! It only reads, and it reads a **copy**: opening a set on the computer that
//! plays it has stopped the sound there before. What it finds is site data and
//! does not belong into this repository.

mod besides;
mod changes;
mod xml;

use std::collections::BTreeMap;
use std::io::Read;

use besides::{by_macro, moved, unknown};
use xml::Element;

/// The lowest place of a fader in Live, which is silence: -70 dB.
const SILENCE: f64 = 0.000_316_3;

/// Why a set could not be read.
#[derive(Debug, thiserror::Error)]
pub enum SetError {
    #[error("this is no set of Live, which is gzipped: {0}")]
    NotGzipped(std::io::Error),
    #[error("the XML of the set is broken: {0}")]
    Xml(String),
    #[error("the set has no {0}")]
    Missing(&'static str),
    #[error("{track}: {what} is {is:?}")]
    Value {
        track: String,
        what: String,
        is: String,
    },
}

/// What a set says.
#[derive(Clone, Debug, PartialEq)]
pub struct Set {
    /// The version of Live that wrote it.
    pub creator: String,
    /// In the order Live shows them, the returns last.
    pub tracks: Vec<Track>,
    /// Whether what goes to each return is taken before the faders.
    pub sends_before_fader: Vec<bool>,
    /// What there is beside the tracks that may change their sound, in words.
    pub besides: Vec<String>,
}

/// A track or a return.
#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    /// Live's number for it, which the ways of other tracks name.
    pub id: u32,
    pub name: String,
    pub is_return: bool,
    /// Where its sound comes from, in Live's words. A return has none.
    pub input: Option<String>,
    /// When it lets its input through. A return always does and has none.
    pub monitoring: Option<Monitoring>,
    /// Where its sound goes, in Live's words.
    pub output: String,
    /// `None` is silence.
    pub fader_db: Option<f64>,
    /// From -1 to 1.
    pub pan: f64,
    pub muted: bool,
    /// It silences all tracks that are not soloed.
    pub soloed: bool,
    /// How much goes to each return, in their order. `None` is silence.
    pub sends_db: Vec<Option<f64>>,
    /// Something in it has an envelope, by which it moves while Live plays.
    pub automated: bool,
    /// What else there is that may change its sound, in words.
    pub besides: Vec<String>,
    pub devices: Vec<Device>,
    /// All that the file has of it.
    pub all: All,
}

/// All that a file has of a track, for [`Track::changes`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct All(Element);

/// When a track lets its input through.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Monitoring {
    In,
    /// While it is armed.
    Auto,
    Off,
}

/// A device in a track or in a chain of a rack.
#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    /// The name somebody gave it, or nothing.
    pub label: String,
    /// A switch that a macro moves counts as on, as it says nothing itself.
    pub on: bool,
    /// Where its second input comes from, in Live's words, when it is in use.
    pub second_input: Option<String>,
    /// What else there is that may change its sound, in words. What is in the
    /// values of Live's own, and in the chains of a rack, is told there.
    pub besides: Vec<String>,
    pub kind: Kind,
}

/// What a device is.
#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Plugin(Plugin),
    /// Chains beside each other.
    Rack(Vec<Chain>),
    /// One of Live's own, with its values by their names, as Live writes them.
    Own {
        tag: String,
        values: BTreeMap<String, String>,
    },
}

/// A VST3 plug-in with what it saved itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plugin {
    pub name: String,
    /// The class of the plug-in, 32 hexadecimal digits.
    pub class_id: String,
    /// The state of its sound.
    pub state: Vec<u8>,
    /// The state of its window, which many leave empty.
    pub window_state: Vec<u8>,
    /// Its settings that the set has beside its state, from 0 to 1, each with its title and
    /// as Live writes it. Two may have the same title.
    pub settings: Vec<(String, String)>,
}

/// One of the chains of a rack.
#[derive(Clone, Debug, PartialEq)]
pub struct Chain {
    pub name: String,
    /// Its sound goes on: it is on, has a level, no other chain is soloed in its
    /// place, and the chain selector stands in its range. A switch or a level that
    /// a macro moves counts as on.
    pub heard: bool,
    /// `None` is silence.
    pub level_db: Option<f64>,
    /// From -1 to 1.
    pub pan: f64,
    /// What else there is that may change its sound, in words.
    pub besides: Vec<String>,
    pub devices: Vec<Device>,
}

impl Set {
    /// Reads the bytes of an `.als` file.
    ///
    /// # Errors
    ///
    /// When it is none, or says something that is not understood.
    pub fn read(file: &[u8]) -> Result<Self, SetError> {
        let mut xml = Vec::new();
        flate2::read::GzDecoder::new(file)
            .read_to_end(&mut xml)
            .map_err(SetError::NotGzipped)?;
        Self::from_xml(&xml)
    }

    /// Reads the XML that is in an `.als` file.
    ///
    /// # Errors
    ///
    /// As [`read`](Self::read).
    pub fn from_xml(xml: &[u8]) -> Result<Self, SetError> {
        let xml = std::str::from_utf8(xml).map_err(|error| SetError::Xml(error.to_string()))?;
        let root = Element::read(xml)?;
        let tracks = root
            .at("LiveSet/Tracks")
            .ok_or(SetError::Missing("tracks"))?;
        let sends = root.at("LiveSet/SendsPre");
        let sends = sends.map_or(&[][..], |sends| &sends.children);
        let from = At { track: "the set" };
        let tracks: Vec<Track> = tracks
            .children
            .iter()
            .map(track)
            .collect::<Result<_, _>>()?;
        let returns = tracks.iter().filter(|track| track.is_return).count();
        if sends.len() != returns || tracks.iter().any(|track| track.sends_db.len() != returns) {
            return Err(SetError::Missing("send for each return"));
        }
        Ok(Self {
            creator: root.attribute("Creator").unwrap_or_default().to_owned(),
            tracks,
            // A modulation is not known to belong to the track that it is in.
            besides: root
                .any(&|part| part.tag == "SignalModulations" && !part.children.is_empty())
                .then(|| "SignalModulations is there".to_owned())
                .into_iter()
                .collect(),
            sends_before_fader: sends
                .iter()
                .map(|send| match send.attribute("Value").unwrap_or_default() {
                    "true" => Ok(true),
                    "false" => Ok(false),
                    other => Err(from.wrong("a send before the fader", other)),
                })
                .collect::<Result<_, _>>()?,
        })
    }
}

impl Track {
    /// The devices that the sound goes through: those that are on. In a rack it
    /// goes through the chains that are heard, which [`Kind::Rack`] has. A rack
    /// stands for itself here only when a chain of it has a device that is on.
    pub fn heard(&self) -> impl Iterator<Item = &Device> {
        self.devices.iter().filter(|device| device.is_heard())
    }

    /// What is another in it than it was in this copy of it, in words: all values that
    /// Live writes, also those nobody here understands. The states of plug-ins are not
    /// compared, as some save more than what they do to the sound.
    #[must_use]
    pub fn changes(&self, was: &Self) -> Vec<String> {
        changes::changes(&was.all.0, &self.all.0)
    }
}

impl Device {
    /// What it is: a plug-in's name, `rack`, or Live's word for its own.
    #[must_use]
    pub fn what(&self) -> &str {
        match &self.kind {
            Kind::Plugin(plugin) => &plugin.name,
            Kind::Rack(_) => "rack",
            Kind::Own { tag, .. } => tag,
        }
    }

    fn is_heard(&self) -> bool {
        self.on
            && match &self.kind {
                Kind::Rack(chains) => chains
                    .iter()
                    .any(|chain| chain.heard && chain.devices.iter().any(Self::is_heard)),
                Kind::Plugin(_) | Kind::Own { .. } => true,
            }
    }
}

fn track(element: &Element) -> Result<Track, SetError> {
    let name = element.value("Name/EffectiveName").unwrap_or_default();
    let from = At { track: name };
    let chain = element
        .at("DeviceChain")
        .ok_or(SetError::Missing("chain in a track"))?;
    let mixer = chain
        .at("Mixer")
        .ok_or(SetError::Missing("mixer in a track"))?;
    let id = element.attribute("Id").unwrap_or_default();
    let sends = mixer.at("Sends").map_or(&[][..], |sends| &sends.children);
    let is_return = element.tag == "ReturnTrack";
    let input = chain.value("AudioInputRouting/Target").map(str::to_owned);
    if input.is_none() && !is_return {
        return Err(SetError::Missing("input of a track"));
    }
    let output = chain.value("AudioOutputRouting/Target");
    let inside = chain
        .at("DeviceChain")
        .filter(|inside| inside.at("Devices").is_some())
        .ok_or(SetError::Missing("devices of a track"))?;
    let mut besides = unknown(element, besides::TRACK);
    besides.extend(unknown(chain, besides::WAY));
    for routing in ["AudioInputRouting", "AudioOutputRouting"] {
        let routing = chain.at(routing).into_iter();
        besides.extend(routing.flat_map(|routing| unknown(routing, besides::ROUTING)));
    }
    besides.extend(unknown(mixer, besides::MIXER));
    besides.extend(moved(mixer));
    besides.extend(unknown(inside, besides::DEVICES));
    for send in sends {
        // No set was seen in which one that is switched off was not at silence too.
        let level = decibels(from.number(send, "Send/Manual")?);
        if let (Some("false"), Some(db)) = (send.value("EnabledByUser"), level) {
            besides.push(format!("a send at {db:.2} dB is switched off"));
        }
    }
    Ok(Track {
        id: id.parse().map_err(|_| from.wrong("its number", id))?,
        name: name.to_owned(),
        is_return,
        input,
        monitoring: chain
            .value("MainSequencer/MonitoringEnum")
            .map(|monitoring| match monitoring {
                "0" => Ok(Monitoring::In),
                "1" => Ok(Monitoring::Auto),
                "2" => Ok(Monitoring::Off),
                other => Err(from.wrong("MonitoringEnum", other)),
            })
            .transpose()?,
        output: output
            .ok_or(SetError::Missing("output of a track"))?
            .to_owned(),
        fader_db: decibels(from.number(mixer, "Volume/Manual")?),
        pan: from.number(mixer, "Pan/Manual")?,
        muted: !from.switch(mixer, "Speaker/Manual")?,
        soloed: mixer.value("SoloSink") == Some("true"),
        sends_db: sends
            .iter()
            .map(|send| from.number(send, "Send/Manual").map(decibels))
            .collect::<Result<_, _>>()?,
        // The clips have theirs for themselves.
        automated: element
            .any(&|part| matches!(part.tag.as_str(), "AutomationEnvelope" | "ClipEnvelope")),
        besides,
        devices: from.devices(inside.at("Devices"))?,
        all: All(element.clone()),
    })
}

/// Live's faders are factors, and the lowest place is silence.
fn decibels(factor: f64) -> Option<f64> {
    (factor > SILENCE).then(|| to_db(factor))
}

/// A factor in dB, to the hundred-thousandth: Live keeps seven digits, and its
/// 1.99526238 is a fader at its top of 6 dB and not above it.
#[must_use]
pub fn to_db(factor: f64) -> f64 {
    (20.0e5 * factor.log10()).round() / 1.0e5
}

/// The track in which something is read, for the words of an error.
struct At<'a> {
    track: &'a str,
}

impl At<'_> {
    fn wrong(&self, what: &str, is: &str) -> SetError {
        SetError::Value {
            track: self.track.to_owned(),
            what: what.to_owned(),
            is: is.to_owned(),
        }
    }

    fn number(&self, element: &Element, path: &str) -> Result<f64, SetError> {
        let value = element.value(path).unwrap_or_default();
        match value.parse::<f64>() {
            Ok(number) if number.is_finite() => Ok(number),
            _ => Err(self.wrong(path, value)),
        }
    }

    fn switch(&self, element: &Element, path: &str) -> Result<bool, SetError> {
        match element.value(path).unwrap_or_default() {
            "true" => Ok(true),
            "false" => Ok(false),
            other => Err(self.wrong(path, other)),
        }
    }

    fn devices(&self, list: Option<&Element>) -> Result<Vec<Device>, SetError> {
        let list = list.map_or(&[][..], |list| &list.children);
        list.iter().map(|element| self.device(element)).collect()
    }

    fn device(&self, element: &Element) -> Result<Device, SetError> {
        let second = element.at("SideChain").filter(|second| {
            second.value("OnOff/Manual") == Some("true")
                && second.value("RoutedInput/Routable/Target") != Some("AudioIn/None")
        });
        let kind = self.kind(element)?;
        let mut besides = match &kind {
            Kind::Plugin(_) => unknown(element, besides::PLUGIN),
            Kind::Rack(_) => unknown(element, besides::RACK),
            Kind::Own { .. } => Vec::new(),
        };
        besides.extend(moved(element));
        if let (Kind::Plugin(_), Some(second)) = (&kind, element.at("SideChain")) {
            besides.extend(unknown(second, besides::SECOND));
        }
        if let Some(second) = second {
            for (what, path) in [("level", "RoutedInput/Volume"), ("mix", "DryWet")] {
                let value = second.value(&format!("{path}/Manual")).unwrap_or("1");
                if value != "1" {
                    besides.push(format!("the {what} of its second input is {value}"));
                }
            }
        }
        Ok(Device {
            label: element.value("UserName").unwrap_or_default().to_owned(),
            on: self.switch(element, "On/Manual")? || element.at("On").is_some_and(by_macro),
            second_input: second
                .and_then(|second| second.value("RoutedInput/Routable/Target"))
                .map(str::to_owned),
            besides,
            kind,
        })
    }

    fn kind(&self, element: &Element) -> Result<Kind, SetError> {
        if let Some(plugin) = element.at("PluginDesc/Vst3PluginInfo") {
            return self.plugin(plugin, settings(element)).map(Kind::Plugin);
        }
        if let Some(chains) = element.at("Branches") {
            let solo = |chain: &Element| chain.value("IsSoloed") == Some("true");
            let any_solo = chains.children.iter().any(solo);
            let selector = match element.at("ChainSelector") {
                Some(_) => Some(self.number(element, "ChainSelector/Manual")?),
                None => None,
            };
            let chain = |chain: &Element| {
                let mut found = self.chain(chain, selector)?;
                // Live silences the ones beside it, whether it is on itself or not.
                found.heard &= solo(chain) || !any_solo;
                Ok(found)
            };
            let chains = chains.children.iter().map(chain);
            return chains.collect::<Result<_, _>>().map(Kind::Rack);
        }
        Ok(Kind::Own {
            tag: element.tag.clone(),
            values: values(element),
        })
    }

    fn plugin(
        &self,
        element: &Element,
        settings: Vec<(String, String)>,
    ) -> Result<Plugin, SetError> {
        let name = element.value("Name").unwrap_or_default();
        let mut class_id = String::new();
        for field in 0..4 {
            let value = element
                .value(&format!("Uid/Fields.{field}"))
                .unwrap_or_default();
            // Live writes the four words as signed numbers.
            let word: i32 = value
                .parse()
                .map_err(|_| self.wrong(&format!("the class of {name}"), value))?;
            class_id.push_str(&format!("{word:08x}"));
        }
        let state = |which: &str| {
            let text = element
                .at(&format!("Preset/Vst3Preset/{which}"))
                .map_or("", |state| &state.text);
            bytes(text).ok_or_else(|| self.wrong(&format!("the state of {name}"), which))
        };
        Ok(Plugin {
            name: name.to_owned(),
            class_id,
            state: state("ProcessorState")?,
            window_state: state("ControllerState")?,
            settings,
        })
    }

    /// Reads a chain of a rack whose chain selector stands at `selector`.
    fn chain(&self, element: &Element, selector: Option<f64>) -> Result<Chain, SetError> {
        let mixer = element
            .at("MixerDevice")
            .ok_or(SetError::Missing("mixer in a chain of a rack"))?;
        let inside = element
            .at("DeviceChain")
            .and_then(|chain| chain.children.first())
            .filter(|inside| inside.at("Devices").is_some())
            .ok_or(SetError::Missing("devices of a chain"))?;
        let by_macro = |path: &str| mixer.at(path).is_some_and(by_macro);
        let level_db = decibels(self.number(mixer, "Volume/Manual")?);
        let mut heard = (self.switch(mixer, "Speaker/Manual")? || by_macro("Speaker"))
            && (level_db.is_some() || by_macro("Volume"));
        let mut besides = unknown(element, besides::CHAIN);
        besides.extend(unknown(mixer, besides::CHAIN_MIXER));
        besides.extend(unknown(inside, besides::DEVICES));
        besides.extend(moved(mixer));
        if let (Some(at), Some(range)) = (selector, element.at("BranchSelectorRange")) {
            let (min, max) = (self.number(range, "Min")?, self.number(range, "Max")?);
            heard &= (min..=max).contains(&at);
            // At its edges a range may go over into silence.
            let full = self.number(range, "CrossfadeMin")?..=self.number(range, "CrossfadeMax")?;
            if !full.contains(&at) {
                besides.push(format!("the chain selector at {at} fades it"));
            }
        }
        Ok(Chain {
            name: element
                .value("Name/EffectiveName")
                .unwrap_or_default()
                .to_owned(),
            heard,
            level_db,
            pan: self.number(mixer, "Panorama/Manual")?,
            besides,
            devices: self.devices(inside.at("Devices"))?,
        })
    }
}

/// What the set has of a plug-in beside its state.
fn settings(plugin: &Element) -> Vec<(String, String)> {
    let all = plugin
        .at("ParameterList")
        .map_or(&[][..], |list| &list.children);
    let setting = |is: &Element| {
        let at = is.value("ParameterValue/Manual")?;
        Some((is.value("ParameterName")?.to_owned(), at.to_owned()))
    };
    all.iter().filter_map(setting).collect()
}

/// What is set in one of Live's own devices, also what lies deeper, such as the
/// bands of an equaliser: that has its way as its name, `Bands.0/Freq`. What each
/// device has besides is about its looks.
fn values(device: &Element) -> BTreeMap<String, String> {
    // The switch of the device itself is not one of its values.
    let mut found = BTreeMap::new();
    for part in device.children.iter().filter(|part| part.tag != "On") {
        collect(part, &part.tag, &mut found);
    }
    found
}

fn collect(element: &Element, name: &str, found: &mut BTreeMap<String, String>) {
    if besides::LOOKS.contains(&element.tag.as_str()) {
        return;
    }
    // Beside `Manual` is only how it may be moved; a macro that does is told.
    if let Some(value) = element
        .value("Manual")
        .or_else(|| element.attribute("Value"))
    {
        found.insert(name.to_owned(), value.to_owned());
        return;
    }
    for part in &element.children {
        collect(part, &format!("{name}/{}", part.tag), found);
    }
}

/// The bytes of hexadecimal digits over several lines.
fn bytes(text: &str) -> Option<Vec<u8>> {
    let digits: Vec<u8> = text
        .chars()
        .filter(|character| !character.is_whitespace())
        .map(|character| character.to_digit(16)?.try_into().ok())
        .collect::<Option<_>>()?;
    let (pairs, rest) = digits.as_chunks::<2>();
    rest.is_empty()
        .then(|| pairs.iter().map(|[high, low]| high * 16 + low).collect())
}
