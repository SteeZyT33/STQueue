use super::*;
use std::{
    collections::HashMap,
    io::{self, Read},
    net::{TcpListener, TcpStream},
    sync::{mpsc, Arc, Mutex},
    thread,
    time::Instant,
};
pub(super) const ADDR: &str = "127.0.0.1:47874";
const MAX: usize = 4096;

fn parse(header: &str, addr: &str) -> Option<(String, usize)> {
    let mut lines = header.split("\r\n");
    if lines.next()? != "POST /v1/report HTTP/1.1" {
        return None;
    }
    let mut values = HashMap::new();
    for line in lines {
        let (name, val) = line.split_once(':')?;
        if !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            || values
                .insert(name.to_ascii_lowercase(), val.trim())
                .is_some()
        {
            return None;
        }
    }
    if values.get("host") != Some(&addr)
        || values.get("content-type") != Some(&"application/json")
        || values.contains_key("origin")
        || values.contains_key("sec-fetch-site")
        || values.contains_key("transfer-encoding")
    {
        return None;
    }
    let n = values
        .get("content-length")?
        .parse::<usize>()
        .ok()
        .filter(|n| (1..=MAX).contains(n))?;
    let auth = values.get("authorization")?.strip_prefix("Bearer ")?;
    (auth.len() == 43).then(|| (auth.to_owned(), n))
}
fn receive(
    s: &mut TcpStream,
    addr: &str,
    db: &Connection,
    repos: &[String],
    cases: &claims::Hub,
) -> Reply {
    if !s.peer_addr().is_ok_and(|p| p.ip().is_loopback()) {
        return Err(403);
    }
    let started = Instant::now();
    let mut buf = [0u8; 2 * MAX];
    let mut end = 0;
    let offset = loop {
        if end >= MAX || started.elapsed() > Duration::from_secs(2) {
            return Err(400);
        }
        let n = s.read(&mut buf[end..MAX]).map_err(|_| 400u16)?;
        if n == 0 {
            return Err(400);
        }
        end += n;
        if let Some(i) = buf[..end].windows(4).position(|p| p == b"\r\n\r\n") {
            break i + 4;
        }
    };
    let header = std::str::from_utf8(&buf[..offset - 4]).map_err(|_| 400u16)?;
    let (token, len) = parse(header, addr).ok_or(400u16)?;
    let total = offset + len;
    if end > total {
        return Err(400);
    }
    while end < total {
        if started.elapsed() > Duration::from_secs(2) {
            return Err(400);
        }
        let n = s.read(&mut buf[end..total]).map_err(|_| 400u16)?;
        if n == 0 {
            return Err(400);
        }
        end += n;
    }
    if let Ok(request) = serde_json::from_slice::<claims::Request>(&buf[offset..total]) {
        return cases.request(db, repos, &token, request, now());
    }
    if let Ok(request) = serde_json::from_slice::<gate::Check>(&buf[offset..total]) {
        return gate::check(db, repos, &token, request, now());
    }
    let msg = serde_json::from_slice(&buf[offset..total]).map_err(|_| 400u16)?;
    apply(db, repos, &token, msg, now())
}
fn serve(
    mut s: TcpStream,
    addr: &str,
    db: &Connection,
    repos: &[String],
    cases: &claims::Hub,
) -> io::Result<()> {
    s.set_read_timeout(Some(Duration::from_secs(2)))?;
    s.set_write_timeout(Some(Duration::from_secs(2)))?;
    let (status, data) = match receive(&mut s, addr, db, repos, cases) {
        Ok(v) => ("200 OK", v),
        Err(403) => ("403 Forbidden", json!({"error":"Profile unavailable"})),
        Err(409) => (
            "409 Conflict",
            json!({"error":"Revision changed or expired. Submit a fresh report."}),
        ),
        Err(503) => ("503 Unavailable", json!({"error":"Busy"})),
        _ => ("400 Bad Request", json!({"error":"Invalid report"})),
    };
    let body = data.to_string();
    write!(s,"HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}",body.len())
}
// A dedicated port scopes check-ins and optional CI coordination to the enrollment. Neither
// the phone server nor the dashboard listener is forwarded to remote clients.
pub(super) struct Receiver {
    listener: TcpListener,
    tx: mpsc::SyncSender<TcpStream>,
}
impl Receiver {
    pub(super) fn start(
        listener: TcpListener,
        dir: &Path,
        repos: crate::repositories::Scope,
        cases: claims::Hub,
    ) -> io::Result<Self> {
        listener.set_nonblocking(true)?;
        let (tx, rx) = mpsc::sync_channel::<TcpStream>(64);
        let workers = Arc::new(Mutex::new(rx));
        for _ in 0..4 {
            let db = open(dir).map_err(io::Error::other)?;
            let addr = listener.local_addr()?.to_string();
            let q = workers.clone();
            let scope = repos.to_owned();
            let cases = cases.clone();
            thread::spawn(move || loop {
                let next = q.lock().unwrap().recv();
                let Ok(s) = next else { break };
                let _ = serve(s, &addr, &db, &scope.get(), &cases);
            });
        }
        Ok(Self { listener, tx })
    }
    pub(super) fn pump(&self) {
        for _ in 0..64 {
            let Ok((s, _)) = self.listener.accept() else {
                break;
            };
            let _ = self.tx.try_send(s);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_report_messages_allowed() {
        let req=format!("POST /v1/report HTTP/1.1\r\nHost: {ADDR}\r\nContent-Type: application/json\r\nAuthorization: Bearer {}\r\nContent-Length: 34","a".repeat(43));
        assert_eq!(parse(&req, ADDR).unwrap().1, 34);
        for other in [
            req.replace("/v1/report", "/api/status"),
            req.replace("POST", "GET"),
            req.replace("34", "5000"),
            format!("{req}\r\nTransfer-Encoding: chunked"),
            format!("{req}\r\nOrigin: http://{ADDR}"),
            format!("{req}\r\nContent-Length: 34"),
        ] {
            assert!(parse(&other, ADDR).is_none())
        }
    }
    #[test]
    fn loopback_reporter_round_trip() {
        let db = init(Connection::open_in_memory().unwrap()).unwrap();
        let key = "a".repeat(43);
        db.execute("INSERT INTO reporters(id,repo,node,provider,location,secret) VALUES('test','team/app','second','Claude','cloud',?)",[&key]).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let remote = thread::spawn(move || {
            let mut s = TcpStream::connect(addr).unwrap();
            let body=json!({"schema":1,"agent":"test","op":"report","revision":0,"report":{"objective":"Test build","state":"working","access":{"read":"machine"}}}).to_string();
            write!(s,"POST /v1/report HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\nAuthorization: Bearer {key}\r\nContent-Length: {}\r\n\r\n{body}",body.len()).unwrap();
            let mut response = String::new();
            s.read_to_string(&mut response).unwrap();
            response
        });
        let (s, _) = listener.accept().unwrap();
        let scope = ["team/app".into()];
        serve(s, &addr.to_string(), &db, &scope, &claims::Hub::default()).unwrap();
        let response = remote.join().unwrap();
        assert!(response.starts_with("HTTP/1.1 200 OK"));
        assert!(!response.contains("Test build"));
        let rows = view::rows(&db, &scope, now()).unwrap();
        assert_eq!(rows[0]["access"]["risk"], "review");
        assert_eq!(rows[0]["location"], "cloud")
    }
}
