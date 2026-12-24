//! Public keys of SSH as people paste them: the line of a `.pub` file, or the block that PuTTYgen saves.
//!
//! What is kept is only the kind and the key itself. Options in front of a key, which could tell sshd to
//! run something, are not understood here and so never get in.
use anyhow::{Result, bail};
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD},
};

const BLOCK: (&str, &str) = ("---- BEGIN SSH2 PUBLIC KEY ----", "---- END SSH2 PUBLIC KEY ----");

/// More than the longest RSA key needs. The server drops an account with a key that is not as it should be,
/// so nothing may be taken here that it would refuse.
const LONGEST: usize = 4096;

#[derive(Debug, PartialEq)]
pub struct Key {
    /// Kind and key with one space between them, as sshd reads them.
    pub line: String,
    /// What the key says about itself, usually `name@computer`.
    pub comment: String,
}

/// Reads what somebody pasted.
pub fn read(text: &str) -> Result<Key> {
    let text = text.trim();
    if text.contains("PRIVATE KEY") || text.starts_with("PuTTY-User-Key-File") {
        bail!("ssh-key-private")
    }
    let (said, encoded, comment) = if let Some(block) = text.strip_prefix(BLOCK.0) {
        let Some(block) = block.trim_end().strip_suffix(BLOCK.1) else { bail!("ssh-key-invalid") };
        let (encoded, comment) = unfold(block);
        (None, encoded, comment)
    } else {
        // More than one line is more than one key, or something else.
        let mut words = text.split([' ', '\t']).filter(|word| !word.is_empty());
        let (Some(kind), Some(encoded), false) = (words.next(), words.next(), text.contains(['\n', '\r'])) else {
            bail!("ssh-key-invalid")
        };
        (Some(kind), encoded.to_owned(), words.collect::<Vec<_>>().join(" "))
    };
    let Ok(blob) = STANDARD.decode(&encoded) else { bail!("ssh-key-invalid") };
    let kind = kind(&blob)?;
    if said.is_some_and(|said| said != kind) {
        bail!("ssh-key-invalid")
    }
    let line = format!("{kind} {}", STANDARD.encode(&blob));
    if line.len() > LONGEST {
        bail!("ssh-key-invalid")
    }
    Ok(Key { line, comment })
}
/// Key and comment of the block form (RFC 4716).
fn unfold(block: &str) -> (String, String) {
    let (mut encoded, mut comment, mut goes_on) = (String::new(), String::new(), false);
    for line in block.lines().map(str::trim) {
        // A header ends with `\` when it goes on in the next line.
        let header = goes_on || line.contains(':');
        goes_on = header && line.ends_with('\\');
        if !header {
            encoded += line;
        } else if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("comment")
        {
            comment = value.trim().trim_end_matches('\\').trim_matches('"').to_owned();
        }
    }
    (encoded, comment)
}

/// Whether a line is one that `read` makes.
pub fn is_line(line: &str) -> bool {
    read(line).is_ok_and(|key| key.line == line)
}
/// What `ssh-keygen -l` shows after `SHA256:`.
pub fn fingerprint(line: &str) -> String {
    let blob = line.split(' ').nth(1).and_then(|encoded| STANDARD.decode(encoded).ok()).unwrap_or_default();
    STANDARD_NO_PAD.encode(crate::security::sha256(&blob))
}

/// The parts of a key, each with its length in front.
struct Parts<'a>(&'a [u8]);
impl<'a> Iterator for Parts<'a> {
    type Item = &'a [u8];
    fn next(&mut self) -> Option<&'a [u8]> {
        let (length, rest) = self.0.split_first_chunk::<4>()?;
        let (part, rest) = rest.split_at_checked(u32::from_be_bytes(*length) as usize)?;
        self.0 = rest;
        Some(part)
    }
}
/// The bits of a number, or nothing if it is not a positive one in its shortest form.
fn bits(number: &[u8]) -> Option<usize> {
    let digits = match number {
        [0, next, ..] if *next >= 0x80 => &number[1..],
        [first, ..] if (1..0x80).contains(first) => number,
        _ => return None,
    };
    Some(digits.len() * 8 - digits[0].leading_zeros() as usize)
}
/// The kind of a key, once every part of it is as that kind has it.
fn kind(blob: &[u8]) -> Result<&str> {
    let mut parts = Parts(blob);
    let kind = parts.next().and_then(|kind| std::str::from_utf8(kind).ok()).unwrap_or_default();
    let mut point = |curve: &str, size: usize| {
        parts.next() == Some(curve.as_bytes())
            && parts.next().is_some_and(|point| point.len() == size && point.first() == Some(&4))
    };
    let mut weak = false;
    let fine = match kind {
        "ssh-ed25519" => parts.next().is_some_and(|key| key.len() == 32),
        "ecdsa-sha2-nistp256" => point("nistp256", 65),
        "ecdsa-sha2-nistp384" => point("nistp384", 97),
        "ecdsa-sha2-nistp521" => point("nistp521", 133),
        // Keys on a stick such as a YubiKey. The last part says what they were made for.
        "sk-ssh-ed25519@openssh.com" => {
            parts.next().is_some_and(|key| key.len() == 32) && parts.next().is_some_and(|made_for| !made_for.is_empty())
        }
        "sk-ecdsa-sha2-nistp256@openssh.com" => {
            point("nistp256", 65) && parts.next().is_some_and(|made_for| !made_for.is_empty())
        }
        "ssh-rsa" => {
            let exponent = parts.next().and_then(bits).is_some_and(|bits| (2..=64).contains(&bits));
            let size = parts.next().and_then(bits).unwrap_or(0);
            weak = size < 2048;
            exponent && (1..=16_384).contains(&size)
        }
        "ssh-dss" => bail!("ssh-key-weak"),
        _ => false,
    };
    if !fine || !parts.0.is_empty() {
        bail!("ssh-key-invalid")
    }
    if weak {
        bail!("ssh-key-weak")
    }
    Ok(kind)
}

#[cfg(test)]
#[path = "ssh_key_tests.rs"]
pub mod tests;
