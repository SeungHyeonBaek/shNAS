//! What a WebDAV program asks for in the body of a request (RFC 4918, chapter 14).
//!
//! A body is at most 64 KiB, has no DTD and no entities of its own, and every prefix in it must be
//! declared. Anything else is refused as a whole instead of being half understood.
use anyhow::{Context, Result, bail};
use quick_xml::{
    NsReader,
    events::{BytesStart, Event},
    name::ResolveResult,
};

const DEEPEST: usize = 32;
/// Of one kept property or lock owner. Every element repeats its namespace, so a small request could
/// otherwise become an answer of a thousand times its size.
const WRITTEN_MAX: usize = 4096;
const INVALID: &str = "invalid-xml";

/// The name of a property: its namespace and its name in there.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Name {
    pub space: String,
    pub name: String,
}
impl Name {
    #[cfg(test)]
    pub fn new(space: &str, name: &str) -> Self {
        Self { space: space.into(), name: name.into() }
    }
    fn is(&self, name: &str) -> bool {
        self.space == "DAV:" && self.name == name
    }
}

#[derive(Debug)]
enum Part {
    Element(Element),
    Text(String),
}
#[derive(Debug)]
struct Element {
    name: Name,
    language: Option<String>,
    parts: Vec<Part>,
}
impl Element {
    fn children(&self) -> impl Iterator<Item = &Element> {
        self.parts.iter().filter_map(|part| match part {
            Part::Element(element) => Some(element),
            Part::Text(_) => None,
        })
    }
    fn child(&self, name: &str) -> Option<&Element> {
        self.children().find(|child| child.name.is(name))
    }
    fn text(&self) -> String {
        self.parts
            .iter()
            .map(|part| match part {
                Part::Text(text) => text.clone(),
                Part::Element(element) => element.text(),
            })
            .collect()
    }
    /// The element so that it means the same wherever it is put, unless that is too long.
    fn written(&self) -> Option<String> {
        let mut out = String::new();
        self.write(&mut out).then_some(out)
    }
    fn write(&self, out: &mut String) -> bool {
        if out.len() + self.name.space.len() + self.name.name.len() > WRITTEN_MAX {
            return false;
        }
        out.push('<');
        out.push_str(&self.name.name);
        out.push_str(" xmlns=\"");
        escape(out, &self.name.space);
        out.push('"');
        if let Some(language) = &self.language {
            out.push_str(" xml:lang=\"");
            escape(out, language);
            out.push('"');
        }
        if self.parts.is_empty() {
            out.push_str("/>");
            return out.len() <= WRITTEN_MAX;
        }
        out.push('>');
        for part in &self.parts {
            let fits = match part {
                Part::Element(element) => element.write(out),
                Part::Text(text) => {
                    escape(out, text);
                    out.len() <= WRITTEN_MAX
                }
            };
            if !fits {
                return false;
            }
        }
        out.push_str("</");
        out.push_str(&self.name.name);
        out.push('>');
        out.len() <= WRITTEN_MAX
    }
}

/// Text for the inside of an element or an attribute. XML has no way to write most control characters.
pub fn escape(out: &mut String, text: &str) {
    for character in text.chars() {
        match character {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\r' => out.push_str("&#13;"),
            '\t' | '\n' => out.push(character),
            '\0'..='\u{1f}' | '\u{fffe}' | '\u{ffff}' => out.push('\u{fffd}'),
            _ => out.push(character),
        }
    }
}

fn open(reader: &NsReader<&[u8]>, tag: &BytesStart<'_>) -> Result<Element> {
    let space = match reader.resolver().resolve_element(tag.name()).0 {
        ResolveResult::Bound(space) => quick_xml::escape::unescape(std::str::from_utf8(space.as_ref())?)?.into_owned(),
        ResolveResult::Unbound => String::new(),
        ResolveResult::Unknown(_) => bail!(INVALID),
    };
    let mut language = None;
    for attribute in tag.attributes() {
        let attribute = attribute?;
        let value = attribute.normalized_value(quick_xml::XmlVersion::Implicit1_0)?;
        let key = attribute.key.as_ref();
        if key.starts_with(b"xmlns:") && value.is_empty() {
            bail!(INVALID) // Only the namespace without a prefix can be taken back.
        }
        if key == b"xml:lang" {
            language = Some(value.into_owned())
        }
    }
    let name = std::str::from_utf8(tag.local_name().as_ref())?.to_owned();
    // It is written into answers for everyone, so it must be a name for every reader of XML. The two
    // namespaces belong to XML itself and cannot be declared.
    let letter = |c: char| c.is_ascii_alphabetic() || c == '_' || ('가'..='힣').contains(&c);
    let first = name.chars().next().is_some_and(letter);
    if !first || !name.chars().all(|c| letter(c) || c.is_ascii_digit() || matches!(c, '-' | '.')) {
        bail!(INVALID)
    }
    if matches!(space.as_str(), "http://www.w3.org/XML/1998/namespace" | "http://www.w3.org/2000/xmlns/") {
        bail!(INVALID)
    }
    Ok(Element { name: Name { space, name }, language, parts: Vec::new() })
}

fn parse(body: &[u8]) -> Result<Element> {
    let mut reader = NsReader::from_reader(body);
    let mut above: Vec<Element> = Vec::new();
    let mut root = None;
    loop {
        let done = match reader.read_event().context(INVALID)? {
            Event::Start(tag) => {
                if above.len() >= DEEPEST || root.is_some() {
                    bail!(INVALID)
                }
                above.push(open(&reader, &tag).context(INVALID)?);
                None
            }
            Event::Empty(tag) => Some(open(&reader, &tag).context(INVALID)?),
            Event::End(_) => Some(above.pop().context(INVALID)?),
            Event::Text(text) => {
                add(&mut above, &text.decode().context(INVALID)?)?;
                None
            }
            Event::CData(text) => {
                add(&mut above, &text.decode().context(INVALID)?)?;
                None
            }
            Event::GeneralRef(reference) => {
                let name = reference.decode().context(INVALID)?;
                add(&mut above, &quick_xml::escape::unescape(&format!("&{name};")).context(INVALID)?)?;
                None
            }
            Event::DocType(_) => bail!(INVALID),
            Event::Eof => break,
            Event::Decl(_) | Event::PI(_) | Event::Comment(_) => None,
        };
        if let Some(element) = done {
            match above.last_mut() {
                Some(parent) => parent.parts.push(Part::Element(element)),
                None if root.is_none() => root = Some(element),
                None => bail!(INVALID),
            }
        }
    }
    root.filter(|_| above.is_empty()).context(INVALID)
}
fn add(above: &mut [Element], text: &str) -> Result<()> {
    let Some(element) = above.last_mut() else {
        if text.trim_matches(['\u{feff}', ' ', '\t', '\r', '\n']).is_empty() {
            return Ok(());
        }
        bail!(INVALID)
    };
    match element.parts.last_mut() {
        Some(Part::Text(before)) => before.push_str(text),
        _ => element.parts.push(Part::Text(text.to_owned())),
    }
    Ok(())
}

/// Which properties a listing should have.
#[derive(Debug, PartialEq)]
pub enum Wanted {
    /// The usual ones, and these.
    All(Vec<Name>),
    /// Only what they are called.
    Names,
    These(Vec<Name>),
}
pub fn wanted(body: &[u8]) -> Result<Wanted> {
    if body.is_empty() {
        return Ok(Wanted::All(Vec::new()));
    }
    let root = parse(body)?;
    if !root.name.is("propfind") {
        bail!(INVALID)
    }
    let names = |element: &Element| element.children().map(|child| child.name.clone()).collect();
    if let Some(these) = root.child("prop") {
        Ok(Wanted::These(names(these)))
    } else if root.child("propname").is_some() {
        Ok(Wanted::Names)
    } else if root.child("allprop").is_some() {
        Ok(Wanted::All(root.child("include").map(names).unwrap_or_default()))
    } else {
        bail!(INVALID)
    }
}

#[derive(Debug, PartialEq)]
pub enum Edit {
    /// The text in it, and the whole element as it is kept if it is not too long for that.
    Set {
        name: Name,
        text: String,
        element: Option<String>,
    },
    Remove(Name),
}
impl Edit {
    pub fn name(&self) -> &Name {
        match self {
            Edit::Set { name, .. } | Edit::Remove(name) => name,
        }
    }
}
/// In the order in which they were asked for.
pub fn edits(body: &[u8], most: usize) -> Result<Vec<Edit>> {
    let root = parse(body)?;
    if !root.name.is("propertyupdate") {
        bail!(INVALID)
    }
    let mut edits = Vec::new();
    for part in root.children() {
        let set = part.name.is("set");
        if !set && !part.name.is("remove") {
            continue;
        }
        for property in part.child("prop").context(INVALID)?.children() {
            if edits.len() == most {
                bail!("too-many-properties")
            }
            edits.push(if set {
                Edit::Set { name: property.name.clone(), text: property.text(), element: property.written() }
            } else {
                Edit::Remove(property.name.clone())
            });
        }
    }
    if edits.is_empty() { bail!(INVALID) } else { Ok(edits) }
}

/// How properties are kept with a file, and back.
pub fn keep(properties: &[(Name, String)]) -> String {
    let elements = properties.iter().map(|(_, element)| element.as_str()).collect::<String>();
    if elements.is_empty() { elements } else { format!("<kept>{elements}</kept>") }
}
pub fn kept(raw: &[u8]) -> Result<Vec<(Name, String)>> {
    if raw.is_empty() {
        return Ok(Vec::new());
    }
    Ok(parse(raw)?.children().filter_map(|property| Some((property.name.clone(), property.written()?))).collect())
}

#[derive(Debug, PartialEq)]
pub struct LockWish {
    pub shared: bool,
    /// Who holds it, as the program wants others to see it.
    pub holder: String,
}
pub fn lock_wish(body: &[u8]) -> Result<LockWish> {
    let root = parse(body)?;
    if !root.name.is("lockinfo") {
        bail!(INVALID)
    }
    let scope = root.child("lockscope").context(INVALID)?;
    root.child("locktype").and_then(|kind| kind.child("write")).context(INVALID)?;
    let shared = scope.child("shared").is_some();
    if !shared && scope.child("exclusive").is_none() {
        bail!(INVALID)
    }
    // Without a name when it is too long: a listing repeats it for every file under the lock.
    let holder = root.child("owner").and_then(Element::written).filter(|holder| holder.len() <= 1024);
    let holder = holder.unwrap_or_default();
    Ok(LockWish { shared, holder })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_three_ways_to_ask_for_properties() {
        assert_eq!(wanted(b"").unwrap(), Wanted::All(vec![]));
        assert_eq!(wanted(br#"<propfind xmlns="DAV:"><propname/></propfind>"#).unwrap(), Wanted::Names);
        let these = br#"<?xml version="1.0"?>
            <a:propfind xmlns:a="DAV:"><a:prop><a:getetag/><x xmlns="urn:x"/><plain/></a:prop></a:propfind>"#;
        let names = vec![Name::new("DAV:", "getetag"), Name::new("urn:x", "x"), Name::new("", "plain")];
        assert_eq!(wanted(these).unwrap(), Wanted::These(names));
        let more = br#"<D:propfind xmlns:D="DAV:"><D:allprop/><D:include><D:owner/></D:include></D:propfind>"#;
        assert_eq!(wanted(more).unwrap(), Wanted::All(vec![Name::new("DAV:", "owner")]));
    }

    #[test]
    fn a_body_that_is_not_exactly_xml_is_refused() {
        for bad in [
            "<foo>",
            "text",
            "<D:propfind xmlns:D=\"DAV:\"><D:prop/>",
            "<D:propfind><D:prop/></D:propfind>",
            "<D:propfind xmlns:D=\"DAV:\"><D:prop><bar:foo xmlns:bar=\"\"/></D:prop></D:propfind>",
            "<D:propfind xmlns:D=\"DAV:\"/>",
            "<D:propfind xmlns:D=\"DAV:\"><D:prop/></D:propfind><more/>",
            "<!DOCTYPE a [<!ENTITY b SYSTEM \"file:///etc/passwd\">]><propfind xmlns=\"DAV:\"><prop/></propfind>",
            "<propfind xmlns=\"DAV:\"><prop><a<b/></prop></propfind>",
            "<propfind xmlns=\"DAV:\"><prop><a\"b/></prop></propfind>",
            "<propfind xmlns=\"DAV:\"><prop>&b;</prop></propfind>",
        ] {
            assert!(wanted(bad.as_bytes()).is_err(), "{bad}");
        }
        assert!(parse("<a>".repeat(5000).as_bytes()).is_err());
    }

    #[test]
    fn a_property_means_the_same_after_it_was_kept() {
        let body = r#"<D:propertyupdate xmlns:D="DAV:" xmlns:z="urn:&amp;z"><D:set><D:prop>
            <z:color xml:lang="ko">빨강 &lt;1&#33;<z:in x="1"/><n xmlns="">&#x1F600;</n></z:color></D:prop></D:set>
            <D:remove><D:prop><z:old/></D:prop></D:remove></D:propertyupdate>"#;
        let edits = edits(body.as_bytes(), 2).unwrap();
        let Edit::Set { name, text, element: Some(element) } = &edits[0] else { panic!() };
        assert!(super::edits(body.as_bytes(), 1).is_err());
        assert_eq!((name, text.as_str()), (&Name::new("urn:&z", "color"), "빨강 <1!😀"));
        assert_eq!(edits[1], Edit::Remove(Name::new("urn:&z", "old")));
        let again = parse(element.as_bytes()).unwrap();
        assert_eq!((&again.name, again.language.as_deref()), (name, Some("ko")));
        assert_eq!(&again.written().unwrap(), element);
        let properties = vec![(name.clone(), element.clone())];
        assert_eq!(kept(keep(&properties).as_bytes()).unwrap(), properties);
        assert!(kept(b"").unwrap().is_empty() && keep(&[]).is_empty());
    }

    #[test]
    fn a_small_request_does_not_become_a_large_answer() {
        let body = format!("<a xmlns=\"{}\">{}</a>", "u".repeat(2000), "<b/>".repeat(10_000));
        assert!(parse(body.as_bytes()).unwrap().written().is_none());
        for name in ["ª", "a²", "1a", "-a", "a:b:c"] {
            assert!(parse(format!("<{name}/>").as_bytes()).is_err(), "{name}");
        }
        assert!(parse("<색/>".as_bytes()).is_ok());
        assert!(parse(b"<lang xmlns=\"http://www.w3.org/2000/xmlns/\"/>").is_err());
    }

    #[test]
    fn what_a_program_wants_to_lock() {
        let body = |scope: &str| {
            format!(
                "<D:lockinfo xmlns:D=\"DAV:\"><D:lockscope><D:{scope}/></D:lockscope><D:locktype><D:write/></D:locktype><D:owner><D:href>me</D:href></D:owner></D:lockinfo>"
            )
        };
        let wish = lock_wish(body("shared").as_bytes()).unwrap();
        assert!(wish.shared && wish.holder.contains("me") && wish.holder.starts_with("<owner xmlns=\"DAV:\">"));
        assert!(!lock_wish(body("exclusive").as_bytes()).unwrap().shared);
        assert!(lock_wish(body("other").as_bytes()).is_err());
    }
}
