//! Opt-in, future-only private PR reports. Runs inside the sole loopback collector.
//! No repository-supplied template, credentials, raw logs or generated text are sent.
mod compose;
mod publisher;
#[cfg(test)]
mod tests;

use crate::{
    commands::Remote,
    github::Client,
    investigation::{rows, sha},
    model::{now, valid_repo},
};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

type Result<T> = std::result::Result<T, &'static str>;
const DB: &str = "PR report history unavailable";
const CHECK: &str = "Could not verify the GitHub identity, PR or workflow. No new comment sent.";
const UNCONFIRMED: &str = "Write unconfirmed. Check the PR. Automatic reposting is paused.";
const CHANGED: &str = "Comment edited, missing or ambiguous. Automatic updates paused.";
const SKIP: &str = "Run has changed, is incomplete or is no longer the latest failure.";
fn n(v: &Value, k: &str) -> u64 {
    v[k].as_u64().unwrap_or(0)
}
fn txt<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Policy {
    repo: String,
    repo_id: u64,
    sender: u64,
    since: i64,
}
fn init(c: Connection) -> Result<Connection> {
    c.busy_timeout(Duration::from_secs(3)).map_err(|_| DB)?;
    c.execute_batch("PRAGMA trusted_schema=OFF;
        CREATE TABLE IF NOT EXISTS policies(repo TEXT PRIMARY KEY,repo_id INTEGER NOT NULL,sender INTEGER NOT NULL,since INTEGER NOT NULL);
        CREATE TABLE IF NOT EXISTS receipts(repo TEXT,pr INTEGER,value TEXT NOT NULL, PRIMARY KEY(repo,pr));
        CREATE TABLE IF NOT EXISTS events(repo TEXT,pr INTEGER,at INTEGER,note TEXT, PRIMARY KEY(repo,pr));").map_err(|_|DB)?;
    Ok(c)
}
fn open() -> Result<Connection> {
    let dir = PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or(DB)?).join("STQueue");
    std::fs::create_dir_all(&dir).map_err(|_| DB)?;
    init(Connection::open(dir.join("pr-reports.sqlite3")).map_err(|_| DB)?)
}
fn policies(db: &Connection) -> Result<Vec<Policy>> {
    let mut q = db
        .prepare("SELECT repo,repo_id,sender,since FROM policies ORDER BY repo")
        .map_err(|_| DB)?;
    let iter = q
        .query_map([], |r| {
            Ok(Policy {
                repo: r.get(0)?,
                repo_id: r.get(1)?,
                sender: r.get(2)?,
                since: r.get(3)?,
            })
        })
        .map_err(|_| DB)?;
    iter.collect::<rusqlite::Result<_>>().map_err(|_| DB)
}
fn event(db: &Connection, repo: &str, pr: u64, note: &str) -> Result<()> {
    db.execute(
        "INSERT OR REPLACE INTO events VALUES(?,?,?,?)",
        params![repo, pr, now(), note],
    )
    .map_err(|_| DB)?;
    Ok(())
}
fn status(db: &Connection) -> Result<Value> {
    let mut stmt=db.prepare("SELECT e.repo,e.pr,e.at,e.note,json_extract(r.value,'$.comment'),json_extract(r.value,'$.head') FROM events e LEFT JOIN receipts r ON e.repo=r.repo AND e.pr=r.pr ORDER BY e.at DESC LIMIT 60").map_err(|_|DB)?;
    let items=stmt.query_map([],|r|Ok(json!({"repo":r.get::<_,String>(0)?,"pr":r.get::<_,u64>(1)?,"at":r.get::<_,i64>(2)?,"note":r.get::<_,String>(3)?,"comment":r.get::<_,Option<u64>>(4)?,"head":r.get::<_,Option<String>>(5)?}))).map_err(|_|DB)?
       .collect::<rusqlite::Result<Vec<_>>>().map_err(|_|DB)?;
    Ok(json!({"enabled":policies(db)?,"recent":items}))
}
fn identify(api: &impl Remote, s: &Value, repo: &str) -> Result<Policy> {
    if !valid_repo(repo) || !rows(&s["repos"]).iter().any(|r| r == repo) {
        return Err("Choose a monitored repository.");
    }
    let meta = api.read(&format!("repos/{repo}")).map_err(|_| CHECK)?;
    let user = api.read("user").map_err(|_| CHECK)?;
    if meta["full_name"] != repo
        || meta["private"] != true
        || meta["archived"] != false
        || n(&meta, "id") == 0
        || n(&user, "id") == 0
    {
        return Err("Only active private repositories with a verified identity are supported.");
    }
    Ok(Policy {
        repo: repo.into(),
        repo_id: n(&meta, "id"),
        sender: n(&user, "id"),
        since: now(),
    })
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields, tag = "action", rename_all = "lowercase")]
enum Request {
    Enable { repo: String },
    Disable { repo: String },
    Preview { repo: String, pr: u64 },
}
fn change(db: &Connection, api: &impl publisher::Api, s: &Value, req: Request) -> Result<Value> {
    match req {
        Request::Disable { repo } => {
            db.execute("DELETE FROM policies WHERE repo=?1", [&repo])
                .map_err(|_| DB)?;
            Ok(json!({"enabled":false,"repo":repo}))
        }
        Request::Enable { repo } => {
            let p = identify(api, s, &repo)?;
            if let Some(existing) = policies(db)?.into_iter().find(|v| v.repo == repo) {
                if existing.sender != p.sender || existing.repo_id != p.repo_id {
                    return Err("Disable the previous identity before opting in again.");
                }
                return Ok(json!({"enabled":true,"policy":existing}));
            }
            db.execute(
                "INSERT INTO policies VALUES(?,?,?,?)",
                params![repo, p.repo_id, p.sender, p.since],
            )
            .map_err(|_| DB)?;
            Ok(json!({"enabled":true,"policy":p}))
        }
        Request::Preview { repo, pr } => {
            let mut p = identify(api, s, &repo)?;
            p.since = 0;
            let batch = compose::groups(s, &p, now())
                .remove(&pr)
                .ok_or("No current, supported failure for this PR.")?;
            let body = compose::render(api, s, &p, &batch)?;
            publisher::verify(api, &p, &batch)?;
            Ok(json!({"preview":body,"posted":false}))
        }
    }
}
pub(crate) fn handle(raw: &[u8], status: &[u8], api: &Client) -> Value {
    let run = || {
        let req = serde_json::from_slice(raw).map_err(|_| "Invalid reporting request")?;
        let s = serde_json::from_slice(status).map_err(|_| "Waiting for the collector")?;
        change(&open()?, api, &s, req)
    };
    run().unwrap_or_else(|e| json!({"error":e}))
}

#[derive(Default)]
struct Feed {
    current: Option<Arc<Vec<u8>>>,
    view: Value,
}
#[derive(Clone, Default)]
pub(crate) struct Service(Arc<Mutex<Feed>>);
impl Service {
    pub(crate) fn start(api: Client) -> Self {
        let service = Self::default();
        let weak = Arc::downgrade(&service.0);
        std::thread::spawn(move || {
            let mut retry = BTreeMap::new();
            while let Some(feed) = weak.upgrade() {
                let mut read = || -> Result<Value> {
                    let db = open()?;
                    let current = feed.lock().unwrap().current.clone();
                    if !api.cooling_down() {
                        let settings = policies(&db)?;
                        if let Some(bytes) = current.filter(|_| !settings.is_empty()) {
                            let s: Value = serde_json::from_slice(&bytes)
                                .map_err(|_| "Waiting for the collector")?;
                            publisher::tick(&db, &api, &s, &settings, &mut retry)?;
                        }
                    }
                    status(&db)
                };
                let view = read().unwrap_or_else(|e| json!({"error":e}));
                feed.lock().unwrap().view = view;
                drop(feed);
                std::thread::sleep(Duration::from_secs(15));
            }
        });
        service
    }
    pub(crate) fn snapshot(&self, s: &Value) -> Value {
        let mut out = self.0.lock().unwrap().view.clone();
        for key in ["enabled", "recent"] {
            if let Some(rows_out) = out[key].as_array_mut() {
                rows_out.retain(|p| rows(&s["repos"]).contains(&p["repo"]));
            }
        }
        out
    }
    pub(crate) fn observe(&self, bytes: Arc<Vec<u8>>) {
        self.0.lock().unwrap().current = Some(bytes);
    }
}

pub(crate) fn cli(args: &[String]) -> std::result::Result<(), String> {
    let usage="stq reports status [--json]\nstq reports preview OWNER/REPO PR\nstq reports enable OWNER/REPO     Post future failures to private same-repository PRs using the signed-in GitHub account\nstq reports disable OWNER/REPO";
    let op = args.first().map(String::as_str).unwrap_or("status");
    if op == "--help" {
        println!("{usage}");
        return Ok(());
    }
    let db = open()?;
    if op == "status" && (args.len() <= 1 || args[1..] == ["--json"]) {
        let data = status(&db)?;
        if args.len() == 2 {
            println!("{data}");
            return Ok(());
        }
        println!("{} repositories enabled", rows(&data["enabled"]).len());
        for p in rows(&data["enabled"]) {
            println!("{} · new failures since {}", txt(p, "repo"), p["since"])
        }
        for e in rows(&data["recent"]).iter().take(10) {
            println!("{} #{} · {}", txt(e, "repo"), e["pr"], txt(e, "note"))
        }
        return Ok(());
    }
    let repo = args
        .get(1)
        .filter(|s| valid_repo(s))
        .ok_or(usage)?
        .to_owned();
    let req = match (op, args.len()) {
        ("enable", 2) => Request::Enable { repo },
        ("disable", 2) => Request::Disable { repo },
        ("preview", 3) => Request::Preview {
            repo,
            pr: args[2].parse().map_err(|_| usage)?,
        },
        _ => return Err(usage.into()),
    };
    let s = if op == "disable" {
        Value::Null
    } else {
        serde_json::from_str(&crate::dashboard::get("/api/status")?)
            .map_err(|_| "Collector unavailable")?
    };
    let v = change(&db, &Client::default(), &s, req)?;
    if let Some(body) = v["preview"].as_str() {
        println!("{body}")
    } else {
        println!("{v}")
    }
    Ok(())
}
