//! Opens what another NAS shared with someone here.
//!
//! Folders are listed and files are read from the other server while they are looked at; nothing is
//! kept. The secret of a share stays on this server: the browser only ever talks to this one.
use crate::{
    auth::{self, SessionUser},
    config::Config,
    db, federation, http_clients,
};
use anyhow::{Context, Result, bail};
use axum::{
    body::Body,
    http::{HeaderMap, HeaderValue, StatusCode},
    response::Response,
};
use percent_encoding::percent_decode_str;
use quick_xml::{NsReader, events::Event, name::ResolveResult};
use reqwest::Method;
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
use std::time::Duration;
use url::Url;

const LISTING_MAX: usize = 8 * 1024 * 1024;
const ENTRIES_MAX: usize = 20_000;
const ASK: &str = r#"<?xml version="1.0" encoding="utf-8"?><D:propfind xmlns:D="DAV:"><D:prop><D:resourcetype/><D:getcontentlength/><D:getlastmodified/></D:prop></D:propfind>"#;

/// An accepted share of this person and what opens it.
pub struct Remote {
    base: Url,
    secret: String,
    name: String,
    folder: bool,
}

pub fn remote(config: &Config, user: &SessionUser, id: &str) -> Result<Remote> {
    federation::require_feature(config)?;
    let conn = db::open_readonly(&config.db)?;
    let (provider, name, kind, uri, state, cipher, nonce, inbound) = conn
        .query_row(
            "SELECT s.provider_id,s.name,s.resource_type,s.remote_uri,s.state,s.secret_cipher,s.secret_nonce,p.inbound_enabled
             FROM federation_incoming_shares s JOIN federation_peers p ON p.domain=s.peer_domain WHERE s.id=? AND s.recipient_id=?",
            params![id, user.id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, Vec<u8>>(5)?,
                    r.get::<_, Vec<u8>>(6)?,
                    r.get::<_, i64>(7)? != 0,
                ))
            },
        )
        .optional()?
        .context("federation-share-unknown")?;
    if !inbound {
        bail!("federation-peer-inbound-disabled")
    }
    if state != "accepted" {
        bail!("federation-share-not-accepted")
    }
    let secret = federation::open_secret(config, &provider, &cipher, &nonce)?;
    Ok(Remote { base: federation::endpoint(&uri)?, secret, name, folder: kind == "folder" })
}

/// The address of something inside the share. Names are added one by one, so none can leave it.
fn address(base: &Url, path: &str) -> Result<Url> {
    let mut url = base.clone();
    url.set_query(None);
    if path.len() > 4096 {
        bail!("federation-share-path-invalid")
    }
    {
        let mut parts = url.path_segments_mut().map_err(|()| anyhow::anyhow!("federation-invalid-url"))?;
        parts.pop_if_empty();
        for part in path.split('/').filter(|part| !part.is_empty()) {
            if !plain_name(part) {
                bail!("federation-share-path-invalid")
            }
            parts.push(part);
        }
    }
    Ok(url)
}

fn plain_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && name != "."
        && name != ".."
        && !name.contains(['/', '\\'])
        && !name.chars().any(char::is_control)
}

/// Asks the other server. Newer servers take the secret as a bearer token, older ones as a user name.
async fn ask(remote: &Remote, method: Method, url: &Url, headers: &[(&str, &str)]) -> Result<reqwest::Response> {
    federation::assert_public_target(url).await?;
    let request = || {
        let mut request = http_clients::peer().request(method.clone(), url.clone());
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        if method.as_str() == "PROPFIND" {
            request = request.header("content-type", "application/xml; charset=utf-8").body(ASK);
        }
        request
    };
    let first = request().bearer_auth(&remote.secret).send().await.context("federation-peer-unreachable")?;
    let response = if first.status() == StatusCode::UNAUTHORIZED {
        request().basic_auth(&remote.secret, Some("")).send().await.context("federation-peer-unreachable")?
    } else {
        first
    };
    match response.status().as_u16() {
        200 | 206 | 207 | 304 | 416 => Ok(response),
        401 | 403 | 404 | 410 => bail!("federation-share-gone"),
        422 => bail!("federation-file-refused"),
        503 => bail!("federation-file-not-ready"),
        _ => bail!("federation-peer-failed"),
    }
}

/// What is in one folder of the share.
pub async fn list(remote: &Remote, path: &str) -> Result<Value> {
    if !remote.folder {
        bail!("federation-not-a-folder")
    }
    let mut url = address(&remote.base, path)?;
    let depth = decoded_segments(url.path()).context("federation-share-path-invalid")?.len();
    // With the slash other servers do not first send us to the same address with one.
    url.path_segments_mut().map_err(|()| anyhow::anyhow!("federation-invalid-url"))?.push("");
    let method = Method::from_bytes(b"PROPFIND")?;
    let collect = async {
        let mut response = ask(remote, method, &url, &[("depth", "1")]).await?;
        if response.status() != StatusCode::MULTI_STATUS {
            bail!("federation-peer-failed")
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.context("federation-peer-unreachable")? {
            if body.len() + chunk.len() > LISTING_MAX {
                bail!("federation-listing-too-large")
            }
            body.extend_from_slice(&chunk);
        }
        Ok(body)
    };
    let body =
        tokio::time::timeout(Duration::from_secs(45), collect).await.context("federation-peer-unreachable")??;
    let entries = parse_listing(&body, depth)?;
    Ok(json!({"v":1,"name":remote.name,"path":path.trim_matches('/'),"entries":entries}))
}

fn decoded_segments(path: &str) -> Option<Vec<String>> {
    path.split('/')
        .filter(|part| !part.is_empty())
        .map(|part| percent_decode_str(part).decode_utf8().ok().map(|value| value.into_owned()))
        .collect()
}

#[derive(Default)]
struct Found {
    href: String,
    folder: bool,
    size: String,
    modified: String,
}

/// Reads a WebDAV answer. `depth` is how many names the address of the folder has: what has one more is in it.
fn parse_listing(body: &[u8], depth: usize) -> Result<Vec<Value>> {
    let bad = "federation-peer-answer-invalid";
    let mut reader = NsReader::from_reader(body);
    let mut entries = Vec::new();
    let mut found: Option<Found> = None;
    let mut field = String::new();
    let mut buffer = Vec::new();
    loop {
        let (space, event) = reader.read_resolved_event_into(&mut buffer).context(bad)?;
        let dav = matches!(space, ResolveResult::Bound(name) if name.as_ref() == b"DAV:");
        match event {
            Event::Start(tag) | Event::Empty(tag) if dav => match tag.local_name().as_ref() {
                b"response" => found = Some(Found::default()),
                b"collection" => {
                    if let Some(found) = &mut found {
                        found.folder = true
                    }
                }
                b"href" | b"getcontentlength" | b"getlastmodified" => {
                    field = String::from_utf8_lossy(tag.local_name().as_ref()).into_owned()
                }
                _ => {}
            },
            Event::Text(text) if !field.is_empty() => put(&mut found, &field, &text.decode().context(bad)?),
            Event::GeneralRef(name) if !field.is_empty() => {
                let name = name.decode().context(bad)?;
                put(&mut found, &field, &quick_xml::escape::unescape(&format!("&{name};")).context(bad)?);
            }
            Event::End(tag) => {
                field.clear();
                if dav && tag.local_name().as_ref() == b"response" {
                    entries.extend(found.take().and_then(|found| entry(found, depth)));
                    if entries.len() > ENTRIES_MAX {
                        bail!("federation-listing-too-large")
                    }
                }
            }
            Event::DocType(_) => bail!(bad),
            Event::Eof => break,
            _ => {}
        }
        buffer.clear();
    }
    entries.sort_by_key(|entry| {
        (entry["directory"] != json!(true), entry["name"].as_str().unwrap_or_default().to_lowercase())
    });
    Ok(entries)
}

fn put(found: &mut Option<Found>, field: &str, text: &str) {
    let Some(found) = found else { return };
    match field {
        "href" => found.href.push_str(text),
        "getcontentlength" => found.size.push_str(text),
        _ => found.modified.push_str(text),
    }
}

fn entry(found: Found, depth: usize) -> Option<Value> {
    let href = found.href.trim();
    let path = match Url::parse(href) {
        Ok(url) => url.path().to_owned(),
        Err(_) => href.split(['?', '#']).next()?.to_owned(),
    };
    let mut names = decoded_segments(&path)?;
    if names.len() != depth + 1 {
        return None;
    }
    let name = names.pop().filter(|name| plain_name(name))?;
    let modified = crate::http_file::http_date(found.modified.trim()).unwrap_or(0);
    let size = found.size.trim().parse::<u64>().ok();
    Some(json!({"name":name,"directory":found.folder,"size":if found.folder{None}else{size},"modified":modified}))
}

/// Hands one file on while it arrives. It is always a download: what another server sends is not shown as a page of this one.
pub async fn download(remote: &Remote, path: &str, asked: &HeaderMap) -> Result<Response> {
    let trimmed = path.trim_matches('/');
    if remote.folder == trimmed.is_empty() {
        bail!("federation-not-a-file")
    }
    let url = address(&remote.base, trimmed)?;
    let wanted: Vec<(&str, &str)> = ["range", "if-range"]
        .into_iter()
        .filter_map(|name| Some((name, asked.get(name)?.to_str().ok()?)))
        .chain([("accept-encoding", "identity")])
        .collect();
    let answer = ask(remote, Method::GET, &url, &wanted).await?;
    let status = StatusCode::from_u16(answer.status().as_u16())?;
    if !matches!(status, StatusCode::OK | StatusCode::PARTIAL_CONTENT | StatusCode::RANGE_NOT_SATISFIABLE) {
        bail!("federation-peer-failed")
    }
    let mut headers = HeaderMap::new();
    for name in ["content-length", "content-range", "accept-ranges", "etag", "last-modified"] {
        if let Some(value) = answer.headers().get(name) {
            headers.insert(name, value.clone());
        }
    }
    headers.insert("content-type", HeaderValue::from_static("application/octet-stream"));
    headers.insert("x-accel-buffering", HeaderValue::from_static("no"));
    let mut response = Response::new(Body::from_stream(answer.bytes_stream()));
    *response.status_mut() = status;
    *response.headers_mut() = headers;
    auth::apply_common_headers(response.headers_mut());
    let label = if trimmed.is_empty() { &remote.name } else { trimmed.rsplit('/').next().unwrap_or(trimmed) };
    Ok(crate::server::attachment(response, label))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_stay_inside_the_share() {
        let base = Url::parse("https://nas.example/ocm/dav/abc/").unwrap();
        assert_eq!(address(&base, "").unwrap().as_str(), "https://nas.example/ocm/dav/abc");
        assert_eq!(
            address(&base, "사진/100%25 a?b#c.jpg").unwrap().path(),
            "/ocm/dav/abc/%EC%82%AC%EC%A7%84/100%2525%20a%3Fb%23c.jpg"
        );
        for bad in ["..", "a/../../b", "a/./b", "a\\b", "a\nb"] {
            assert!(address(&base, bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_listing_is_read_whatever_prefix_the_other_server_uses() {
        let body = r#"<?xml version="1.0"?><x:multistatus xmlns:x="DAV:" xmlns:o="http://other">
          <x:response><x:href>/ocm/dav/abc/</x:href><x:propstat><x:prop><x:resourcetype><x:collection/></x:resourcetype></x:prop></x:propstat></x:response>
          <x:response><x:href>https://nas.example/ocm/dav/abc/b%20%26%20c.txt</x:href><x:propstat><x:prop><o:getcontentlength>9</o:getcontentlength><x:getcontentlength>12</x:getcontentlength><x:getlastmodified>Sun, 06 Nov 1994 08:49:37 GMT</x:getlastmodified></x:prop></x:propstat></x:response>
          <x:response><x:href>/ocm/dav/abc/a&amp;b/</x:href><x:propstat><x:prop><x:resourcetype><x:collection/></x:resourcetype></x:prop></x:propstat></x:response>
          <x:response><x:href>/ocm/dav/abc/deep/inside</x:href></x:response>
          <x:response><x:href>/ocm/dav/abc/%2E%2E</x:href></x:response>
          <x:response><x:href>/ocm/dav/abc/x%2Fy</x:href></x:response></x:multistatus>"#;
        assert_eq!(
            parse_listing(body.as_bytes(), 3).unwrap(),
            vec![
                json!({"name":"a&b","directory":true,"size":null,"modified":0}),
                json!({"name":"b & c.txt","directory":false,"size":12,"modified":784111777}),
            ]
        );
        assert!(parse_listing(b"<!DOCTYPE a [<!ENTITY b 'c'>]><a>&b;</a>", 3).is_err());
        assert!(parse_listing(b"<a><b></a>", 3).is_err());
    }
}
