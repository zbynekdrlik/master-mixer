//! Reads what a copy of an Ableton Live set says: its tracks with their ways and
//! levels, the devices with their values, and the states of its plug-ins.
//!
//! It only reads, and it reads a **copy**: opening a set on the computer that
//! plays it has stopped the sound there before. What it finds is site data and
//! does not belong into this repository.

mod xml;

use std::collections::BTreeMap;
use std::io::Read;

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
    /// Where its sound goes, in Live's words.
    pub output: Option<String>,
    /// `None` is silence.
    pub fader_db: Option<f64>,
    /// From -1 to 1.
    pub pan: f64,
    pub muted: bool,
    /// How much goes to each return, in their order. `None` is silence.
    pub sends_db: Vec<Option<f64>>,
    /// Something in it has an envelope, by which it moves while Live plays.
    pub automated: bool,
    pub devices: Vec<Device>,
}

/// A device in a track or in a chain of a rack.
#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    /// The name somebody gave it, or nothing.
    pub label: String,
    pub on: bool,
    /// Where its second input comes from, in Live's words, when it is in use.
    pub second_input: Option<String>,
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
}

/// One of the chains of a rack.
#[derive(Clone, Debug, PartialEq)]
pub struct Chain {
    pub name: String,
    pub on: bool,
    /// `None` is silence.
    pub level_db: Option<f64>,
    /// From -1 to 1.
    pub pan: f64,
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
        Ok(Self {
            creator: root.attribute("Creator").unwrap_or_default().to_owned(),
            tracks: tracks
                .children
                .iter()
                .map(track)
                .collect::<Result<_, _>>()?,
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
    /// goes through the chains that are on, which [`Kind::Rack`] has. A rack
    /// stands for itself here only when a chain of it has a device that is on.
    pub fn heard(&self) -> impl Iterator<Item = &Device> {
        self.devices.iter().filter(|device| device.is_heard())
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
                    .any(|chain| chain.on && chain.devices.iter().any(Self::is_heard)),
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
    Ok(Track {
        id: id.parse().map_err(|_| from.wrong("its number", id))?,
        name: name.to_owned(),
        is_return: element.tag == "ReturnTrack",
        input: chain.value("AudioInputRouting/Target").map(str::to_owned),
        output: chain.value("AudioOutputRouting/Target").map(str::to_owned),
        fader_db: decibels(from.number(mixer, "Volume/Manual")?),
        pan: from.number(mixer, "Pan/Manual")?,
        muted: !from.switch(mixer, "Speaker/Manual")?,
        sends_db: sends
            .iter()
            .map(|send| from.number(send, "Send/Manual").map(decibels))
            .collect::<Result<_, _>>()?,
        automated: element
            .at("AutomationEnvelopes")
            .is_some_and(|all| all.any(&|part| part.tag == "AutomationEnvelope")),
        devices: from.devices(chain.at("DeviceChain/Devices"))?,
    })
}

/// Live's gains are factors.
fn decibels(factor: f64) -> Option<f64> {
    (factor > SILENCE).then(|| 20.0 * factor.log10())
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
        Ok(Device {
            label: element.value("UserName").unwrap_or_default().to_owned(),
            on: self.switch(element, "On/Manual")?,
            second_input: second
                .and_then(|second| second.value("RoutedInput/Routable/Target"))
                .map(str::to_owned),
            kind: self.kind(element)?,
        })
    }

    fn kind(&self, element: &Element) -> Result<Kind, SetError> {
        if let Some(plugin) = element.at("PluginDesc/Vst3PluginInfo") {
            return self.plugin(plugin).map(Kind::Plugin);
        }
        if let Some(chains) = element.at("Branches") {
            let chains = chains.children.iter().map(|chain| self.chain(chain));
            return chains.collect::<Result<_, _>>().map(Kind::Rack);
        }
        Ok(Kind::Own {
            tag: element.tag.clone(),
            values: values(element),
        })
    }

    fn plugin(&self, element: &Element) -> Result<Plugin, SetError> {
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
        })
    }

    fn chain(&self, element: &Element) -> Result<Chain, SetError> {
        let mixer = element
            .at("MixerDevice")
            .ok_or(SetError::Missing("mixer in a chain of a rack"))?;
        let inside = element.at("DeviceChain");
        let inside = inside.and_then(|chain| chain.children.first());
        Ok(Chain {
            name: element
                .value("Name/EffectiveName")
                .unwrap_or_default()
                .to_owned(),
            on: self.switch(mixer, "Speaker/Manual")?,
            level_db: decibels(self.number(mixer, "Volume/Manual")?),
            pan: self.number(mixer, "Panorama/Manual")?,
            devices: self.devices(inside.and_then(|chain| chain.at("Devices")))?,
        })
    }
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
    const LOOKS: [&str; 19] = [
        "Annotation",
        "BreakoutIsExpanded",
        "IsExpanded",
        "IsFolded",
        "LastPresetRef",
        "LastSelectedClipEnvelopeIndex",
        "LastSelectedTimeableIndex",
        "LockedScripts",
        "LomId",
        "LomIdView",
        "ModulationSourceCount",
        "MpePitchBendUsesTuning",
        "OverwriteProtectionNumber",
        "ParametersListWrapper",
        "Pointee",
        "ShouldShowPresetName",
        "SourceContext",
        "UserName",
        "ViewData",
    ];
    if LOOKS.contains(&element.tag.as_str()) {
        return;
    }
    // Beside `Manual` is only how it may be moved.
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
