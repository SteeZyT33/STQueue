//! Phone-scoped transport for local model history and single-use Pi approvals.
use super::*;

pub(super) struct Grant {
    pub key: [u8; 32],
    pub born: Instant,
    id: String,
}
impl Grant {
    pub fn new() -> io::Result<Self> {
        Ok(Self {
            key: random()?,
            born: Instant::now(),
            id: hex(&random::<16>()?),
        })
    }
}

const REQUEST: &[u8] = b"stq-inspector-request-v1\n";
const RESPONSE: &[u8] = b"stq-inspector-reply-v1\n";

pub(super) fn exchange(
    s: &Session,
    approve: bool,
    data: &[u8],
    forward: impl FnOnce(&[u8], Option<&str>) -> Option<Vec<u8>>,
) -> Option<Vec<u8>> {
    if data.len() < 40 || s.expired() {
        return None;
    }
    // Rotation and revocation serialize with approvals. File decision keys are never used.
    let guard;
    let (key, scope) = if approve {
        guard = s.pi.lock().ok()?;
        let grant = guard.as_ref()?;
        if grant.born.elapsed() >= Duration::from_secs(3600) {
            return None;
        }
        (&grant.key, Some(grant.id.as_str()))
    } else {
        (&s.key, None)
    };
    let cipher = XSalsa20Poly1305::new(key.into());
    let plain = cipher
        .decrypt(Nonce::from_slice(&data[..24]), &data[24..])
        .ok()?;
    let body = plain.strip_prefix(REQUEST)?;
    let response=forward(body,scope).unwrap_or_else(||br#"{"error":"Inspector unavailable. Check the PC and review history before retrying."}"#.to_vec());
    let mut frame = RESPONSE.to_vec();
    frame.extend_from_slice(&data[..24]);
    frame.extend(response);
    let nonce = random::<24>().ok()?;
    let sealed = cipher
        .encrypt(Nonce::from_slice(&nonce), frame.as_slice())
        .ok()?;
    let mut out = nonce.to_vec();
    out.extend(sealed);
    Some(out)
}
#[cfg(test)]
mod tests {
    use super::*;
    fn seal(key: &[u8; 32]) -> Vec<u8> {
        let nonce = random::<24>().unwrap();
        let mut out = nonce.to_vec();
        out.extend(
            XSalsa20Poly1305::new(key.into())
                .encrypt(
                    Nonce::from_slice(&nonce),
                    [REQUEST, b"inspect"].concat().as_slice(),
                )
                .unwrap(),
        );
        out
    }
    #[test]
    fn distinct_roles_expiration_revocation_and_bound_replies() {
        let mut s = Session::create(Ipv4Addr::new(192, 168, 4, 9)).unwrap();
        let g = Grant::new().unwrap();
        let pi = seal(&g.key);
        let viewer = seal(&s.key);
        let files = random::<32>().unwrap();
        *s.reviewer.lock().unwrap() = Some((files, Instant::now()));
        let key = g.key;
        let scope = g.id.clone();
        *s.pi.lock().unwrap() = Some(g);
        let fail = |_: &[u8], _: Option<&str>| panic!("unexpected authorization");
        assert!(exchange(&s, true, &viewer, fail).is_none());
        assert!(exchange(&s, true, &seal(&files), fail).is_none());
        assert!(exchange(&s, false, &pi, fail).is_none());
        assert!(decision(&s, &pi, |_| panic!()).is_none());
        let mut bad = pi.clone();
        bad[34] ^= 1;
        assert!(exchange(&s, true, &bad, fail).is_none());
        assert!(exchange(&s, false, &viewer, |_, id| {
            assert!(id.is_none());
            Some(vec![])
        })
        .is_some());
        let reply = exchange(&s, true, &pi, |body, id| {
            assert_eq!(id, Some(scope.as_str()));
            assert_eq!(body, b"inspect");
            Some(b"ok".to_vec())
        })
        .unwrap();
        let plain = XSalsa20Poly1305::new((&key).into())
            .decrypt(Nonce::from_slice(&reply[..24]), &reply[24..])
            .unwrap();
        assert_eq!(plain, [RESPONSE, &pi[..24], b"ok"].concat());
        assert!(exchange(&s, true, &reply, fail).is_none());
        s.pi.lock().unwrap().as_mut().unwrap().born -= Duration::from_secs(3600);
        assert!(exchange(&s, true, &pi, fail).is_none());
        *s.pi.lock().unwrap() = Some(Grant::new().unwrap());
        assert!(exchange(&s, true, &pi, fail).is_none());
        *s.pi.lock().unwrap() = None;
        assert!(exchange(&s, true, &pi, fail).is_none());
        s.start -= SESSION;
        assert!(exchange(&s, false, &viewer, fail).is_none());
    }
}
