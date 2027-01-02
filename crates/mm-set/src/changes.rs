//! What became another between two copies of a track.

use crate::besides::LOOKS;
use crate::xml::Element;

/// What is shown, and what is selected in it. Beside [`LOOKS`], which a device has too.
/// A knob of a device may have such a name, and has a `Manual` then.
const SHOWN: [&str; 26] = [
    "AreAdditionalAutomationLanesFolded",
    "AreDevicesVisible",
    "AreMacroControlsVisible",
    "AreMacroVariationsControlsVisible",
    "AreTakeLanesFolded",
    "BranchesSplitterProportion",
    "ChainSelectorRelativePosition",
    "Color",
    "IsBranchesListVisible",
    "IsContentSelectedInDocument",
    "IsHighlightedInSessionView",
    "IsOutputCurveVisible",
    "IsRangesEditorVisible",
    "IsReturnBranchesListVisible",
    "IsSelected",
    "LaneHeight",
    "MacroColor",
    "PreferredContentViewMode",
    "SelectedBand",
    "SelectedDevice",
    "SelectedEnvelope",
    "SessionViewBranchWidth",
    "ShowBranchesInSessionMixer",
    "TrackUnfolded",
    "ViewStateSessionTrackWidth",
    "ViewsToRestoreWhenUnfolding",
];

/// Live writes them anew when it looks for the file of a device in other places. Its
/// size, its checksum and its date stand beside them.
const PLACES: [&str; 3] = ["Path", "RelativePath", "RelativePathType"];

/// The state of a plug-in. Some save more than what they do to the sound.
const STATE: &str = "Vst3Preset";

/// What is another in `now` than it `was`, in words: whatever has a value or a text in
/// the file, whether anybody knows what it does or not.
pub(crate) fn changes(was: &Element, now: &Element) -> Vec<String> {
    let mut found = Vec::new();
    compare(was, now, "", &mut found);
    found
}

fn compare(was: &Element, now: &Element, at: &str, found: &mut Vec<String>) {
    let (one, other) = (was.attribute("Value"), now.attribute("Value"));
    if one != other {
        let word = |value: Option<&str>| value.unwrap_or("nothing").to_owned();
        found.push(format!("{at} is {} and was {}", word(other), word(one)));
    }
    // Around its parts an element has the spaces of their lines.
    if !(was.text.split_whitespace()).eq(now.text.split_whitespace()) {
        found.push(format!("{at} has another text"));
    }
    let (one, other) = (parts(was), parts(now));
    if !(one.iter().map(|part| &part.tag)).eq(other.iter().map(|part| &part.tag)) {
        found.push(format!("{at} has other parts"));
        return;
    }
    for (nth, (was, now)) in one.iter().zip(&other).enumerate() {
        let before = one.iter().take(nth).filter(|part| part.tag == was.tag);
        let mut way = if at.is_empty() {
            was.tag.clone()
        } else {
            format!("{at}/{}", was.tag)
        };
        // The second of the same name is its number 1.
        match before.count() {
            0 => {}
            number => way.push_str(&format!("#{number}")),
        }
        compare(was, now, &way, found);
    }
}

fn parts(element: &Element) -> Vec<&Element> {
    let tells = |part: &&Element| {
        // Live counts some of them, such as `MacroColor.0`.
        let name = part.tag.split('.').next().unwrap_or_default();
        let is_shown = SHOWN.contains(&name) && part.at("Manual").is_none();
        name != STATE && !is_shown && !LOOKS.contains(&name) && !PLACES.contains(&name)
    };
    element.children.iter().filter(tells).collect()
}
