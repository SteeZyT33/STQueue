//! Read-only history plus a distinct, expiring, one-use Pi confirmation.
use super::{inspector::Action, *};
use std::time::{Duration, Instant};

const LIFETIME: Duration = Duration::from_secs(90);

#[derive(Deserialize, Serialize)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
enum Request {
    Inspect { key: Key },
    Preview { key: Key, approved: Vec<pi::Tool> },
    Research { key: Key, ticket: String },
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Packet {
    session: Option<String>,
    request: Request,
}

/// Re-encode typed data. The mobile caller cannot supply its own pairing scope.
pub(crate) fn packet(raw: &[u8], session: Option<&str>) -> Option<Vec<u8>> {
    let request: Request = serde_json::from_slice(raw).ok()?;
    if session.is_none() && !matches!(request, Request::Inspect { .. }) {
        return None;
    }
    serde_json::to_vec(&Packet {
        session: session.map(str::to_owned),
        request,
    })
    .ok()
}

pub(super) struct Review {
    issued: Instant,
    session: String,
    key: Key,
    snapshot: u64,
    approved: Vec<pi::Tool>,
}

impl Queue {
    fn phone_request(&mut self, p: Packet, enabled: bool) -> Result<Value, String> {
        let session = p
            .session
            .filter(|s| s.len() == 32 && s.bytes().all(|x| x.is_ascii_hexdigit()));
        self.phone_reviews
            .retain(|_, r| r.issued.elapsed() < LIFETIME);
        let t = now();
        let auth = "Scan the Pi approval QR on the PC.";
        match p.request {
            Request::Inspect { key } => {
                let (mut response, _) = self.inspect(&Action::Inspect { key }, enabled, t)?;
                response["can_approve"] = json!(session.is_some());
                response["can_stop"] = json!(false);
                Ok(response)
            }
            Request::Preview { key, approved } => {
                let session = session.ok_or(auth)?;
                if !enabled || !pi::valid(&approved) {
                    return Err("Choose available Pi summary reads.".into());
                }
                let (view, _) = self.inspect(&Action::Inspect { key: key.clone() }, enabled, t)?;
                if let Some(reason) = view["pi_block"].as_str().filter(|s| !s.is_empty()) {
                    return Err(reason.into());
                }
                let snapshot = self
                    .items
                    .iter()
                    .find(|i| i.deep.key == key)
                    .ok_or("Failure changed.")?
                    .deep
                    .hash;
                let mut random = [0; 24];
                getrandom::fill(&mut random).map_err(|_| "Cannot create confirmation.")?;
                let ticket = base64::Engine::encode(
                    &base64::engine::general_purpose::URL_SAFE_NO_PAD,
                    random,
                );
                // A new preview for this attempt supersedes a previous confirmation.
                self.phone_reviews
                    .retain(|_, r| r.session != session || r.key != key);
                if self.phone_reviews.len() >= 128 {
                    return Err("Too many pending confirmations.".into());
                }
                let view = json!({"ticket":ticket,"key":key,"approved":approved,"seconds":LIFETIME.as_secs()});
                self.phone_reviews.insert(
                    ticket,
                    Review {
                        issued: Instant::now(),
                        session,
                        key,
                        snapshot,
                        approved,
                    },
                );
                Ok(view)
            }
            Request::Research { key, ticket } => {
                let session = session.ok_or(auth)?;
                let stale =
                    "Confirmation expired or evidence changed. Review your selection again.";
                // Consume before dispatch, including refusals. Never queue a delayed retry.
                let review = self.phone_reviews.remove(&ticket).ok_or(stale)?;
                if review.session != session
                    || review.key != key
                    || !self
                        .items
                        .iter()
                        .any(|i| i.deep.key == key && i.deep.hash == review.snapshot)
                {
                    return Err(stale.into());
                }
                let (result, _) = self.inspect(
                    &Action::Research {
                        key,
                        approved: review.approved,
                    },
                    enabled,
                    t,
                )?;
                self.requested.as_mut().ok_or(stale)?.from_phone = true;
                Ok(result)
            }
        }
    }
}
impl Service {
    pub(crate) fn phone(&self, raw: &[u8]) -> Value {
        let result = (|| -> Result<Value, String> {
            let local = self.local.as_ref().ok_or("Local AI disabled.")?;
            let p = serde_json::from_slice::<Packet>(raw).map_err(|_| "Invalid review request.")?;
            let enabled = pi::available(&local.config, &local.runtime());
            let mut q = local.queue.lock().unwrap();
            let history = if let Request::Inspect { key } = &p.request {
                q.items
                    .iter()
                    .find(|i| i.quick.key == *key)
                    .map(|i| (key.clone(), i.quick.hash))
            } else {
                None
            };
            let mut response = q.phone_request(p, enabled)?;
            drop(q);
            if let Some((key, hash)) = history {
                response["history"] =
                    json!(audit::history(&local.cache, &key, hash)
                        .map_err(|_| "History unavailable.")?);
            }
            Ok(response)
        })();
        result.unwrap_or_else(|error| json!({"error":error}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local_ai::tests::ready;
    const ID: &str = "12345678123456781234567812345678";
    fn paired(request: Request) -> Packet {
        Packet {
            session: Some(ID.into()),
            request,
        }
    }
    fn preview(q: &mut Queue) -> String {
        let key = q.items[0].deep.key.clone();
        q.phone_request(
            paired(Request::Preview {
                key,
                approved: vec![pi::Tool::Timing],
            }),
            true,
        )
        .unwrap()["ticket"]
            .as_str()
            .unwrap()
            .to_owned()
    }
    fn confirm(q: &Queue, ticket: String) -> Packet {
        paired(Request::Research {
            key: q.items[0].deep.key.clone(),
            ticket,
        })
    }
    #[test]
    fn view_pair_cannot_acquire_or_submit_permissions() {
        let mut q = ready();
        let key = q.items[0].deep.key.clone();
        let raw = |v: Value| serde_json::to_vec(&v).unwrap();
        assert!(packet(&raw(json!({"key":key,"action":"inspect"})), None).is_some());
        for v in [
            json!({"action":"stop","key":key}),
            json!({"action":"refresh","key":key}),
            json!({"action":"research","key":key,"approved":["timing"],"ticket":"a"}),
            json!({"action":"preview","session":ID,"key":key,"approved":["signals"]}),
            json!({"action":"preview","key":key,"approved":["shell"]}),
        ] {
            assert!(packet(&raw(v), Some(ID)).is_none())
        }
        let v = raw(json!({"action":"preview","key":key,"approved":["timing"]}));
        assert!(packet(&v, None).is_none());
        assert!(packet(&v, Some(ID)).is_some());
        let ticket = preview(&mut q);
        let mut p = confirm(&q, ticket);
        p.session = None;
        assert!(q.phone_request(p, true).is_err());
        assert!(q.requested.is_none());
    }
    #[test]
    fn only_the_exact_review_can_run_once() {
        let mut q = ready();
        let ticket = preview(&mut q);
        q.phone_request(confirm(&q, ticket.clone()), true).unwrap();
        let task = q.take(now()).unwrap();
        assert!(task.from_phone && task.pi == [pi::Tool::Timing]);
        assert!(q.phone_request(confirm(&q, ticket), true).is_err());
        assert!(q.requested.is_none());
    }
    #[test]
    fn stale_mismatched_or_busy_reviews_never_resume() {
        for variant in 0..8 {
            let mut q = ready();
            let ticket = preview(&mut q);
            let mut p = confirm(&q, ticket.clone());
            match variant {
                0 => q.gate.idle = false,
                1 => q.items[0].deep.hash += 1,
                2 => q.items[0].deep.key.attempt += 1,
                3 => q.phone_reviews.get_mut(&ticket).unwrap().issued -= LIFETIME,
                4 => p.session = Some("b".repeat(32)),
                5 => {
                    preview(&mut q);
                }
                6 => q.gate.fresh = false,
                _ => q.items[0].deep.key.repo = "other/app".into(),
            }
            assert!(q.phone_request(p, true).is_err());
            q.gate = ready().gate;
            assert!(q.phone_request(confirm(&q, ticket), true).is_err());
            assert!(q.requested.is_none());
        }
    }
}
