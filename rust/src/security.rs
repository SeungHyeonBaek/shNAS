use aes_gcm::{aead::{Aead, KeyInit, Payload}, Aes256Gcm, Nonce};
use anyhow::{bail, Result};
use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use hmac::{Hmac, Mac};
use pbkdf2::pbkdf2_hmac;
use rand::RngCore;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

pub fn password_hash(password: &str) -> String {
    let mut salt = [0u8; 16]; rand::rng().fill_bytes(&mut salt);
    let mut out = [0u8; 32]; pbkdf2_hmac::<Sha256>(password.as_bytes(), &salt, 310_000, &mut out);
    format!("pbkdf2_sha256$310000${}${}", B64.encode(salt), format!("${}", B64.encode(out)))
}

pub fn verify_password(password: &str, verifier: &str) -> bool {
    let parts: Vec<&str> = verifier.split('$').collect();
    if parts.len() != 4 || parts[0] != "pbkdf2_sha256" { return false; }
    let Ok(rounds) = parts[1].parse::<u32>() else { return false; };
    let Ok(salt) = B64.decode(parts[2]) else { return false; };
    let Ok(expected) = B64.decode(parts[3]) else { return false; };
    let mut got = vec![0u8; expected.len()]; pbkdf2_hmac::<Sha256>(password.as_bytes(), &salt, rounds, &mut got);
    got.ct_eq(&expected).into()
}

pub fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8;32] {
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(key).expect("HMAC accepts arbitrary key");
    mac.update(data); mac.finalize().into_bytes().into()
}

pub fn sha256(data: &[u8]) -> [u8;32] { Sha256::digest(data).into() }

pub fn random_token(bytes: usize) -> String {
    let mut raw = vec![0u8; bytes]; rand::rng().fill_bytes(&mut raw);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(raw)
}

pub fn aes_gcm_encrypt(key: &[u8;32], aad: &[u8], plain: &[u8]) -> Result<(Vec<u8>, [u8;12])> {
    let cipher=Aes256Gcm::new_from_slice(key)?; let mut nonce=[0u8;12]; rand::rng().fill_bytes(&mut nonce);
    let ciphertext=cipher.encrypt(Nonce::from_slice(&nonce),Payload{msg:plain,aad}).map_err(|_| anyhow::anyhow!("encrypt-failed"))?;
    Ok((ciphertext,nonce))
}

pub fn aes_gcm_decrypt(key: &[u8;32], nonce: &[u8], aad: &[u8], ciphertext: &[u8]) -> Result<Vec<u8>> {
    if nonce.len()!=12 { bail!("invalid-nonce"); }
    let cipher=Aes256Gcm::new_from_slice(key)?;
    cipher.decrypt(Nonce::from_slice(nonce),Payload{msg:ciphertext,aad}).map_err(|_| anyhow::anyhow!("decrypt-failed"))
}
