use aes_gcm::{
    Aes256Gcm, Nonce,
    aead::{Aead, KeyInit, Payload},
};
use anyhow::{Result, bail};
use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use hmac::{Hmac, Mac};
use pbkdf2::pbkdf2_hmac;
use rand::RngCore;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

/// Cost of every new verifier (OWASP guidance for PBKDF2-HMAC-SHA256).
const PASSWORD_ROUNDS: u32 = 600_000;
/// Oldest accepted cost. Verifiers below PASSWORD_ROUNDS keep working and are replaced after
/// the owner's next successful sign-in (`password_needs_rehash`).
const MIN_PASSWORD_ROUNDS: u32 = 310_000;
const MAX_PASSWORD_ROUNDS: u32 = 1_000_000;
const PASSWORD_SALT_BYTES: usize = 16;
const PASSWORD_HASH_BYTES: usize = 32;
const MAX_PASSWORD_VERIFIER_BYTES: usize = 192;

pub fn password_hash(password: &str) -> String {
    let mut salt = [0u8; PASSWORD_SALT_BYTES];
    rand::rng().fill_bytes(&mut salt);
    let mut out = [0u8; PASSWORD_HASH_BYTES];
    pbkdf2_hmac::<Sha256>(password.as_bytes(), &salt, PASSWORD_ROUNDS, &mut out);
    format!("pbkdf2_sha256${PASSWORD_ROUNDS}${}${}", B64.encode(salt), B64.encode(out))
}

/// Hashes several secrets at once. Each hash is slow on purpose, so ten recovery codes in a
/// row kept people waiting for seconds; the order of the result matches the input.
pub fn password_hashes(values: &[String]) -> Vec<String> {
    let workers = std::thread::available_parallelism().map_or(1, usize::from).clamp(1, 4);
    let chunk = values.len().div_ceil(workers).max(1);
    std::thread::scope(|scope| {
        let running: Vec<_> = values
            .chunks(chunk)
            .map(|part| scope.spawn(move || part.iter().map(|value| password_hash(value)).collect::<Vec<_>>()))
            .collect();
        running.into_iter().flat_map(|worker| worker.join().expect("hash worker")).collect()
    })
}

pub fn verify_password(password: &str, verifier: &str) -> bool {
    if verifier.len() > MAX_PASSWORD_VERIFIER_BYTES {
        return false;
    }
    let mut parts = verifier.split('$');
    let (Some(scheme), Some(rounds_text), Some(salt_text), Some(expected_text)) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    if parts.next().is_some() || scheme != "pbkdf2_sha256" {
        return false;
    }
    let Ok(rounds) = rounds_text.parse::<u32>() else { return false };
    if !(MIN_PASSWORD_ROUNDS..=MAX_PASSWORD_ROUNDS).contains(&rounds) {
        return false;
    }
    if salt_text.len() > 32 || expected_text.len() > 64 {
        return false;
    }
    let Ok(salt) = B64.decode(salt_text) else { return false };
    if salt.len() != PASSWORD_SALT_BYTES {
        return false;
    }
    let Ok(expected) = B64.decode(expected_text) else { return false };
    if expected.len() != PASSWORD_HASH_BYTES {
        return false;
    }
    let mut got = [0u8; PASSWORD_HASH_BYTES];
    pbkdf2_hmac::<Sha256>(password.as_bytes(), &salt, rounds, &mut got);
    got.ct_eq(expected.as_slice()).into()
}

fn verifier_rounds(verifier: &str) -> Option<u32> {
    verifier.strip_prefix("pbkdf2_sha256$")?.split('$').next()?.parse().ok()
}

pub fn password_needs_rehash(verifier: &str) -> bool {
    verifier_rounds(verifier).is_some_and(|rounds| rounds < PASSWORD_ROUNDS)
}

/// Verify an account password at the same KDF cost an unknown username pays through
/// `password_hash`. Without the top-up, accounts still on an older cost would answer faster
/// and reveal that they exist.
pub fn verify_account_password(password: &str, verifier: &str) -> bool {
    let accepted = verify_password(password, verifier);
    if let Some(rounds) =
        verifier_rounds(verifier).filter(|rounds| (MIN_PASSWORD_ROUNDS..PASSWORD_ROUNDS).contains(rounds))
    {
        let mut out = [0u8; PASSWORD_HASH_BYTES];
        pbkdf2_hmac::<Sha256>(password.as_bytes(), &[0u8; PASSWORD_SALT_BYTES], PASSWORD_ROUNDS - rounds, &mut out);
        std::hint::black_box(&out);
    }
    accepted
}

/// A verifier at the previous cost, for tests of accounts created before the increase.
#[cfg(test)]
pub fn legacy_password_hash(password: &str) -> String {
    let salt = [7u8; PASSWORD_SALT_BYTES];
    let mut out = [0u8; PASSWORD_HASH_BYTES];
    pbkdf2_hmac::<Sha256>(password.as_bytes(), &salt, MIN_PASSWORD_ROUNDS, &mut out);
    format!("pbkdf2_sha256${MIN_PASSWORD_ROUNDS}${}${}", B64.encode(salt), B64.encode(out))
}

pub fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(key).expect("HMAC accepts arbitrary key");
    mac.update(data);
    mac.finalize().into_bytes().into()
}

/// Return the durable verifier used for guest-owned files.
///
/// Guest file passwords are deliberately restricted to four decimal digits by
/// the product contract. Only this keyed verifier is persisted; the plaintext
/// password never reaches SQLite.
pub fn guest_file_password_verifier(key: &[u8], password: &str) -> Option<String> {
    if password.len() != 4 || !password.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    Some(hex::encode(hmac_sha256(key, format!("shNAS/guest-file-password/v1\0{password}").as_bytes())))
}

pub fn sha256(data: &[u8]) -> [u8; 32] {
    Sha256::digest(data).into()
}

/// Decode standard base64, for HTTP Basic credentials.
pub fn base64_standard_decode(value: &str) -> Option<Vec<u8>> {
    if value.len() > 4096 {
        return None;
    }
    B64.decode(value).ok()
}

pub fn random_token(bytes: usize) -> String {
    let mut raw = vec![0u8; bytes];
    rand::rng().fill_bytes(&mut raw);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(raw)
}

pub fn aes_gcm_encrypt(key: &[u8; 32], aad: &[u8], plain: &[u8]) -> Result<(Vec<u8>, [u8; 12])> {
    let cipher = Aes256Gcm::new_from_slice(key)?;
    let mut nonce = [0u8; 12];
    rand::rng().fill_bytes(&mut nonce);
    let ciphertext = cipher
        .encrypt(&Nonce::from(nonce), Payload { msg: plain, aad })
        .map_err(|_| anyhow::anyhow!("encrypt-failed"))?;
    Ok((ciphertext, nonce))
}

pub fn aes_gcm_decrypt(key: &[u8; 32], nonce: &[u8], aad: &[u8], ciphertext: &[u8]) -> Result<Vec<u8>> {
    let Ok(nonce) = <[u8; 12]>::try_from(nonce) else { bail!("invalid-nonce") };
    let cipher = Aes256Gcm::new_from_slice(key)?;
    cipher
        .decrypt(&Nonce::from(nonce), Payload { msg: ciphertext, aad })
        .map_err(|_| anyhow::anyhow!("decrypt-failed"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_hash_uses_random_salt_and_verifies() {
        let first = password_hash("correct horse battery staple");
        let second = password_hash("correct horse battery staple");
        assert_ne!(first, second, "identical passwords must receive independent random salts");
        assert!(verify_password("correct horse battery staple", &first));
        assert!(verify_password("correct horse battery staple", &second));
        assert!(!verify_password("wrong", &first));
    }

    #[test]
    fn hashing_several_codes_at_once_keeps_their_order() {
        let codes: Vec<String> = (0..5).map(|n| format!("code-{n}")).collect();
        let hashes = password_hashes(&codes);
        assert_eq!(hashes.len(), 5);
        for (code, hash) in codes.iter().zip(&hashes) {
            assert!(verify_password(code, hash))
        }
        assert!(password_hashes(&[]).is_empty());
    }

    #[test]
    fn older_password_cost_still_verifies_and_is_marked_for_rehash() {
        let old = legacy_password_hash("correct horse");
        assert!(old.starts_with("pbkdf2_sha256$310000$"));
        assert!(verify_password("correct horse", &old) && verify_account_password("correct horse", &old));
        assert!(!verify_account_password("wrong", &old));
        assert!(password_needs_rehash(&old));
        let new = password_hash("correct horse");
        assert!(new.starts_with("pbkdf2_sha256$600000$"));
        assert!(verify_account_password("correct horse", &new));
        assert!(!password_needs_rehash(&new));
        assert!(!password_needs_rehash("x"));
        assert!(!verify_account_password("pw", "pbkdf2_sha256$1$x$x"));
    }

    #[test]
    fn password_verifier_rejects_untrusted_cost_and_shape_before_kdf() {
        let salt = B64.encode([0u8; PASSWORD_SALT_BYTES]);
        let hash = B64.encode([0u8; PASSWORD_HASH_BYTES]);
        assert!(!verify_password("pw", &format!("pbkdf2_sha256$1${salt}${hash}")));
        assert!(!verify_password("pw", &format!("pbkdf2_sha256$1000001${salt}${hash}")));
        assert!(!verify_password("pw", &format!("pbkdf2_sha256$310000$AA==${hash}")));
        assert!(!verify_password("pw", &format!("pbkdf2_sha256$310000${salt}$AA==")));
        assert!(!verify_password("pw", &"x".repeat(MAX_PASSWORD_VERIFIER_BYTES + 1)));
    }

    #[test]
    fn guest_file_password_verifier_accepts_only_four_digits() {
        let key = b"guest-file-test-key";
        let verifier = guest_file_password_verifier(key, "0427").expect("valid guest password");
        assert_eq!(verifier.len(), 64);
        assert_eq!(verifier, guest_file_password_verifier(key, "0427").unwrap());
        assert_ne!(verifier, guest_file_password_verifier(key, "0428").unwrap());
        for invalid in ["", "427", "04270", "abcd", "１２３４"] {
            assert!(guest_file_password_verifier(key, invalid).is_none(), "accepted {invalid:?}");
        }
    }
}
