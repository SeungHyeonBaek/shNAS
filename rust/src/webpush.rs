use anyhow::{Context, Result, bail};
use base64::Engine;
use hmac::{Hmac, Mac};
use p256::ecdh::diffie_hellman;
use p256::ecdsa::{Signature, SigningKey, signature::Signer};
use p256::elliptic_curve::sec1::ToSec1Point;
use p256::{PublicKey, SecretKey};
use sha2::Sha256;

// Web Push, as a NAS actually needs it: tell the operator a disk failed even
// when no shNAS tab is open.
//
// Two specs are involved and they are easy to conflate:
//   RFC 8291 encrypts the payload so the push service cannot read it.
//   RFC 8292 (VAPID) proves to the push service which application sent it.
// Both are implemented here rather than pulled in, because p256, hkdf and
// aes-gcm were already in the dependency tree.

// URL-safe base64 without padding, which every field in these specs uses.
pub fn b64(input: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(input)
}

pub fn unb64(input: &str) -> Result<Vec<u8>> {
    // Browsers hand out unpadded URL-safe base64, but operators paste values
    // from all sorts of places, so accept padding and the standard alphabet too.
    let cleaned: String = input.chars().filter(|c| !c.is_whitespace()).collect();
    let normalized = cleaned.replace('+', "-").replace('/', "_");
    let trimmed = normalized.trim_end_matches('=');
    base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(trimmed).context("invalid-push-base64")
}

// A browser subscription: where to POST, and the two keys the browser derived.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Subscription {
    pub endpoint: String,
    // The browser's public key, uncompressed P-256 point, 65 bytes.
    pub p256dh: Vec<u8>,
    // The browser's auth secret, 16 bytes.
    pub auth: Vec<u8>,
}

impl Subscription {
    // Parse what the browser gave us, refusing anything we cannot use.
    //
    // Validated here rather than at send time so a broken subscription is
    // rejected while the user is still looking at the browser prompt.
    pub fn parse(endpoint: &str, p256dh: &str, auth: &str) -> Result<Self> {
        // The endpoint is a URL we will POST to, so it decides where bytes go.
        if !endpoint.starts_with("https://") {
            bail!("invalid-push-endpoint");
        }
        // A name is looked up when it is used; an address written out is not.
        let address = match url::Url::parse(endpoint).ok().and_then(|url| url.host().map(|host| host.to_owned())) {
            Some(url::Host::Ipv4(ip)) => Some(std::net::IpAddr::V4(ip)),
            Some(url::Host::Ipv6(ip)) => Some(std::net::IpAddr::V6(ip)),
            Some(url::Host::Domain(_)) => None,
            None => bail!("invalid-push-endpoint"),
        };
        if address.is_some_and(|ip| !crate::federation::public_address(ip)) && !crate::http_clients::own_push_relay() {
            bail!("invalid-push-endpoint");
        }
        if endpoint.len() > 2048 {
            bail!("invalid-push-endpoint");
        }
        if endpoint.chars().any(|c| c.is_control() || c.is_whitespace()) {
            bail!("invalid-push-endpoint");
        }
        let key = unb64(p256dh)?;
        // An uncompressed SEC1 point. Compressed points are legal SEC1 but no
        // browser sends one, and accepting them would widen the parser for no
        // gain.
        if key.len() != 65 || key[0] != 0x04 {
            bail!("invalid-push-key");
        }
        // Reject a point that is not actually on the curve: otherwise the
        // failure surfaces later as an opaque ECDH error.
        PublicKey::from_sec1_bytes(&key).context("invalid-push-key")?;
        let secret = unb64(auth)?;
        if secret.len() != 16 {
            bail!("invalid-push-auth");
        }
        Ok(Self { endpoint: endpoint.to_string(), p256dh: key, auth: secret })
    }

    // The origin a VAPID token is scoped to: scheme and host only.
    //
    // Scoping to the full URL would make the token usable for exactly one
    // subscription, and scoping wider than the origin would let a different
    // push service replay it.
    pub fn audience(&self) -> Result<String> {
        let rest = self.endpoint.strip_prefix("https://").context("invalid-push-endpoint")?;
        let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
        if host.is_empty() {
            bail!("invalid-push-endpoint");
        }
        Ok(format!("https://{}", host))
    }
}

// The server's identity for VAPID. Stored as a base64url P-256 private key.
#[derive(Clone)]
pub struct Vapid {
    secret: SecretKey,
    pub subject: String,
}

// The private key must never reach a log line or a panic message, so Debug is
// written by hand instead of derived.
impl std::fmt::Debug for Vapid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Vapid").field("subject", &self.subject).field("secret", &"<redacted>").finish()
    }
}

impl Vapid {
    pub fn from_base64(secret: &str, subject: &str) -> Result<Self> {
        let raw = unb64(secret)?;
        if raw.len() != 32 {
            bail!("invalid-vapid-key");
        }
        let secret = SecretKey::from_slice(&raw).context("invalid-vapid-key")?;
        // The subject tells the push service who to contact about abuse. A
        // malformed one gets the whole application blocked, so check it here.
        if !usable_contact(subject) {
            bail!("invalid-vapid-subject");
        }
        Ok(Self { secret, subject: subject.to_string() })
    }

    // The application server key the browser needs when it subscribes.
    pub fn public_key(&self) -> Vec<u8> {
        self.secret.public_key().to_sec1_point(false).as_bytes().to_vec()
    }

    // A signed VAPID JWT for one audience.
    //
    // Written by hand instead of through a JWT library because the ES256
    // signature has to be the raw 64-byte r||s form; a DER-encoded signature is
    // valid ECDSA and rejected by every push service.
    pub fn token(&self, audience: &str, expires_at: i64) -> Result<String> {
        let header = b64(br#"{"typ":"JWT","alg":"ES256"}"#);
        let claims = serde_json::json!({
            "aud": audience,
            "exp": expires_at,
            "sub": self.subject,
        });
        let payload = b64(serde_json::to_string(&claims)?.as_bytes());
        let signing_input = format!("{}.{}", header, payload);
        let key = SigningKey::from(&self.secret);
        let signature: Signature = key.sign(signing_input.as_bytes());
        Ok(format!("{}.{}", signing_input, b64(&signature.to_bytes())))
    }

    // The Authorization header value for one request.
    pub fn authorization(&self, audience: &str, expires_at: i64) -> Result<String> {
        Ok(format!("vapid t={}, k={}", self.token(audience, expires_at)?, b64(&self.public_key())))
    }
}

// Whom a push service may write to about this server when nobody said it: the project, which is a real page.
const PROJECT: &str = "https://github.com/SeungHyeonBaek/shNAS";

// Who this server is to the push services.
//
// Nobody has to make a key: it follows from the server's own secret, so it stays the same over updates and a
// recovery, and a copy of the database alone cannot send in this server's name. A key an owner set goes first.
pub fn identity(server_secret: &[u8]) -> Result<Vapid> {
    let set = |name: &str| std::env::var(name).ok().map(|v| v.trim().to_owned()).filter(|v| !v.is_empty());
    let subject = contact(set("NAS_VAPID_SUBJECT"), crate::public_origin::configured());
    match set("NAS_VAPID_PRIVATE_KEY") {
        Some(key) => Vapid::from_base64(&key, &subject),
        None => Ok(Vapid { secret: derived(server_secret)?, subject }),
    }
}

// Some push services refuse a sender whose contact is not a real one, so the example of earlier versions is passed over.
fn contact(set: Option<String>, origin: Option<String>) -> String {
    set.filter(|subject| usable_contact(subject) && !subject.ends_with("@example.com"))
        .or(origin.filter(|origin| crate::public_origin::parse(origin).is_ok()))
        .unwrap_or_else(|| PROJECT.into())
}

fn usable_contact(subject: &str) -> bool {
    (subject.starts_with("mailto:") || subject.starts_with("https://"))
        && !subject.chars().any(|c| c.is_control() || c.is_whitespace())
}

/// Once the last device is gone nobody would hear anything, and what is told once would be lost: the setting says so.
pub fn off_without_devices(conn: &rusqlite::Connection, user: &str) -> rusqlite::Result<usize> {
    conn.execute(
        "UPDATE notification_config SET enabled=0 WHERE user_id=?1 AND channel='web_push' AND NOT EXISTS(SELECT 1 FROM push_subscriptions WHERE user_id=?1)",
        [user],
    )
}

fn derived(server_secret: &[u8]) -> Result<SecretKey> {
    // As in `random_secret`: the first turn is a valid key in all but a few of 2^32 cases.
    for turn in 0..=u8::MAX {
        let raw = crate::security::hmac_sha256(server_secret, &[b"shnas/web-push/v1\0".as_slice(), &[turn]].concat());
        if let Ok(secret) = SecretKey::from_slice(&raw) {
            return Ok(secret);
        }
    }
    bail!("push-key-generation-failed")
}

// Print a fresh VAPID key pair.
//
// The private half is printed to stdout and never written to disk or the
// database: it is the server's identity to every push service, and a copy in a
// backup would let whoever holds that backup send notifications as this NAS.
pub fn keygen() -> Result<()> {
    let secret = random_secret()?;
    let public = secret.public_key().to_sec1_point(false).as_bytes().to_vec();
    println!("NAS_VAPID_PRIVATE_KEY={}", b64(&secret.to_bytes()));
    println!("NAS_VAPID_SUBJECT=");
    println!();
    println!("# public key (the browser receives this, no need to copy it by hand):");
    println!("# {}", b64(&public));
    Ok(())
}

type HmacSha256 = Hmac<Sha256>;

// HKDF-Extract. Split out so the appendix A intermediate values (PRK_key and
// PRK) can be asserted one step at a time instead of only through the final
// ciphertext.
fn extract(salt: &[u8], secret: &[u8]) -> Result<Vec<u8>> {
    let mut mac = HmacSha256::new_from_slice(salt).context("push-hkdf")?;
    mac.update(secret);
    Ok(mac.finalize().into_bytes().to_vec())
}

fn hkdf(salt: &[u8], secret: &[u8], info: &[u8], length: usize) -> Result<Vec<u8>> {
    // One-block HKDF, which is all RFC 8291 needs (every output is <= 32 bytes).
    if length > 32 {
        bail!("push-hkdf-length");
    }
    let prk = extract(salt, secret)?;
    let mut expand = HmacSha256::new_from_slice(&prk).context("push-hkdf")?;
    expand.update(info);
    expand.update(&[1u8]);
    let out = expand.finalize().into_bytes();
    Ok(out[..length].to_vec())
}

// The two info strings RFC 8291 builds from the two public keys.
fn key_info(recipient: &[u8], sender: &[u8]) -> Vec<u8> {
    let mut info = Vec::with_capacity(14 + 1 + 65 + 65);
    info.extend_from_slice(b"WebPush: info");
    info.push(0);
    info.extend_from_slice(recipient);
    info.extend_from_slice(sender);
    info
}

fn content_info(label: &[u8]) -> Vec<u8> {
    let mut info = Vec::with_capacity(label.len() + 1);
    info.extend_from_slice(label);
    info.push(0);
    info
}

// The aes128gcm body: header, then one AEAD record.
//
// Split from the network call so the encryption can be tested against the
// RFC 8291 example vector without a push service.
pub fn encrypt_with(
    subscription: &Subscription,
    plaintext: &[u8],
    salt: &[u8; 16],
    ephemeral: &SecretKey,
) -> Result<Vec<u8>> {
    use aes_gcm::aead::{Aead, KeyInit, Payload};
    use aes_gcm::{Aes128Gcm, Nonce};

    let recipient = PublicKey::from_sec1_bytes(&subscription.p256dh).context("invalid-push-key")?;
    let sender_public = ephemeral.public_key().to_sec1_point(false).as_bytes().to_vec();
    let shared = diffie_hellman(ephemeral.to_nonzero_scalar(), recipient.as_affine());

    // The auth secret is the salt of the first extraction, and the shared ECDH
    // output is the input keying material. Getting these two the wrong way
    // round still produces 32 plausible bytes, which is why the RFC vector test
    // below matters more than any assertion here.
    let ikm = hkdf(
        &subscription.auth,
        shared.raw_secret_bytes().as_slice(),
        &key_info(&subscription.p256dh, &sender_public),
        32,
    )?;
    let content_key = hkdf(salt, &ikm, &content_info(b"Content-Encoding: aes128gcm"), 16)?;
    let nonce: [u8; 12] = hkdf(salt, &ikm, &content_info(b"Content-Encoding: nonce"), 12)?[..].try_into()?;

    // A single record, so the padding delimiter is 0x02 (last record).
    let mut padded = Vec::with_capacity(plaintext.len() + 1);
    padded.extend_from_slice(plaintext);
    padded.push(2);

    let cipher = Aes128Gcm::new_from_slice(&content_key).context("push-cipher")?;
    let sealed = cipher
        .encrypt(&Nonce::from(nonce), Payload { msg: &padded, aad: b"" })
        .map_err(|_| anyhow::anyhow!("push-encrypt-failed"))?;

    // rs is the record size; one record means it only has to exceed the record.
    let record_size: u32 = 4096;
    let mut body = Vec::with_capacity(21 + sender_public.len() + sealed.len());
    body.extend_from_slice(salt);
    body.extend_from_slice(&record_size.to_be_bytes());
    body.push(sender_public.len() as u8);
    body.extend_from_slice(&sender_public);
    body.extend_from_slice(&sealed);
    Ok(body)
}

// Draw a P-256 scalar from the system RNG. `p256` 0.13 speaks rand_core 0.6
// while the rest of this tree is on rand 0.9, so the bytes are bridged by hand
// rather than linking a second RNG stack just for key generation.
fn random_secret() -> Result<SecretKey> {
    use rand::RngCore;
    // `from_slice` rejects zero and anything >= the group order. Both are
    // astronomically unlikely; the bound keeps this from ever spinning.
    for _ in 0..64 {
        let mut raw = [0u8; 32];
        rand::rng().fill_bytes(&mut raw);
        if let Ok(secret) = SecretKey::from_slice(&raw) {
            return Ok(secret);
        }
    }
    bail!("ephemeral-key-generation-failed")
}

// Encrypt with a fresh ephemeral key and random salt.
pub fn encrypt(subscription: &Subscription, plaintext: &[u8]) -> Result<Vec<u8>> {
    use rand::RngCore;
    let mut salt = [0u8; 16];
    rand::rng().fill_bytes(&mut salt);
    let ephemeral = random_secret()?;
    encrypt_with(subscription, plaintext, &salt, &ephemeral)
}

// What a push service told us about a subscription.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Delivered,
    // 404 or 410: the browser is gone for good. Retrying forever would keep a
    // dead subscription in the queue and hide live ones behind it.
    Expired,
    // Anything else, including a 429 or a 5xx, is worth another attempt.
    Retry,
}

pub fn classify(status: u16) -> Outcome {
    match status {
        200..=299 => Outcome::Delivered,
        404 | 410 => Outcome::Expired,
        _ => Outcome::Retry,
    }
}

// Deliver one encrypted payload.
pub async fn send(
    client: &reqwest::Client,
    vapid: &Vapid,
    subscription: &Subscription,
    plaintext: &[u8],
    now: i64,
) -> Result<Outcome> {
    let body = encrypt(subscription, plaintext)?;
    let audience = subscription.audience()?;
    // 12 hours is the ceiling RFC 8292 allows; push services reject longer.
    let authorization = vapid.authorization(&audience, now + 12 * 3600)?;
    let response = client
        .post(&subscription.endpoint)
        .header("Authorization", authorization)
        .header("Content-Encoding", "aes128gcm")
        .header("Content-Type", "application/octet-stream")
        .header("TTL", "86400")
        .header("Urgency", "high")
        .timeout(std::time::Duration::from_secs(10))
        .body(body)
        .send()
        .await
        .context("push-request-failed")?;
    Ok(classify(response.status().as_u16()))
}

#[cfg(test)]
mod tests {
    use super::*;

    // RFC 8291 appendix A. These are the published values, so a bug in the key
    // derivation order or the info strings changes the ciphertext and fails
    // here. A self-consistent round trip would not catch that.
    const RFC_PLAINTEXT: &str = "V2hlbiBJIGdyb3cgdXAsIEkgd2FudCB0byBiZSBhIHdhdGVybWVsb24";
    const RFC_RECIPIENT_PUBLIC: &str =
        "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4";
    const RFC_AUTH: &str = "BTBZMqHH6r4Tts7J_aSIgg";
    const RFC_SALT: &str = "DGv6ra1nlYgDCS1FRnbzlw";
    const RFC_SENDER_SECRET: &str = "yfWPiYE-n46HLnH0KqZOF1fJJU3MYrct3AELtAQ-oRw";
    // Section 5 of RFC 8291: the full aes128gcm body, 144 octets.
    const RFC_EXPECTED: &str = concat!(
        "DGv6ra1nlYgDCS1FRnbzlwAAEABBBP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27ml",
        "mlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A_yl95bQpu6cVPT",
        "pK4Mqgkf1CXztLVBSt2Ks3oZwbuwXPXLWyouBWLVWGNWQexSgSxsj_Qulcy4a-fN"
    );
    // Appendix A of RFC 8291: the ciphertext on its own, without the header.
    const RFC_CIPHERTEXT: &str =
        concat!("8pfeW0KbunFT06SuDKoJH9Ql87S1QUrdirN6GcG7sFz1y1sqLgVi1VhjVkHsUoEs", "bI_0LpXMuGvnzQ");
    // Appendix A intermediate values. Each one is a distinct step, so a wrong
    // info string or a swapped salt/IKM pair fails at the step that caused it
    // rather than only at the final ciphertext.
    const RFC_ECDH_SECRET: &str = "kyrL1jIIOHEzg3sM2ZWRHDRB62YACZhhSlknJ672kSs";
    const RFC_PRK_KEY: &str = "Snr3JMxaHVDXHWJn5wdC52WjpCtd2EIEGBykDcZW32k";
    const RFC_IKM: &str = "S4lYMb_L0FxCeq0WhDx813KgSYqU26kOyzWUdsXYyrg";
    const RFC_CEK: &str = "oIhVW04MRdy2XN9CiKLxTg";
    const RFC_NONCE: &str = "4h_95klXJ5E_qnoN";
    const RFC_RECIPIENT_SECRET: &str = "q1dXpw3UpT5VOmu_cf_v6ih07Aems3njxI-JWgLcM94";
    const RFC_SENDER_PUBLIC: &str =
        concat!("BP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS", "6TlzAC8wEqKK6PBru3jl7A8");

    fn rfc_subscription() -> Subscription {
        Subscription::parse(
            "https://push.example.net/push/JzLQ3raZJfFBR0aqvOMsLrt54w4rJUsV",
            RFC_RECIPIENT_PUBLIC,
            RFC_AUTH,
        )
        .expect("the RFC subscription must parse")
    }

    #[test]
    fn the_rfc_8291_example_vector_is_reproduced_byte_for_byte() {
        let subscription = rfc_subscription();
        let plaintext = unb64(RFC_PLAINTEXT).unwrap();
        let salt_bytes = unb64(RFC_SALT).unwrap();
        let mut salt = [0u8; 16];
        salt.copy_from_slice(&salt_bytes);
        let secret = SecretKey::from_slice(&unb64(RFC_SENDER_SECRET).unwrap()).unwrap();

        let body = encrypt_with(&subscription, &plaintext, &salt, &secret).expect("encryption must succeed");
        assert_eq!(b64(&body), RFC_EXPECTED, "the encrypted body must match the published vector");
    }

    #[test]
    fn the_key_follows_the_server_secret_and_the_contact_is_a_real_one() {
        let of = |secret: &[u8]| Vapid { secret: derived(secret).unwrap(), subject: contact(None, None) }.public_key();
        assert_eq!(of(b"one server"), of(b"one server"));
        assert_ne!(of(b"one server"), of(b"another server"));
        let s = |v: &str| Some(v.to_owned());
        assert_eq!(contact(s("mailto:me@nas.test"), s("https://nas.test")), "mailto:me@nas.test");
        assert_eq!(contact(s("mailto:operator@example.com"), s("https://nas.test")), "https://nas.test");
        assert_eq!(contact(None, s("http://192.168.0.7")), PROJECT);
        assert_eq!(contact(s("me@nas.test"), None), PROJECT, "one that push services refuse is not used");
    }

    #[test]
    fn every_hkdf_step_matches_the_published_intermediate_value() {
        // The final ciphertext only says pass or fail. These assertions say
        // *which* derivation step is wrong, and they pin the two info strings
        // that no round-trip test can check.
        let recipient_public = unb64(RFC_RECIPIENT_PUBLIC).unwrap();
        let sender_public = unb64(RFC_SENDER_PUBLIC).unwrap();
        let auth = unb64(RFC_AUTH).unwrap();
        let salt = unb64(RFC_SALT).unwrap();

        // Both private keys must reach the same shared secret, so the ECDH
        // direction is verified rather than assumed.
        let sender_secret = SecretKey::from_slice(&unb64(RFC_SENDER_SECRET).unwrap()).unwrap();
        let recipient_secret = SecretKey::from_slice(&unb64(RFC_RECIPIENT_SECRET).unwrap()).unwrap();
        let from_sender = diffie_hellman(
            sender_secret.to_nonzero_scalar(),
            PublicKey::from_sec1_bytes(&recipient_public).unwrap().as_affine(),
        );
        let from_recipient = diffie_hellman(
            recipient_secret.to_nonzero_scalar(),
            PublicKey::from_sec1_bytes(&sender_public).unwrap().as_affine(),
        );
        assert_eq!(
            b64(from_sender.raw_secret_bytes().as_slice()),
            RFC_ECDH_SECRET,
            "the shared ECDH secret must match the published value"
        );
        assert_eq!(
            b64(from_recipient.raw_secret_bytes().as_slice()),
            RFC_ECDH_SECRET,
            "both sides must derive the same secret"
        );

        // The auth secret is the HKDF salt here and the ECDH output is the
        // input keying material. Swapping them still yields 32 bytes, so this
        // is the assertion that catches it.
        let ecdh = from_sender.raw_secret_bytes().to_vec();
        let prk_key = extract(&auth, &ecdh).unwrap();
        assert_eq!(b64(&prk_key), RFC_PRK_KEY, "PRK_key");

        let info = key_info(&recipient_public, &sender_public);
        assert_eq!(info.len(), 144, "key_info is 13 + 1 + 65 + 65 octets");
        assert!(info.starts_with(b"WebPush: info\0"), "key_info label");
        // Recipient first, then sender. The reverse order is the classic bug.
        assert_eq!(&info[14..79], &recipient_public[..], "recipient key comes first");
        assert_eq!(&info[79..144], &sender_public[..], "sender key comes second");

        let ikm = hkdf(&auth, &ecdh, &info, 32).unwrap();
        assert_eq!(b64(&ikm), RFC_IKM, "IKM");

        let cek = hkdf(&salt, &ikm, &content_info(b"Content-Encoding: aes128gcm"), 16).unwrap();
        assert_eq!(b64(&cek), RFC_CEK, "CEK");

        let nonce = hkdf(&salt, &ikm, &content_info(b"Content-Encoding: nonce"), 12).unwrap();
        assert_eq!(b64(&nonce), RFC_NONCE, "NONCE");
    }

    #[test]
    fn the_ciphertext_carries_the_padding_delimiter_and_the_gcm_tag() {
        // 41 octets of plaintext + 1 delimiter + 16 tag = 58. A body that
        // forgot the 0x02 delimiter would be 57 and the browser would reject it.
        let subscription = rfc_subscription();
        let plaintext = unb64(RFC_PLAINTEXT).unwrap();
        let mut salt = [0u8; 16];
        salt.copy_from_slice(&unb64(RFC_SALT).unwrap());
        let secret = SecretKey::from_slice(&unb64(RFC_SENDER_SECRET).unwrap()).unwrap();
        let body = encrypt_with(&subscription, &plaintext, &salt, &secret).unwrap();
        assert_eq!(body.len(), 144, "the published body is 144 octets");
        assert_eq!(b64(&body[86..]), RFC_CIPHERTEXT, "the ciphertext alone must match appendix A");
        assert_eq!(body.len() - 86, plaintext.len() + 1 + 16);
    }

    #[test]
    fn the_body_layout_matches_the_aes128gcm_header() {
        let subscription = rfc_subscription();
        let body = encrypt(&subscription, b"disk failed").unwrap();
        // 16 salt + 4 record size + 1 key length + 65 key = 86 bytes of header.
        assert!(body.len() > 86, "body too short: {}", body.len());
        assert_eq!(body[20], 65, "the sender key length byte must be 65");
        assert_eq!(body[21], 0x04, "the sender key must be an uncompressed point");
        let record_size = u32::from_be_bytes([body[16], body[17], body[18], body[19]]);
        assert!(record_size as usize >= body.len() - 86, "the record size must cover the record");
    }

    #[test]
    fn each_message_uses_a_fresh_salt_and_ephemeral_key() {
        // Reusing either one with the same subscription would leak the
        // relationship between two alerts and, with a repeated nonce, the
        // plaintext itself.
        let subscription = rfc_subscription();
        let first = encrypt(&subscription, b"same text").unwrap();
        let second = encrypt(&subscription, b"same text").unwrap();
        assert_ne!(first[..16], second[..16], "salt must differ");
        assert_ne!(first[21..86], second[21..86], "ephemeral key must differ");
        assert_ne!(first, second, "identical plaintext must not produce identical bytes");
    }

    #[test]
    fn a_subscription_that_cannot_be_used_is_rejected_at_parse_time() {
        let good_key = RFC_RECIPIENT_PUBLIC;
        let good_auth = RFC_AUTH;
        let cases: Vec<(&str, &str, &str, &str)> = vec![
            ("http://push.example.net/x", good_key, good_auth, "invalid-push-endpoint"),
            ("ftp://push.example.net/x", good_key, good_auth, "invalid-push-endpoint"),
            ("https://192.168.0.1/x", good_key, good_auth, "invalid-push-endpoint"),
            ("https://[::1]:8443/x", good_key, good_auth, "invalid-push-endpoint"),
            ("", good_key, good_auth, "invalid-push-endpoint"),
            ("https://push.example.net/a b", good_key, good_auth, "invalid-push-endpoint"),
            ("https://push.example.net/x", "AAAA", good_auth, "invalid-push-key"),
            ("https://push.example.net/x", good_key, "AAAA", "invalid-push-auth"),
        ];
        for (endpoint, key, auth, expected) in cases {
            let error = Subscription::parse(endpoint, key, auth)
                .expect_err(&format!("{} must be rejected", endpoint))
                .to_string();
            assert_eq!(error, expected, "endpoint {}", endpoint);
        }
    }

    #[test]
    fn a_key_that_is_not_on_the_curve_is_rejected() {
        // 65 bytes starting with 0x04 is the right shape but not necessarily a
        // point. Accepting it turns a clear error into an opaque ECDH failure.
        let mut bogus = vec![0x04u8];
        bogus.extend_from_slice(&[0x11u8; 64]);
        let error = Subscription::parse("https://push.example.net/x", &b64(&bogus), RFC_AUTH)
            .expect_err("a non-point must be rejected")
            .to_string();
        assert_eq!(error, "invalid-push-key");
    }

    #[test]
    fn the_vapid_audience_is_the_origin_not_the_full_url() {
        // Scoped too narrowly the token works for one subscription only; scoped
        // too widely another push service could replay it.
        let subscription =
            Subscription::parse("https://fcm.googleapis.com/fcm/send/abc123?x=1", RFC_RECIPIENT_PUBLIC, RFC_AUTH)
                .unwrap();
        assert_eq!(subscription.audience().unwrap(), "https://fcm.googleapis.com");
    }

    fn test_vapid() -> Vapid {
        // A fixed key so the assertions below are about structure, not luck.
        let secret = SecretKey::from_slice(&[0x42u8; 32]).unwrap();
        Vapid::from_base64(&b64(&secret.to_bytes()), "mailto:ops@example.com").unwrap()
    }

    #[test]
    fn the_vapid_signature_is_raw_r_s_not_der() {
        // A DER signature is valid ECDSA and rejected by every push service.
        // The symptom is a 401 with no explanation, so assert the length.
        let vapid = test_vapid();
        let token = vapid.token("https://push.example.net", 1788000000).unwrap();
        let parts: Vec<&str> = token.split('.').collect();
        assert_eq!(parts.len(), 3, "a JWT has three parts");
        let signature = unb64(parts[2]).unwrap();
        assert_eq!(signature.len(), 64, "ES256 must be 64 raw bytes");
        assert_ne!(signature[0], 0x30, "a leading 0x30 means DER encoding");
    }

    #[test]
    fn the_vapid_claims_carry_the_audience_and_a_bounded_expiry() {
        let vapid = test_vapid();
        let token = vapid.token("https://push.example.net", 1788000000).unwrap();
        let claims = unb64(token.split('.').nth(1).unwrap()).unwrap();
        let parsed: serde_json::Value = serde_json::from_slice(&claims).unwrap();
        assert_eq!(parsed["aud"], "https://push.example.net");
        assert_eq!(parsed["exp"], 1788000000);
        assert_eq!(parsed["sub"], "mailto:ops@example.com");
        // The header must name ES256; a push service that sees RS256 refuses.
        let header = unb64(token.split('.').next().unwrap()).unwrap();
        let parsed: serde_json::Value = serde_json::from_slice(&header).unwrap();
        assert_eq!(parsed["alg"], "ES256");
    }

    #[test]
    fn the_authorization_header_carries_the_public_key() {
        // Without k= the push service cannot verify the signature.
        let vapid = test_vapid();
        let header = vapid.authorization("https://push.example.net", 1788000000).unwrap();
        assert!(header.starts_with("vapid t="), "header was {}", header);
        let key_part = header.split(", k=").nth(1).expect("k= must be present");
        let key = unb64(key_part).unwrap();
        assert_eq!(key.len(), 65, "an uncompressed P-256 point");
        assert_eq!(key[0], 0x04);
    }

    #[test]
    fn a_malformed_vapid_configuration_is_refused() {
        let good = b64(&[0x42u8; 32]);
        assert_eq!(Vapid::from_base64("AAAA", "mailto:ops@example.com").unwrap_err().to_string(), "invalid-vapid-key");
        // A subject the push service cannot act on gets the application blocked.
        for subject in ["ops@example.com", "tel:123", "", "mailto:a b"] {
            assert_eq!(
                Vapid::from_base64(&good, subject).unwrap_err().to_string(),
                "invalid-vapid-subject",
                "subject {:?} must be refused",
                subject
            );
        }
    }

    #[test]
    fn a_gone_subscription_is_retired_not_retried_forever() {
        // 410 means the browser is gone. Retrying it keeps a dead endpoint at
        // the head of the queue and delays live alerts.
        assert_eq!(classify(410), Outcome::Expired);
        assert_eq!(classify(404), Outcome::Expired);
        assert_eq!(classify(201), Outcome::Delivered);
        assert_eq!(classify(200), Outcome::Delivered);
        // Rate limiting and outages are temporary.
        assert_eq!(classify(429), Outcome::Retry);
        assert_eq!(classify(500), Outcome::Retry);
        assert_eq!(classify(503), Outcome::Retry);
        // An auth failure is a configuration problem, but retrying costs little
        // and gives the operator a chance to fix the key without losing alerts.
        assert_eq!(classify(401), Outcome::Retry);
    }

    #[test]
    fn base64_input_is_accepted_in_the_forms_browsers_and_people_produce() {
        let expected = vec![0xfbu8, 0xff, 0xbe];
        // URL-safe unpadded, what a browser sends.
        assert_eq!(unb64("-_--").unwrap(), expected);
        // Standard alphabet with padding, what a person pastes.
        assert_eq!(unb64("+/++").unwrap(), expected);
        assert_eq!(unb64("-_--=").unwrap(), expected);
        // Whitespace from a wrapped line.
        assert_eq!(unb64("-_-\n-").unwrap(), expected);
        assert!(unb64("not base64!").is_err());
    }
}
