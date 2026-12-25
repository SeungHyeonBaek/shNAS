//! The one address people open this NAS at, set once with `NAS_PUBLIC_ORIGIN`.
//!
//! It is never guessed from a request: a forged Host header must not be able to choose
//! where passkeys or sign-in callbacks belong.
use anyhow::{Result, bail};
use url::Url;

fn value(name: &str) -> Option<String> {
    std::env::var(name).ok().map(|v| v.trim().trim_end_matches('/').to_owned()).filter(|v| !v.is_empty())
}

/// An https origin without credentials, path, query or fragment.
pub fn parse(raw: &str) -> Result<Url> {
    let Ok(url) = Url::parse(raw.trim()) else { bail!("public-origin-invalid") };
    if url.scheme() != "https"
        || url.host_str().is_none()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        bail!("public-origin-invalid")
    }
    Ok(url)
}

pub fn configured() -> Option<String> {
    value("NAS_PUBLIC_ORIGIN")
}

/// The passkey relying party: `(id, origin)`. The specific settings win over the shared one.
pub fn passkey() -> Result<(String, String)> {
    passkey_from(value("NAS_PASSKEY_RP_ID"), value("NAS_PASSKEY_ORIGIN"), configured())
}

fn passkey_from(id: Option<String>, origin: Option<String>, shared: Option<String>) -> Result<(String, String)> {
    let Some(origin) = origin.or(shared) else { bail!("passkey-not-configured") };
    let url = parse(&origin)?;
    // Browsers tie a passkey to a name: an IP address has none, and only the name itself or one above it will do.
    let Some(name) = url.domain() else { bail!("passkey-not-configured") };
    let id = id.unwrap_or_else(|| name.to_owned());
    if name != id && !name.ends_with(&format!(".{id}")) {
        bail!("passkey-not-configured")
    }
    Ok((id, url.origin().ascii_serialization()))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn s(v: &str) -> Option<String> {
        Some(v.into())
    }

    #[test]
    fn passkeys_follow_the_owner_address_and_never_fall_back_to_someone_elses() {
        assert_eq!(passkey_from(None, None, None).unwrap_err().to_string(), "passkey-not-configured");
        assert_eq!(
            passkey_from(None, None, s("https://nas.example.com")).unwrap(),
            ("nas.example.com".into(), "https://nas.example.com".into())
        );
        assert_eq!(
            passkey_from(None, None, s("https://nas.example.com:8443")).unwrap(),
            ("nas.example.com".into(), "https://nas.example.com:8443".into())
        );
        assert_eq!(
            passkey_from(s("example.com"), s("https://a.example.com"), s("https://b.example.com")).unwrap(),
            ("example.com".into(), "https://a.example.com".into())
        );
        for (id, origin) in [
            (None, "https://192.168.0.10"),
            (None, "https://[fd00::1]"),
            (s("other.example"), "https://nas.example.com"),
            (s("ple.com"), "https://nas.example.com"),
        ] {
            assert_eq!(
                passkey_from(id, None, s(origin)).unwrap_err().to_string(),
                "passkey-not-configured",
                "{origin}"
            );
        }
    }

    #[test]
    fn only_a_plain_https_origin_is_accepted() {
        assert!(parse("https://nas.example.com/").is_ok());
        for raw in [
            "",
            "nas.example.com",
            "http://nas.example.com",
            "https://nas.example.com/files",
            "https://nas.example.com/?a=1",
            "https://nas.example.com/#a",
            "https://user:pw@nas.example.com",
        ] {
            assert!(parse(raw).is_err(), "{raw}");
        }
    }
}
