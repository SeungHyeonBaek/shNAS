//! Names that come from other systems. A Mac writes 한글 as separate letters, which Windows then shows as
//! ㅎㅏㄴㄱㅡㄹ, and an old Windows program writes the names in a ZIP file in its own code page.
use anyhow::Result;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use std::{borrow::Cow, fs, io::Read, path::Path};

/// The usual form of a name, in which 한 is one character.
pub fn composed(name: &str) -> Cow<'_, str> {
    if name.is_ascii() { Cow::Borrowed(name) } else { icu_normalizer::ComposingNormalizer::new_nfc().normalize(name) }
}

/// How `raw` is to be written below `root`: what is there already keeps its name, in whichever form it is,
/// and what is new gets the usual one. Two files whose names look the same would be the result otherwise.
pub fn settled(root: &Path, raw: &str) -> String {
    if raw.is_ascii() {
        return raw.to_owned();
    }
    let mut folder = root.to_owned();
    let mut parts = Vec::new();
    for part in raw.split('/') {
        if part == ".." {
            return raw.to_owned(); // refused by whoever makes a path of it
        }
        let there = |name: &str| fs::symlink_metadata(folder.join(name)).is_ok();
        let usual = composed(part);
        let name = if part.is_ascii() || there(part) {
            part.to_owned()
        } else if there(&usual) {
            usual.into_owned()
        } else {
            let apart = icu_normalizer::DecomposingNormalizer::new_nfd().normalize(part);
            if there(&apart) { apart.into_owned() } else { usual.into_owned() }
        };
        folder.push(&name);
        parts.push(name);
    }
    parts.join("/")
}

/// For the header that says what a download is called.
pub fn disposition(kind: &str, name: &str) -> String {
    const PLAIN: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'.').remove(b'_').remove(b'~');
    format!("{kind}; filename*=UTF-8''{}", utf8_percent_encode(&composed(name), PLAIN))
}

/// The name of a file in a ZIP file. Those without a mark are UTF-8 from newer programs, or in the code page
/// of the Windows on which they were made. Only Korean is told apart from the usual one, code page 437: the
/// bytes of its common syllables are lines and boxes there, which nobody has in a name.
pub fn in_zip<R: Read>(file: &zip::read::ZipFile<'_, R>) -> Result<String> {
    let raw = file.name_raw();
    let name = match std::str::from_utf8(raw) {
        Ok(name) => composed(name).into_owned(),
        Err(_) => match korean(raw) {
            Some(name) => name,
            None => composed(&file.name()?).into_owned(),
        },
    };
    Ok(name.replace('\\', "/")) // some programs for Windows write it that way
}

/// The name of a file in any other archive.
pub fn from_bytes(raw: &[u8]) -> String {
    let name = std::str::from_utf8(raw).map(Cow::Borrowed);
    let name = name.unwrap_or_else(|_| korean(raw).map_or_else(|| String::from_utf8_lossy(raw), Cow::Owned));
    composed(&name).into_owned()
}

fn korean(raw: &[u8]) -> Option<String> {
    let (mut at, mut common) = (0, false);
    while at < raw.len() {
        if raw[at] < 0x80 {
            at += 1;
            continue;
        }
        common |= (0xb0..=0xc8).contains(&raw[at]) && raw.get(at + 1).is_some_and(|next| *next >= 0xa1);
        at += 2;
    }
    let name = encoding_rs::EUC_KR.decode_without_bom_handling_and_without_replacement(raw)?;
    common.then(|| name.into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    const APART: &str = "\u{1112}\u{1161}\u{11ab}\u{1100}\u{1173}\u{11af}";

    #[test]
    fn new_names_are_composed_and_old_ones_stay() {
        let t = tempfile::tempdir().unwrap();
        assert_eq!(settled(t.path(), &format!("{APART}/{APART}.txt")), "한글/한글.txt");
        fs::create_dir(t.path().join(APART)).unwrap();
        for asked in [APART, "한글"] {
            assert_eq!(settled(t.path(), &format!("{asked}/{APART}.txt")), format!("{APART}/한글.txt"));
        }
        fs::create_dir(t.path().join("한글")).unwrap();
        assert_eq!(settled(t.path(), APART), APART);
        assert_eq!(settled(t.path(), "한글"), "한글");
        assert_eq!(settled(t.path(), "../한글"), "../한글");
    }

    #[test]
    fn old_korean_names_are_told_from_western_ones() {
        // 보고서/가격표 1.txt, 똠방각하 (which has a syllable outside of the first standard)
        let name = [&[0xba, 0xb8, 0xb0, 0xed, 0xbc, 0xad][..], b"/", &[0xb0, 0xa1], b" 1.txt"].concat();
        assert_eq!(korean(&name).unwrap(), "보고서/가 1.txt");
        assert_eq!(korean(&[0x8c, 0x63, 0xb9, 0xe6, 0xb0, 0xa2, 0xc7, 0xcf]).unwrap(), "똠방각하");
        for western in [&b"caf\x82.txt"[..], b"r\x82sum\x82.doc", b"\x9aber.txt", b"Gr\x94\xe1e.txt"] {
            assert!(korean(western).is_none(), "{western:?}");
        }
    }

    #[test]
    fn a_download_has_the_usual_name() {
        assert_eq!(disposition("inline", &format!("{APART}.txt")), "inline; filename*=UTF-8''%ED%95%9C%EA%B8%80.txt");
    }
}
