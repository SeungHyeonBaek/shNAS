use anyhow::{bail, Context, Result};
use once_cell::sync::Lazy;
use regex::Regex;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio_rustls::rustls::pki_types::{CertificateDer, ServerName};
use tokio_rustls::rustls::{ClientConfig, RootCertStore};
use tokio_rustls::TlsConnector;

// A mailbox we are willing to put in an envelope or a header.
//
// Deliberately narrow. An address that reaches this far has already been
// stored, so the useful guarantee is that it cannot inject a second SMTP
// command or a second header: no CR, no LF, no spaces, no angle brackets.
static ADDRESS: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"^[A-Za-z0-9!#$%&'*+/=?^_{|}~.-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,63}$").unwrap()
});

// Environment variable names, same convention the webhook destination uses:
// the database stores the name, never the secret.
static ENV_NAME: Lazy<Regex> = Lazy::new(|| Regex::new(r"^[A-Z_][A-Z0-9_]{0,127}$").unwrap());

// How the session reaches TLS. Cleartext SMTP is not an option here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Security {
    // TLS from the first byte, conventionally port 465.
    ImplicitTls,
    // Plaintext greeting, then STARTTLS before anything sensitive is sent.
    StartTls,
}

impl Security {
    pub fn parse(value: &str) -> Result<Self> {
        match value {
            "implicit_tls" | "tls" | "smtps" => Ok(Self::ImplicitTls),
            "starttls" => Ok(Self::StartTls),
            _ => bail!("invalid-smtp-security"),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::ImplicitTls => "implicit_tls",
            Self::StartTls => "starttls",
        }
    }
}

// Everything needed to send, with the secret already resolved.
//
// Built by Settings::resolve_with so the parsing rules can be unit tested
// without a live server and without touching the process environment.
#[derive(Clone, Debug)]
pub struct Endpoint {
    pub host: String,
    pub port: u16,
    pub security: Security,
    pub username: String,
    pub password: String,
    pub from: String,
}

// The stored shape: host, port, mode, sender, and the names of the
// environment variables holding the credentials.
#[derive(Clone, Debug)]
pub struct Settings {
    pub host: String,
    pub port: u16,
    pub security: Security,
    pub from: String,
    pub username_env: String,
    pub password_env: String,
}

impl Settings {
    // Validate without needing the environment. Called on the write path so a
    // malformed configuration is rejected at the API, not at delivery time.
    pub fn validate(&self) -> Result<()> {
        if self.host.is_empty() || self.host.len() > 253 {
            bail!("invalid-smtp-host");
        }
        // A host that is not a plain name or literal cannot be checked against
        // a certificate, and would also let a caller smuggle a second command.
        if !self
            .host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
        {
            bail!("invalid-smtp-host");
        }
        if self.port == 0 {
            bail!("invalid-smtp-port");
        }
        if !ADDRESS.is_match(&self.from) {
            bail!("invalid-smtp-from");
        }
        // Anonymous relays exist, but a NAS that emails disk failures should
        // authenticate; requiring both names keeps the failure obvious.
        if !ENV_NAME.is_match(&self.username_env) {
            bail!("invalid-smtp-username-env");
        }
        if !ENV_NAME.is_match(&self.password_env) {
            bail!("invalid-smtp-password-env");
        }
        Ok(())
    }

    // Resolve the credentials from a lookup function.
    //
    // The lookup is a parameter rather than std::env::var so tests do not
    // mutate global state and race each other.
    pub fn resolve_with<F>(&self, lookup: F) -> Result<Endpoint>
    where
        F: Fn(&str) -> Option<String>,
    {
        self.validate()?;
        let username = lookup(&self.username_env).unwrap_or_default();
        let password = lookup(&self.password_env).unwrap_or_default();
        if username.is_empty() {
            bail!("smtp-username-unset");
        }
        if password.is_empty() {
            bail!("smtp-password-unset");
        }
        // A credential carrying CR or LF would end the AUTH line early.
        if username.bytes().any(|b| b == b'\r' || b == b'\n')
            || password.bytes().any(|b| b == b'\r' || b == b'\n')
        {
            bail!("invalid-smtp-credential");
        }
        Ok(Endpoint {
            host: self.host.clone(),
            port: self.port,
            security: self.security,
            username,
            password,
            from: self.from.clone(),
        })
    }

    pub fn resolve(&self) -> Result<Endpoint> {
        self.resolve_with(|name| std::env::var(name).ok())
    }
}

// Whether a recipient will survive the envelope and header stages.
//
// Exposed so the configuration API rejects a bad recipient while the operator
// is still looking at the form, rather than at delivery time when the only
// evidence is a retry counter.
pub fn is_deliverable_address(address: &str) -> bool {
    ADDRESS.is_match(address)
}
// One outgoing message. Subject and body are plain text.
#[derive(Clone, Debug)]
pub struct Message {
    pub to: String,
    pub subject: String,
    pub body: String,
}

// Fold a subject into an encoded word when it is not plain ASCII, and never
// let a control character reach the header block.
//
// Stripping CR and LF is enough to stop the header from splitting, but the
// residue then reads as "disk failedBcc: attacker@example.com" in the mail
// client -- a plausible-looking line that a person may act on. Encoding any
// subject that carried a control character keeps the original text visible as
// one subject while making it structurally impossible to be read as a header.
pub fn encode_subject(subject: &str) -> String {
    let suspicious = subject.chars().any(|c| c.is_control());
    let cleaned: String = subject
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if cleaned.is_ascii() && !suspicious {
        return cleaned;
    }
    use base64::Engine;
    let encoded = base64::engine::general_purpose::STANDARD.encode(cleaned.as_bytes());
    format!("=?UTF-8?B?{}?=", encoded)
}

// Escape a body for the DATA stage: normalize newlines and dot-stuff, so a
// line consisting of a single dot cannot terminate the message early.
pub fn encode_body(body: &str) -> String {
    let mut out = String::with_capacity(body.len() + 16);
    for line in body.replace("\r\n", "\n").split('\n') {
        if line.starts_with('.') {
            out.push('.');
        }
        out.push_str(line);
        out.push_str("\r\n");
    }
    out
}

// Assemble the RFC 5322 message. Returned as a string so the framing is
// testable without a network.
pub fn compose(
    endpoint: &Endpoint,
    message: &Message,
    date: &str,
    message_id: &str,
) -> Result<String> {
    if !ADDRESS.is_match(&message.to) {
        bail!("invalid-smtp-recipient");
    }
    let mut out = String::new();
    out.push_str(&format!("From: {}\r\n", endpoint.from));
    out.push_str(&format!("To: {}\r\n", message.to));
    out.push_str(&format!("Subject: {}\r\n", encode_subject(&message.subject)));
    out.push_str(&format!("Date: {}\r\n", date));
    out.push_str(&format!("Message-ID: <{}>\r\n", message_id));
    out.push_str("MIME-Version: 1.0\r\n");
    out.push_str("Content-Type: text/plain; charset=utf-8\r\n");
    out.push_str("Content-Transfer-Encoding: 8bit\r\n");
    out.push_str("Auto-Submitted: auto-generated\r\n");
    out.push_str("\r\n");
    out.push_str(&encode_body(&message.body));
    Ok(out)
}

// Parse one SMTP reply, following continuation lines.
//
// Returns the numeric code. A server that answers 250-X then 250 Y is one
// reply, not two, and treating it as two desynchronizes every later command.
async fn read_reply<R: AsyncBufReadExt + Unpin>(reader: &mut R) -> Result<(u16, String)> {
    let mut text = String::new();
    loop {
        let mut line = String::new();
        let read = reader.read_line(&mut line).await?;
        if read == 0 {
            bail!("smtp-connection-closed");
        }
        if line.len() > 4096 {
            bail!("smtp-reply-too-long");
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.len() < 3 {
            bail!("smtp-reply-malformed");
        }
        let code: u16 = trimmed[..3].parse().context("smtp-reply-malformed")?;
        text.push_str(trimmed);
        let more = trimmed.as_bytes().get(3) == Some(&b'-');
        if !more {
            return Ok((code, text));
        }
        text.push('\n');
    }
}

// The trust anchors used for every SMTP connection.
//
// Built from the webpki bundle plus, when present, the operator's own store at
// NAS_SMTP_CA_FILE. Self-hosted NAS deployments frequently relay through an
// internal mail server with a private CA; without a way to add that anchor the
// only options are disabling verification (unacceptable) or no email at all.
//
// There is deliberately no switch to skip verification.
fn tls_config() -> Arc<ClientConfig> {
    static CONFIG: Lazy<Arc<ClientConfig>> = Lazy::new(|| {
        let mut roots = RootCertStore {
            roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
        };
        if let Some(path) = std::env::var("NAS_SMTP_CA_FILE")
            .ok()
            .filter(|v| !v.is_empty())
        {
            match load_pem_certificates(&path) {
                Ok(extra) => {
                    for certificate in extra {
                        // A malformed anchor is skipped rather than fatal: the
                        // public roots still work, so email keeps flowing.
                        let _ = roots.add(certificate);
                    }
                }
                Err(_) => {}
            }
        }
        Arc::new(
            ClientConfig::builder()
                .with_root_certificates(roots)
                .with_no_client_auth(),
        )
    });
    CONFIG.clone()
}

// Read every CERTIFICATE block out of a PEM file.
//
// Written by hand rather than pulling in a PEM crate: the format is two
// markers and base64, and a new dependency for that is not a good trade.
pub fn parse_pem_certificates(text: &str) -> Vec<Vec<u8>> {
    use base64::Engine;
    const BEGIN: &str = "-----BEGIN CERTIFICATE-----";
    const END: &str = "-----END CERTIFICATE-----";
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find(BEGIN) {
        let body = &rest[start + BEGIN.len()..];
        let Some(stop) = body.find(END) else { break };
        let encoded: String = body[..stop]
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        if let Ok(der) = base64::engine::general_purpose::STANDARD.decode(&encoded) {
            if !der.is_empty() {
                out.push(der);
            }
        }
        rest = &body[stop + END.len()..];
    }
    out
}

fn load_pem_certificates(path: &str) -> Result<Vec<CertificateDer<'static>>> {
    let text = std::fs::read_to_string(path).context("smtp-ca-file-unreadable")?;
    Ok(parse_pem_certificates(&text)
        .into_iter()
        .map(CertificateDer::from)
        .collect())
}

fn ehlo_name() -> String {
    std::env::var("NAS_SMTP_EHLO_NAME")
        .ok()
        .filter(|v| {
            !v.is_empty()
                && v.len() <= 253
                && v.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
        })
        .unwrap_or_else(|| "shnas".to_string())
}

// Deliver one message. Fails closed: any stage that does not get the reply it
// requires aborts without sending the body.
pub async fn send(
    endpoint: &Endpoint,
    message: &Message,
    date: &str,
    message_id: &str,
) -> Result<()> {
    let payload = compose(endpoint, message, date, message_id)?;
    let target = format!("{}:{}", endpoint.host, endpoint.port);
    let stream = tokio::time::timeout(Duration::from_secs(15), TcpStream::connect(&target))
        .await
        .context("smtp-connect-timeout")??;
    stream.set_nodelay(true).ok();
    let server_name = ServerName::try_from(endpoint.host.clone()).context("invalid-smtp-host")?;

    match endpoint.security {
        Security::ImplicitTls => {
            let tls = TlsConnector::from(tls_config())
                .connect(server_name, stream)
                .await
                .context("smtp-tls-failed")?;
            let (read_half, mut write_half) = tokio::io::split(tls);
            let mut reader = BufReader::new(read_half);
            let (code, _) = read_reply(&mut reader).await?;
            if code != 220 {
                bail!("smtp-greeting-rejected:{}", code);
            }
            session(&mut reader, &mut write_half, endpoint, message, &payload).await
        }
        Security::StartTls => {
            let (read_half, mut write_half) = tokio::io::split(stream);
            let mut reader = BufReader::new(read_half);
            let (code, _) = read_reply(&mut reader).await?;
            if code != 220 {
                bail!("smtp-greeting-rejected:{}", code);
            }
            write_half
                .write_all(format!("EHLO {}\r\n", ehlo_name()).as_bytes())
                .await?;
            let (code, advertised) = read_reply(&mut reader).await?;
            if code != 250 {
                bail!("smtp-ehlo-rejected:{}", code);
            }
            if !advertised.to_ascii_uppercase().contains("STARTTLS") {
                bail!("smtp-starttls-unavailable");
            }
            write_half.write_all(b"STARTTLS\r\n").await?;
            let (code, _) = read_reply(&mut reader).await?;
            if code != 220 {
                bail!("smtp-starttls-rejected:{}", code);
            }
            // Anything the plaintext reader buffered arrived before the
            // handshake and must not be trusted afterwards; SMTP requires the
            // buffer to be empty at this point, so refuse if it is not.
            if !reader.buffer().is_empty() {
                bail!("smtp-starttls-injection");
            }
            let stream = reader.into_inner().unsplit(write_half);
            let tls = TlsConnector::from(tls_config())
                .connect(server_name, stream)
                .await
                .context("smtp-tls-failed")?;
            let (read_half, mut write_half) = tokio::io::split(tls);
            let mut reader = BufReader::new(read_half);
            session(&mut reader, &mut write_half, endpoint, message, &payload).await
        }
    }
}

// The authenticated part of the session. Reached only with TLS in place, in
// both the implicit and the STARTTLS branch, so the credential never touches
// a cleartext socket.
async fn session<R, W>(
    reader: &mut BufReader<R>,
    writer: &mut W,
    endpoint: &Endpoint,
    message: &Message,
    payload: &str,
) -> Result<()>
where
    R: tokio::io::AsyncRead + Unpin,
    W: tokio::io::AsyncWrite + Unpin,
{
    writer
        .write_all(format!("EHLO {}\r\n", ehlo_name()).as_bytes())
        .await?;
    let (code, _) = read_reply(reader).await?;
    if code != 250 {
        bail!("smtp-ehlo-rejected:{}", code);
    }

    use base64::Engine;
    let secret = format!("\0{}\0{}", endpoint.username, endpoint.password);
    let encoded = base64::engine::general_purpose::STANDARD.encode(secret.as_bytes());
    writer
        .write_all(format!("AUTH PLAIN {}\r\n", encoded).as_bytes())
        .await?;
    let (code, _) = read_reply(reader).await?;
    if code != 235 {
        bail!("smtp-auth-rejected:{}", code);
    }

    writer
        .write_all(format!("MAIL FROM:<{}>\r\n", endpoint.from).as_bytes())
        .await?;
    let (code, _) = read_reply(reader).await?;
    if code != 250 {
        bail!("smtp-mail-from-rejected:{}", code);
    }

    writer
        .write_all(format!("RCPT TO:<{}>\r\n", message.to).as_bytes())
        .await?;
    let (code, _) = read_reply(reader).await?;
    if code != 250 && code != 251 {
        bail!("smtp-rcpt-to-rejected:{}", code);
    }

    writer.write_all(b"DATA\r\n").await?;
    let (code, _) = read_reply(reader).await?;
    if code != 354 {
        bail!("smtp-data-rejected:{}", code);
    }

    writer.write_all(payload.as_bytes()).await?;
    writer.write_all(b".\r\n").await?;
    let (code, _) = read_reply(reader).await?;
    if code != 250 {
        bail!("smtp-body-rejected:{}", code);
    }

    writer.write_all(b"QUIT\r\n").await?;
    writer.flush().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> Settings {
        Settings {
            host: "smtp.example.com".into(),
            port: 587,
            security: Security::StartTls,
            from: "nas@example.com".into(),
            username_env: "NAS_SMTP_USERNAME".into(),
            password_env: "NAS_SMTP_PASSWORD".into(),
        }
    }

    fn endpoint() -> Endpoint {
        settings()
            .resolve_with(|name| match name {
                "NAS_SMTP_USERNAME" => Some("nas".into()),
                "NAS_SMTP_PASSWORD" => Some("secret".into()),
                _ => None,
            })
            .expect("valid settings resolve")
    }

    fn block<F: std::future::Future>(f: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(f)
    }

    #[test]
    fn an_unset_credential_fails_before_any_connection_is_attempted() {
        // The stored configuration holds env var names, so a deployment that
        // forgot to set them must fail loudly rather than authenticate with an
        // empty password and get a confusing 535 from the relay.
        let unset = settings().resolve_with(|_| None);
        assert_eq!(unset.unwrap_err().to_string(), "smtp-username-unset");

        let no_password = settings().resolve_with(|name| {
            if name == "NAS_SMTP_USERNAME" {
                Some("nas".into())
            } else {
                None
            }
        });
        assert_eq!(no_password.unwrap_err().to_string(), "smtp-password-unset");
    }

    #[test]
    fn a_credential_cannot_smuggle_a_second_smtp_command() {
        // AUTH PLAIN base64-encodes the credential, so a CR here would not
        // reach the wire as a newline today. Rejecting it anyway keeps the
        // invariant local instead of depending on the encoder downstream.
        let injected = settings().resolve_with(|name| match name {
            "NAS_SMTP_USERNAME" => Some("nas".into()),
            "NAS_SMTP_PASSWORD" => Some("secret\r\nQUIT".into()),
            _ => None,
        });
        assert_eq!(injected.unwrap_err().to_string(), "invalid-smtp-credential");
    }

    #[test]
    fn a_recipient_cannot_inject_a_header_or_a_command() {
        let endpoint = endpoint();
        for bad in [
            "victim@example.com\r\nBcc: attacker@example.com",
            "victim@example.com\nRCPT TO:<attacker@example.com>",
            "victim@example.com Bcc: attacker@example.com",
            "<victim@example.com>",
            "not-an-address",
        ] {
            let result = compose(
                &endpoint,
                &Message {
                    to: bad.into(),
                    subject: "hi".into(),
                    body: "hi".into(),
                },
                "Mon, 31 Aug 2026 09:00:00 +0900",
                "id@shnas",
            );
            assert!(
                result.is_err(),
                "recipient {:?} must be rejected before composing",
                bad
            );
        }
    }

    #[test]
    fn a_subject_cannot_inject_a_header() {
        // A newline in the subject is the classic way to add a Bcc. Stripping
        // the newline alone leaves "disk failedBcc: attacker@example.com"
        // readable in the client, so a subject that carried a control
        // character is encoded and cannot be read as a header at all.
        let composed = compose(
            &endpoint(),
            &Message {
                to: "ops@example.com".into(),
                subject: "disk failed\r\nBcc: attacker@example.com".into(),
                body: "body".into(),
            },
            "Mon, 31 Aug 2026 09:00:00 +0900",
            "id@shnas",
        )
        .expect("composes");
        let header_block = composed.split("\r\n\r\n").next().unwrap();
        assert!(
            !header_block.contains("Bcc:"),
            "the injected header must not survive: {}",
            header_block
        );
        assert_eq!(header_block.matches("Subject:").count(), 1);
        // Every header line must still be one of ours.
        for line in header_block.split("\r\n") {
            let name = line.split(':').next().unwrap_or_default();
            assert!(
                [
                    "From",
                    "To",
                    "Subject",
                    "Date",
                    "Message-ID",
                    "MIME-Version",
                    "Content-Type",
                    "Content-Transfer-Encoding",
                    "Auto-Submitted",
                ]
                .contains(&name),
                "unexpected header line {:?}",
                line
            );
        }
        // The original words are still recoverable by the client, so the
        // operator is not left with a blanked-out subject.
        use base64::Engine;
        let subject_line = header_block
            .split("\r\n")
            .find(|l| l.starts_with("Subject: "))
            .unwrap();
        let payload = subject_line
            .trim_start_matches("Subject: =?UTF-8?B?")
            .trim_end_matches("?=");
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(payload)
            .expect("the subject is an encoded word");
        let text = String::from_utf8(decoded).unwrap();
        assert!(text.starts_with("disk failed"), "decoded {:?}", text);
        assert!(!text.contains('\r') && !text.contains('\n'));
    }

    #[test]
    fn a_korean_subject_survives_as_an_encoded_word() {
        // shNAS speaks Korean, so a non-ASCII subject is the normal case. A
        // raw 8-bit subject header is not legal and several relays mangle it.
        let encoded = encode_subject("디스크 고장");
        assert!(
            encoded.starts_with("=?UTF-8?B?") && encoded.ends_with("?="),
            "expected an encoded word, got {}",
            encoded
        );
        use base64::Engine;
        let payload = encoded
            .trim_start_matches("=?UTF-8?B?")
            .trim_end_matches("?=");
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(payload)
            .expect("decodes");
        assert_eq!(
            String::from_utf8(decoded).unwrap(),
            "디스크 고장"
        );
    }

    #[test]
    fn an_ascii_subject_is_left_alone() {
        assert_eq!(
            encode_subject("storage pool degraded"),
            "storage pool degraded"
        );
    }

    #[test]
    fn a_body_line_of_one_dot_cannot_end_the_message_early() {
        // Without dot-stuffing, a body containing a bare dot line truncates
        // the message and the rest is interpreted as SMTP commands.
        let encoded = encode_body("first\n.\nsecond");
        assert_eq!(encoded, "first\r\n..\r\nsecond\r\n");
        assert!(!encoded.contains("\r\n.\r\n"));
    }

    #[test]
    fn a_body_that_already_uses_crlf_is_not_doubled() {
        assert_eq!(encode_body("a\r\nb"), "a\r\nb\r\n");
    }

    #[test]
    fn malformed_settings_are_rejected_at_configuration_time() {
        let cases: Vec<(Settings, &str)> = vec![
            (Settings { host: String::new(), ..settings() }, "invalid-smtp-host"),
            (
                Settings { host: "smtp.example.com\r\nQUIT".into(), ..settings() },
                "invalid-smtp-host",
            ),
            (Settings { port: 0, ..settings() }, "invalid-smtp-port"),
            (
                Settings { from: "not-an-address".into(), ..settings() },
                "invalid-smtp-from",
            ),
            (
                Settings { username_env: "lowercase".into(), ..settings() },
                "invalid-smtp-username-env",
            ),
            (
                Settings { password_env: "with-dash".into(), ..settings() },
                "invalid-smtp-password-env",
            ),
        ];
        for (candidate, expected) in cases {
            let err = candidate.validate().expect_err("must reject");
            assert_eq!(err.to_string(), expected);
        }
    }

    #[test]
    fn there_is_no_cleartext_security_mode_to_select() {
        assert_eq!(Security::parse("starttls").unwrap(), Security::StartTls);
        assert_eq!(
            Security::parse("implicit_tls").unwrap(),
            Security::ImplicitTls
        );
        assert_eq!(Security::StartTls.as_str(), "starttls");
        assert_eq!(Security::ImplicitTls.as_str(), "implicit_tls");
        for rejected in ["none", "plain", "cleartext", "insecure", ""] {
            assert!(
                Security::parse(rejected).is_err(),
                "{} must not be selectable",
                rejected
            );
        }
    }

    #[test]
    fn a_multiline_reply_is_one_reply() {
        // 250-SIZE / 250-STARTTLS / 250 HELP is one 250, not three. Reading it
        // as three desynchronizes every command that follows.
        let payload = b"250-smtp.example.com\r\n250-SIZE 1000\r\n250 STARTTLS\r\n" as &[u8];
        let mut reader = BufReader::new(payload);
        let (code, text) = block(read_reply(&mut reader)).expect("parses");
        assert_eq!(code, 250);
        assert!(text.contains("STARTTLS"), "capabilities preserved: {}", text);
        let mut rest = String::new();
        block(reader.read_line(&mut rest)).unwrap();
        assert!(rest.is_empty(), "reply consumed exactly: {:?}", rest);
    }

    #[test]
    fn a_truncated_reply_is_an_error_not_a_success() {
        let payload = b"25" as &[u8];
        let mut reader = BufReader::new(payload);
        assert!(block(read_reply(&mut reader)).is_err());
    }

    // The STARTTLS branch is the one place where the credential could reach a
    // cleartext socket: if the server does not offer STARTTLS and we continue
    // anyway, AUTH PLAIN goes out in the clear. Deleting that check compiles,
    // every behavioural test above still passes, and the only symptom is a
    // leaked mail password -- so the invariant is asserted against the source.
    #[test]
    fn the_starttls_branch_refuses_to_continue_without_tls() {
        let source = include_str!("smtp.rs");
        let start = source
            .find("Security::StartTls => {")
            .expect("the starttls branch must exist");
        let branch = &source[start..];
        let end = branch
            .find("session(&mut reader, &mut write_half")
            .expect("the branch must reach the authenticated session");
        let branch = &branch[..end];

        let advertised = branch
            .find("smtp-starttls-unavailable")
            .expect("a server that does not offer STARTTLS must be refused");
        let handshake = branch
            .find("TlsConnector::from(tls_config())")
            .expect("the branch must perform a TLS handshake");
        assert!(
            advertised < handshake,
            "the capability check has to happen before the handshake"
        );

        // The buffered-data check closes the STARTTLS injection hole: bytes that
        // arrived before the handshake are attacker-controlled.
        let injection = branch
            .find("smtp-starttls-injection")
            .expect("buffered plaintext must not be trusted after STARTTLS");
        assert!(
            injection < handshake,
            "the buffer check has to happen before the handshake"
        );
    }

    // Both branches must reach the same authenticated helper. A future edit that
    // inlines authentication into the plaintext branch would not be caught by any
    // behavioural test in this module.
    #[test]
    fn authentication_lives_only_in_the_post_tls_helper() {
        let source = include_str!("smtp.rs");
        // Only the implementation half counts: this test module mentions the
        // command in its own assertions.
        let implementation = source
            .split("#[cfg(test)]")
            .next()
            .expect("the implementation precedes the test module");
        let command = concat!("AUTH", " PLAIN");
        let occurrences = implementation.matches(command).count();
        assert_eq!(
            occurrences, 1,
            "authentication must be written in exactly one place, found {}",
            occurrences
        );
        let auth_at = implementation.find(command).unwrap();
        let helper_at = implementation
            .find("async fn session<R, W>(")
            .expect("the post-TLS helper must exist");
        assert!(
            auth_at > helper_at,
            "authentication must sit inside the post-TLS helper"
        );
    }

    #[test]
    fn an_operator_ca_bundle_yields_every_certificate_in_it() {
        // A bundle usually holds a chain, so stopping after the first block
        // would silently drop the intermediate and verification would fail with
        // a confusing error.
        let pem = concat!(
            "# comment lines are common in bundles\n",
            "-----BEGIN CERTIFICATE-----\n",
            "AQIDBAU=\n",
            "-----END CERTIFICATE-----\n",
            "trailing prose between blocks\n",
            "-----BEGIN CERTIFICATE-----\n",
            "BgcICQo=\n",
            "-----END CERTIFICATE-----\n",
        );
        let found = parse_pem_certificates(pem);
        assert_eq!(found.len(), 2, "both blocks must be read");
        assert_eq!(found[0], vec![1, 2, 3, 4, 5]);
        assert_eq!(found[1], vec![6, 7, 8, 9, 10]);
    }

    #[test]
    fn a_bundle_with_no_certificate_block_yields_nothing() {
        // An operator who points at the wrong file gets zero anchors, which
        // leaves the public roots intact rather than breaking all delivery.
        assert!(parse_pem_certificates("").is_empty());
        assert!(parse_pem_certificates("not a certificate").is_empty());
        // A truncated block is not a certificate.
        assert!(parse_pem_certificates("-----BEGIN CERTIFICATE-----\nAQID\n").is_empty());
    }

    #[test]
    fn verification_cannot_be_switched_off() {
        // The one setting that would make email work against any misconfigured
        // relay is also the one that makes it worthless. Assert against the
        // source so a future "just make it work" patch fails here.
        let source = include_str!("smtp.rs");
        let implementation = source.split("#[cfg(test)]").next().unwrap();
        for forbidden in [
            "dangerous",
            "with_custom_certificate_verifier",
            "ServerCertVerifier",
            "set_certificate_verifier",
        ] {
            assert!(
                !implementation.contains(forbidden),
                "{} must not appear: TLS verification stays mandatory",
                forbidden
            );
        }
        assert!(
            implementation.contains("with_root_certificates"),
            "the client must verify against a root store"
        );
    }
    #[test]
    fn the_composed_message_marks_itself_auto_generated() {
        // Without this an out-of-office autoresponder can answer a disk
        // failure alert and start a loop.
        let composed = compose(
            &endpoint(),
            &Message {
                to: "ops@example.com".into(),
                subject: "pool degraded".into(),
                body: "one disk failed".into(),
            },
            "Mon, 31 Aug 2026 09:00:00 +0900",
            "id@shnas",
        )
        .unwrap();
        assert!(composed.contains("Auto-Submitted: auto-generated"));
        assert!(composed.contains("Content-Type: text/plain; charset=utf-8"));
        assert!(composed.ends_with("one disk failed\r\n"));
    }
}
