//! One request to an indexer: permit, redirects by hand, size limit and what
//! a refusal means for the next request. No error here holds an address.
use std::{net::IpAddr, time::Duration};

use anyhow::{Context, Result, anyhow, bail};
use reqwest::{StatusCode, header};
use url::{Host, Url, form_urlencoded};

use super::{
    super::budget::{self, Unavailable, Use},
    parse,
};
use crate::{app::App, config::Indexer};

const MAX_REDIRECTS: usize = 3;
const KEY_REFUSED_SECONDS: u64 = 1800;
/// The limit covers a rolling day, so there may be room again within the hour.
const LIMIT_REACHED_SECONDS: u64 = 3600;

/// The indexer's API address with the key and these parameters.
pub fn api(indexer: &Indexer, params: &[(&str, &str)]) -> Result<Url> {
    let mut url = Url::parse(&indexer.url).map_err(|_| anyhow!("{} has no valid address", indexer.name))?;
    if url.path() == "/" {
        url.set_path("/api");
    }
    url.query_pairs_mut().append_pair("apikey", &indexer.api_key).append_pair("o", "xml").extend_pairs(params);
    Ok(url)
}

struct Answer {
    status: StatusCode,
    retry_after: Option<u64>,
    /// Another host than the indexer answered, so its refusal says nothing
    /// about the key.
    elsewhere: bool,
    body: Vec<u8>,
}

pub async fn get(app: &App, indexer: &Indexer, url: Url, use_: Use, background: bool) -> Result<Vec<u8>> {
    let (limit, seconds) = if use_ == Use::Search { (16 << 20, 20) } else { (128 << 20, 45) };
    let mut again = true;
    let (answer, _permit) = loop {
        let permit = budget::permit(app, indexer, use_, background).await?;
        let work = follow(app, indexer, url.clone(), use_ == Use::Grab, limit);
        let why = match tokio::time::timeout(Duration::from_secs(seconds), work).await {
            Ok(Ok(answer)) => break (answer, permit),
            // Many indexers share one front service. When it closes its open
            // connections, all of them fail at once and answer the next moment.
            Ok(Err(error)) if again && cut_off(&error) => {
                again = false;
                continue;
            }
            Ok(Err(error)) => format!("{error:#}"),
            Err(_) => "did not answer in time".into(),
        };
        budget::back_off(app, indexer);
        return Err(Unavailable::new(indexer, format!("failed: {why}")).into());
    };
    if answer.status.is_success() {
        return Ok(answer.body);
    }
    let status = answer.status.as_u16();
    if answer.elsewhere {
        bail!("the host {} sent us to answered HTTP {status}", indexer.name);
    }
    if let (429 | 503, Some(seconds)) = (status, answer.retry_after) {
        budget::cool_down(app, indexer, seconds);
    } else if let Some(code) = parse::error_code(&answer.body) {
        return Err(refused(app, indexer, use_, code));
    } else if let 401 | 403 = status {
        budget::cool_down(app, indexer, KEY_REFUSED_SECONDS);
    } else if let (Use::Grab, 404 | 410) = (use_, status) {
        bail!("{} no longer has this NZB", indexer.name);
    } else {
        budget::back_off(app, indexer);
    }
    Err(Unavailable::new(indexer, format!("answered HTTP {status}")).into())
}

/// The connection was closed before any answer came.
fn cut_off(error: &anyhow::Error) -> bool {
    error.downcast_ref::<reqwest::Error>().is_some_and(|e| e.is_request() && !e.is_timeout())
}

/// What a Newznab `<error code>` means. The description is left out: some
/// indexers repeat the key in it.
pub fn refused(app: &App, indexer: &Indexer, use_: Use, code: u32) -> anyhow::Error {
    let why = match code {
        100..=199 => {
            budget::cool_down(app, indexer, KEY_REFUSED_SECONDS);
            "refused the key"
        }
        500 => {
            budget::stop(app, indexer, Use::Search, LIMIT_REACHED_SECONDS);
            if use_ == Use::Grab {
                budget::stop(app, indexer, Use::Grab, LIMIT_REACHED_SECONDS);
            }
            "says today's requests are used"
        }
        501 => {
            budget::stop(app, indexer, Use::Grab, LIMIT_REACHED_SECONDS);
            "says today's downloads are used"
        }
        // The question was wrong or the upload is gone; the indexer is fine.
        200..=399 => return anyhow!("{} could not do this (Newznab error {code})", indexer.name),
        _ => {
            budget::back_off(app, indexer);
            "failed"
        }
    };
    Unavailable::new(indexer, format!("{why} (Newznab error {code})")).into()
}

async fn follow(app: &App, indexer: &Indexer, mut url: Url, may_leave: bool, limit: usize) -> Result<Answer> {
    // The indexer's verified download host counts as the indexer.
    let first = url.clone();
    for _ in 0..=MAX_REDIRECTS {
        let home = same_site(&first, &url);
        let client = if home { app.http_no_redirect.clone() } else { outside(&url).await? };
        let accept = "application/xml, application/rss+xml, application/x-nzb, text/plain;q=0.8";
        let mut response = client.get(url.clone()).header(header::ACCEPT, accept).send().await.map_err(|e| e.without_url())?;
        if !response.status().is_redirection() {
            let retry_after = response.headers().get(header::RETRY_AFTER).and_then(|v| retry_after(v.to_str().ok()?, chrono::Utc::now()));
            let status = response.status();
            let mut body = vec![];
            while let Some(part) = response.chunk().await.map_err(|e| e.without_url())? {
                if body.len() + part.len() > limit {
                    bail!("the answer is too large");
                }
                body.extend_from_slice(&part);
            }
            return Ok(Answer { status, retry_after, elsewhere: !home, body: unzip(body, limit)? });
        }
        let location = response.headers().get(header::LOCATION).and_then(|l| l.to_str().ok()).context("a redirect without an address")?;
        url = redirect(&first, &url, location, &indexer.api_key, may_leave)?;
    }
    bail!("too many redirects")
}

/// Seconds, or an HTTP date. A wait that is already over says nothing.
fn retry_after(value: &str, now: chrono::DateTime<chrono::Utc>) -> Option<u64> {
    let value = value.trim();
    let seconds = value.parse().ok().or_else(|| {
        let at = chrono::DateTime::parse_from_rfc2822(value).ok()?;
        u64::try_from(at.timestamp() - now.timestamp()).ok()
    });
    seconds.filter(|s| *s > 0)
}

/// Some indexers send the file itself gzipped (`.nzb.gz`).
fn unzip(body: Vec<u8>, limit: usize) -> Result<Vec<u8>> {
    if !body.starts_with(&[0x1f, 0x8b]) {
        return Ok(body);
    }
    use std::io::Read;
    let mut plain = vec![];
    flate2::read::MultiGzDecoder::new(&body[..]).take(limit as u64 + 1).read_to_end(&mut plain).context("a broken gzip file")?;
    if plain.len() > limit {
        bail!("the answer is too large");
    }
    Ok(plain)
}

/// The same host (with or without `www.`), never from https to http.
fn same_site(home: &Url, url: &Url) -> bool {
    let host = |u: &Url| u.host_str().map(|h| h.trim_end_matches('.').trim_start_matches("www.").to_string());
    let port = |u: &Url| u.port_or_known_default();
    let to_https = home.scheme() == "http" && url.scheme() == "https" && port(url) == Some(443);
    host(home) == host(url) && ((home.scheme() == url.scheme() && port(home) == port(url)) || to_https)
}

/// Where a redirect goes. Outside the indexer's own host only a download may
/// go, only over https, and never with the key.
fn redirect(home: &Url, from: &Url, location: &str, key: &str, may_leave: bool) -> Result<Url> {
    let to = if location.len() <= 8192 { from.join(location).ok() } else { None };
    let mut to = to.filter(|u| u.username().is_empty() && u.password().is_none()).context("a redirect to an unusable address")?;
    to.set_fragment(None);
    if same_site(home, &to) {
        return Ok(to);
    }
    if !may_leave {
        bail!("a redirect to another host");
    }
    let named = matches!(to.host(), Some(Host::Domain(name)) if !name.trim_end_matches('.').eq_ignore_ascii_case("localhost"));
    if !is_test_server(&to) && !(named && to.scheme() == "https" && to.port_or_known_default() == Some(443)) {
        bail!("a redirect to an unsafe address");
    }
    if let Some(query) = to.query() {
        let kept: Vec<&str> = query.split('&').filter(|part| !holds(part, key)).collect();
        let kept = kept.join("&");
        to.set_query((!kept.is_empty()).then_some(&kept));
    }
    if holds(to.as_str(), key) {
        bail!("a redirect that would give the key to another host");
    }
    Ok(to)
}

/// Is the key in this text, also when percent-encoded a few times over?
pub fn holds(text: &str, key: &str) -> bool {
    if key.is_empty() {
        return false;
    }
    let mut text = text.to_string();
    for _ in 0..4 {
        if text.contains(key) {
            return true;
        }
        let one = text.replace('&', "%26").replace('=', "%3D").replace('+', "%2B");
        text = form_urlencoded::parse(one.as_bytes()).next().map_or_else(String::new, |(name, _)| name.into_owned());
    }
    false
}

fn is_test_server(url: &Url) -> bool {
    cfg!(test) && url.host_str() == Some("127.0.0.1")
}

/// A client that can only reach the public addresses the host has right now,
/// so a redirect cannot open something on our own network.
async fn outside(url: &Url) -> Result<reqwest::Client> {
    let mut client = reqwest::Client::builder()
        .user_agent("media-manager/1")
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .connect_timeout(Duration::from_secs(10))
        .local_address(IpAddr::from([0, 0, 0, 0]));
    if !is_test_server(url) {
        let host = url.host_str().context("a redirect without a host")?;
        let addresses: Vec<_> =
            tokio::net::lookup_host((host, 443)).await.map_err(|_| anyhow!("the host of a redirect was not found"))?.collect();
        if addresses.is_empty() || !addresses.iter().all(|a| is_public(a.ip())) {
            bail!("a redirect to an address that is not public");
        }
        client = client.resolve_to_addrs(host, &addresses);
    }
    Ok(client.build()?)
}

fn is_public(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(ip) => {
            let [a, b, c, _] = ip.octets();
            !(ip.is_private() || ip.is_loopback() || ip.is_link_local() || ip.is_documentation() || a == 0 || a >= 224)
                && !(a == 100 && (64..128).contains(&b))
                && !(a == 198 && (b == 18 || b == 19))
                && !(a == 192 && b == 0 && c == 0)
        }
        // Only 2000::/3 is handed out, without the parts for examples (2001:db8::)
        // and for tunnels that can point back at a private IPv4 address.
        IpAddr::V6(ip) => {
            let [a, b, ..] = ip.segments();
            a & 0xe000 == 0x2000 && !(a == 0x2001 && (b == 0 || b == 0xdb8)) && a != 0x2002
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(text: &str) -> Url {
        Url::parse(text).unwrap()
    }

    #[test]
    fn redirects_never_take_the_key_to_another_host() {
        let home = url("https://news.example/api?t=get&id=1&apikey=k3y");
        // location, may a download go there, where it goes
        for (location, want) in [
            ("/getnzb/1.nzb?r=k3y", Some("https://news.example/getnzb/1.nzb?r=k3y")),
            ("https://www.news.example/getnzb/1&r=k3y", Some("https://www.news.example/getnzb/1&r=k3y")),
            ("https://files.example/1.nzb?r=k3y&x=1", Some("https://files.example/1.nzb?x=1")),
            ("https://files.example/1.nzb?u=https%3A%2F%2Fa%2F%3Fr%3Dk3y", Some("https://files.example/1.nzb")),
            ("https://files.example/1.nzb?r=%256b3y#part", Some("https://files.example/1.nzb")),
            ("https://files.example/k3y/1.nzb", None),
            ("https://files.example/%6b3y/1.nzb", None),
            ("http://files.example/1.nzb", None),
            ("http://news.example/1.nzb", None),
            ("https://news.example:8443/1.nzb?r=k3y", None),
            ("https://files.example:8443/1.nzb", None),
            ("https://user:pass@files.example/1.nzb", None),
            ("https://192.168.1.10/1.nzb", None),
            ("https://[::1]/1.nzb", None),
            ("https://localhost/1.nzb", None),
            ("https://localhost./1.nzb", None),
            ("file:///etc/passwd", None),
        ] {
            let got = redirect(&home, &home, location, "k3y", true);
            assert_eq!(got.as_ref().ok().map(Url::as_str), want, "{location}");
            if let Err(error) = got {
                assert!(!error.to_string().contains("example"), "{error}");
            }
        }
        assert!(redirect(&home, &home, "https://files.example/feed", "k3y", false).is_err());
        assert!(redirect(&home, &home, "/api2?t=search", "k3y", false).is_ok());
    }

    #[test]
    fn private_addresses_are_not_public() {
        for (ip, want) in [
            ("1.1.1.1", true),
            ("2606:4700::1111", true),
            ("0.0.0.0", false),
            ("10.0.0.1", false),
            ("100.64.0.1", false),
            ("127.0.0.1", false),
            ("169.254.169.254", false),
            ("172.16.0.1", false),
            ("192.0.0.1", false),
            ("192.0.2.1", false),
            ("192.168.1.1", false),
            ("198.18.0.1", false),
            ("224.0.0.1", false),
            ("255.255.255.255", false),
            ("::1", false),
            ("::ffff:10.0.0.1", false),
            ("2001:db8::1", false),
            ("2002:a00:1::", false),
            ("fc00::1", false),
            ("fe80::1", false),
            ("ff02::1", false),
        ] {
            assert_eq!(is_public(ip.parse().unwrap()), want, "{ip}");
        }
    }

    #[test]
    fn retry_after_in_seconds_or_as_a_date() {
        let now = "2026-11-15T12:00:00Z".parse().unwrap();
        for (value, want) in [
            ("120", Some(120)),
            (" 7 ", Some(7)),
            ("0", None),
            ("-5", None),
            ("soon", None),
            ("Sun, 15 Nov 2026 12:05:00 GMT", Some(300)),
            ("Sun, 15 Nov 2026 11:05:00 GMT", None),
        ] {
            assert_eq!(retry_after(value, now), want, "{value}");
        }
    }
}
