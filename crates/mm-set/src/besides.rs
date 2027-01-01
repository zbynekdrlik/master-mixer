//! What an element of the set has besides what is read from it. Whoever takes a
//! set over has to hear of everything that may change the sound, also of what a
//! later Live adds. So every name is either known, or told.

use crate::xml::Element;

/// What is known of the parts of an element with one name.
pub(crate) enum Known {
    /// Read elsewhere, or nothing that changes the sound.
    Fine,
    /// Changes nothing as long as it is this.
    Only(&'static str),
    /// Changes nothing as long as nothing is in it.
    Empty,
}

use Known::{Empty, Fine, Only};

pub(crate) type Names = [(&'static str, Known)];

/// What nearly every element has about its looks, and the number of what moves
/// it, which [`moved`] tells.
pub(crate) const LOOKS: [&str; 19] = [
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

pub(crate) const TRACK: &Names = &[
    ("Name", Fine),
    ("DeviceChain", Fine),
    ("AutomationEnvelopes", Fine),
    ("TrackDelay", Only("0")),
    ("Freeze", Only("false")),
    ("TrackGroupId", Only("-1")),
    ("ArrangementClipsListWrapper", Fine),
    ("ClipSlotsListWrapper", Fine),
    ("Color", Fine),
    ("DevicesListWrapper", Fine),
    ("IsContentSelectedInDocument", Fine),
    ("IsTuned", Fine),
    ("LinkedTrackGroupId", Fine),
    ("PostProcessFreezeClips", Fine),
    ("PreferredContentViewMode", Fine),
    ("SavedPlayingOffset", Fine),
    ("SavedPlayingSlot", Fine),
    ("TakeLanes", Fine),
    ("TakeLanesListWrapper", Fine),
    ("TrackUnfolded", Fine),
];

/// What a track has around its devices.
pub(crate) const WAY: &Names = &[
    ("AudioInputRouting", Fine),
    ("AudioOutputRouting", Fine),
    ("Mixer", Fine),
    ("MainSequencer", Fine),
    ("DeviceChain", Fine),
    ("AutomationLanes", Fine),
    ("ClipEnvelopeChooserViewState", Fine),
    ("FreezeSequencer", Fine),
    ("MidiInputRouting", Fine),
    ("MidiOutputRouting", Fine),
];

pub(crate) const MIXER: &Names = &[
    ("Sends", Fine),
    ("Speaker", Fine),
    ("SoloSink", Fine),
    ("Pan", Fine),
    ("Volume", Fine),
    ("On", Only("true")),
    // Another one pans the two sides for themselves, by the two values below.
    ("PanMode", Only("0")),
    ("SplitStereoPanL", Fine),
    ("SplitStereoPanR", Fine),
    // On neither side of the crossfader.
    ("CrossFadeState", Only("1")),
    ("SendsListWrapper", Fine),
    ("ViewStateSessionTrackWidth", Fine),
];

/// Where the sound of a track comes from or goes to.
pub(crate) const ROUTING: &Names = &[
    ("Target", Fine),
    ("LowerDisplayString", Fine),
    ("MpeSettings", Fine),
    ("UpperDisplayString", Fine),
];

/// Where the devices lie, in a track and in a chain.
pub(crate) const DEVICES: &Names = &[("Devices", Fine), ("SignalModulations", Empty)];

pub(crate) const RACK: &Names = &[
    ("On", Fine),
    ("Branches", Fine),
    ("ChainSelector", Fine),
    ("ReturnBranches", Empty),
    // What a macro moves is told where it moves something.
    ("MacroControls", Fine),
    ("AreDevicesVisible", Fine),
    ("AreMacroControlsVisible", Fine),
    ("AreMacroVariationsControlsVisible", Fine),
    ("BranchesSplitterProportion", Fine),
    ("ChainSelectorRelativePosition", Fine),
    ("ChainsListWrapper", Fine),
    ("ExcludeMacroFromRandomization", Fine),
    ("ExcludeMacroFromSnapshots", Fine),
    ("ForceDisplayGenericValue", Fine),
    ("IsAutoSelectEnabled", Fine),
    ("IsBranchesListVisible", Fine),
    ("IsRangesEditorVisible", Fine),
    ("IsReturnBranchesListVisible", Fine),
    ("LockId", Fine),
    ("LockSeal", Fine),
    ("MacroAnnotations", Fine),
    ("MacroColor", Fine),
    ("MacroDefaults", Fine),
    ("MacroDisplayNames", Fine),
    ("MacroVariations", Fine),
    ("NumVisibleMacroControls", Fine),
    ("ReturnChainsListWrapper", Fine),
    ("ShowBranchesInSessionMixer", Fine),
    ("ViewsToRestoreWhenUnfolding", Fine),
];

pub(crate) const CHAIN: &Names = &[
    ("Name", Fine),
    ("DeviceChain", Fine),
    ("MixerDevice", Fine),
    ("BranchSelectorRange", Fine),
    ("IsSoloed", Fine),
    ("AutoColorScheme", Fine),
    ("AutoColored", Fine),
    ("Color", Fine),
    ("DevicesListWrapper", Fine),
    ("IsHighlightedInSessionView", Fine),
    ("IsSelected", Fine),
    ("SessionViewBranchWidth", Fine),
    ("SoloActivatedInSessionMixer", Fine),
];

pub(crate) const CHAIN_MIXER: &Names = &[
    ("Speaker", Fine),
    ("Volume", Fine),
    ("Panorama", Fine),
    ("On", Only("true")),
    ("SendInfos", Empty),
    ("RoutingHelper", Only("AudioOut/None")),
    ("SendsListWrapper", Fine),
];

pub(crate) const PLUGIN: &Names = &[
    ("On", Fine),
    ("PluginDesc", Fine),
    ("SideChain", Fine),
    ("AxisX", Fine),
    ("AxisY", Fine),
    ("MpeEnabled", Fine),
    ("MpeSettings", Fine),
    ("ParameterList", Fine),
];

/// The second input of a plug-in, whose values are told when it is in use.
pub(crate) const SECOND: &Names = &[("OnOff", Fine), ("RoutedInput", Fine), ("DryWet", Fine)];

/// The parts of `element` that are not known, or not as they change nothing.
pub(crate) fn unknown(element: &Element, names: &Names) -> Vec<String> {
    let parts = element.children.iter();
    parts.filter_map(|part| one(part, names)).collect()
}

fn one(part: &Element, names: &Names) -> Option<String> {
    let tag = part.tag.as_str();
    if LOOKS.contains(&tag) {
        return None;
    }
    // Live counts some of them, such as `MacroControls.0`.
    let name = tag.split_once('.').map_or(tag, |(name, _)| name);
    let known = names.iter().find(|(known, _)| *known == name);
    let value = said(part);
    let fine = match known {
        Some((_, Fine)) => true,
        Some((_, Only(only))) => value == Some(only),
        Some((_, Empty)) => part.children.is_empty(),
        None => false,
    };
    (!fine).then(|| match value {
        Some(value) => format!("{tag} is {value}"),
        None => format!("{tag} is there"),
    })
}

/// What an element says, in one of the ways of Live.
fn said(element: &Element) -> Option<&str> {
    element
        .attribute("Value")
        .or_else(|| element.value("Manual"))
        .or_else(|| element.value("Value"))
        .or_else(|| element.value("Routable/Target"))
}

/// Whether a macro of the rack around it moves a value. What it says itself is
/// then an old value. Live writes a macro as a channel of MIDI that there is not.
pub(crate) fn by_macro(value: &Element) -> bool {
    value.value("KeyMidi/Channel") == Some("16")
}

/// What is moved by a macro or by another device, in `element` and below it.
pub(crate) fn moved(element: &Element) -> Vec<String> {
    const SOURCES: &str = "ModulationSourceCount";
    let mut found = Vec::new();
    if let Some(sources) = element.value(SOURCES).filter(|sources| *sources != "0") {
        found.push(format!("{SOURCES} of {} is {sources}", element.tag));
    }
    for part in &element.children {
        if by_macro(part) {
            found.push(format!("{} is moved by a macro", part.tag));
        }
        // The chains of a rack tell their own.
        if part.tag != "Branches" {
            found.extend(moved(part));
        }
    }
    found
}
