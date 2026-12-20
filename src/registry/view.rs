use super::*;
use crate::worktrees::live::Feed;
use std::{
    net::TcpListener,
    sync::{Arc, Mutex},
    thread,
    time::Instant,
};

#[derive(Clone, Default)]
struct Snapshot {
    full: Arc<Vec<u8>>,
    brief: Arc<Value>,
}
#[derive(Clone, Default)]
pub(crate) struct Registry(Arc<Mutex<Snapshot>>, pub(crate) claims::Hub);
fn status(seen: i64, state: &str, t: i64) -> &'static str {
    if seen == 0 {
        "pending"
    } else if state == "done" {
        "finished"
    } else if t - seen >= OFFLINE {
        "offline"
    } else if t < seen || t - seen >= STALE {
        "stale"
    } else {
        "fresh"
    }
}
pub(super) fn rows(db: &Connection, repos: &[String], t: i64) -> rusqlite::Result<Vec<Value>> {
    let mut q=db.prepare("SELECT id,repo,node,provider,location,updated,seen,report,audit,revision,h.data,h.version,
        EXISTS(SELECT 1 FROM ci_access a WHERE a.agent=reporters.id)
        FROM reporters LEFT JOIN permission_history h ON h.identity='reporter:'||lower(id) ORDER BY id LIMIT 4096")?;
    let mut data = q.query([])?;
    let mut out = Vec::new();
    while let Some(r) = data.next()? {
        let repo: String = r.get(1)?;
        if !repos.contains(&repo) {
            continue;
        }
        let updated: i64 = r.get(5)?;
        let seen: i64 = r.get(6)?;
        let id: String = r.get(0)?;
        let mut v = json!({"id":id,"key":format!("profile-{id}"),"repo":repo,"node":r.get::<_,String>(2)?,
            "provider":r.get::<_,String>(3)?,"location":r.get::<_,String>(4)?,"updated":updated,"seen":seen,
            "revision":r.get::<_,i64>(9)?,"source":"reported","ci_access":r.get::<_,bool>(12)?,"state":"pending","health":"pending",
            "access":access::Access::default().view("Awaiting report",0)});
        if let Some(a) = r
            .get::<_, Option<String>>(7)?
            .and_then(|s| serde_json::from_str::<Report>(&s).ok())
            .filter(Report::valid)
        {
            v["health"] = status(seen, &a.state, t).into();
            v["access"] = a.access.view("Agent report", updated);
            v["drift"] = drift::reported(r.get(10)?, r.get(11)?);
            v["state"] = a.state.into();
            v["objective"] = a.objective.into();
            v["branch"] = a.branch.into();
            v["pr"] = a.pr.into();
            v["progress"] = a.progress.into();
            v["scope"] = a.scope.into();
            v["request"] = a.request.into();
            v["events"] = serde_json::from_str(&r.get::<_, String>(8)?).unwrap_or_default();
        }
        out.push(v);
    }
    gate::decorate(db, &mut out, t)?;
    Ok(out)
}
fn observed(link: &Value) -> Value {
    let e = &link["events"][0];
    let pr = link["pr"].as_u64().unwrap_or(0);
    let repo = link["repo"].as_str().unwrap_or("");
    let state = match e["kind"].as_str() {
        Some("done") => "turn complete",
        Some("stopped") => "stopped",
        Some("approval") => "approval",
        _ if link["available"] == false => "unavailable",
        _ => "observed",
    };
    json!({"id":format!("Codex #{pr}"),"key":format!("linked-{repo}-{pr}"),"repo":repo,"node":"This PC","provider":"Codex",
       "location":"local","source":"observed","state":state,"seen":e["at"],"updated":link["sampled"],
       "health":if link["available"]==true{"observed"}else{"unavailable"},"objective":e["label"],"branch":link["branch"],"pr":pr,
       "access":link["audit"]["access"],"drift":link["audit"]["drift"],"events":link["audit"]["events"],"git":link["git"]})
}
fn snapshot(
    mut agents: Vec<Value>,
    repos: &[String],
    t: i64,
    receiver: bool,
    warning: &str,
) -> Snapshot {
    let mut counts = json!({"total":agents.len(),"fresh":0,"observed":0,"stale":0,"offline":0,"blocked":0,"risk":0,"pending":0,"finished":0,"unavailable":0});
    counts["drift"] = 0.into();
    counts["paused"] = agents
        .iter()
        .filter(|a| a["pause"]["state"] == "waiting")
        .count()
        .into();
    let mut scopes = std::collections::BTreeMap::<(&str, &str), usize>::new();
    for a in &agents {
        let health = a["health"].as_str().unwrap_or("unavailable");
        counts[health] = (counts[health].as_u64().unwrap_or(0) + 1).into();
        if drift::pending(a) {
            counts["drift"] = (counts["drift"].as_u64().unwrap_or(0) + 1).into()
        }
        if drift::pending(a) || a["access"]["risk"] == "high" || a["access"]["risk"] == "review" {
            counts["risk"] = (counts["risk"].as_u64().unwrap_or(0) + 1).into()
        }
        if health == "fresh" && a["state"] == "blocked" {
            counts["blocked"] = (counts["blocked"].as_u64().unwrap_or(0) + 1).into()
        }
        if health == "fresh" && a["state"] != "idle" {
            for key in a["scope"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                *scopes
                    .entry((a["repo"].as_str().unwrap_or(""), key))
                    .or_default() += 1;
            }
        }
    }
    let overlap: Vec<_> = agents
        .iter()
        .map(|a| {
            a["health"] == "fresh"
                && a["state"] != "idle"
                && a["scope"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .any(|k| {
                        scopes
                            .get(&(a["repo"].as_str().unwrap_or(""), k))
                            .is_some_and(|n| *n > 1)
                    })
        })
        .collect();
    drop(scopes);
    for (a, shared) in agents.iter_mut().zip(overlap) {
        a["shared_scope"] = shared.into()
    }
    agents.sort_by_key(|a| {
        let priority = if a["pause"]["state"] == "waiting" {
            -1
        } else if drift::pending(a) {
            0
        } else if (a["health"] == "fresh" && a["state"] == "blocked")
            || a["access"]["risk"] == "high"
        {
            1
        } else if a["access"]["risk"] == "review" {
            2
        } else if a["health"] == "fresh" || a["health"] == "observed" {
            3
        } else {
            4
        };
        (
            priority,
            std::cmp::Reverse(a["seen"].as_i64().unwrap_or_default()),
        )
    });
    let mut view = json!({"schema":1,"time":t,"repos":repos,"counts":counts,"warning":warning,"receiving":receiver,
       "heartbeat_s":INTERVAL,"stale_s":STALE,"offline_s":OFFLINE,"truncated":false});
    view["agents"] = Value::Array(agents);
    let full = Arc::new(serde_json::to_vec(&view).unwrap_or_default());
    let rows = view["agents"].as_array_mut().unwrap();
    let truncated = rows.len() > 80;
    rows.truncate(80);
    for r in rows {
        if let Some(d) = r["drift"].as_object_mut() {
            d.remove("version");
            if let Some(events) = d.get_mut("events").and_then(Value::as_array_mut) {
                events.truncate(6)
            }
        }
        if let Some(events) = r["events"].as_array_mut() {
            events.truncate(8)
        }
        if let Some(items) = r["requests"].as_array_mut() {
            items.truncate(6)
        }
    }
    view["truncated"] = truncated.into();
    Snapshot {
        full,
        brief: Arc::new(view),
    }
}
impl Registry {
    pub(crate) fn start(scope: crate::repositories::Scope, feed: Feed) -> Self {
        let registry = Self::default();
        let sink = registry.clone();
        thread::spawn(move || {
            let dir = folder().ok();
            let mut db = None;
            let mut listener = None;
            loop {
                let repos = scope.get();
                let mut warning = "";
                let t = now();
                if db.is_none() {
                    db = dir
                        .as_ref()
                        .and_then(|d| open(d).ok())
                        .filter(|c| drift::seed(c).is_ok())
                }
                let mut agents = match db.as_ref().and_then(|c| rows(c, &repos, t).ok()) {
                    Some(rows) => rows,
                    None => {
                        warning = "Reporter storage unavailable. Showing local links only.";
                        db = None;
                        Vec::new()
                    }
                };
                if agents.is_empty() {
                    listener = None
                } else if listener.is_none() {
                    listener = dir.as_ref().and_then(|d| {
                        TcpListener::bind(wire::ADDR).ok().and_then(|s| {
                            wire::Receiver::start(s, d, scope.clone(), sink.1.clone()).ok()
                        })
                    });
                    if listener.is_none() {
                        warning = "Check-in receiver unavailable. Verify the local port on this PC."
                    }
                }
                sink.1.refresh(db.as_ref(), t);
                agents.extend(feed.with_audit().iter().map(observed));
                *sink.0.lock().unwrap() = snapshot(agents, &repos, t, listener.is_some(), warning);
                let until = Instant::now() + Duration::from_secs(3);
                while Instant::now() < until {
                    if let Some(receiver) = &listener {
                        receiver.pump();
                        thread::sleep(Duration::from_millis(40))
                    } else {
                        thread::sleep(Duration::from_secs(3))
                    }
                }
            }
        });
        registry
    }
    pub(crate) fn compact(&self) -> Value {
        self.0.lock().unwrap().brief.as_ref().clone()
    }
    pub(crate) fn full(&self) -> Arc<Vec<u8>> {
        self.0.lock().unwrap().full.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mobile_has_recent_history_without_the_reference_revision() {
        let events = vec![json!({"at":9}); 12];
        let agent = json!({"id":"a","health":"observed","requests":events,"drift":{"version":"private","pending":1,"events":events}});
        let snapshot = snapshot(vec![agent], &[], 101, false, "");
        assert_eq!(snapshot.brief["counts"]["drift"], 1);
        assert_eq!(snapshot.brief["counts"]["risk"], 1);
        let d = &snapshot.brief["agents"][0]["drift"];
        assert!(d.get("version").is_none());
        assert_eq!(d["events"].as_array().unwrap().len(), 6);
        let full: Value = serde_json::from_slice(&snapshot.full).unwrap();
        assert_eq!(full["agents"][0]["requests"].as_array().unwrap().len(), 12);
        assert_eq!(
            snapshot.brief["agents"][0]["requests"]
                .as_array()
                .unwrap()
                .len(),
            6
        );
        assert_eq!(
            full["agents"][0]["drift"]["events"]
                .as_array()
                .unwrap()
                .len(),
            12
        );
    }
    #[test]
    fn thousand_reporters_bounded_mobile_cross_repo_scope() {
        let mut agents:Vec<_>=(0..1000).map(|i|json!({"id":format!("agent-{i}"),"repo":"team/repo","state":"working","health":"fresh","scope":["auth.api"],"seen":i})).collect();
        agents[14]["repo"] = "another/repo".into();
        agents[12]["access"] = json!({"risk":"high"});
        let output = snapshot(
            agents,
            &["team/repo".into(), "another/repo".into()],
            1000,
            true,
            "",
        );
        let pc: Value = serde_json::from_slice(&output.full).unwrap();
        assert_eq!(pc["agents"].as_array().unwrap().len(), 1000);
        assert_eq!(pc["counts"]["risk"], 1);
        assert_eq!(pc["agents"][0]["id"], "agent-12");
        assert_eq!(pc["agents"][0]["shared_scope"], true);
        assert_eq!(
            pc["agents"]
                .as_array()
                .unwrap()
                .iter()
                .find(|a| a["id"] == "agent-14")
                .unwrap()["shared_scope"],
            false
        );
        assert_eq!(output.brief["agents"].as_array().unwrap().len(), 80);
        assert_eq!(output.brief["truncated"], true)
    }
}
