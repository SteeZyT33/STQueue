//! Coordination only. No access to the GitHub client, shell, files or other agent reports.
mod incidents;
use super::*;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
};

const LEASE: i64 = 15 * 60;
const MAX_ACTIVE: usize = 6;
type Key = (String, u64, u64);

pub(super) fn init(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS ci_access(agent TEXT COLLATE NOCASE PRIMARY KEY);
        CREATE TABLE IF NOT EXISTS ci_leases(
          repo TEXT NOT NULL,run INTEGER NOT NULL,attempt INTEGER NOT NULL,
          agent TEXT COLLATE NOCASE NOT NULL,session TEXT NOT NULL,
          started INTEGER NOT NULL,expires INTEGER NOT NULL,
          PRIMARY KEY(repo,run,attempt));
        CREATE TRIGGER IF NOT EXISTS revoke_ci AFTER DELETE ON reporters
          BEGIN DELETE FROM ci_access WHERE agent=OLD.id; END;
        CREATE TRIGGER IF NOT EXISTS clear_ci AFTER DELETE ON ci_access
          BEGIN DELETE FROM ci_leases WHERE agent=OLD.agent; END;",
    )
}

pub(super) fn configure(db: &Connection, agent: &str, enable: bool) -> Result<(), String> {
    let sql = if enable {
        "INSERT INTO ci_access(agent) SELECT id FROM reporters WHERE id=?1 ON CONFLICT(agent) DO NOTHING"
    } else {
        "DELETE FROM ci_access WHERE agent=?1"
    };
    if db
        .execute(sql, [agent])
        .map_err(|_| "Registry unavailable")?
        == 0
    {
        return Err("Unknown enrollment or access already in that state".into());
    }
    Ok(())
}

#[derive(Clone, Default)]
pub(crate) struct Hub(Arc<Mutex<Feed>>);
#[derive(Default)]
struct Feed {
    updated: i64,
    stale: bool,
    open: BTreeMap<Key, Value>,
    owners: BTreeMap<Key, Value>,
    available: bool,
}
fn items(v: &Value) -> impl Iterator<Item = &Value> {
    v.as_array().into_iter().flatten()
}
fn text<'a>(v: &'a Value, field: &str) -> &'a str {
    v[field].as_str().unwrap_or_default()
}
fn number(v: &Value, field: &str) -> u64 {
    v[field].as_u64().unwrap_or_default()
}

fn owner(row: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
    Ok(
        json!({"agent":row.get::<_,String>(0)?,"provider":row.get::<_,String>(1)?,
        "since":row.get::<_,i64>(2)?,"expires":row.get::<_,i64>(3)?}),
    )
}
const OWNERS: &str = "SELECT r.id,r.provider,l.started,l.expires,l.repo,l.run,l.attempt,l.session
    FROM ci_leases l JOIN reporters r ON r.id=l.agent AND r.repo=l.repo
    JOIN ci_access a ON a.agent=r.id WHERE l.expires>?1 AND l.started<=?1";

// A candidate is a test location to inspect, never a claim about the offending change.
// Do not relay logs, branch names, arguments, paths, free-form AI answers or PR text.
fn locate(status: &Value, repo: &str, job: &Value) -> Value {
    let id = number(job, "id");
    let failures = &status["diagnostics"]["failures"];
    let Some(f) = items(failures).find(|f| f["repo"] == repo && f["id"] == id) else {
        return json!({"job_id":id,"finding":"Awaiting diagnosis"});
    };
    let d = &f["diagnosis"];
    let sig = text(d, "signature");
    let test = ["pytest:", "cargo:", "unittest:"]
        .iter()
        .find_map(|kind| sig.strip_prefix(kind))
        .filter(|s| {
            s.len() <= 230
                && !s.is_empty()
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.:".contains(&b))
        });
    let hosting = |j: &Value| {
        if j["self_hosted"] == true {
            "self-hosted"
        } else if j["self_hosted"] == false && text(j, "runner").starts_with("GitHub Actions ") {
            "github-hosted"
        } else {
            "unknown"
        }
    };
    let runner_issue = d["category"] == "Runner";
    let mut runners = BTreeSet::new();
    let mut prs = BTreeSet::new();
    let mut related = 0;
    if !sig.is_empty() && !matches!(text(d, "category"), "Unknown" | "Pending") {
        for other in items(failures).filter(|o| {
            o["repo"] == repo
                && o["diagnosis"]["signature"] == sig
                && (!runner_issue || hosting(o) == hosting(f))
                && o["superseded"] != true
                && o["id"] != id
        }) {
            related += 1;
            if let Some(pr) = other["pr"].as_u64() {
                prs.insert(pr);
            }
            if !text(other, "runner").is_empty() {
                runners.insert(text(other, "runner"));
            }
        }
    }
    let green = items(&status["jobs"])
        .filter(|j| {
            j["repo"] == repo
                && j["status"] == "success"
                && j["workflow"] == f["workflow"]
                && j["job"] == f["job"]
                && j["branch"] == f["branch"]
                && !text(f, "branch").is_empty()
                && j["pr"] == f["pr"]
                && number(j, "end") > 0
                && number(j, "end") < number(f, "end")
        })
        .max_by_key(|j| number(j, "end"))
        .map(|j| {
            json!({"run_id":j["run_id"],"attempt":j["attempt"],
            "sha":revision(j),"same_commit":!text(f,"sha").is_empty() && f["sha"]==j["sha"]})
        });
    let route = match text(d, "category") {
        "GitHub" => "provider",
        "Runner" => "runner",
        "Tests" => "test",
        "Build" => "build",
        "Workflow" => "workflow",
        "Timeout" => "timing",
        _ => "unknown",
    };
    let check = if hosting(f) == "github-hosted" && d["title"] == "Disk space exhausted" {
        "Inspect the first failed write and disk use on the GitHub-hosted job. Cleaning this PC cannot increase its space."
    } else {
        text(d, "next")
    };
    json!({"job_id":id,"route":route,"hosting":hosting(f),"finding":d["title"],"confidence":d["confidence"],
        "test":test,"signals":d["signals"],"check":check,"previous_green":green,
        "related_jobs":related,"related_prs":prs.len(),"related_runners":runners.len()})
}
fn revision(v: &Value) -> Option<&str> {
    let sha = text(v, "sha");
    ((7..=64).contains(&sha.len()) && sha.bytes().all(|c| c.is_ascii_hexdigit())).then_some(sha)
}

impl Hub {
    pub(super) fn refresh(&self, db: Option<&Connection>, t: i64) {
        let result = db.map(|db| -> rusqlite::Result<BTreeMap<Key, Value>> {
            let mut stmt = db.prepare(OWNERS)?;
            let rows =
                stmt.query_map([t], |r| Ok(((r.get(4)?, r.get(5)?, r.get(6)?), owner(r)?)))?;
            rows.collect()
        });
        let mut feed = self.0.lock().unwrap();
        feed.available = matches!(result, Some(Ok(_)));
        feed.owners = result.and_then(Result::ok).unwrap_or_default();
    }

    pub(crate) fn publish(&self, inbox: &mut Value, status: &Value, t: i64) {
        let membership = incidents::index(inbox);
        let mut open = BTreeMap::new();
        let stale = inbox["stale"] != false;
        let mut cases = vec![];
        let (owners, available) = {
            let feed = self.0.lock().unwrap();
            (feed.owners.clone(), feed.available)
        };
        for item in inbox["items"].as_array_mut().into_iter().flatten() {
            if item["source"] != "GitHub Actions" || item["kind"] != "recovery" {
                continue;
            }
            let repo = text(item, "repo").to_owned();
            let pr = item["pr"].as_u64();
            let sha = revision(item).map(str::to_owned);
            let fresh = !stale
                && (pr.is_none()
                    || items(&status["worktrees"]).any(|w| {
                        w["repo"] == repo
                            && w["partial"] != true
                            && w["checked"]
                                .as_i64()
                                .is_some_and(|at| (0..=600).contains(&(t - at)))
                    }));
            let runs = match item.get_mut("runs").and_then(Value::as_array_mut) {
                Some(runs) => runs.as_mut_slice(),
                None => std::slice::from_mut(item),
            };
            for run in runs {
                let key = (repo.clone(), number(run, "run_id"), number(run, "attempt"));
                if key.1 == 0 || key.2 == 0 {
                    continue;
                }
                let clues: Vec<_> = items(&run["jobs"])
                    .take(8)
                    .map(|j| locate(status, &repo, j))
                    .collect();
                let mut brief = json!({"repo":repo,"run_id":key.1,"attempt":key.2,"pr":pr,"sha":sha,
                    "jobs":clues,"job_count":items(&run["jobs"]).count(),"fresh":fresh,
                    "job_ids":items(&run["jobs"]).map(|j|number(j,"id")).collect::<Vec<_>>()});
                let matches: BTreeMap<_, _> = items(&run["jobs"])
                    .filter_map(|j| membership.get(&(repo.clone(), number(j, "id"))))
                    .map(|incident| (text(incident, "id"), incident))
                    .collect();
                if brief["job_count"] == 1 {
                    if let Some(incident) = matches.values().next() {
                        let mut meta = (*incident).clone();
                        if let Some(pair) = meta.as_object_mut().unwrap().remove("prior_fix") {
                            brief["prior_fix"] = pair;
                        }
                        brief["incident"] = meta;
                    }
                } else if !matches.is_empty() {
                    // Display mixed runs on the timeline, without sharing their lease.
                    brief["related_incidents"] = json!(matches.keys().collect::<Vec<_>>());
                }
                let summary = summary(&brief);
                run["investigation"] = summary.clone();
                for (j, clue) in run["jobs"].as_array_mut().into_iter().flatten().zip(clues) {
                    j["lead"] = clue;
                }
                cases.push(summary);
                open.insert(key, brief);
            }
        }
        // Resolve owners after all eligible anchors are known.
        let current_owner = |key: &Key| owners.get(key).filter(|o| number(o, "expires") > t as u64);
        for row in &mut cases {
            let key = (
                text(row, "repo").to_owned(),
                number(row, "run_id"),
                number(row, "attempt"),
            );
            row["owner"] = json!(incidents::effective(&open, &key, current_owner));
            if let Some(peers) = same_test(&open, &key, current_owner) {
                row["same_test"] = peers;
            }
        }
        incidents::decorate(
            inbox,
            &cases,
            available && status["registry"]["receiving"] == true && !stale,
        );
        inbox["investigations"] =
            json!({"available":available && status["registry"]["receiving"] == true,"cases":cases});
        let mut feed = self.0.lock().unwrap();
        feed.updated = t;
        feed.stale = stale;
        feed.open = open;
    }
}

// A matching test name alone remains a hint, independent of incident ownership.
fn same_test<'a>(
    open: &BTreeMap<Key, Value>,
    key: &Key,
    owner: impl Fn(&Key) -> Option<&'a Value>,
) -> Option<Value> {
    let tests: BTreeSet<_> = items(&open.get(key)?["jobs"])
        .filter_map(|j| j["test"].as_str())
        .collect();
    if tests.is_empty() {
        return None;
    }
    let mut matches:Vec<_>=open.iter()
        .filter(|(k,c)|*k!=key && k.0==key.0 && c["fresh"]==true && items(&c["jobs"]).any(|j|tests.contains(text(j,"test"))))
        .map(|(k,c)|json!({"run_id":k.1,"attempt":k.2,"pr":c["pr"],"agent":owner(k).map(|o|text(o,"agent"))}))
        .collect();
    matches.sort_by_key(|p| p["agent"].is_null());
    matches.truncate(6);
    (!matches.is_empty()).then_some(Value::Array(matches))
}

fn summary(case: &Value) -> Value {
    json!({"repo":case["repo"],"run_id":case["run_id"],"attempt":case["attempt"],
        "pr":case["pr"],"sha":case["sha"],"incident":case["incident"],"related_incidents":case["related_incidents"],"finding":case["jobs"][0]["finding"],
        "jobs":case["job_count"],"fresh":case["fresh"],"job_ids":case["job_ids"]})
}

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Action {
    List,
    Claim,
    Renew,
    Release,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Request {
    schema: u8,
    agent: String,
    repo: String,
    investigation: Action,
    #[serde(default)]
    run: u64,
    #[serde(default)]
    attempt: u64,
    #[serde(default)]
    session: String,
}

impl Hub {
    pub(super) fn request(
        &self,
        db: &Connection,
        repos: &[String],
        token: &str,
        m: Request,
        t: i64,
    ) -> Reply {
        if m.schema != 1 || !label(&m.agent) || !repos.contains(&m.repo) {
            return Err(403);
        }
        let action = m.investigation;
        if action != Action::List
            && (m.run == 0
                || m.run > i64::MAX as u64
                || m.attempt > i64::MAX as u64
                || m.session.len() != 64
                || !m.session.bytes().all(|b| b.is_ascii_hexdigit())
                || (action != Action::Claim && m.attempt == 0))
        {
            return Err(400);
        }
        let busy = |_: rusqlite::Error| 503u16;
        // Serialize competing workers before reading the owner, including across processes.
        let tx = rusqlite::Transaction::new_unchecked(db, rusqlite::TransactionBehavior::Immediate)
            .map_err(busy)?;
        let secret = tx
            .query_row(
                "SELECT secret FROM reporters r JOIN ci_access a ON a.agent=r.id
            WHERE r.id=? AND r.repo=?",
                params![m.agent, m.repo],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(busy)?
            .ok_or(403u16)?;
        if !bool::from(secret.as_bytes().ct_eq(token.as_bytes())) {
            return Err(403);
        }
        tx.execute("DELETE FROM ci_leases WHERE expires<=?1 OR started>?1", [t])
            .map_err(busy)?;
        let mut stmt = tx
            .prepare(&format!("{OWNERS} AND l.repo=?2"))
            .map_err(busy)?;
        let rows = stmt
            .query_map(params![t, m.repo], |r| {
                Ok((
                    (m.repo.clone(), r.get(5)?, r.get(6)?),
                    (owner(r)?, r.get::<_, String>(7)?),
                ))
            })
            .map_err(busy)?;
        let leases: BTreeMap<Key, (Value, String)> =
            rows.collect::<rusqlite::Result<_>>().map_err(busy)?;
        drop(stmt);
        let feed = self.0.lock().unwrap();
        let stale = feed.stale || feed.updated == 0 || !(0..=15).contains(&(t - feed.updated));
        let current_owner = |key: &Key| leases.get(key).map(|l| &l.0);
        if action == Action::List {
            let cases: Vec<_> = feed
                .open
                .iter()
                .filter(|(k, _)| k.0 == m.repo)
                .map(|(k, v)| {
                    let mut row = summary(v);
                    row["owner"] = json!(incidents::effective(&feed.open, k, current_owner));
                    if let Some(peers) = same_test(&feed.open, k, current_owner) {
                        row["same_test"] = peers;
                    }
                    row
                })
                .collect();
            return Ok(json!({"schema":1,"state":"list","stale":stale,"cases":cases}));
        }
        let key = if m.attempt != 0 {
            (m.repo.clone(), m.run, m.attempt)
        } else {
            let Some(k) = feed
                .open
                .keys()
                .rev()
                .find(|k| k.0 == m.repo && k.1 == m.run)
            else {
                return Ok(json!({"schema":1,"state":"not_current"}));
            };
            k.clone()
        };
        let existing = leases.get(&key);
        let mine = existing.is_some_and(|(o, s)| {
            text(o, "agent").eq_ignore_ascii_case(&m.agent) && s == &m.session
        });
        let mut reply = json!({"schema":1,"run_id":key.1,"attempt":key.2});
        if action == Action::Release {
            if !mine {
                reply["state"] = "not_owner".into();
                return Ok(reply);
            }
            tx.execute("DELETE FROM ci_leases WHERE repo=? AND run=? AND attempt=? AND agent=? AND session=?",
                params![key.0,key.1,key.2,m.agent,m.session]).map_err(busy)?;
            reply["state"] = "released".into();
        } else {
            let Some(case) = feed.open.get(&key) else {
                reply["state"] = "not_current".into();
                return Ok(reply);
            };
            if stale || case["fresh"] != true {
                reply["state"] = "stale".into();
                return Ok(reply);
            }
            if let Some(owner) = incidents::effective(&feed.open, &key, current_owner)
                .filter(|o| !mine || o["via_incident"].is_string())
            {
                reply["state"] = "owned".into();
                reply["owner"] = owner;
                reply["incident"] = case["incident"].clone();
                return Ok(reply);
            }
            if !mine && action == Action::Renew {
                reply["state"] = "expired".into();
                return Ok(reply);
            }
            if !mine
                && leases
                    .iter()
                    .filter(|(k, (o, _))| {
                        feed.open.contains_key(*k)
                            && text(o, "agent").eq_ignore_ascii_case(&m.agent)
                    })
                    .count()
                    >= MAX_ACTIVE
            {
                reply["state"] = "limit".into();
                return Ok(reply);
            }
            let expires = t + LEASE;
            let changed = tx.execute("INSERT INTO ci_leases(repo,run,attempt,agent,session,started,expires)
                VALUES(?,?,?,?,?,?,?) ON CONFLICT(repo,run,attempt) DO UPDATE SET expires=excluded.expires
                WHERE agent=excluded.agent AND session=excluded.session",
                params![key.0,key.1,key.2,m.agent,m.session,t,expires]).map_err(busy)?;
            if changed != 1 {
                return Err(503);
            }
            reply["state"] = "mine".into();
            reply["incident"] = case["incident"].clone();
            reply["expires"] = expires.into();
            reply["brief"] = case.clone();
            if let Some(peers) = same_test(&feed.open, &key, current_owner) {
                reply["brief"]["same_test"] = peers;
            }
        }
        tx.commit().map_err(busy)?;
        Ok(reply)
    }
}

#[cfg(test)]
mod tests;
