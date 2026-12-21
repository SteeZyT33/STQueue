//! Separate loopback backend for HTTPS Tailscale Serve. Never point Serve at
//! the dashboard, Wi-Fi pairing listener or agent API.
use super::*;
use serde_json::Value;
use std::{collections::HashMap, path::Path, process::Command};

pub(super) const ADDR: &str = "127.0.0.1:47875";
#[derive(PartialEq)]
struct Identity {
    host: String,
    user: String,
    addresses: Vec<IpAddr>,
}
fn identity(status: &Value, computer: &str, phone: &str) -> Option<Identity> {
    identity_for_domain(status, computer, phone, ".ts.net")
}

fn identity_for_domain(
    status: &Value,
    computer: &str,
    phone: &str,
    suffix: &str,
) -> Option<Identity> {
    let pc = &status["Self"];
    if status["BackendState"] != "Running"
        || pc["Online"] != true
        || pc["ID"] != computer
        || computer == phone
    {
        return None;
    }
    let id = pc["UserID"].as_u64()?;
    if id == 0 {
        return None;
    }
    let peer = status["Peer"]
        .as_object()?
        .values()
        .find(|p| p["ID"] == phone)?;
    if peer["UserID"].as_u64() != Some(id)
        || !peer["OS"].as_str()?.eq_ignore_ascii_case("ios")
        || peer["Expired"] == true
        || peer["Tags"].as_array().is_some_and(|x| !x.is_empty())
    {
        return None;
    }
    let user = status["User"][id.to_string()].get("LoginName")?.as_str()?;
    let dns = pc["DNSName"].as_str()?.trim_end_matches('.');
    if user.is_empty()
        || !user.is_ascii()
        || !dns.ends_with(suffix)
        || !dns
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
    {
        return None;
    }
    let addresses = peer["TailscaleIPs"]
        .as_array()?
        .iter()
        .filter_map(|ip| ip.as_str()?.parse().ok())
        .collect::<Vec<IpAddr>>();
    if addresses.is_empty() {
        return None;
    }
    Some(Identity {
        host: format!("{dns}:8443"),
        user: user.into(),
        addresses,
    })
}
fn current(pc: &str, phone: &str) -> Option<Identity> {
    let bin = Path::new(r"C:\Program Files\Tailscale\tailscale.exe");
    if !bin.is_file() {
        return None;
    }
    let mut cmd = Command::new(bin);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let output = cmd.args(["status", "--json"]).output().ok()?;
    if !output.status.success() {
        return None;
    }
    identity(&serde_json::from_slice(&output.stdout).ok()?, pc, phone)
}

pub(super) struct Gate {
    pc: String,
    phone: String,
    expected: Identity,
    last: Mutex<Option<(Instant, bool)>>,
}
impl Gate {
    pub fn host(&self) -> &str {
        &self.expected.host
    }
    pub fn allows(&self, headers: &str) -> bool {
        if !trusted(headers, &self.expected) {
            return false;
        }
        let Ok(mut last) = self.last.lock() else {
            return false;
        };
        if let Some((t, valid)) = *last {
            if t.elapsed() < Duration::from_secs(15) {
                return valid;
            }
        }
        let valid = current(&self.pc, &self.phone).as_ref() == Some(&self.expected);
        *last = Some((Instant::now(), valid));
        valid
    }
}
fn trusted(headers: &str, id: &Identity) -> bool {
    // Serve sets all four headers. Reject duplicated or comma-joined sources.
    let mut fields = HashMap::new();
    for line in headers.lines().skip(1).take_while(|l| !l.is_empty()) {
        let Some((k, v)) = line.split_once(':') else {
            return false;
        };
        if k.trim() != k || fields.insert(k.to_ascii_lowercase(), v.trim()).is_some() {
            return false;
        }
    }
    let get = |k: &str| fields.get(k).copied().unwrap_or("");
    get("host").eq_ignore_ascii_case(&id.host)
        && get("x-forwarded-host").eq_ignore_ascii_case(&id.host)
        && get("x-forwarded-proto") == "https"
        && get("tailscale-user-login") == id.user
        && get("x-forwarded-for")
            .parse::<IpAddr>()
            .is_ok_and(|ip| id.addresses.contains(&ip))
        && !fields.contains_key("tailscale-funnel-request")
}
pub(super) fn start(pc: String, phone: String) -> io::Result<()> {
    let expected = current(&pc, &phone)
        .ok_or_else(|| io::Error::other("Check your Tailscale account and the enrolled iPhone."))?;
    let gate = Gate {
        pc,
        phone,
        expected,
        last: Mutex::new(None),
    };
    let session = Session::new(Ipv4Addr::LOCALHOST, Some(gate))?;
    let listener = TcpListener::bind(ADDR)?;
    serve(listener, Some(Arc::new(session)), false)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn launcher_targets_only_the_phone_listener() {
        let launcher = include_str!("../../remote.ps1");
        let port = ADDR.strip_prefix("127.0.0.1:").unwrap();
        assert!(launcher.contains(&format!("$viewerPort = {port}")));
        assert!(launcher.contains(r#"$backend = "http://127.0.0.1:$viewerPort""#));
        let wire = include_str!("../registry/wire.rs");
        assert!(!wire.contains(ADDR));
        assert!(!launcher.contains("http://127.0.0.1:47874"));
    }

    // Only reserved example names and documentation addresses are used here.
    fn fixture_identity(status: &Value, pc: &str, phone: &str) -> Option<Identity> {
        identity_for_domain(status, pc, phone, ".invalid")
    }

    #[test]
    fn production_rejects_the_example_domain() {
        assert!(identity(&data(), "pc", "phone").is_none());
    }

    fn data() -> Value {
        serde_json::json!({"BackendState":"Running","Self":{"ID":"pc","UserID":12,"Online":true,"DNSName":"desktop.example.invalid."},
        "Peer":{"x":{"ID":"phone","UserID":12,"OS":"iOS","TailscaleIPs":["192.0.2.1","2001:db8::1"]}},
        "User":{"12":{"LoginName":"sample@example.invalid"}}})
    }
    fn request(
        s: &Session,
        method: &str,
        path: &str,
        origin: &str,
        auth: &str,
        body: &[u8],
    ) -> String {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = TcpStream::connect(server.local_addr().unwrap()).unwrap();
        let (socket, _) = server.accept().unwrap();
        let host = s.origin();
        let op = path.trim_start_matches('/');
        let bearer = if auth.is_empty() {
            String::new()
        } else {
            format!("Authorization: Bearer {auth}\r\n")
        };
        let raw=format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\nX-Forwarded-Host: {host}\r\nX-Forwarded-Proto: https\r\nX-Forwarded-For: 192.0.2.1\r\nTailscale-User-Login: sample@example.invalid\r\nOrigin: {origin}\r\nX-STQueue: {op}\r\nContent-Type: application/octet-stream\r\n{bearer}Content-Length: {}\r\n\r\n",body.len());
        client.write_all(raw.as_bytes()).unwrap();
        client.write_all(body).unwrap();
        respond(socket, Some(s), false).unwrap();
        let mut res = String::new();
        client.read_to_string(&mut res).unwrap();
        res
    }
    #[test]
    fn private_session_stays_separate_from_wifi_and_agent_controls() {
        let gate = Gate {
            pc: "pc".into(),
            phone: "phone".into(),
            expected: fixture_identity(&data(), "pc", "phone").unwrap(),
            last: Mutex::new(Some((Instant::now(), true))),
        };
        let s = Session::new(Ipv4Addr::LOCALHOST, Some(gate)).unwrap();
        let origin = format!("https://{}", s.origin());
        let ok = |res: String| res.starts_with("HTTP/1.1 200 ");
        assert!(ok(request(&s, "GET", "/", &origin, "", b"")));
        for endpoint in ["/connect", "/pair.svg", "/pair.js", "/api/status", "/feed"] {
            assert!(!ok(request(&s, "GET", endpoint, &origin, "", b"")));
        }
        let bootstrap = request(&s, "POST", "/tail-session", &origin, "", b"view");
        assert!(bootstrap.ends_with(&format!("{}.{}", s.token, hex(&s.key))));
        assert!(!ok(request(
            &s, "POST", "/tail-pi", &origin, "wrong", b"enable"
        )));
        assert!(!ok(request(
            &s,
            "POST",
            "/tail-pi",
            "https://other.test",
            &s.token,
            b"enable"
        )));
        assert!(s.pi.lock().unwrap().is_none());
        assert!(ok(request(
            &s, "POST", "/tail-pi", &origin, &s.token, b"enable"
        )));
        assert!(s.pi.lock().unwrap().is_some());
        assert!(ok(request(
            &s, "POST", "/tail-pi", &origin, &s.token, b"end"
        )));
        assert!(s.pi.lock().unwrap().is_none());
        assert!(s.reviewer.lock().unwrap().is_none());
    }
    #[test]
    fn pinned_device_and_account_only() {
        assert!(fixture_identity(&data(), "pc", "other").is_none());
        assert!(fixture_identity(&data(), "other", "phone").is_none());
        for (field, val) in [
            ("UserID", serde_json::json!(13)),
            ("OS", serde_json::json!("linux")),
            ("Expired", Value::Bool(true)),
            ("Tags", serde_json::json!(["tag:shared"])),
        ] {
            let mut status = data();
            status["Peer"]["x"][field] = val;
            assert!(fixture_identity(&status, "pc", "phone").is_none())
        }
    }
    #[test]
    fn rejects_public_unverified_and_ambiguous_requests() {
        let identity = fixture_identity(&data(), "pc", "phone").unwrap();
        let headers="GET / HTTP/1.1\r\nHost: desktop.example.invalid:8443\r\nX-Forwarded-Host: desktop.example.invalid:8443\r\nX-Forwarded-Proto: https\r\nX-Forwarded-For: 192.0.2.1\r\nTailscale-User-Login: sample@example.invalid\r\n\r\n";
        assert!(trusted(headers, &identity));
        assert!(trusted(
            &headers.replace("192.0.2.1", "2001:db8::1"),
            &identity
        ));
        for (from, to) in [
            ("sample@", "other@"),
            ("192.0.2.1", "192.0.2.2"),
            ("https", "http"),
            ("desktop.example", "other.example"),
            ("192.0.2.1", "192.0.2.1, 192.0.2.1"),
            ("Tailscale-User-Login", "Other"),
            ("Host: desktop", "Host: x\r\nhost: desktop"),
            (
                "GET / HTTP/1.1",
                "GET / HTTP/1.1\r\nTailscale-Funnel-Request: true",
            ),
        ] {
            assert!(!trusted(&headers.replace(from, to), &identity))
        }
    }
}
