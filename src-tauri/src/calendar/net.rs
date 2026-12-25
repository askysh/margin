//! The requests for calendars (D118): from this computer to the provider, and to nobody else.
//!
//! The person pastes the address, so a wrong or a bad one must do no harm. Every address, also
//! each redirect, must be `https` and public. A time limit and a size limit hold for the whole
//! answer. No error holds the address, because it is a secret.
//!
//! A test puts a server of its own in place of the internet: `Wire { fake }`. Then
//! `https://calendar.example.com/a.ics` goes to `http://127.0.0.1:<port>/calendar.example.com/a.ics`,
//! after all the checks. A debug build takes the port from `MARGIN_CALENDAR_FAKE`. A release
//! build has no such door.

use std::io::Read;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::OnceLock;
use std::time::Duration;
use tauri::Url;
use ureq::unversioned::resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::{DefaultConnector, NextTimeout};

const MAX_REDIRECTS: usize = 3;

/// Why there is no answer. It never says which address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trouble {
    /// No network, no such server, or no answer in time.
    Offline,
    /// Not `https`, or an address of this computer or the local network.
    Address,
    /// Too many redirects.
    Redirects,
    TooLarge,
}

#[derive(Debug, Default, PartialEq)]
pub struct Reply {
    pub status: u16,
    pub body: Vec<u8>,
    pub etag: Option<String>,
    pub modified: Option<String>,
    /// Seconds to wait, when the server says so.
    pub retry_after: Option<u64>,
}

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub bytes: u64,
    pub time: Duration,
}

/// Ten years of a busy calendar have about 10 MB.
pub const FEED: Limits = Limits { bytes: 25 * 1024 * 1024, time: Duration::from_secs(40) };

#[derive(Debug, Clone, Copy, Default)]
pub struct Wire {
    pub fake: Option<SocketAddr>,
}

/// One request. `form` makes it a POST.
#[derive(Default)]
pub struct Ask<'a> {
    pub etag: Option<&'a str>,
    pub modified: Option<&'a str>,
    pub bearer: Option<&'a str>,
    pub form: Option<&'a [(&'a str, &'a str)]>,
}

impl Wire {
    pub fn of_the_app() -> Self {
        let fake = if cfg!(debug_assertions) { std::env::var("MARGIN_CALENDAR_FAKE").ok().and_then(|a| a.parse().ok()) } else { None };
        Wire { fake }
    }

    /// A GET that follows a few redirects, or a POST that follows none.
    pub fn send(&self, url: &str, ask: &Ask, limits: Limits) -> Result<Reply, Trouble> {
        let mut url = checked(Url::parse(url).map_err(|_| Trouble::Address)?)?;
        for _ in 0..=MAX_REDIRECTS {
            let (reply, to) = self.once(&url, ask, limits)?;
            let Some(to) = to else { return Ok(reply) };
            if ask.form.is_some() || ask.bearer.is_some() {
                return Ok(reply);
            }
            url = checked(url.join(&to).map_err(|_| Trouble::Address)?)?;
        }
        Err(Trouble::Redirects)
    }

    /// The address that the request goes to: the real one, or the one of the stand-in.
    pub fn address(&self, url: &Url) -> String {
        match self.fake {
            None => url.to_string(),
            Some(fake) => {
                let query = url.query().map(|q| format!("?{q}")).unwrap_or_default();
                format!("http://{fake}/{}{}{query}", url.host_str().unwrap_or_default(), url.path())
            }
        }
    }

    fn once(&self, url: &Url, ask: &Ask, limits: Limits) -> Result<(Reply, Option<String>), Trouble> {
        let address = self.address(url);
        let agent = if self.fake.is_some() { fake_agent() } else { agent() };
        let headers = [
            ("Accept", Some(if ask.bearer.is_some() || ask.form.is_some() { "application/json".to_string() } else { "text/calendar, */*;q=0.5".to_string() })),
            ("If-None-Match", ask.etag.map(str::to_string)),
            ("If-Modified-Since", ask.modified.map(str::to_string)),
            ("Authorization", ask.bearer.map(|b| format!("Bearer {b}"))),
        ];
        let headers = headers.into_iter().filter_map(|(k, v)| Some((k, v?)));
        let sent = match ask.form {
            Some(form) => {
                let request = headers.fold(agent.post(&address), |r, (k, v)| r.header(k, v));
                request.config().timeout_global(Some(limits.time)).build().send_form(form.iter().copied())
            }
            None => {
                let request = headers.fold(agent.get(&address), |r, (k, v)| r.header(k, v));
                request.config().timeout_global(Some(limits.time)).build().call()
            }
        };
        let answer = sent.map_err(trouble)?;
        let header = |name: &str| answer.headers().get(name).and_then(|v| v.to_str().ok()).map(|v| v.trim().to_string()).filter(|v| !v.is_empty() && v.len() < 1000);
        let status = answer.status().as_u16();
        let to = matches!(status, 301 | 302 | 303 | 307 | 308).then(|| header("location")).flatten();
        let mut reply = Reply { status, etag: header("etag"), modified: header("last-modified"), retry_after: header("retry-after").and_then(|v| v.parse().ok()), body: vec![] };
        if to.is_none() && status != 304 {
            // The limit counts the bytes after a compressed answer is unpacked.
            let mut body = answer.into_body().into_reader().take(limits.bytes + 1);
            body.read_to_end(&mut reply.body).map_err(|_| Trouble::Offline)?;
            if reply.body.len() as u64 > limits.bytes {
                return Err(Trouble::TooLarge);
            }
        }
        Ok((reply, to))
    }
}

fn trouble(error: ureq::Error) -> Trouble {
    match error {
        ureq::Error::Other(inner) if inner.is::<LocalAddress>() => Trouble::Address,
        ureq::Error::BadUri(_) | ureq::Error::RequireHttpsOnly(_) => Trouble::Address,
        _ => Trouble::Offline,
    }
}

fn settings(https: bool) -> ureq::config::Config {
    ureq::Agent::config_builder()
        .https_only(https)
        // Margin follows a redirect itself, after a check of the new address.
        .max_redirects(0)
        .max_redirects_will_error(false)
        .http_status_as_error(false)
        // Straight to the provider. A proxy would look up the name itself.
        .proxy(None)
        .timeout_connect(Some(Duration::from_secs(10)))
        .user_agent("Margin")
        .build()
}

fn agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| ureq::Agent::with_parts(settings(true), DefaultConnector::default(), OnlyPublic))
}

fn fake_agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| settings(false).new_agent())
}

// ---------------------------------------------------------------- addresses

/// `https`, with a public name or address, and no user name in it. The lookup of the name
/// comes later (`OnlyPublic`).
pub fn checked(url: Url) -> Result<Url, Trouble> {
    let host = url.host_str().unwrap_or_default().trim_end_matches('.').to_lowercase();
    let literal = host.trim_start_matches('[').trim_end_matches(']').parse::<IpAddr>().ok();
    let public = match literal {
        Some(ip) => is_public(ip),
        // A name with no dot, and the endings of local networks.
        None => host.contains('.') && ![".local", ".localhost", ".internal", ".lan", ".home.arpa"].iter().any(|end| host.ends_with(end)),
    };
    let ok = url.scheme() == "https" && public && url.username().is_empty() && url.password().is_none();
    ok.then_some(url).ok_or(Trouble::Address)
}

/// Looks up a name, and drops each address that is not on the public internet. The connection
/// then uses these same addresses, so a name that changes in between leads nowhere else.
#[derive(Debug)]
struct OnlyPublic;

#[derive(Debug)]
struct LocalAddress;

impl std::fmt::Display for LocalAddress {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("an address of the local network")
    }
}

impl std::error::Error for LocalAddress {}

impl Resolver for OnlyPublic {
    fn resolve(&self, uri: &ureq::http::Uri, config: &ureq::config::Config, timeout: NextTimeout) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let found = DefaultResolver::default().resolve(uri, config, timeout)?;
        let mut public = self.empty();
        for address in found.iter().filter(|a| is_public(a.ip())) {
            public.push(*address);
        }
        if public.is_empty() {
            return Err(ureq::Error::Other(Box::new(LocalAddress)));
        }
        Ok(public)
    }
}

pub fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => is_public_v4(ip),
        IpAddr::V6(ip) => is_public_v6(ip),
    }
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    let shared = a == 100 && (64..128).contains(&b);
    let special = (a == 192 && b == 0 && c == 0) || (a == 198 && (b == 18 || b == 19)) || a == 0 || a >= 240;
    !(ip.is_private() || ip.is_loopback() || ip.is_link_local() || ip.is_multicast() || ip.is_documentation() || shared || special)
}

fn is_public_v6(ip: Ipv6Addr) -> bool {
    // An IPv4 address in the form of an IPv6 address.
    if let Some(v4) = ip.to_ipv4() {
        return is_public_v4(v4);
    }
    let s = ip.segments();
    let v4_at = |i: usize| is_public_v4(Ipv4Addr::from((u32::from(s[i]) << 16) | u32::from(s[i + 1])));
    match s[0] {
        // NAT64 and 6to4 hold an IPv4 address.
        0x64 if s[1] == 0xff9b => s[2..6] == [0; 4] && v4_at(6),
        0x2002 => v4_at(1),
        // The public internet is 2000::/3, without Teredo and the examples.
        first => (0x2000..0x4000).contains(&first) && !(first == 0x2001 && (s[1] == 0 || s[1] == 0xdb8)),
    }
}

#[cfg(test)]
#[path = "net_tests.rs"]
pub mod tests;
