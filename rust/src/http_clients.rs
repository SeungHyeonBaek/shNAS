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

/// Browsers name the address their notifications go to, so any account could have this server call
/// another machine at home. Only addresses on the internet are answered, unless there is a push relay here.
struct PublicOnly;
impl reqwest::dns::Resolve for PublicOnly {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        Box::pin(async move {
            let found = tokio::net::lookup_host((name.as_str(), 0)).await?;
            let public: Vec<_> = found.filter(|address| crate::federation::public_address(address.ip())).collect();
            if public.is_empty() {
                return Err("push-address-not-public".into());
            }
            Ok(Box::new(public.into_iter()) as reqwest::dns::Addrs)
        })
    }
}
/// Another NAS we share with. The rule about addresses is asked for the address really connected to, and
/// an answer may only point to another path of the same server.
struct PeerAddresses;
impl reqwest::dns::Resolve for PeerAddresses {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        Box::pin(async move {
            let found = tokio::net::lookup_host((name.as_str(), 0)).await?;
            let allowed: Vec<_> = found.filter(|address| crate::federation::global_address(address.ip())).collect();
            if allowed.is_empty() {
                return Err("federation-target-not-public".into());
            }
            Ok(Box::new(allowed.into_iter()) as reqwest::dns::Addrs)
        })
    }
}
fn same_server(before: &reqwest::Url, next: &reqwest::Url) -> bool {
    before.origin() == next.origin()
}
static PEER: Lazy<Client> = Lazy::new(|| {
    Client::builder()
        .redirect(Policy::custom(|attempt| {
            if attempt.previous().len() <= 3
                && attempt.previous().last().is_some_and(|url| same_server(url, attempt.url()))
            {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }))
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(60))
        .pool_idle_timeout(Duration::from_secs(90))
        .pool_max_idle_per_host(8)
        .tcp_keepalive(Duration::from_secs(30))
        .no_proxy()
        .dns_resolver(std::sync::Arc::new(PeerAddresses))
        .build()
        .expect("build peer HTTP client")
});
pub fn peer() -> &'static Client {
    &PEER
}
pub fn own_push_relay() -> bool {
    std::env::var("NAS_PUSH_CA_FILE").is_ok_and(|value| !value.is_empty())
}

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
    if !own_push_relay() {
        builder = builder.dns_resolver(std::sync::Arc::new(PublicOnly));
    }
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
