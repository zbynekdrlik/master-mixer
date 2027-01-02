//! The set's XML as a tree. Live writes nearly every value into an attribute
//! `Value`, and only the states of plug-ins as text.

use quick_xml::XmlVersion;
use quick_xml::events::{BytesStart, Event};

use crate::SetError;

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Element {
    pub tag: String,
    attributes: Vec<(String, String)>,
    pub text: String,
    pub children: Vec<Element>,
}

impl Element {
    pub fn read(xml: &str) -> Result<Self, SetError> {
        let wrong = |error: &dyn std::fmt::Display| SetError::Xml(error.to_string());
        let mut reader = quick_xml::Reader::from_str(xml);
        // What is open, the outermost first; the first is none of the file's.
        let mut open = vec![Self::default()];
        loop {
            let event = reader.read_event().map_err(|error| wrong(&error))?;
            if matches!(event, Event::Eof) {
                break;
            }
            match event {
                Event::Start(start) => open.push(Self::begin(&start)?),
                Event::Empty(start) => {
                    let element = Self::begin(&start)?;
                    if let Some(parent) = open.last_mut() {
                        parent.children.push(element);
                    }
                }
                Event::End(_) => {
                    if let Some(done) = open.pop()
                        && let Some(parent) = open.last_mut()
                    {
                        parent.children.push(done);
                    }
                }
                Event::Text(text) => {
                    if let Some(element) = open.last_mut() {
                        element.text.push_str(&text.xml10_content());
                    }
                }
                _ => {}
            }
        }
        match open.pop() {
            Some(mut file) if open.is_empty() => {
                file.children.pop().ok_or(SetError::Missing("any element"))
            }
            Some(element) => Err(SetError::Xml(format!("{} has no end", element.tag))),
            None => Err(SetError::Missing("any element")),
        }
    }

    fn begin(start: &BytesStart<'_>) -> Result<Self, SetError> {
        let mut attributes = Vec::new();
        for attribute in start.attributes() {
            let attribute = attribute.map_err(|error| SetError::Xml(error.to_string()))?;
            let value = attribute
                .normalized_value(XmlVersion::Implicit1_0)
                .map_err(|error| SetError::Xml(error.to_string()))?;
            attributes.push((attribute.key.as_ref().to_owned(), value.into_owned()));
        }
        Ok(Self {
            tag: start.name().as_ref().to_owned(),
            attributes,
            ..Self::default()
        })
    }

    pub fn attribute(&self, name: &str) -> Option<&str> {
        let found = self.attributes.iter().find(|(key, _)| key == name);
        found.map(|(_, value)| value.as_str())
    }

    /// The element at the end of this path of tags, the first of each name.
    pub fn at(&self, path: &str) -> Option<&Self> {
        path.split('/').try_fold(self, |element, tag| {
            element.children.iter().find(|child| child.tag == tag)
        })
    }

    /// The `Value` of the element at the end of this path.
    pub fn value(&self, path: &str) -> Option<&str> {
        self.at(path)?.attribute("Value")
    }

    /// Whether this element or one below it fulfils this.
    pub fn any(&self, fulfils: &impl Fn(&Self) -> bool) -> bool {
        fulfils(self) || self.children.iter().any(|child| child.any(fulfils))
    }
}
