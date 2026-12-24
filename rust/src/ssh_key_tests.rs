use super::*;

/// Made with `ssh-keygen`. Nobody has the other halves.
pub const ED25519: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIGzxE8DlhXKnwKhXucpOLL9Rd8Cib3Svtar5PlpCedap";
pub const ECDSA: &str = "ecdsa-sha2-nistp256 AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAyNTYAAABBBLSRD0rRLCMd7twqyztgdBqLVcY9oohkFvRcbljwfvLYxlZHNs0AEbFmb7QBc5qbZ53T0ZEbzR7H+hcSXi4Yq1c=";
const ECDSA_384: &str = "ecdsa-sha2-nistp384 AAAAE2VjZHNhLXNoYTItbmlzdHAzODQAAAAIbmlzdHAzODQAAABhBEd/QjIPB7yq4MrFVtXeryTuqRn7kkuzVefw7/BPE3/YcQxGQo8iOnIQph9xxhZhUKWLbeboP3j7dTDODmyKydASwl39VD/oGXaiIG6OgBwXtMx8xBzfwG0r0eVRTjIZpw==";
const ECDSA_521: &str = "ecdsa-sha2-nistp521 AAAAE2VjZHNhLXNoYTItbmlzdHA1MjEAAAAIbmlzdHA1MjEAAACFBACiKW4JetQ0s0U/6UQ90LJW4JvLlHO8bwlsiepL1N6zR629LZpaaVW2sxOGcGJm/Gunj8JY79D6+sPI+moADWHWsAFLtMjGSD4rogDhyxEL31rfMsFjuTL9VkT4tR63oLv5KmEZy4UgQlGvCgdK+1+R5a2UWvoeBL21qVPLJefcIwPQ+Q==";
const RSA: &str = "ssh-rsa AAAAB3NzaC1yc2EAAAADAQABAAABAQDxw41G+1ecGnF/zMu4ueHNmNLr07kZRR88MUVsUS5QEdEUyt887qIArMgoxCSLDqvPVvK70gDHLcUQVvYnrQ9iLbmF6xGBmaJ1QK4/eThFPWYUY11FomNCi4s40NJ0v3CA19dA0f+v2svSnaxZCzMjzBGJVYBaGQGF+AXwxe+y+C7hSdu2fMokwgIqxt/QbVzbBQaxGUBnIklkvGZ9HuPg/VxiX8udxYu3/7xrCStfNJHDus3yBkqtz/YOPmwiIfyWxRxV+rMqRQp5hdgKQGkFt+ytiz1rlo0A2h0x5fYbvK1VKdWKgSmHK7xhj3wQwTGLh7EiDvFYrwNbC0Be9aNH";
const SHORT_RSA: &str = "ssh-rsa AAAAB3NzaC1yc2EAAAADAQABAAAAgQC4vSeyKgHaCgLEbMpD40f+OzkYcVxlgrdXV9JYK+RCH866DiB2+ylkc+XF+Y6EmDJ8WDeHCGrgO0jKJ2ZxoZOd8xGxU1AhZL8t2f6wMV2ABjfvPCPEMLJVQyyrlbC/6m2WsntkDySNVbH0++VlXM+UDmKBcl8wXBVUKzj9v+DsuQ==";

fn why(text: &str) -> String {
    read(text).map(|key| key.line).unwrap_or_else(|error| error.to_string())
}
/// A key made of these parts.
fn made(parts: &[&[u8]]) -> String {
    let blob =
        parts.iter().flat_map(|part| [&(part.len() as u32).to_be_bytes()[..], part].concat()).collect::<Vec<_>>();
    format!("{} {}", String::from_utf8_lossy(parts[0]), STANDARD.encode(blob))
}

#[test]
fn every_kind_people_have_is_read() {
    for line in [ED25519, ECDSA, ECDSA_384, ECDSA_521, RSA] {
        assert_eq!(read(line).unwrap(), Key { line: line.into(), comment: String::new() });
        assert!(is_line(line));
        let pasted = read(&format!("  {} ann@laptop  of Ann\n", line.replace(' ', "\t"))).unwrap();
        assert_eq!((pasted.line.as_str(), pasted.comment.as_str()), (line, "ann@laptop of Ann"));
    }
    let (key, point) = ([7; 32], [&[4][..], &[9; 64]].concat());
    for stick in [
        made(&[b"sk-ssh-ed25519@openssh.com", &key, b"ssh:"]),
        made(&[b"sk-ecdsa-sha2-nistp256@openssh.com", b"nistp256", &point, b"ssh:"]),
    ] {
        assert_eq!(why(&stick), stick);
    }
    assert_eq!(fingerprint(ED25519), "5y8VLzyfRKtaZi4Yj4tcJupHbe30kwCztTAtIzN/tQs");
    assert_eq!(fingerprint(RSA), "QwgjvYE5fFmmMhBHxj70pREgsAMdYEHVLte2I17g9Lk");
}

#[test]
fn the_block_of_puttygen_is_read_too() {
    let encoded = ED25519.split(' ').nth(1).unwrap();
    let block =
        |headers: &str| format!("{}\r\n{headers}{}\r\n{}\r\n{}\r\n", BLOCK.0, &encoded[..60], &encoded[60..], BLOCK.1);
    let key = read(&block("Comment: \"ed25519-key-20261225\"\r\n")).unwrap();
    assert_eq!((key.line.as_str(), key.comment.as_str()), (ED25519, "ed25519-key-20261225"));
    assert_eq!(why(&block("x-note: goes on \\\r\nin the next line\r\n")), ED25519);
    assert_eq!(why(&block("").replace(BLOCK.1, "")), "ssh-key-invalid");
}

#[test]
fn whatever_else_is_pasted_is_told_apart() {
    for text in [
        "-----BEGIN OPENSSH PRIVATE KEY-----\nabc\n-----END OPENSSH PRIVATE KEY-----",
        "PuTTY-User-Key-File-3: ssh-ed25519",
    ] {
        assert_eq!(why(text), "ssh-key-private");
    }
    let dss = made(&[b"ssh-dss", &[1; 128], &[1; 20], &[1; 128], &[1; 128]]);
    assert_eq!((why(SHORT_RSA), why(&dss)), ("ssh-key-weak".into(), "ssh-key-weak".into()));
    let blob = STANDARD.decode(ED25519.split(' ').nth(1).unwrap()).unwrap();
    let longer = format!("ssh-ed25519 {}", STANDARD.encode([&blob[..], &[0]].concat()));
    let shorter = format!("ssh-ed25519 {}", STANDARD.encode(&blob[..blob.len() - 1]));
    for text in [
        String::new(),
        "ssh-ed25519".into(),
        "hello world".into(),
        longer,
        shorter,
        // Options would tell sshd what to do.
        format!("command=\"/bin/sh\" {ED25519}"),
        format!("restrict,pty {ED25519}"),
        // Two keys, or a line of its own inside the comment.
        format!("{ED25519}\n{ECDSA}"),
        format!("{ED25519} ann\rssh-rsa x"),
        ED25519.replace("ssh-ed25519", "ssh-rsa"),
        made(&[b"ssh-ed25519-cert-v01@openssh.com", &[1; 32]]),
        made(&[b"ecdsa-sha2-nistp256", b"nistp384", &[4; 65]]),
        made(&[b"ecdsa-sha2-nistp256", b"nistp256", &[2; 33]]),
        made(&[b"sk-ssh-ed25519@openssh.com", &[1; 32]]),
        made(&[b"sk-ssh-ed25519@openssh.com", &[1; 32], &[b'x'; 4000]]),
        // A negative number, one with needless zeros and one that is far too long.
        made(&[b"ssh-rsa", &[3], &[0xff; 256]]),
        made(&[b"ssh-rsa", &[3], &[&[0, 0x7f][..], &[1; 255]].concat()]),
        made(&[b"ssh-rsa", &[3], &[1; 3000]]),
        made(&[b"ssh-rsa", b"", &[1; 256]]),
    ] {
        assert_eq!(why(&text), "ssh-key-invalid", "{text:?}");
    }
}

#[test]
fn the_server_takes_only_the_exact_line() {
    for line in [
        format!("{ED25519} ann"),
        format!(" {ED25519}"),
        ED25519.replace(' ', "  "),
        format!("{ED25519}\n"),
        String::new(),
    ] {
        assert!(!is_line(&line), "{line:?}");
    }
}
