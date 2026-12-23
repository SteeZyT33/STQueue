//! Local enrollment and durable agent check-ins. The reporting listener has no
//! routes for administration, GitHub, agent commands or dashboard data.
pub(crate) mod access;
pub(crate) mod claims;
pub(crate) mod drift;
pub(crate) mod gate;
pub(crate) mod preflight;
mod view;
mod wire;
use crate::model::{now, safe, valid_repo};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::Duration,
};
use subtle::ConstantTimeEq;
pub(crate) use view::Registry;
const CAP: usize = 4096;
const STALE: i64 = 90;
const OFFLINE: i64 = 300;
const INTERVAL: i64 = 30;
const USAGE: &str = "stq agent list [--json]
stq agent guard ID --read . --write src    Scope the enrolled file hook (. = repository, none = ask)
stq agent drift [--agent ID_OR_KEY] [--json]    Review access changes
stq agent preflight --help    Check a proposed access policy before launch
stq agent enroll ID --repo OWNER/REPO --node MACHINE --provider NAME --location local|remote|cloud
stq agent cases [--json]          Current failed runs and investigation owners
stq agent incidents [--json]      Incident history and reviewed fixes
stq agent ci ID enable|disable    Allow compact case summaries and ownership for the enrolled repo
stq agent revoke ID

Enrollment is local to the collector account. Keep the resulting profile private.
Use stq-agent.py with that profile to report work. Never paste profile contents into chat.";
fn folder() -> Result<PathBuf, String> {
    let dir = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .ok_or("User storage unavailable")?
        .join("STQueue");
    fs::create_dir_all(&dir).map_err(|_| "Cannot create user storage")?;
    Ok(dir)
}
fn open(dir: &Path) -> rusqlite::Result<Connection> {
    init(Connection::open(dir.join("registry.sqlite3"))?)
}
fn init(db: Connection) -> rusqlite::Result<Connection> {
    db.busy_timeout(Duration::from_secs(2))?;
    db.execute_batch(
        "PRAGMA trusted_schema=OFF; PRAGMA journal_mode=WAL;
        CREATE TABLE IF NOT EXISTS reporters(
          id TEXT COLLATE NOCASE PRIMARY KEY,repo TEXT NOT NULL,node TEXT NOT NULL,
          provider TEXT NOT NULL,location TEXT NOT NULL,secret TEXT NOT NULL,
          revision INTEGER NOT NULL DEFAULT 0, updated INTEGER NOT NULL DEFAULT 0,
          seen INTEGER NOT NULL DEFAULT 0,report TEXT,audit TEXT NOT NULL DEFAULT '[]');
        CREATE TABLE IF NOT EXISTS permission_history(
          identity TEXT PRIMARY KEY, version TEXT UNIQUE NOT NULL, data TEXT NOT NULL);
        CREATE TRIGGER IF NOT EXISTS remove_permission_history AFTER DELETE ON reporters
        BEGIN DELETE FROM permission_history WHERE identity='reporter:'||lower(OLD.id); END;",
    )?;
    gate::init(&db)?;
    claims::init(&db)?;
    Ok(db)
}
#[cfg(test)]
mod tests;
fn label(s: &str) -> bool {
    (1..=48).contains(&s.len())
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}
pub(crate) fn public_text(s: &str, limit: usize) -> bool {
    if s.trim() != s || s.len() > limit || safe(s) != s {
        return false;
    }
    let lower = s.to_lowercase();
    ![
        ":/",
        "\\",
        "/home/",
        "/users/",
        "%userprofile%",
        "bearer ",
        "ghp_",
        "github_pat_",
        "sk-proj-",
        "-----begin ",
        "password=",
        "token=",
        "secret=",
    ]
    .iter()
    .any(|v| lower.contains(v))
}
fn path_key(s: &str) -> bool {
    (1..=100).contains(&s.len())
        && s.split('/').all(|part| !matches!(part, "" | "." | ".."))
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-+/".contains(&b))
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Report {
    state: String,
    objective: String,
    #[serde(default)]
    branch: String,
    #[serde(default)]
    pr: Option<u64>,
    #[serde(default)]
    progress: Option<u8>,
    #[serde(default)]
    scope: Vec<String>,
    #[serde(default)]
    request: String,
    #[serde(default)]
    access: access::Access,
    #[serde(default)]
    touches: Vec<String>,
}
impl Report {
    fn valid(&self) -> bool {
        matches!(
            self.state.as_str(),
            "planning"
                | "working"
                | "reviewing"
                | "testing"
                | "waiting"
                | "blocked"
                | "idle"
                | "done"
        ) && !self.objective.is_empty()
            && public_text(&self.objective, 160)
            && (self.branch.is_empty() || path_key(&self.branch))
            && self.pr.is_none_or(|n| (1..=u32::MAX as u64).contains(&n))
            && self.progress.is_none_or(|n| n <= 100)
            && self.scope.len() <= 8
            && self
                .scope
                .iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                == self.scope.len()
            && self.scope.iter().all(|s| path_key(s))
            && public_text(&self.request, 200)
            && (self.request.is_empty() || self.state == "blocked")
            && self.access.valid()
            && self.touches.len() <= 8
            && self.touches.iter().all(|t| {
                matches!(
                    t.as_str(),
                    "read"
                        | "edit"
                        | "test"
                        | "build"
                        | "push"
                        | "network"
                        | "deploy"
                        | "secret"
                        | "delete"
                )
            })
    }
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Message {
    schema: u8,
    agent: String,
    op: String,
    revision: Option<i64>,
    report: Option<Report>,
}
type Reply = Result<Value, u16>;
fn ack(rev: i64) -> Value {
    json!({"schema":1,"revision":rev,"heartbeat_s":INTERVAL,"stale_s":STALE,"offline_s":OFFLINE})
}
fn apply(db: &Connection, repos: &[String], token: &str, m: Message, t: i64) -> Reply {
    if m.schema != 1 || !label(&m.agent) {
        return Err(400);
    }
    let (repo, key, rev, seen, previous, history) = db
        .query_row(
            "SELECT repo,secret,revision,seen,report,audit FROM reporters WHERE id=?1",
            [&m.agent],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, String>(5)?,
                ))
            },
        )
        .optional()
        .map_err(|_| 503u16)?
        .ok_or(403u16)?;
    if !bool::from(key.as_bytes().ct_eq(token.as_bytes())) || !repos.contains(&repo) {
        return Err(403);
    }
    if m.op == "revision" && m.report.is_none() && m.revision.is_none() {
        return Ok(ack(rev));
    }
    if m.revision != Some(rev) {
        return Err(409);
    }
    // Commit reports and permission deltas together, including short-lived grants
    // between two dashboard refreshes.
    let tx = db.unchecked_transaction().map_err(|_| 503u16)?;
    let id = &m.agent;
    let mut next = rev;
    let audit = |report: &Report| {
        let mut items: Vec<Value> = serde_json::from_str(&history).unwrap_or_default();
        items.insert(0,json!({"at":t,"action":report.state,"touches":report.touches,
            "read":report.access.read,"write":report.access.write,"network":report.access.network,"admin":report.access.admin,
            "markers":report.access.markers.len(),"pr":report.pr}));
        items.truncate(24);
        Value::Array(items).to_string()
    };
    let changed=match (m.op.as_str(),m.report){
        ("report",Some(mut report)) if report.valid()=>{
            if report.touches.iter().any(|s|s=="secret"){report.access.markers.insert("Injected secret".into());}
            let raw=serde_json::to_string(&report).map_err(|_|400u16)?;
            next+=1;
            let changed=tx.execute("UPDATE reporters SET seen=?1,updated=?1,report=?2,revision=revision+1,audit=?6
                WHERE id=?3 AND revision=?4 AND secret=?5",params![t,raw,id,rev,key,audit(&report)]).map_err(|_|503u16)?;
            if changed==1{
                drift::report(&tx,id,&report.access,t).map_err(|_|503u16)?;
            }
            Ok(changed)
        }
        ("heartbeat",None)|("finish",None)=>{
            let mut r:Report=serde_json::from_str(previous.as_deref().ok_or(409u16)?).map_err(|_|409u16)?;
            if r.state=="done" || !(0..OFFLINE).contains(&(t-seen)){return Err(409)}
            if m.op=="heartbeat" {
                tx.execute("UPDATE reporters SET seen=max(seen,?1) WHERE id=?2 AND revision=?3 AND secret=?4",params![t,id,rev,key])
            } else {
                r.state="done".into();r.request.clear();r.progress=Some(100);
                next+=1;
                r.touches.clear();
                tx.execute("UPDATE reporters SET seen=?1,updated=?1,report=?2,revision=revision+1,audit=?6 WHERE id=?3 AND revision=?4 AND secret=?5",
                    params![t,serde_json::to_string(&r).map_err(|_|400u16)?,id,rev,key,audit(&r)])
            }
        }
        _=>return Err(400),
    }.map_err(|_|503u16)?;
    if changed != 1 {
        return Err(409);
    }
    tx.commit().map_err(|_| 503u16)?;
    Ok(ack(next))
}
fn enroll(
    db: &mut Connection,
    dir: &Path,
    id: &str,
    args: &[String],
    repos: &[String],
) -> Result<PathBuf, String> {
    let mut options = std::collections::HashMap::new();
    for pair in args.chunks(2) {
        if pair.len() != 2
            || !matches!(
                pair[0].as_str(),
                "--repo" | "--node" | "--provider" | "--location"
            )
            || options.insert(pair[0].as_str(), pair[1].as_str()).is_some()
        {
            return Err(USAGE.into());
        }
    }
    let repo = *options.get("--repo").ok_or(USAGE)?;
    let node = *options.get("--node").ok_or(USAGE)?;
    let provider = *options.get("--provider").ok_or(USAGE)?;
    let location = *options.get("--location").ok_or(USAGE)?;
    if !label(id)
        || !label(node)
        || !label(provider)
        || !matches!(location, "local" | "remote" | "cloud")
    {
        return Err("Use short machine, agent and provider names with letters, numbers, dots, hyphens or underscores. Choose local, remote or cloud.".into());
    }
    if !valid_repo(repo) || !repos.iter().any(|r| r == repo) {
        return Err("Choose a repository monitored by this collector.".into());
    }
    let mut key = [0u8; 32];
    getrandom::fill(&mut key).map_err(|_| "OS random source unavailable")?;
    let secret = URL_SAFE_NO_PAD.encode(key);
    let mut suffix = [0u8; 8];
    getrandom::fill(&mut suffix).map_err(|_| "OS random source unavailable")?;
    let path = dir.join(format!(
        "agent-{id}-{}.json",
        URL_SAFE_NO_PAD.encode(suffix)
    ));
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|_| "Registry busy")?;
    let n: usize = tx
        .query_row("SELECT count(*) FROM reporters", [], |r| r.get(0))
        .map_err(|_| "Registry unavailable")?;
    if n >= CAP {
        return Err("Registry full. Revoke unused profiles first.".into());
    }
    tx.execute(
        "INSERT INTO reporters(id,repo,node,provider,location,secret) VALUES(?,?,?,?,?,?)",
        params![id, repo, node, provider, location, secret],
    )
    .map_err(|_| "Cannot enroll. Check for a duplicate agent ID.")?;
    let payload = json!({"schema":1,"agent":id,"repo":repo,"token":secret});
    let mut file = fs::File::create_new(&path).map_err(|_| "Cannot create private profile")?;
    file.write_all(payload.to_string().as_bytes())
        .and_then(|_| file.sync_all())
        .map_err(|_| "Cannot write profile. Enrollment cancelled.")?;
    tx.commit()
        .map_err(|_| "Cannot commit enrollment. Discard the unused profile.")?;
    Ok(path)
}
pub(crate) fn cli(args: &[String]) -> Result<(), String> {
    if args.is_empty() || args == ["--help"] {
        println!("{USAGE}");
        return Ok(());
    }
    match args[0].as_str() {
        "guard" => return gate::configure(&args[1..]),
        "drift" => return drift::cli(&args[1..]),
        "preflight" => return preflight::cli(&args[1..]),
        "list" if args.len() == 1 || args[1..] == ["--json"] => {
            let raw = crate::dashboard::get("/api/agents")?;
            let v: Value =
                serde_json::from_str(&raw).map_err(|_| "Start the v0.13 collector first.")?;
            let rows = v["agents"]
                .as_array()
                .ok_or("Waiting for registry snapshot")?;
            if args.len() > 1 {
                println!("{raw}");
                return Ok(());
            }
            println!(
                "Agents · {} tracked · {} fresh reports · {} observed locally",
                rows.len(),
                v["counts"]["fresh"],
                v["counts"]["observed"]
            );
            if let Some(w) = v["warning"].as_str().filter(|s| !s.is_empty()) {
                println!("{}", safe(w))
            }
            for row in rows {
                let text = |key: &str| safe(row[key].as_str().unwrap_or(""));
                println!(
                    "{:18} {:12} {:12} {}  {}  {}",
                    text("id"),
                    text("health"),
                    text("state"),
                    text("node"),
                    text("repo"),
                    text("objective")
                );
            }
        }
        "incidents" if args.len() == 1 || args[1..] == ["--json"] => {
            let raw = crate::dashboard::get("/api/attention")?;
            let inbox: Value = serde_json::from_str(&raw).map_err(|_| "Unreadable inbox")?;
            let rows = inbox["incidents"]
                .as_array()
                .ok_or("Waiting for a v0.36 collector")?;
            if args.len() > 1 {
                println!(
                    "{}",
                    json!({"schema":1,"stale":inbox["stale"],"github_at":inbox["github_at"],
                    "persistent":inbox["incident_history_persistent"],"limited":inbox["incidents_limited"],"incidents":rows})
                );
            } else {
                println!("{} incidents · past 7 days", rows.len());
                for r in rows {
                    let label = |k: &str| safe(r[k].as_str().unwrap_or_default());
                    println!(
                        "{} · {} · {} / {} · {} jobs · {} PRs · {} · {} verified / {} candidates / {} same SHA",
                        label("id"),
                        label("repo"),
                        label("title"),
                        label("job"),
                        r["jobs"],
                        r["prs"],
                        label("state"),r["resolutions"]["verified"],r["resolutions"]["candidates"],r["resolutions"]["retries"]
                    );
                }
            }
        }
        "cases" if args.len() == 1 || args[1..] == ["--json"] => {
            let raw = crate::dashboard::get("/api/attention")?;
            let inbox: Value = serde_json::from_str(&raw).map_err(|_| "Unreadable inbox")?;
            let mut v = inbox["investigations"].clone();
            if !v["cases"].is_array() {
                return Err("Waiting for a v0.33 collector".into());
            }
            v["stale"] = inbox["stale"].clone();
            v["github_at"] = inbox["github_at"].clone();
            if args.len() > 1 {
                println!("{v}");
                return Ok(());
            }
            if v["stale"] != false || v["available"] != true {
                println!("Ownership or GitHub data unavailable. Verify before investigating.");
            }
            let rows = v["cases"].as_array().unwrap();
            println!("{} open CI investigations", rows.len());
            for r in rows {
                let label = if r["fresh"] != true || v["available"] != true {
                    "Check freshness"
                } else {
                    "Unclaimed"
                };
                println!(
                    "{} · {} / {} · {} · {}",
                    safe(r["repo"].as_str().unwrap_or("")),
                    r["run_id"],
                    r["attempt"],
                    safe(r["owner"]["agent"].as_str().unwrap_or(label)),
                    safe(r["finding"].as_str().unwrap_or("Pending"))
                );
            }
        }
        "enroll" if args.len() >= 2 => {
            let raw = crate::dashboard::get("/api/agents")?;
            let v: Value =
                serde_json::from_str(&raw).map_err(|_| "Start the v0.13 collector first.")?;
            let repos: Vec<String> = serde_json::from_value(v["repos"].clone())
                .map_err(|_| "Missing configured repos")?;
            let dir = folder()?;
            let mut db = open(&dir).map_err(|_| "Registry unavailable")?;
            let path = enroll(&mut db, &dir, &args[1], &args[2..], &repos)?;
            println!(
                "Enrolled {}. Private profile saved at {}\nKeep this file out of Git and chat.",
                args[1],
                path.display()
            )
        }
        "ci" if args.len() == 3
            && label(&args[1])
            && matches!(args[2].as_str(), "enable" | "disable") =>
        {
            let db = open(&folder()?).map_err(|_| "Registry unavailable")?;
            claims::configure(&db, &args[1], args[2] == "enable")?;
            println!("Investigation access updated for {}", args[1]);
        }
        "revoke" if args.len() == 2 && label(&args[1]) => {
            let db = open(&folder()?).map_err(|_| "Registry unavailable")?;
            if db
                .execute("DELETE FROM reporters WHERE id=?", [&args[1]])
                .map_err(|_| "Registry busy")?
                != 1
            {
                return Err("Unknown agent".into());
            }
            println!("Revoked {}. Existing profile copies are invalid.", args[1])
        }
        _ => return Err(USAGE.into()),
    }
    Ok(())
}
