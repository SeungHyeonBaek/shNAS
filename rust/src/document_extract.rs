//! Bounded text and source locations for the isolated document worker.
//!
//! The HWP/HWPX entry point runs as a separate, OS-confined child. It never
//! opens the NAS configuration, database, relationships, scripts or OLE data.
//! HWP uses section/paragraph locations; layout-dependent page numbers are not
//! inferred from paragraph counts. HWPX follows the OPF spine, not ZIP order.
//!
//! 본 제품은 한글과컴퓨터의 한글 문서 파일(.hwp) 공개 문서를 참고하여 개발하였습니다.
//! Format sources and dependency notices: docs/SEARCH_EXTRACTION.md.
use anyhow::{Context, Result, bail};
use quick_xml::{
    NsReader,
    events::{BytesStart, Event},
    name::ResolveResult,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{Read, Seek, Write},
    os::unix::fs::OpenOptionsExt,
    path::Path,
};

pub const MAX_SEGMENTS: usize = 4096;
pub const MAX_TEXT_BYTES: usize = 16 * 1024 * 1024;
const SOURCE_MAX: u64 = 256 * 1024 * 1024;
const XML_MAX: usize = 8 * 1024 * 1024;
const PACKAGE_MAX: u64 = 128 * 1024 * 1024;
const MANIFEST_MAX: usize = 1024 * 1024;
const MAX_SECTIONS: usize = 512;
const MAX_XML_EVENTS: usize = 1_000_000;
const OPF: &[u8] = b"http://www.idpf.org/2007/opf";
const PARA: &[u8] = b"http://www.hancom.co.kr/hwpml/2011/paragraph";
const SECTION: &[u8] = b"http://www.hancom.co.kr/hwpml/2011/section";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct OcrOptions {
    pub enabled: bool,
    pub languages: String,
}
impl Default for OcrOptions {
    fn default() -> Self {
        Self { enabled: false, languages: "kor+eng".into() }
    }
}
impl OcrOptions {
    pub fn validate(&self) -> Result<()> {
        if !matches!(self.languages.as_str(), "kor" | "eng" | "kor+eng" | "eng+kor") {
            bail!("ocr-languages-unsupported")
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TextSegment {
    pub start_byte: usize,
    pub end_byte: usize,
    pub page: Option<u32>,
    pub section: Option<u32>,
    pub paragraph: Option<u32>,
    /// source = PDF page; rendered = Office's rendered PDF page;
    /// image = raster frame. Absent for HWP/HWPX section/paragraph references.
    pub page_kind: Option<String>,
    pub method: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TextExtraction {
    pub v: u32,
    pub text: String,
    pub truncated: bool,
    pub method: String,
    pub language: String,
    pub segments: Vec<TextSegment>,
    pub pages_total: Option<u32>,
    pub pages_indexed: u32,
    pub warnings: Vec<String>,
}

fn known_method(method: &str) -> bool {
    matches!(method, "plain" | "hwp5" | "hwpx" | "pdf-text" | "ocr" | "pdf-text+ocr")
}
impl TextExtraction {
    pub fn empty(method: &str) -> Self {
        Self {
            v: 2,
            text: String::new(),
            truncated: false,
            method: method.to_owned(),
            language: "und".into(),
            segments: Vec::new(),
            pages_total: None,
            pages_indexed: 0,
            warnings: Vec::new(),
        }
    }
    pub fn json_limit(max: usize) -> usize {
        max.saturating_mul(2).saturating_add(MAX_SEGMENTS * 256).saturating_add(65_536)
    }
    pub fn validate(&self, max: usize) -> Result<()> {
        if self.v != 2
            || self.text.len() > max.min(MAX_TEXT_BYTES)
            || self.segments.len() > MAX_SEGMENTS
            || !known_method(&self.method)
            || !matches!(self.language.as_str(), "und" | "kor" | "eng" | "kor+eng" | "eng+kor")
            || self.warnings.len() > 16
            || self.warnings.iter().any(|warning| {
                warning.len() > 64 || !warning.bytes().all(|byte| byte.is_ascii_lowercase() || byte == b'-')
            })
        {
            bail!("fulltext-invalid-response")
        }
        if self.pages_total.is_some_and(|total| total == 0 || self.pages_indexed > total) || self.pages_indexed > 500 {
            bail!("fulltext-invalid-response")
        }
        let mut previous = 0;
        for segment in &self.segments {
            if segment.start_byte < previous
                || segment.end_byte <= segment.start_byte
                || segment.end_byte > self.text.len()
                || !self.text.is_char_boundary(segment.start_byte)
                || !self.text.is_char_boundary(segment.end_byte)
                || !known_method(&segment.method)
                || segment.method == "pdf-text+ocr"
            {
                bail!("fulltext-invalid-response")
            }
            if segment.page == Some(0) || segment.section == Some(0) || segment.paragraph == Some(0) {
                bail!("fulltext-invalid-response")
            }
            if let Some(page) = segment.page {
                if page > self.pages_indexed
                    || self.pages_total.is_none_or(|total| page > total)
                    || segment.section.is_some()
                    || segment.paragraph.is_some()
                    || !matches!(segment.page_kind.as_deref(), Some("source" | "rendered" | "image"))
                {
                    bail!("fulltext-invalid-response")
                }
            } else if segment.page_kind.is_some() {
                bail!("fulltext-invalid-response")
            }
            if matches!(segment.method.as_str(), "hwp5" | "hwpx")
                && (segment.page.is_some() || segment.section.is_none() || segment.paragraph.is_none())
            {
                bail!("fulltext-invalid-response")
            }
            previous = segment.end_byte;
        }
        if !self.text.trim().is_empty() && self.segments.is_empty() {
            bail!("fulltext-invalid-response")
        }
        if normalize_text(&self.text, max).0 != self.text {
            bail!("fulltext-invalid-response")
        }
        Ok(())
    }
    pub fn warning(&mut self, warning: &str) {
        if self.warnings.len() < 16 && !self.warnings.iter().any(|value| value == warning) {
            self.warnings.push(warning.into())
        }
    }
}

pub fn normalize_text(raw: &str, max: usize) -> (String, bool) {
    let normalized = icu_normalizer::ComposingNormalizer::new_nfc().normalize(raw);
    let mut text = String::with_capacity(normalized.len().min(max));
    let mut truncated = false;
    for ch in normalized.chars() {
        let mapped = match ch {
            '\r' => '\n',
            '\n' | '\t' => ch,
            ch if ch.is_control() => ' ',
            _ => ch,
        };
        if mapped.len_utf8() > max.saturating_sub(text.len()) {
            truncated = true;
            break;
        }
        text.push(mapped)
    }
    (text, truncated)
}

pub struct TextBuilder {
    pub result: TextExtraction,
    max: usize,
}
impl TextBuilder {
    pub fn new(method: &str, max: usize) -> Self {
        Self { result: TextExtraction::empty(method), max: max.clamp(1, MAX_TEXT_BYTES) }
    }
    pub fn remaining(&self) -> usize {
        self.max.saturating_sub(self.result.text.len()).saturating_sub(usize::from(!self.result.text.is_empty()))
    }
    pub fn full(&self) -> bool {
        self.remaining() == 0 || self.result.segments.len() >= MAX_SEGMENTS
    }
    pub fn push(
        &mut self,
        raw: &str,
        method: &str,
        page: Option<u32>,
        page_kind: Option<&str>,
        section: Option<u32>,
        paragraph: Option<u32>,
    ) {
        if raw.trim().is_empty() {
            return;
        }
        if self.result.segments.len() >= MAX_SEGMENTS {
            self.result.truncated = true;
            self.result.warning("segment-budget");
            return;
        }
        let (text, truncated) = normalize_text(raw.trim(), self.remaining());
        self.result.truncated |= truncated;
        if truncated {
            self.result.warning("text-budget")
        }
        if text.is_empty() {
            return;
        }
        if !self.result.text.is_empty() {
            self.result.text.push('\n')
        }
        let start_byte = self.result.text.len();
        self.result.text.push_str(&text);
        self.result.segments.push(TextSegment {
            start_byte,
            end_byte: self.result.text.len(),
            page,
            section,
            paragraph,
            page_kind: page_kind.map(ToOwned::to_owned),
            method: method.to_owned(),
        });
    }
    pub fn finish(self) -> Result<TextExtraction> {
        self.result.validate(self.max)?;
        Ok(self.result)
    }
}

fn bounded_read(reader: impl Read, max: usize) -> Result<Vec<u8>> {
    let mut data = Vec::with_capacity(max.min(65_536));
    reader.take(max as u64 + 1).read_to_end(&mut data)?;
    if data.len() > max {
        bail!("document-expanded-too-large")
    }
    Ok(data)
}
fn attr(start: &BytesStart<'_>, name: &[u8]) -> Result<Option<String>> {
    let mut found = None;
    for attribute in start.attributes() {
        let attribute = attribute?;
        if attribute.key.as_ref() == name {
            if found.is_some() {
                bail!("document-invalid-xml")
            }
            found = Some(attribute.normalized_value(quick_xml::XmlVersion::Implicit1_0)?.into_owned())
        }
    }
    Ok(found)
}
fn bound_namespace(value: &ResolveResult<'_>, expected: &[u8]) -> bool {
    matches!(value,ResolveResult::Bound(namespace) if namespace.as_ref()==expected)
}

struct XmlBudget {
    depth: usize,
    events: usize,
    roots: usize,
}
impl XmlBudget {
    fn new() -> Self {
        Self { depth: 0, events: 0, roots: 0 }
    }
    fn observe(&mut self, event: &Event<'_>) -> Result<()> {
        self.events += 1;
        if self.events > MAX_XML_EVENTS {
            bail!("document-xml-budget")
        }
        match event {
            Event::Start(_) => {
                if self.depth == 0 {
                    self.roots += 1
                }
                self.depth += 1;
                if self.depth > 64 || self.roots > 1 {
                    bail!("document-invalid-xml")
                }
            }
            Event::Empty(_) => {
                if self.depth == 0 {
                    self.roots += 1;
                    if self.roots > 1 {
                        bail!("document-invalid-xml")
                    }
                }
            }
            Event::End(_) => self.depth = self.depth.checked_sub(1).context("document-invalid-xml")?,
            Event::DocType(_) => bail!("document-external-entity-forbidden"),
            Event::PI(_) => bail!("document-processing-instruction-unsupported"),
            Event::Text(text) if self.depth == 0 => {
                if !text.xml10_content()?.trim().is_empty() {
                    bail!("document-invalid-xml")
                }
            }
            Event::CData(_) if self.depth == 0 => bail!("document-invalid-xml"),
            Event::GeneralRef(reference) => {
                if self.depth == 0 {
                    bail!("document-invalid-xml")
                }
                entity(reference)?;
            }
            Event::Eof if self.depth != 0 || self.roots != 1 => bail!("document-invalid-xml"),
            _ => {}
        }
        Ok(())
    }
}
fn entity(reference: &quick_xml::events::BytesRef<'_>) -> Result<char> {
    if let Some(ch) = reference.resolve_char_ref()? {
        return Ok(ch);
    }
    match reference.decode()?.as_ref() {
        "amp" => Ok('&'),
        "lt" => Ok('<'),
        "gt" => Ok('>'),
        "quot" => Ok('"'),
        "apos" => Ok('\''),
        _ => bail!("document-external-entity-forbidden"),
    }
}
fn check_xml_flags(data: &[u8]) -> Result<()> {
    let xml = std::str::from_utf8(data).context("document-invalid-xml")?;
    let mut reader = NsReader::from_str(xml);
    let mut budget = XmlBudget::new();
    loop {
        let event = reader.read_event()?;
        budget.observe(&event)?;
        match event {
            Event::Start(ref node) | Event::Empty(ref node) => {
                let local = node.local_name();
                let name = local.as_ref();
                if matches!(name, b"encryption-data" | b"EncryptedData" | b"encryption" | b"Encryption") {
                    bail!("document-encrypted")
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(())
}
fn section_path(href: &str) -> Result<String> {
    let file = href.strip_prefix("Contents/").unwrap_or(href);
    let number = file
        .strip_prefix("section")
        .and_then(|value| value.strip_suffix(".xml"))
        .context("document-spine-unsupported")?;
    if number.is_empty() || number.len() > 6 || !number.bytes().all(|byte| byte.is_ascii_digit()) {
        bail!("document-spine-unsupported")
    }
    Ok(format!("Contents/{file}"))
}
fn hwpx_spine(data: &[u8]) -> Result<Vec<String>> {
    let xml = std::str::from_utf8(data).context("document-invalid-xml")?;
    let mut reader = NsReader::from_str(xml);
    let mut budget = XmlBudget::new();
    let mut items = BTreeMap::new();
    let mut references = Vec::new();
    let mut manifest_depth = None;
    let mut spine_depth = None;
    let mut root_valid = false;
    loop {
        let (namespace, event) = reader.read_resolved_event()?;
        let opf = bound_namespace(&namespace, OPF);
        budget.observe(&event)?;
        match event {
            Event::Start(ref node) | Event::Empty(ref node) => {
                let local = node.local_name();
                let name = local.as_ref();
                if budget.depth == 1 && opf && name == b"package" {
                    root_valid = true
                }
                if opf && name == b"manifest" {
                    manifest_depth = Some(budget.depth)
                }
                if opf && name == b"spine" {
                    spine_depth = Some(budget.depth)
                }
                if opf && name == b"item" && manifest_depth.is_some() {
                    let id = attr(node, b"id")?
                        .filter(|value| !value.is_empty() && value.len() <= 256)
                        .context("document-invalid-spine")?;
                    let href =
                        attr(node, b"href")?.filter(|value| value.len() <= 1024).context("document-invalid-spine")?;
                    if items.insert(id, href).is_some() || items.len() > 4096 {
                        bail!("document-invalid-spine")
                    }
                }
                if opf && name == b"itemref" && spine_depth.is_some() {
                    let id = attr(node, b"idref")?.context("document-invalid-spine")?;
                    let linear = attr(node, b"linear")?.unwrap_or_else(|| "yes".into());
                    references.push((id, linear));
                    if references.len() > MAX_SECTIONS + 1 {
                        bail!("document-section-budget")
                    }
                }
            }
            Event::End(ref node) => {
                if opf && node.local_name().as_ref() == b"manifest" {
                    manifest_depth = None
                }
                if opf && node.local_name().as_ref() == b"spine" {
                    spine_depth = None
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if !root_valid {
        bail!("document-invalid-spine")
    }
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for (id, linear) in references {
        let href = items.get(&id).context("document-invalid-spine")?;
        if linear == "no" && matches!(href.as_str(), "header.xml" | "Contents/header.xml") {
            continue;
        }
        let path = section_path(href)?;
        if !seen.insert(path.clone()) {
            bail!("document-invalid-spine")
        }
        out.push(path);
    }
    if out.is_empty() || out.len() > MAX_SECTIONS {
        bail!("document-invalid-spine")
    }
    Ok(out)
}
fn flush_paragraph(builder: &mut TextBuilder, buffer: &mut String, section: u32, paragraph: Option<u32>) {
    if let Some(paragraph) = paragraph {
        builder.push(buffer, "hwpx", None, None, Some(section), Some(paragraph))
    }
    buffer.clear()
}
fn hwpx_section(data: &[u8], section: u32, builder: &mut TextBuilder) -> Result<()> {
    let xml = std::str::from_utf8(data).context("document-invalid-xml")?;
    let mut reader = NsReader::from_str(xml);
    let mut budget = XmlBudget::new();
    let mut paragraphs = Vec::new();
    let mut number = 0u32;
    let mut text_depth = None;
    let mut text = String::new();
    let mut section_root = false;
    loop {
        let (namespace, event) = reader.read_resolved_event()?;
        let para = bound_namespace(&namespace, PARA);
        let sect = bound_namespace(&namespace, SECTION);
        budget.observe(&event)?;
        match event {
            Event::Start(ref node) | Event::Empty(ref node) => {
                let local = node.local_name();
                let name = local.as_ref();
                let empty = matches!(event, Event::Empty(_));
                if budget.depth == 1 && !empty && sect && name == b"sec" {
                    section_root = true
                }
                if para
                    && matches!(name, b"deleteBegin" | b"deleteEnd" | b"insertBegin" | b"insertEnd" | b"trackChange")
                {
                    bail!("document-tracked-changes-unsupported")
                }
                if para && name == b"p" {
                    flush_paragraph(builder, &mut text, section, paragraphs.last().copied());
                    number = number.checked_add(1).context("document-paragraph-budget")?;
                    if !empty {
                        paragraphs.push(number)
                    }
                } else if para && name == b"t" && !paragraphs.is_empty() && !empty {
                    if text_depth.is_some() {
                        bail!("document-invalid-xml")
                    }
                    text_depth = Some(budget.depth)
                } else if para
                    && !paragraphs.is_empty()
                    && matches!(name, b"tab" | b"lineBreak" | b"nbSpace" | b"fwSpace")
                {
                    text.push(if name == b"tab" {
                        '\t'
                    } else if name == b"lineBreak" {
                        '\n'
                    } else {
                        ' '
                    })
                }
            }
            Event::End(ref node) => {
                if para && node.local_name().as_ref() == b"t" {
                    text_depth = None
                }
                if para && node.local_name().as_ref() == b"p" {
                    flush_paragraph(builder, &mut text, section, paragraphs.last().copied());
                    paragraphs.pop();
                }
            }
            Event::Text(ref value) if text_depth.is_some() => text.push_str(&value.xml10_content()?),
            Event::CData(ref value) if text_depth.is_some() => text.push_str(&value.decode()?),
            Event::GeneralRef(ref value) if text_depth.is_some() => text.push(entity(value)?),
            Event::Eof => break,
            _ => {}
        }
        if text.len() > XML_MAX {
            bail!("document-paragraph-budget")
        }
    }
    if !section_root || !paragraphs.is_empty() {
        bail!("document-invalid-section")
    }
    Ok(())
}
fn zip_entry<R: Read + Seek>(archive: &mut zip::ZipArchive<R>, name: &str, max: usize) -> Result<Vec<u8>> {
    let file = archive.by_name(name).context("document-entry-missing")?;
    if file.encrypted() {
        bail!("document-encrypted")
    }
    if file.size() > max as u64 {
        bail!("document-expanded-too-large")
    }
    bounded_read(file, max)
}
fn hwpx(file: File, max: usize) -> Result<TextExtraction> {
    let mut archive = zip::ZipArchive::new(file).context("document-invalid-hwpx")?;
    if archive.len() > 4096 {
        bail!("document-entry-budget")
    }
    let mut seen = BTreeSet::new();
    let mut total = 0u64;
    for index in 0..archive.len() {
        let item = archive.by_index_raw(index)?;
        let name = item.name().context("document-unsafe-entry")?;
        let name = name.as_ref();
        if !seen.insert(name.to_owned())
            || name.starts_with('/')
            || name.contains('\\')
            || name.contains(':')
            || name.trim_end_matches('/').split('/').any(|component| matches!(component, "" | "." | ".."))
            || item.unix_mode().is_some_and(|mode| mode & 0o170000 == 0o120000)
        {
            bail!("document-unsafe-entry")
        }
        if item.encrypted() {
            bail!("document-encrypted")
        }
        total = total.checked_add(item.size()).context("document-expanded-too-large")?;
        if total > PACKAGE_MAX {
            bail!("document-expanded-too-large")
        }
    }
    if zip_entry(&mut archive, "mimetype", 64)? != b"application/hwp+zip" {
        bail!("document-invalid-hwpx")
    }
    if seen.contains("META-INF/manifest.xml") {
        check_xml_flags(&zip_entry(&mut archive, "META-INF/manifest.xml", MANIFEST_MAX)?)?
    }
    let spine = hwpx_spine(&zip_entry(&mut archive, "Contents/content.hpf", MANIFEST_MAX)?)?;
    let mut builder = TextBuilder::new("hwpx", max);
    for (index, name) in spine.iter().enumerate() {
        hwpx_section(&zip_entry(&mut archive, name, XML_MAX)?, index as u32 + 1, &mut builder)?;
    }
    builder.finish()
}

fn hwp_flags(header: &[u8]) -> Result<bool> {
    if header.len() != 256
        || !header[..32].starts_with(b"HWP Document File")
        || header[17..32].iter().any(|byte| *byte != 0)
    {
        bail!("document-invalid-hwp")
    }
    let version = u32::from_le_bytes(header[32..36].try_into()?);
    if version >> 24 != 5 || (version >> 16) & 255 != 0 {
        bail!("document-hwp-version-unsupported")
    }
    let flags = u32::from_le_bytes(header[36..40].try_into()?);
    if flags & ((1 << 1) | (1 << 4) | (1 << 8) | (1 << 10) | (1 << 13)) != 0 {
        bail!("document-encrypted")
    }
    if flags & (1 << 2) != 0 {
        bail!("document-distribution-unsupported")
    }
    if flags & (1 << 15) != 0 {
        bail!("document-tracked-changes-unsupported")
    }
    if flags >> 18 != 0 {
        bail!("document-hwp-flags-unsupported")
    }
    Ok(flags & 1 != 0)
}
fn hwp_paragraph(data: &[u8]) -> Result<String> {
    if data.len() % 2 != 0 {
        bail!("document-invalid-hwp-record")
    }
    let words = data.chunks_exact(2).map(|bytes| u16::from_le_bytes([bytes[0], bytes[1]])).collect::<Vec<_>>();
    let mut kept = Vec::with_capacity(words.len());
    let mut index = 0;
    while index < words.len() {
        let word = words[index];
        match word {
            1..=9 | 11..=12 | 14..=23 => {
                if index + 8 > words.len() || words[index + 7] != word {
                    bail!("document-invalid-hwp-control")
                }
                kept.push(if word == 9 { 9 } else { 32 });
                index += 8;
            }
            10 | 13 => {
                kept.push(10);
                index += 1;
            }
            24 => {
                kept.push(45);
                index += 1;
            }
            0 | 25..=31 => {
                kept.push(32);
                index += 1;
            }
            _ => {
                kept.push(word);
                index += 1;
            }
        }
    }
    String::from_utf16(&kept).context("document-invalid-hwp-text")
}
fn hwp_section(data: &[u8], section: u32, builder: &mut TextBuilder) -> Result<()> {
    let mut offset = 0usize;
    let mut records = 0usize;
    let mut paragraph = 0u32;
    let mut text = String::new();
    while offset < data.len() {
        if data.len() - offset < 4 {
            bail!("document-invalid-hwp-record")
        }
        let header = u32::from_le_bytes(data[offset..offset + 4].try_into()?);
        offset += 4;
        let tag = header & 1023;
        let mut size = (header >> 20) as usize;
        if size == 4095 {
            if data.len() - offset < 4 {
                bail!("document-invalid-hwp-record")
            }
            size = u32::from_le_bytes(data[offset..offset + 4].try_into()?) as usize;
            offset += 4;
        }
        if size > data.len() - offset {
            bail!("document-invalid-hwp-record")
        }
        let content = &data[offset..offset + size];
        offset += size;
        records += 1;
        if records > 1_000_000 {
            bail!("document-record-budget")
        }
        if tag == 66 {
            if paragraph > 0 {
                builder.push(&text, "hwp5", None, None, Some(section), Some(paragraph));
                text.clear()
            }
            if content.len() < 22 {
                bail!("document-invalid-hwp-paragraph")
            }
            paragraph = paragraph.checked_add(1).context("document-paragraph-budget")?;
        } else if tag == 67 {
            if paragraph == 0 {
                bail!("document-invalid-hwp-paragraph")
            }
            text.push_str(&hwp_paragraph(content)?);
            if text.len() > XML_MAX {
                bail!("document-paragraph-budget")
            }
        }
    }
    if paragraph > 0 {
        builder.push(&text, "hwp5", None, None, Some(section), Some(paragraph))
    }
    Ok(())
}
fn hwp(file: File, max: usize) -> Result<TextExtraction> {
    let mut compound = cfb::CompoundFile::open(file).context("document-invalid-hwp")?;
    let header = bounded_read(compound.open_stream("/FileHeader").context("document-invalid-hwp")?, 256)?;
    let compressed = hwp_flags(&header)?;
    let mut sections = BTreeMap::new();
    let mut entries = 0usize;
    for entry in compound.read_storage("/BodyText").context("document-invalid-hwp")? {
        entries += 1;
        if entries > MAX_SECTIONS {
            bail!("document-section-budget")
        }
        if !entry.is_stream() {
            bail!("document-invalid-hwp-section")
        }
        let number = entry
            .name()
            .strip_prefix("Section")
            .filter(|value| !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()))
            .and_then(|value| value.parse::<usize>().ok())
            .context("document-invalid-hwp-section")?;
        if number >= MAX_SECTIONS
            || entry.len() > XML_MAX as u64
            || sections.insert(number, entry.path().to_path_buf()).is_some()
        {
            bail!("document-section-budget")
        }
    }
    if sections.is_empty() || sections.keys().copied().ne(0..sections.len()) {
        bail!("document-invalid-hwp-section")
    }
    let mut total = 0usize;
    let mut builder = TextBuilder::new("hwp5", max);
    for (number, path) in sections {
        let stream = compound.open_stream(path)?;
        let data = if compressed {
            bounded_read(flate2::read::DeflateDecoder::new(stream), XML_MAX)?
        } else {
            bounded_read(stream, XML_MAX)?
        };
        total = total.checked_add(data.len()).context("document-expanded-too-large")?;
        if total > 64 * 1024 * 1024 {
            bail!("document-expanded-too-large")
        }
        hwp_section(&data, number as u32 + 1, &mut builder)?;
    }
    builder.finish()
}

pub fn extract_native(kind: &str, path: &Path, max: usize) -> Result<TextExtraction> {
    if !path.is_absolute() || max == 0 || max > MAX_TEXT_BYTES {
        bail!("document-invalid-request")
    }
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.len() > SOURCE_MAX {
        bail!("document-source-too-large")
    }
    match kind {
        "hwp" => hwp(file, max),
        "hwpx" => hwpx(file, max),
        _ => bail!("document-format-unsupported"),
    }
}
pub fn run_cli(args: Vec<String>) -> Result<()> {
    if args.len() != 3 {
        bail!("document-invalid-request")
    }
    let result = extract_native(&args[0], Path::new(&args[1]), args[2].parse().context("document-invalid-request")?);
    // Errors are a stable, bounded protocol. Raw parser diagnostics and source
    // snippets never leave the confined child via stderr or the API.
    match result {
        Ok(value) => {
            serde_json::to_writer(std::io::stdout().lock(), &value)?;
            Ok(())
        }
        Err(error) => {
            let code = stable_error(&error);
            writeln!(std::io::stdout().lock(), "{}", serde_json::json!({"error":code}))?;
            bail!("{code}")
        }
    }
}
pub fn stable_error(error: &anyhow::Error) -> &'static str {
    let text = error.to_string();
    if text.contains("encrypted") {
        "document-encrypted"
    } else if text.contains("distribution") {
        "document-distribution-unsupported"
    } else if text.contains("tracked-changes") {
        "document-tracked-changes-unsupported"
    } else if text.contains("unsupported") {
        "document-format-unsupported"
    } else if text.contains("budget") || text.contains("too-large") {
        "document-budget-exceeded"
    } else {
        "document-invalid"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    fn hwpx_file(
        sections: &[(&str, &str)],
        order: &[&str],
        extra: &[(&str, &str)],
    ) -> (tempfile::TempDir, std::path::PathBuf) {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("test.hwpx");
        let mut zip = zip::ZipWriter::new(File::create(&path).unwrap());
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file("mimetype", options).unwrap();
        zip.write_all(b"application/hwp+zip").unwrap();
        let mut manifest = String::new();
        for (name, _) in sections {
            manifest.push_str(&format!("<opf:item id=\"{name}\" href=\"{name}.xml\"/>"))
        }
        let spine = order.iter().map(|name| format!("<opf:itemref idref=\"{name}\"/>")).collect::<String>();
        zip.start_file("Contents/content.hpf", options).unwrap();
        write!(zip,"<opf:package xmlns:opf=\"http://www.idpf.org/2007/opf\"><opf:manifest>{manifest}</opf:manifest><opf:spine>{spine}</opf:spine></opf:package>").unwrap();
        for (name, text) in sections {
            zip.start_file(format!("Contents/{name}.xml"), options).unwrap();
            write!(zip,"<hs:sec xmlns:hs=\"http://www.hancom.co.kr/hwpml/2011/section\" xmlns:hp=\"http://www.hancom.co.kr/hwpml/2011/paragraph\">{text}</hs:sec>").unwrap();
        }
        for (name, text) in extra {
            zip.start_file(*name, options).unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        (directory, path)
    }
    fn record(tag: u32, data: &[u8], extended: bool) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&(tag | ((if extended { 4095 } else { data.len() as u32 }) << 20)).to_le_bytes());
        if extended {
            bytes.extend_from_slice(&(data.len() as u32).to_le_bytes())
        }
        bytes.extend_from_slice(data);
        bytes
    }
    fn hwp_file(flags: u32, body: &[u8]) -> (tempfile::TempDir, std::path::PathBuf) {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("test.hwp");
        let mut compound = cfb::CompoundFile::create(
            std::fs::OpenOptions::new().read(true).write(true).create_new(true).open(&path).unwrap(),
        )
        .unwrap();
        let mut header = vec![0; 256];
        header[..17].copy_from_slice(b"HWP Document File");
        header[32..36].copy_from_slice(&0x05000300u32.to_le_bytes());
        header[36..40].copy_from_slice(&flags.to_le_bytes());
        compound.create_stream("/FileHeader").unwrap().write_all(&header).unwrap();
        compound.create_storage("/BodyText").unwrap();
        let bytes = if flags & 1 != 0 {
            let mut encoder = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
            encoder.write_all(body).unwrap();
            encoder.finish().unwrap()
        } else {
            body.to_vec()
        };
        compound.create_stream("/BodyText/Section0").unwrap().write_all(&bytes).unwrap();
        drop(compound);
        (directory, path)
    }
    #[test]
    fn hwpx_uses_spine_order_and_preserves_korean_and_nested_paragraph_locations() {
        let (_directory, path) = hwpx_file(
            &[
                ("section0", "<hp:p><hp:run><hp:t>둘째</hp:t></hp:run></hp:p>"),
                (
                    "section1",
                    "<hp:p><hp:run><hp:t>한글 &amp; &#49;</hp:t><hp:tbl><hp:p><hp:run><hp:t>표 안 needle</hp:t></hp:run></hp:p></hp:tbl><hp:t>뒤</hp:t></hp:run></hp:p>",
                ),
            ],
            &["section1", "section0"],
            &[],
        );
        let result = extract_native("hwpx", &path, 1024).unwrap();
        assert_eq!(result.text, "한글 & 1\n표 안 needle\n뒤\n둘째");
        assert_eq!(
            result
                .segments
                .iter()
                .map(|segment| (segment.section, segment.paragraph, segment.page))
                .collect::<Vec<_>>(),
            vec![
                (Some(1), Some(1), None),
                (Some(1), Some(2), None),
                (Some(1), Some(1), None),
                (Some(2), Some(1), None)
            ]
        );
    }
    #[test]
    fn hwpx_refuses_encryption_external_entities_and_unsafe_entries() {
        let section = "<hp:p><hp:run><hp:t>needle</hp:t></hp:run></hp:p>";
        for extra in
            [[("META-INF/manifest.xml", "<manifest><encryption-data/></manifest>")], [("../outside", "secret")]]
        {
            let (_directory, path) = hwpx_file(&[("section0", section)], &["section0"], &extra);
            assert!(extract_native("hwpx", &path, 1024).is_err());
        }
        let mut builder = TextBuilder::new("hwpx", 1024);
        assert!(
            hwpx_section(
                b"<!DOCTYPE x [<!ENTITY external SYSTEM 'file:///etc/passwd'>]><x>&external;</x>",
                1,
                &mut builder
            )
            .is_err()
        );
        let (_directory, path) =
            hwpx_file(&[("section0", "<hp:p><hp:run><hp:t>&unknown;</hp:t></hp:run></hp:p>")], &["section0"], &[]);
        assert!(extract_native("hwpx", &path, 1024).is_err());
    }
    #[test]
    fn hwpx_does_not_treat_fake_namespaces_or_preview_text_as_the_body() {
        let (_directory, path) = hwpx_file(
            &[("section0", "<fake:p xmlns:fake=\"urn:fake\"><fake:t>hidden needle</fake:t></fake:p>")],
            &["section0"],
            &[("Preview/PrvText.txt", "private preview needle")],
        );
        assert!(extract_native("hwpx", &path, 1024).unwrap().text.is_empty());
        assert!(hwpx_spine(b"<package><manifest/><spine/></package>").is_err());
    }
    #[test]
    fn hwp_reads_raw_deflate_extended_records_and_skips_binary_controls() {
        let mut words = "한글 ".encode_utf16().collect::<Vec<_>>();
        words.extend([9, 0xffff, 0, 0, 0, 0, 0, 9]);
        words.extend("needle\n".encode_utf16());
        let payload = words.iter().flat_map(|word| word.to_le_bytes()).collect::<Vec<_>>();
        let mut body = record(66, &[0; 22], false);
        body.extend(record(67, &payload, true));
        for flags in [0, 1] {
            let (_directory, path) = hwp_file(flags, &body);
            let result = extract_native("hwp", &path, 1024).unwrap();
            assert_eq!(result.text, "한글 \tneedle");
            assert_eq!(result.segments[0].section, Some(1));
            assert_eq!(result.segments[0].paragraph, Some(1));
            assert_eq!(result.segments[0].page, None);
        }
    }
    #[test]
    fn hwp_refuses_protected_distribution_and_incomplete_records() {
        let mut body = record(66, &[0; 22], false);
        body.extend(record(
            67,
            &"needle".encode_utf16().flat_map(|word| word.to_le_bytes()).collect::<Vec<_>>(),
            false,
        ));
        for flags in [1 << 1, 1 << 2, 1 << 4, 1 << 8, 1 << 10, 1 << 13, 1 << 15] {
            let (_directory, path) = hwp_file(flags, &body);
            assert!(extract_native("hwp", &path, 1024).is_err());
        }
        body.pop();
        let (_directory, path) = hwp_file(0, &body);
        assert!(extract_native("hwp", &path, 1024).is_err());
        assert!(hwp_paragraph(&[9, 0, 1, 0]).is_err());
        assert!(hwp_paragraph(&[0, 0xd8]).is_err());
    }
    #[test]
    fn text_and_decompression_budgets_are_explicit_and_utf8_safe() {
        let mut builder = TextBuilder::new("hwpx", 5);
        builder.push("한글needle", "hwpx", None, None, Some(1), Some(1));
        let result = builder.finish().unwrap();
        assert_eq!(result.text, "한");
        assert!(result.truncated);
        assert_eq!(result.warnings, ["text-budget"]);
        assert!(bounded_read(Cursor::new(vec![0; 65]), 64).is_err());
        let mut malformed = result;
        malformed.segments[0].end_byte = 1;
        assert!(malformed.validate(5).is_err());
    }
    #[test]
    fn malformed_spine_and_depth_cannot_select_unbounded_or_external_documents() {
        for href in ["../section0.xml", "https://host/section0.xml", "section0.xml?remote=1", "section.xml"] {
            assert!(section_path(href).is_err());
        }
        let xml = format!("{}{}", "<x>".repeat(65), "</x>".repeat(65));
        assert!(check_xml_flags(xml.as_bytes()).is_err());
        let (_directory, path) =
            hwpx_file(&[("section0", "<hp:p><hp:run><hp:t>x</hp:t></hp:run></hp:p>")], &["section0", "section0"], &[]);
        assert!(extract_native("hwpx", &path, 1024).is_err());
    }
}
