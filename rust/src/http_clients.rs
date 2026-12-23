use once_cell::sync::Lazy;
use reqwest::{Client, redirect::Policy};
use std::time::Duration;

fn client(policy: Policy) -> Client {
    Client::builder()
        .redirect(policy)
        .connect_timeout(Duration::from_secs(10))
        .pool_idle_timeout(Duration::from_secs(90))
        .pool_max_idle_per_host(16)
        .tcp_keepalive(Duration::from_secs(30))
        .build()
        .expect("build shared HTTP client")
}

static WEBDAV: Lazy<Client> = Lazy::new(|| client(Policy::none()));
static INTERNAL: Lazy<Client> = Lazy::new(|| client(Policy::none()));
static OFFICE: Lazy<Client> = Lazy::new(|| client(Policy::limited(3)));
static WEBHOOK: Lazy<Client> = Lazy::new(|| client(Policy::limited(3)));
static GOOGLE: Lazy<Client> = Lazy::new(|| client(Policy::none()));

// The client used for web push.
//
// reqwest is built with rustls-tls, which trusts the webpki bundle compiled into
// the binary and does not read the operating system trust store. Public push
// services (FCM, Mozilla) are covered by that bundle, but a deployment behind an
// internal push relay with a private CA has no anchor for it, and mounting a CA
// bundle over /etc/ssl has no effect. NAS_PUSH_CA_FILE adds the anchor, matching
// the NAS_SMTP_CA_FILE convention.
//
// There is deliberately no switch to skip verification.
static PUSH: Lazy<Client> = Lazy::new(|| {
    let mut builder = Client::builder()
        .redirect(Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .pool_idle_timeout(Duration::from_secs(90))
        .pool_max_idle_per_host(16)
        .tcp_keepalive(Duration::from_secs(30));
    if let Some(path) = std::env::var("NAS_PUSH_CA_FILE").ok().filter(|value| !value.is_empty()) {
        if let Ok(pem) = std::fs::read(&path) {
            // A malformed bundle is skipped rather than fatal: the public roots
            // still work, so push keeps flowing.
            if let Ok(anchors) = reqwest::Certificate::from_pem_bundle(&pem) {
                for anchor in anchors {
                    builder = builder.add_root_certificate(anchor);
                }
            }
        }
    }
    builder.build().expect("build push HTTP client")
});

pub fn webdav() -> &'static Client {
    &WEBDAV
}
pub fn internal() -> &'static Client {
    &INTERNAL
}
pub fn office() -> &'static Client {
    &OFFICE
}
pub fn webhook() -> &'static Client {
    &WEBHOOK
}
pub fn google() -> &'static Client {
    &GOOGLE
}
pub fn push() -> &'static Client {
    &PUSH
}
