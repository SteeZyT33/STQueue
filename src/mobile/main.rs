//! Opt-in STQueue mobile front end. The agent API remains loopback-only.
mod inspector;
mod tailnet;
use crypto_secretbox::{
    aead::{Aead, KeyInit},
    Nonce, XSalsa20Poly1305,
};
use qrcode::{render::svg, QrCode};
use std::{
    env,
    io::{self, BufRead, BufReader, Read, Write},
    net::{IpAddr, Ipv4Addr, SocketAddrV4, TcpListener, TcpStream},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};
const LOCAL: &str = "127.0.0.1:47872";
const PHONE: u16 = 47873;
const SESSION: Duration = Duration::from_secs(12 * 60 * 60);
const HTML: &str = "text/html; charset=utf-8";
const JS: &str = "text/javascript; charset=utf-8";
const JSON: &str = "application/json";
const BIN: &str = "application/octet-stream";
const DENIED: &[u8] = b"Access denied";
struct Session {
    tail: Option<tailnet::Gate>,
    pi: Mutex<Option<inspector::Grant>>,
    reviewer: Mutex<Option<([u8; 32], Instant)>>,
    ip: Ipv4Addr,
    token: String,
    key: [u8; 32],
    start: Instant,
}
fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::new(), |mut s, b| {
        write!(s, "{b:02x}").unwrap();
        s
    })
}
fn random<const N: usize>() -> io::Result<[u8; N]> {
    let mut b = [0; N];
    getrandom::fill(&mut b).map_err(|_| io::Error::other("OS randomness unavailable"))?;
    Ok(b)
}
impl Session {
    fn create(ip: Ipv4Addr) -> io::Result<Self> {
        if !ip.is_private() || matches!(ip.octets()[3], 0 | 255) {
            return Err(io::Error::other(
                "Supply the PC's private /24 Wi-Fi IPv4 address",
            ));
        }
        Self::new(ip, None)
    }
    fn new(ip: Ipv4Addr, tail: Option<tailnet::Gate>) -> io::Result<Self> {
        Ok(Self {
            tail,
            reviewer: Mutex::default(),
            pi: Mutex::default(),
            ip,
            token: hex(&random::<16>()?),
            key: random()?,
            start: Instant::now(),
        })
    }
    fn origin(&self) -> String {
        if let Some(t) = &self.tail {
            return t.host().to_owned();
        }
        format!("{}:{PHONE}", self.ip)
    }
    fn expired(&self) -> bool {
        self.tail.is_none() && self.start.elapsed() >= SESSION
    }
    fn scheme(&self) -> &'static str {
        if self.tail.is_some() {
            "https"
        } else {
            "http"
        }
    }
    fn qr(&self) -> io::Result<String> {
        self.code("")
    }
    fn code(&self, extra: &str) -> io::Result<String> {
        let url = format!(
            "http://{}/#{}.{}{}",
            self.origin(),
            self.token,
            hex(&self.key),
            extra
        );
        let code = QrCode::new(url).map_err(io::Error::other)?;
        Ok(code
            .render::<svg::Color>()
            .min_dimensions(348, 348)
            .quiet_zone(true)
            .build())
    }
    fn accepts(&self, peer: IpAddr) -> bool {
        if self.tail.is_some() {
            return peer == IpAddr::V4(Ipv4Addr::LOCALHOST);
        }
        matches!(peer,IpAddr::V4(p) if p.octets()[..3]==self.ip.octets()[..3])
    }
    fn encrypt(&self, data: &[u8]) -> io::Result<Vec<u8>> {
        let nonce = random::<24>()?;
        let boxed = XSalsa20Poly1305::new((&self.key).into())
            .encrypt(Nonce::from_slice(&nonce), data)
            .map_err(|_| io::Error::other("Cannot seal snapshot"))?;
        let mut answer = nonce.to_vec();
        answer.extend(boxed);
        Ok(answer)
    }
}
fn route<'a>(request: &'a str, origin: &str, remote: Option<&Session>) -> Option<&'a str> {
    let mut lines = request.lines();
    let mut first = lines.next()?.split_ascii_whitespace();
    if first.next() != Some("GET") {
        return None;
    }
    let path = first.next()?;
    if first.next() != Some("HTTP/1.1") || first.next().is_some() {
        return None;
    }
    let mut host = false;
    let mut bearer = None;
    for line in lines {
        if line.is_empty() {
            break;
        }
        let (k, v) = line.split_once(':')?;
        let value = v.trim();
        match k.to_ascii_lowercase().as_str() {
            "host" if host || value != origin => return None,
            "host" => host = true,
            "origin"
                if value != format!("{}://{origin}", remote.map_or("http", Session::scheme)) =>
            {
                return None
            }
            "sec-fetch-site" if !matches!(value, "same-origin" | "none") => return None,
            "authorization" => {
                if bearer.is_some() {
                    return None;
                }
                bearer = Some(value.strip_prefix("Bearer ")?);
            }
            _ => {}
        }
    }
    if !host {
        return None;
    }
    if let Some(s) = remote {
        if s.expired() || path == "/connect" || path == "/pair.svg" || path.starts_with("/api/") {
            return None;
        }
        if (matches!(path, "/feed" | "/catchup") || stqueue::context_path(path))
            && bearer != Some(s.token.as_str())
        {
            return None;
        }
    }
    Some(path)
}
fn reply(s: &mut TcpStream, code: &str, mime: &str, bytes: &[u8]) -> io::Result<()> {
    write!(s,"HTTP/1.1 {code}\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\nCross-Origin-Resource-Policy: same-origin\r\nContent-Security-Policy: default-src 'self'; object-src 'none'; base-uri 'none'; frame-ancestors 'none'; form-action 'none'\r\nConnection: close\r\n\r\n",bytes.len())?;
    s.write_all(bytes)
}
fn respond(mut stream: TcpStream, session: Option<&Session>, local: bool) -> io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    stream.set_write_timeout(Some(Duration::from_secs(3)))?;
    let remote = if local { None } else { session };
    if !local && !remote.is_some_and(|s| stream.peer_addr().is_ok_and(|a| s.accepts(a.ip()))) {
        return Ok(());
    }
    let mut bytes = vec![];
    let mut reader = BufReader::new((&stream).take(8192));
    while reader.read_until(b'\n', &mut bytes)? > 0 {
        if bytes.ends_with(b"\r\n\r\n") {
            break;
        }
    }
    let tail = remote.and_then(|s| s.tail.as_ref());
    if let Some(gate) = tail {
        if !std::str::from_utf8(&bytes).is_ok_and(|h| gate.allows(h)) {
            return reply(&mut stream, "403 Forbidden", "text/plain", DENIED);
        }
    }
    let host = remote.map_or_else(|| LOCAL.to_string(), Session::origin);
    if bytes.starts_with(b"POST ") {
        let op = if tail.is_some() && bytes.starts_with(b"POST /tail-session HTTP/1.1\r\n") {
            "tail-session"
        } else if tail.is_some() && bytes.starts_with(b"POST /tail-pi HTTP/1.1\r\n") {
            "tail-pi"
        } else if bytes.starts_with(b"POST /inspector HTTP/1.1\r\n") {
            "inspector"
        } else if bytes.starts_with(b"POST /pi-review HTTP/1.1\r\n") {
            "pi-review"
        } else if local {
            "pair-review"
        } else {
            "decision"
        };
        let size = std::str::from_utf8(&bytes)
            .ok()
            .and_then(|h| post_headers(h, session, local, op));
        let Some(size) = size else {
            return reply(&mut stream, "403 Forbidden", "text/plain", DENIED);
        };
        let mut data = vec![0; size];
        reader.read_exact(&mut data)?;
        if local && op == "inspector" {
            if let Some(response) = stqueue::phone_inspector(&data, None) {
                return reply(&mut stream, "200 OK", JSON, &response);
            }
            return reply(&mut stream, "403 Forbidden", "text/plain", DENIED);
        }
        let Some(s) = session else {
            return reply(&mut stream, "403 Forbidden", "text/plain", DENIED);
        };
        if tail.is_some() {
            if op == "tail-session" && data == b"view" {
                return reply(
                    &mut stream,
                    "200 OK",
                    "text/plain",
                    format!("{}.{}", s.token, hex(&s.key)).as_bytes(),
                );
            }
            if op == "tail-pi" && data == b"enable" {
                let grant = inspector::Grant::new()?;
                let key = hex(&grant.key);
                *s.pi.lock().unwrap() = Some(grant);
                return reply(&mut stream, "200 OK", "text/plain", key.as_bytes());
            }
            if op == "tail-pi" && data == b"end" {
                *s.pi.lock().unwrap() = None;
                return reply(&mut stream, "200 OK", "text/plain", b"ended");
            }
            if !matches!(op, "inspector" | "pi-review") {
                return reply(&mut stream, "403 Forbidden", "text/plain", DENIED);
            }
        }
        if local {
            if data == b"revoke-pi" {
                *s.pi.lock().unwrap() = None;
                return reply(&mut stream, "200 OK", "text/plain", b"revoked");
            }
            if data == b"pair-pi" {
                let grant = inspector::Grant::new()?;
                let svg = s.code(&format!(".pi-{}", hex(&grant.key)))?;
                *s.pi.lock().unwrap() = Some(grant);
                return reply(&mut stream, "200 OK", "image/svg+xml", svg.as_bytes());
            }
            if data == b"revoke" {
                *s.reviewer.lock().unwrap() = None;
                return reply(&mut stream, "200 OK", "text/plain", b"revoked");
            }
            if data == b"pair" {
                let key = random::<32>()?;
                let svg = s.code(&format!(".{}", hex(&key)))?;
                *s.reviewer.lock().unwrap() = Some((key, Instant::now()));
                return reply(&mut stream, "200 OK", "image/svg+xml", svg.as_bytes());
            }
        } else if matches!(op, "inspector" | "pi-review") {
            if let Some(response) =
                inspector::exchange(s, op == "pi-review", &data, stqueue::phone_inspector)
            {
                return reply(&mut stream, "200 OK", BIN, &response);
            }
        } else if let Some(answer) = decision(s, &data, stqueue::phone_decision) {
            return reply(&mut stream, "200 OK", BIN, &answer);
        }
        return reply(&mut stream, "403 Forbidden", "text/plain", DENIED);
    }
    let path = if bytes.ends_with(b"\r\n\r\n") {
        std::str::from_utf8(&bytes)
            .ok()
            .and_then(|r| route(r, &host, remote))
    } else {
        None
    };
    let (mime, body): (&str, &[u8]) = match path {
        Some("/") => (HTML, include_bytes!("phone.html")),
        Some("/local-ai.js") => (JS, include_bytes!("../local-ai.js")),
        Some("/local-ai.css") => ("text/css", include_bytes!("../local-ai.css")),
        Some("/phone-ai.js") => (JS, include_bytes!("phone-ai.js")),
        Some("/mobile.js") => (JS, include_bytes!("mobile.js")),
        Some("/catchup.js") => (JS, include_bytes!("../catchup.js")),
        Some("/lens.js") => (JS, include_bytes!("../lens.js")),
        Some("/lens.css") => ("text/css", include_bytes!("../lens.css")),
        Some("/catchup.css") => ("text/css", include_bytes!("../catchup.css")),
        Some("/agents.js") => (JS, include_bytes!("../registry/view.js")),
        Some("/agent-audit.js") => (JS, include_bytes!("../registry/audit.js")),
        Some("/agents.css") => ("text/css", include_bytes!("../registry/style.css")),
        Some("/preflight.css") => ("text/css", include_bytes!("../registry/preflight.css")),
        Some("/preflight.js") => (JS, include_bytes!("../registry/preflight.js")),
        Some("/preflight.json") => (JSON, include_bytes!("../registry/policy.json")),
        Some("/focus.js") => (JS, include_bytes!("../attention/focus.js")),
        Some("/focus.css") => ("text/css", include_bytes!("../attention/focus.css")),
        Some("/attention.js") => (JS, include_bytes!("../attention/view.js")),
        Some("/attention.css") => ("text/css", include_bytes!("../attention/style.css")),
        Some("/activity.js") => (JS, include_bytes!("../worktrees/activity.js")),
        Some("/activity.css") => ("text/css", include_bytes!("../worktrees/activity.css")),
        Some("/handoff.js") => (JS, include_bytes!("../handoff.js")),
        Some("/mobile.css") => ("text/css", include_bytes!("mobile.css")),
        Some("/nacl.js") => (JS, include_bytes!("vendor/nacl-fast.min.js")),
        Some("/manifest.webmanifest") => (
            "application/manifest+json",
            include_bytes!("manifest.webmanifest"),
        ),
        Some("/apple-touch-icon.png" | "/favicon.ico") => (
            "image/png",
            include_bytes!(concat!(env!("OUT_DIR"), "/stq-180.png")),
        ),
        Some("/icon-192.png") => (
            "image/png",
            include_bytes!(concat!(env!("OUT_DIR"), "/stq-192.png")),
        ),
        Some("/icon-512.png") => (
            "image/png",
            include_bytes!(concat!(env!("OUT_DIR"), "/stq-512.png")),
        ),
        Some("/connect") if local && session.is_some() => (HTML, include_bytes!("connect.html")),
        Some("/pair.js") if local && session.is_some() => (JS, include_bytes!("pair.js")),
        Some("/decisions.js") => (JS, include_bytes!("decisions.js")),
        Some("/pair.svg") if local && session.is_some() => {
            return reply(
                &mut stream,
                "200 OK",
                "image/svg+xml",
                session.unwrap().qr()?.as_bytes(),
            );
        }
        Some(endpoint)
            if matches!(endpoint, "/feed" | "/catchup") || stqueue::context_path(endpoint) =>
        {
            let snapshot = if endpoint == "/catchup" {
                stqueue::local_catchup()
            } else if stqueue::context_path(endpoint) {
                stqueue::local_context(endpoint)
            } else {
                stqueue::local_status()
            };
            let Ok(status) = snapshot else {
                return reply(
                    &mut stream,
                    "503 Service Unavailable",
                    JSON,
                    br#"{"error":"collector offline"}"#,
                );
            };
            if let Some(s) = remote {
                return reply(&mut stream, "200 OK", BIN, &s.encrypt(status.as_bytes())?);
            }
            return reply(&mut stream, "200 OK", JSON, status.as_bytes());
        }
        None => return reply(&mut stream, "403 Forbidden", "text/plain", DENIED),
        _ => return reply(&mut stream, "404 Not Found", "text/plain", b"Not found"),
    };
    reply(&mut stream, "200 OK", mime, body)
}
#[cfg(test)]
fn control_headers(raw: &str, s: &Session, local: bool) -> Option<usize> {
    post_headers(
        raw,
        Some(s),
        local,
        if local { "pair-review" } else { "decision" },
    )
}
fn allowed_post(local: bool, tail: bool, op: &str) -> bool {
    match (local, tail) {
        (false, true) => matches!(op, "inspector" | "pi-review" | "tail-session" | "tail-pi"),
        (true, false) => matches!(op, "inspector" | "pair-review"),
        (false, false) => matches!(op, "inspector" | "pi-review" | "decision"),
        _ => false,
    }
}
fn post_headers(raw: &str, session: Option<&Session>, local: bool, op: &str) -> Option<usize> {
    if !raw.ends_with("\r\n\r\n") || session.is_some_and(|s| s.expired()) {
        return None;
    }
    let tail = !local && session.is_some_and(|s| s.tail.is_some());
    if !allowed_post(local, tail, op) {
        return None;
    }
    let mut lines = raw.lines();
    if lines.next()? != format!("POST /{op} HTTP/1.1") {
        return None;
    }
    let host = if local {
        LOCAL.to_owned()
    } else {
        session?.origin()
    };
    let mut fields = std::collections::HashMap::new();
    for line in lines.take_while(|l| !l.is_empty()) {
        let (name, value) = line.split_once(':')?;
        if name.trim() != name
            || fields
                .insert(name.to_ascii_lowercase(), value.trim())
                .is_some()
        {
            return None;
        }
    }
    if fields.get("host").copied() != Some(&host)
        || *fields.get("origin")? != format!("{}://{host}", if tail { "https" } else { "http" })
        || *fields.get("content-type")? != BIN
        || *fields.get("x-stqueue")? != op
        || fields.contains_key("transfer-encoding")
        || fields
            .get("sec-fetch-site")
            .is_some_and(|v| *v != "same-origin")
        || (!local
            && op != "tail-session"
            && *fields.get("authorization")? != format!("Bearer {}", session?.token))
    {
        return None;
    }
    fields
        .get("content-length")?
        .parse::<usize>()
        .ok()
        .filter(|n| {
            (1..=if matches!(op, "inspector" | "pi-review") {
                1024
            } else {
                512
            })
                .contains(n)
        })
}
fn decision(s: &Session, data: &[u8], apply: impl FnOnce(&[u8]) -> bool) -> Option<Vec<u8>> {
    if data.len() < 40 || s.expired() {
        return None;
    }
    let guard = s.reviewer.lock().ok()?;
    let (key, born) = guard.as_ref()?;
    if born.elapsed() >= Duration::from_secs(3600) {
        return None;
    }
    let cipher = XSalsa20Poly1305::new(key.into());
    let plain = cipher
        .decrypt(Nonce::from_slice(&data[..24]), &data[24..])
        .ok()?;
    let ok = apply(&plain);
    // Replies are authenticated and bound to the request nonce. A reply cannot be a decision.
    let mut ack = data[..24].to_vec();
    ack.push(u8::from(ok));
    let nonce = random::<24>().ok()?;
    let sealed = cipher
        .encrypt(Nonce::from_slice(&nonce), ack.as_ref())
        .ok()?;
    let mut out = nonce.to_vec();
    out.extend(sealed);
    Some(out)
}
fn serve(listener: TcpListener, session: Option<Arc<Session>>, local: bool) -> io::Result<()> {
    let clients = Arc::new(AtomicUsize::new(0));
    listener.set_nonblocking(true)?;
    while !session.as_ref().is_some_and(|s| s.expired()) {
        match listener.accept() {
            Ok((mut stream, _)) => {
                if clients.load(Ordering::Relaxed) >= 8 {
                    let _ = reply(
                        &mut stream,
                        "503 Service Unavailable",
                        "text/plain",
                        b"Busy",
                    );
                    continue;
                }
                let n = clients.clone();
                n.fetch_add(1, Ordering::Relaxed);
                let active = session.clone();
                thread::spawn(move || {
                    let _ = respond(stream, active.as_deref(), local);
                    n.fetch_sub(1, Ordering::Relaxed);
                });
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(75))
            }
            Err(e) => return Err(e),
        }
    }
    Ok(())
}
fn main() -> io::Result<()> {
    let mut args = env::args().skip(1);
    let ip = match (args.next().as_deref(), args.next(), args.next()) {
        (Some("--tailscale"), Some(pc), Some(phone)) if args.next().is_none() => {
            return tailnet::start(pc, phone)
        }
        (Some("--wifi"), Some(addr), None) => {
            Some(addr.parse::<Ipv4Addr>().map_err(io::Error::other)?)
        }
        (None, None, None) => None,
        _ => {
            return Err(io::Error::other(
                "Usage: stq-mobile.exe [--wifi PRIVATE_IPV4 | --tailscale PC_ID PHONE_ID]",
            ))
        }
    };
    let local = TcpListener::bind(LOCAL)?;
    if let Some(ip) = ip {
        let session = Arc::new(Session::create(ip)?);
        let lan = TcpListener::bind(SocketAddrV4::new(ip, PHONE))?;
        let pair = session.clone();
        thread::spawn(move || serve(local, Some(pair), true));
        println!("Phone preview for 12 hours. Scan the code at http://{LOCAL}/connect on this PC.");
        serve(lan, Some(session), false)
    } else {
        println!("Local mobile preview at http://{LOCAL}/");
        serve(local, None, true)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tailnet_post_scope_excludes_local_pairing_and_file_decisions() {
        for op in [
            "decision",
            "pair-review",
            "refresh",
            "local-ai",
            "artifacts",
            "fleet",
        ] {
            assert!(!allowed_post(false, true, op))
        }
        for op in ["tail-session", "tail-pi"] {
            assert!(allowed_post(false, true, op));
            assert!(!allowed_post(true, false, op));
            assert!(!allowed_post(false, false, op));
        }
    }
    fn trial() -> Session {
        Session::create(Ipv4Addr::new(192, 168, 4, 5)).unwrap()
    }
    #[test]
    fn local_only_routes_and_auth() {
        let s = trial();
        let host = s.origin();
        for path in [
            "/connect",
            "/pair.svg",
            "/api/board",
            "/api/diagnostics",
            "/api/status",
            "/api/worktree-actions",
            "/api/handoff",
            "/api/preflight",
            "/api/agent-reference",
            "/api/worktrees/company/repo",
            "/api/conflicts",
            "/api/catchup",
            "/investigate/123/1",
            "/locate/99",
            "/graph/0",
            "/review/0",
            "/releases/0",
            "/catchup",
            "/feed",
        ] {
            assert!(route(
                &format!("GET {path} HTTP/1.1\r\nHost: {host}\r\n\r\n"),
                &host,
                Some(&s)
            )
            .is_none())
        }
        let req = format!(
            "GET /feed HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {}\r\n\r\n",
            s.token
        );
        assert_eq!(route(&req, &host, Some(&s)), Some("/feed"));
        let catchup = req.replace("/feed", "/catchup");
        assert_eq!(route(&catchup, &host, Some(&s)), Some("/catchup"));
        for path in [
            "/locate/99",
            "/investigate/123/1",
            "/graph/0",
            "/review/0",
            "/releases/0",
        ] {
            assert_eq!(
                route(&req.replace("/feed", path), &host, Some(&s)),
                Some(path)
            );
        }
        assert!(route(&catchup.replace(&s.token, "wrong"), &host, Some(&s)).is_none());
        for bad in [
            req.replace(&host, "other.host"),
            req.replace(&s.token, "nope"),
            req.replace("GET", "PUT"),
            req.replace("Host:", "Origin: http://other.host\r\nHost:"),
        ] {
            assert!(route(&bad, &host, Some(&s)).is_none())
        }
    }
    #[test]
    fn data_key_matches_only_current_code() {
        let s = trial();
        let other = trial();
        let data = b"private test";
        let boxed = s.encrypt(data).unwrap();
        assert_ne!(s.encrypt(data).unwrap(), boxed);
        let nonce = Nonce::from_slice(&boxed[..24]);
        assert_eq!(
            XSalsa20Poly1305::new((&s.key).into())
                .decrypt(nonce, &boxed[24..])
                .unwrap(),
            data
        );
        assert!(XSalsa20Poly1305::new((&other.key).into())
            .decrypt(nonce, &boxed[24..])
            .is_err());
    }
    #[test]
    fn can_only_bind_to_private_lan() {
        for ip in [
            Ipv4Addr::UNSPECIFIED,
            Ipv4Addr::LOCALHOST,
            Ipv4Addr::new(203, 0, 113, 10),
        ] {
            assert!(Session::create(ip).is_err())
        }
        let s = trial();
        assert!(!s.accepts("192.168.5.10".parse().unwrap()));
        assert!(s.accepts("192.168.4.10".parse().unwrap()));
        assert!(s.qr().unwrap().contains("<svg"));
    }
}

#[cfg(test)]
mod approval_tests {
    use super::*;
    #[test]
    fn separate_key_mandatory_and_old_pair_stops_working() {
        let s = Session::create(Ipv4Addr::new(192, 168, 7, 8)).unwrap();
        let key = random::<32>().unwrap();
        let nonce = random::<24>().unwrap();
        let seal = |k: &[u8; 32]| {
            let boxed = XSalsa20Poly1305::new(k.into())
                .encrypt(Nonce::from_slice(&nonce), b"one action".as_ref())
                .unwrap();
            let mut packet = nonce.to_vec();
            packet.extend(boxed);
            packet
        };
        let packet = seal(&key);
        assert!(decision(&s, &packet, |_| panic!()).is_none());
        *s.reviewer.lock().unwrap() = Some((key, Instant::now()));
        assert!(decision(&s, &seal(&s.key), |_| panic!()).is_none());
        let mut changed = packet.clone();
        changed[28] ^= 2;
        assert!(decision(&s, &changed, |_| panic!()).is_none());
        let ack = decision(&s, &packet, |p| p == b"one action").unwrap();
        let data = XSalsa20Poly1305::new((&key).into())
            .decrypt(Nonce::from_slice(&ack[..24]), &ack[24..])
            .unwrap();
        assert_eq!(data[..24], nonce);
        assert_eq!(data[24], 1);
        *s.reviewer.lock().unwrap() = Some((random().unwrap(), Instant::now()));
        assert!(decision(&s, &packet, |_| panic!()).is_none());
        *s.reviewer.lock().unwrap() = None;
        assert!(decision(&s, &packet, |_| panic!()).is_none());
    }
    #[test]
    fn controls_require_matching_host_origin_intent_and_bearer() {
        let s = Session::create(Ipv4Addr::new(192, 168, 7, 8)).unwrap();
        let h = s.origin();
        let headers=format!("POST /decision HTTP/1.1\r\nHost: {h}\r\nOrigin: http://{h}\r\nX-STQueue: decision\r\nContent-Type: application/octet-stream\r\nContent-Length: 74\r\nAuthorization: Bearer {}\r\n\r\n",s.token);
        for op in ["inspector", "pi-review"] {
            let request = headers.replace("decision", op);
            assert_eq!(post_headers(&request, Some(&s), false, op), Some(74));
            for invalid in [
                request.replace("Origin:", "Other:"),
                request.replace("Bearer ", "Bearer x"),
                request.replace("74\r\nAuthorization", "1090\r\nAuthorization"),
                request.replace("X-STQueue:", "Other:"),
                request.replace(&format!("/{op}"), "/decision"),
            ] {
                assert!(post_headers(&invalid, Some(&s), false, op).is_none())
            }
            assert!(post_headers(&request, None, false, op).is_none());
            assert!(post_headers(&request, Some(&s), true, op).is_none());
        }
        assert_eq!(control_headers(&headers, &s, false), Some(74));
        assert_eq!(control_headers(&headers, &s, true), None);
        for bad in [
            headers.replace("Origin:", "Other:"),
            headers.replace("Bearer ", "Bearer x"),
            headers.replace("74\r\nAuthorization", "900\r\nAuthorization"),
            headers.replace("X-STQueue: decision", "X-STQueue: pair-review"),
            headers.replace("/decision", "/pair-review"),
            headers.replace("Content-Length:", "Content-Length: 2\r\nContent-Length:"),
        ] {
            assert_eq!(control_headers(&bad, &s, false), None);
        }
        let p=format!("POST /pair-review HTTP/1.1\r\nHost: {LOCAL}\r\nOrigin: http://{LOCAL}\r\nX-STQueue: pair-review\r\nContent-Type: application/octet-stream\r\nContent-Length: 4\r\n\r\n");
        assert_eq!(control_headers(&p, &s, true), Some(4));
        assert_eq!(control_headers(&p, &s, false), None);
    }
}
