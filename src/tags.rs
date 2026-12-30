//! The statistics tags of a Matroska file. Windows Explorer reads the bitrate
//! only from tags whose language is English.

use quick_xml::{Reader, Writer, events::Event};

const STATISTICS: [&str; 7] = [
    "BPS",
    "DURATION",
    "NUMBER_OF_FRAMES",
    "NUMBER_OF_BYTES",
    "_STATISTICS_WRITING_APP",
    "_STATISTICS_WRITING_DATE_UTC",
    "_STATISTICS_TAGS",
];

/// Part of an XML file.
enum Node {
    Element(Element),
    /// Text, comments, and the like, kept as they are.
    Other(Event<'static>),
}

struct Element {
    start: quick_xml::events::BytesStart<'static>,
    children: Vec<Node>,
}

impl Element {
    fn is(&self, name: &str) -> bool {
        self.start.name().as_ref() == name.as_bytes()
    }

    fn elements(&mut self) -> impl Iterator<Item = &mut Element> {
        self.children.iter_mut().filter_map(|node| match node {
            Node::Element(element) => Some(element),
            Node::Other(_) => None,
        })
    }

    fn text(&mut self) -> String {
        let mut text = String::new();
        for node in &self.children {
            if let Node::Other(Event::Text(part)) = node {
                text.push_str(&String::from_utf8_lossy(part));
            }
        }
        text
    }

    /// Text of the child with this name.
    fn child_text(&mut self, name: &str) -> String {
        self.elements().find(|child| child.is(name)).map(|child| child.text()).unwrap_or_default()
    }

    fn set_child(&mut self, name: &'static str, text: &'static str) {
        let content = vec![Node::Other(Event::Text(quick_xml::events::BytesText::new(text)))];
        if let Some(child) = self.elements().find(|child| child.is(name)) {
            child.children = content;
        } else {
            let start = quick_xml::events::BytesStart::new(name);
            self.children.push(Node::Element(Element { start, children: content }));
        }
    }
}

fn parse(xml: &str) -> Result<Element, String> {
    let mut reader = Reader::from_str(xml);
    // The document itself is the element around everything.
    let document = Element { start: quick_xml::events::BytesStart::new(""), children: Vec::new() };
    let mut open = vec![document];
    loop {
        let event = reader.read_event().map_err(|error| error.to_string())?;
        let node = match event {
            Event::Start(start) => {
                open.push(Element { start: start.into_owned(), children: Vec::new() });
                continue;
            }
            Event::Empty(start) => Node::Element(Element { start: start.into_owned(), children: Vec::new() }),
            Event::End(_) => Node::Element(open.pop().ok_or("an element ends that did not start")?),
            Event::Eof => break,
            other => Node::Other(other.into_owned()),
        };
        open.last_mut().ok_or("an element ends that did not start")?.children.push(node);
    }
    let document = open.pop().ok_or("it is empty")?;
    if open.is_empty() { Ok(document) } else { Err("it ends too early".into()) }
}

fn write(nodes: &[Node], writer: &mut Writer<Vec<u8>>) -> std::io::Result<()> {
    for node in nodes {
        match node {
            Node::Element(element) => {
                writer.write_event(Event::Start(element.start.borrow()))?;
                write(&element.children, writer)?;
                writer.write_event(Event::End(element.start.to_end()))?;
            }
            Node::Other(event) => writer.write_event(event.borrow())?,
        }
    }
    Ok(())
}

/// Marks the statistics in and below an element; returns how many there are.
fn mark(element: &mut Element) -> usize {
    let mut marked = 0;
    let is_statistics = element.is("Tag")
        && element
            .elements()
            .any(|child| child.is("Simple") && child.child_text("Name").to_uppercase() == "_STATISTICS_TAGS");
    for child in element.elements() {
        if is_statistics
            && child.is("Simple")
            && STATISTICS.contains(&child.child_text("Name").to_uppercase().as_str())
        {
            child.set_child("TagLanguage", "eng");
            child.set_child("TagLanguageIETF", "en");
            marked += 1;
        }
        marked += mark(child);
    }
    marked
}

/// The tags with English statistics. Nothing when there are no statistics.
pub fn with_english_statistics(xml: &str) -> Result<Option<Vec<u8>>, String> {
    let mut document = parse(xml.trim_start_matches('\u{feff}'))?;
    if mark(&mut document) == 0 {
        return Ok(None);
    }
    let mut writer = Writer::new(Vec::new());
    write(&document.children, &mut writer).map_err(|error| error.to_string())?;
    Ok(Some(writer.into_inner()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_statistics_become_english() {
        let xml = r#"<?xml version="1.0"?>
<!-- <!DOCTYPE Tags SYSTEM "matroskatags.dtd"> -->
<Tags><Tag><Targets><TrackUID>123</TrackUID><Empty /></Targets>
<Simple><Name>BPS</Name><String>3290012</String><TagLanguage>und</TagLanguage></Simple>
<Simple><Name>_STATISTICS_TAGS</Name><String>BPS DURATION</String></Simple>
<Simple><Name>ENCODER</Name><String>a &amp; b</String></Simple>
</Tag><Tag><Simple><Name>BPS</Name></Simple></Tag></Tags>"#;
        let marked = String::from_utf8(with_english_statistics(xml).unwrap().unwrap()).unwrap();
        assert!(marked.contains(
            "<Simple><Name>BPS</Name><String>3290012</String><TagLanguage>eng</TagLanguage>\
             <TagLanguageIETF>en</TagLanguageIETF></Simple>"
        ));
        assert_eq!(marked.matches("<TagLanguage>eng</TagLanguage>").count(), 2);
        assert!(marked.contains("<Simple><Name>ENCODER</Name><String>a &amp; b</String></Simple>"));
        assert!(marked.starts_with("<?xml version=\"1.0\"?>"));
        // Without the list of statistics they are ordinary tags.
        assert!(with_english_statistics("<Tags><Tag><Simple><Name>BPS</Name></Simple></Tag></Tags>").unwrap().is_none());
        assert!(with_english_statistics("<Tags><Tag>").is_err());
    }
}