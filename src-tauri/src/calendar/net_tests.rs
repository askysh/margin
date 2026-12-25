use super::*;
use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

const SMALL: Limits = Limits { bytes: 100_000, time: Duration::from_secs(2) };
/// The port that a test server got.
pub struct Server {
    pub wire: Wire,
    pub asked: Arc<AtomicUsize>,
}

/// Answers each request with `answer(path with query, request)`.
pub fn server(answer: impl Fn(&str, tiny_http::Request) + Send + 'static) -> Server {
    let http = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let fake = http.server_addr().to_ip();
    let asked = Arc::new(AtomicUsize::new(0));
    let count = asked.clone();
    std::thread::spawn(move || {
        for request in http.incoming_requests() {
            count.fetch_add(1, Ordering::SeqCst);
            let path = request.url().to_string();
            answer(&path, request);
        }
    });
    Server { wire: Wire { fake }, asked }
}

pub fn text(status: u16, body: &str, headers: &[(&str, &str)]) -> tiny_http::Response<std::io::Cursor<Vec<u8>>> {
    let mut response = tiny_http::Response::from_string(body).with_status_code(status);
    for (name, value) in headers {
        response.add_header(tiny_http::Header::from_bytes(*name, *value).unwrap());
    }
    response
}

fn get(server: &Server, url: &str) -> Result<Reply, Trouble> {
    server.wire.send(url, &Ask::default(), SMALL)
}

#[test]
fn a_calendar_comes_back_with_the_marks_for_the_next_time() {
    let server = server(|path, request| {
        let seen = |name: &'static str| request.headers().iter().find(|h| h.field.equiv(name)).map(|h| h.value.to_string());
        assert_eq!(path, "/calendar.example.com/private-abc/basic.ics?x=1");
        let same = seen("If-None-Match").as_deref() == Some("\"v1\"") && seen("If-Modified-Since").as_deref() == Some("Mon, 05 Jan 2026 00:00:00 GMT");
        assert_eq!(seen("User-Agent").as_deref(), Some("Margin"), "nothing about the person or the computer");
        let response = if same { text(304, "", &[]) } else { text(200, "BEGIN:VCALENDAR", &[("ETag", "\"v1\""), ("Last-Modified", "Mon, 05 Jan 2026 00:00:00 GMT")]) };
        request.respond(response).unwrap();
    });
    let url = "https://calendar.example.com/private-abc/basic.ics?x=1";
    let first = get(&server, url).unwrap();
    assert_eq!((first.status, first.body.as_slice(), first.etag.as_deref()), (200, &b"BEGIN:VCALENDAR"[..], Some("\"v1\"")));
    let ask = Ask { etag: first.etag.as_deref(), modified: first.modified.as_deref(), ..Ask::default() };
    let again = server.wire.send(url, &ask, SMALL).unwrap();
    assert_eq!((again.status, again.body.len()), (304, 0));
}

#[test]
fn a_redirect_is_followed_only_to_a_public_https_address() {
    let server = server(|path, request| {
        let to = match path {
            "/a.example.com/start" => "https://b.example.com/end",
            "/a.example.com/relative" => "/start",
            "/a.example.com/http" => "http://b.example.com/end",
            "/a.example.com/computer" => "https://127.0.0.1/end",
            "/a.example.com/router" => "https://192.168.1.1/end",
            "/a.example.com/name" => "https://printer.local/end",
            "/a.example.com/file" => "file:///etc/hosts",
            "/a.example.com/loop" => "https://a.example.com/loop",
            "/b.example.com/end" => return request.respond(text(200, "END", &[])).unwrap(),
            other => panic!("{other}"),
        };
        request.respond(text(302, "", &[("Location", to)])).unwrap();
    });
    assert_eq!(get(&server, "https://a.example.com/start").unwrap().body, b"END");
    assert_eq!(get(&server, "https://a.example.com/relative").unwrap().body, b"END");
    for path in ["http", "computer", "router", "name", "file"] {
        assert_eq!(get(&server, &format!("https://a.example.com/{path}")), Err(Trouble::Address), "{path}");
    }
    let before = server.asked.load(Ordering::SeqCst);
    assert_eq!(get(&server, "https://a.example.com/loop"), Err(Trouble::Redirects));
    assert_eq!(server.asked.load(Ordering::SeqCst) - before, 4, "the first request and three redirects");
}

#[test]
fn an_account_key_never_follows_a_redirect() {
    let server = server(|_, request| request.respond(text(302, "", &[("Location", "https://b.example.com/")])).unwrap());
    let ask = Ask { bearer: Some("key"), ..Ask::default() };
    assert_eq!(server.wire.send("https://a.example.com/", &ask, SMALL).unwrap().status, 302);
    assert_eq!(server.asked.load(Ordering::SeqCst), 1);
}

#[test]
fn an_answer_that_is_too_large_is_dropped() {
    let server = server(|path, request| {
        if path.ends_with("/honest") {
            return request.respond(text(200, &"x".repeat(100_001), &[])).unwrap();
        }
        // No length, and no end.
        let mut out = request.into_writer();
        let _ = out.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n");
        while out.write_all(&[b'x'; 8192]).is_ok() {}
    });
    assert_eq!(get(&server, "https://a.example.com/honest"), Err(Trouble::TooLarge));
    assert_eq!(get(&server, "https://a.example.com/endless"), Err(Trouble::TooLarge));
}

#[test]
fn a_slow_answer_ends_at_the_time_limit() {
    let server = server(|path, request| {
        let body = path.ends_with("/body");
        std::thread::spawn(move || {
            let mut out = request.into_writer();
            if body {
                let _ = out.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100000\r\n\r\n");
                for _ in 0..60 {
                    let _ = out.write_all(b"x").and_then(|()| out.flush());
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
            std::thread::sleep(Duration::from_secs(5));
        });
    });
    for path in ["silent", "body"] {
        let started = std::time::Instant::now();
        assert_eq!(get(&server, &format!("https://a.example.com/{path}")), Err(Trouble::Offline), "{path}");
        assert!(started.elapsed() < Duration::from_secs(4), "{path} took {:?}", started.elapsed());
    }
}

#[test]
fn an_error_of_the_server_is_an_answer() {
    let server = server(|path, request| match path {
        "/a.example.com/gone" => request.respond(text(404, "gone", &[])).unwrap(),
        _ => request.respond(text(429, "", &[("Retry-After", "120")])).unwrap(),
    });
    assert_eq!(get(&server, "https://a.example.com/gone").unwrap().status, 404);
    let busy = get(&server, "https://a.example.com/busy").unwrap();
    assert_eq!((busy.status, busy.retry_after), (429, Some(120)));
}

#[test]
fn only_public_https_addresses_pass() {
    let ok = |url: &str| checked(Url::parse(url).unwrap()).is_ok();
    assert!(ok("https://calendar.google.com/calendar/ical/x/basic.ics"));
    assert!(ok("https://cloud.example.com:8443/a.ics") && ok("https://8.8.8.8/a.ics"));
    for bad in [
        "http://calendar.example.com/a", "ftp://example.com/a", "file:///etc/hosts", "https://localhost/a", "https://router/a", "https://mac.local/a", "https://a.internal./x",
        "https://127.0.0.1/a", "https://10.0.0.1/a", "https://[::1]/a", "https://[fe80::1]/a", "https://[::ffff:192.168.0.1]/a", "https://2130706433/a", "https://0x7f.1/a",
        "https://user:pass@example.com/a", "https://169.254.169.254/latest",
    ] {
        assert!(!ok(bad), "{bad}");
    }
    for local in ["100.64.0.1", "0.0.0.0", "172.16.3.4", "224.0.0.1", "255.255.255.255", "198.18.0.1", "::", "fd00::1", "64:ff9b::a00:1", "2002:c0a8:101::", "2001::1", "ff02::1", "::7f00:1"] {
        assert!(!is_public(local.parse().unwrap()), "{local}");
    }
    for public in ["142.250.1.1", "2607:f8b0::1", "64:ff9b::808:808"] {
        assert!(is_public(public.parse().unwrap()), "{public}");
    }
}

/// The agent of the app, with a name that leads to this computer. `localhost` needs no network,
/// and `checked` would stop it earlier, so this asks the agent itself.
#[test]
fn a_public_name_with_a_local_address_is_refused_before_a_connection() {
    let http = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    http.set_nonblocking(true).unwrap();
    let url = format!("https://localhost:{}/a", http.local_addr().unwrap().port());
    assert_eq!(agent().get(&url).call().map(|_| ()).map_err(trouble), Err(Trouble::Address));
    assert!(http.accept().is_err(), "nothing connected");
    assert_eq!(agent().get("http://example.com/").call().map(|_| ()).map_err(trouble), Err(Trouble::Address), "no plain http");
}
