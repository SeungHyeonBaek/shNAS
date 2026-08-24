use once_cell::sync::Lazy;
use reqwest::{redirect::Policy, Client};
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

pub fn webdav() -> &'static Client { &WEBDAV }
pub fn internal() -> &'static Client { &INTERNAL }
pub fn office() -> &'static Client { &OFFICE }
pub fn webhook() -> &'static Client { &WEBHOOK }
