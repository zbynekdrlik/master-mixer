//! What became another between two copies of a track.

use crate::besides::LOOKS;
use crate::xml::Element;

/// Live writes them anew when it looks for the file of a device in other places. The
/// file's name and size stand beside them.
const PLACES: [&str; 3] = ["Path", "RelativePath", "RelativePathType"];

/// What is another in `now` than it `was`, in words: whatever has a value in the file,
/// whether anybody knows what it does or not. The states of plug-ins are not compared:
/// some save more than what they do to the sound.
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
        !LOOKS.contains(&part.tag.as_str()) && !PLACES.contains(&part.tag.as_str())
    };
    element.children.iter().filter(tells).collect()
}
