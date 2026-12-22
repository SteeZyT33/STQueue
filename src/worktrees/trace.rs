//! Conflict evidence. Persist only bounded metadata, never whole patches or checkout locations.
use super::*;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::{thread, time::Duration};
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Port {
    role: String,
    name: String,
    file: String,
    line: u32,
    value: String,
}
impl Port {
    pub(super) fn new(role: &str, name: &str, path: &str, line: u32, value: &str) -> Self {
        Self {
            role: role.into(),
            name: safe(name),
            file: safe(path),
            line,
            value: safe(value),
        }
    }
    pub(super) fn decision(d: &Decision) -> Self {
        Self::new(
            &d.op,
            &d.key,
            if d.evidence.starts_with(REGISTRY) {
                &d.evidence
            } else {
                ""
            },
            0,
            &d.value,
        )
    }
    fn parse(s: &str) -> Option<Self> {
        let (loc, func) = s.rsplit_once('#')?;
        let (path, n) = loc.rsplit_once(':')?;
        let line = n.parse::<u32>().ok()?;
        if !ident(func) || line == 0 || file(path).as_deref() != Some(path) {
            return None;
        }
        Some(Self::new("Reviewed", func, path, line, ""))
    }
}
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Edge {
    kind: String,
    subject: String,
    left: Port,
    right: Port,
    paths: Vec<String>,
}
impl Edge {
    pub(super) fn new(kind: &str, subject: &str, left: Port, right: Port) -> Self {
        Self {
            kind: kind.into(),
            subject: safe(subject),
            left,
            right,
            paths: vec![],
        }
    }
    pub(super) fn reverse_if(mut self, reverse: bool) -> Self {
        if reverse {
            std::mem::swap(&mut self.left, &mut self.right)
        }
        self
    }
    pub(super) fn paths(_a: &Task, b: &Task, common: &[&String]) -> Self {
        let p = common[0];
        let q = b.paths.iter().find(|s| overlaps(p, s)).unwrap_or(p);
        let mut e = Self::new(
            "Shared path",
            &format!("{} shared", common.len()),
            Port::new("Touches", p.rsplit('/').next().unwrap_or(p), p, 0, ""),
            Port::new("Touches", q.rsplit('/').next().unwrap_or(q), q, 0, ""),
        );
        e.paths = common.iter().take(60).map(|s| safe(s)).collect();
        e
    }
}
#[derive(Debug)]
pub(super) struct Risk {
    pr: u64,
    ours: String,
    theirs: String,
    pub(super) left: Port,
    pub(super) right: Port,
    pub(super) why: String,
    pub(super) next: String,
}
impl Risk {
    pub(super) fn parse(s: &str) -> Option<Self> {
        if s.len() > 1600 {
            return None;
        }
        let mut pieces = s
            .trim()
            .strip_prefix("STQ RISK #")?
            .split('|')
            .map(str::trim);
        let mut head = pieces.next()?.split_whitespace();
        let pr = head.next()?.parse::<u64>().ok()?;
        let mut sha = || {
            head.next()
                .filter(|s| s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit()))
                .map(str::to_lowercase)
        };
        let ours = sha()?;
        let theirs = sha()?;
        let left = Port::parse(pieces.next()?)?;
        let right = Port::parse(pieces.next()?)?;
        let why = safe(pieces.next()?);
        let next = safe(pieces.next()?);
        if head.next().is_some() || pieces.next().is_some() || why.is_empty() || next.is_empty() {
            return None;
        }
        Some(Self {
            pr,
            ours,
            theirs,
            left,
            right,
            why,
            next,
        })
    }
    pub(super) fn matches(&self, owner: &Task, other: &Task) -> bool {
        owner.local_repo
            && other.local_repo
            && other.pr == Some(self.pr)
            && owner.sha == self.ours
            && other.sha == self.theirs
            && owner.patched.contains(&self.left.file)
            && other.patched.contains(&self.right.file)
    }
}
#[derive(Default)]
pub(super) struct Cursor {
    old: u32,
    new: u32,
    pub(super) caller: Option<String>,
}
impl Cursor {
    pub(super) fn advance(&mut self, line: &str) -> u32 {
        if let Some(rest) = line.strip_prefix("@@ -") {
            let mut p = rest.split_whitespace();
            let n = |s: Option<&str>| {
                s.and_then(|v| {
                    v.trim_start_matches('+')
                        .split(',')
                        .next()?
                        .parse::<u32>()
                        .ok()
                })
                .unwrap_or(0)
            };
            self.old = n(p.next());
            self.new = n(p.next());
            self.caller = rest
                .split_once("@@")
                .and_then(|(_, s)| symbol(s))
                .map(String::from);
            return 0;
        }
        if line.starts_with("+++") || line.starts_with("---") {
            return 0;
        }
        let pos = if line.starts_with('-') {
            self.old
        } else {
            self.new
        };
        if line.starts_with([' ', '-']) && self.old > 0 {
            self.old = self.old.saturating_add(1)
        }
        if line.starts_with([' ', '+']) {
            if self.new > 0 {
                self.new = self.new.saturating_add(1)
            }
            if let Some(f) = symbol(&line[1..]) {
                self.caller = Some(f.into())
            }
        }
        pos
    }
}

fn phone(r: &Report) -> Value {
    // Explicit allowlist. No checkout path, full patch, ownership paths or mutation ticket.
    let clean = |text: &str| {
        if text.contains(":\\")
            || text.contains(":/")
            || text.contains("/home/")
            || text.contains("/Users/")
        {
            return "Details on PC".to_string();
        }
        let mut display: String = safe(text).chars().take(520).collect();
        if text.chars().nth(520).is_some() {
            display.push('…')
        }
        display
    };
    let tasks:Vec<_>=r.tasks.iter().filter(|t|t.worktree.is_some()).chain(r.tasks.iter().filter(|t|t.worktree.is_none())).take(80).map(|t|{
        let a=json!(t.assignment);
        json!({"branch":t.branch,"pr":t.pr,"rev":t.sha,"sha":t.sha.chars().take(8).collect::<String>(),"name":clean(&t.name),
            "local":t.worktree.is_some(),"known":t.tracking.is_some(),"edits":t.uncommitted,"checkout":t.checkout,
            "author":clean(&t.author),
            "areas":t.paths.iter().filter_map(|f|f.split_once('/').map(|(dir,_)|dir))
                .filter(|dir|!dir.starts_with('.')&&dir.len()<52&&dir.bytes().all(|b|b.is_ascii_alphanumeric()||b"_-".contains(&b)))
                .collect::<std::collections::BTreeSet<_>>().into_iter().take(5).collect::<Vec<_>>(),
            "request":t.request.as_ref().map(|q|json!({"question":clean(&q.question),"suggestion":clean(&q.suggestion),"dependency":q.dependency})),
            "updated":t.updated,"owner":clean(&t.owner),"agent":clean(a["agent"].as_str().unwrap_or("")),
            "at":a["at"],"count":t.paths.len()})
    }).collect();
    let flags: Vec<_> = r
        .flags
        .iter()
        .take(60)
        .map(|f| {
            let mut why = f.why.clone();
            for id in [&f.left, &f.right] {
                if let Some((number, _)) = id.split_once(' ') {
                    if number.starts_with('#') {
                        why = why.replace(id, number)
                    }
                }
            }
            json!({"level":f.level,"left":f.left,"right":f.right,"why":clean(&why),
            "next":clean(&f.next),"from":clean(&f.edge.left.name),"to":clean(&f.edge.right.name)})
        })
        .collect();
    json!({"repo":r.repo,"checked":r.checked,"partial":!r.warnings.is_empty()||tasks.len()<r.tasks.len()||flags.len()<r.flags.len(),"tasks":tasks,"flags":flags})
}
fn report_json(r: &Report) -> Value {
    let mut refs = BTreeMap::new();
    for t in &r.tasks {
        refs.insert(
            t.label(),
            json!({"pr":t.pr,"sha":t.sha,"branch":t.branch,"title":t.name,
            "changed":t.uncommitted>0,"minimums":t.minimums,"local":t.worktree.is_some()}),
        );
    }
    let warnings: Vec<_> = r
        .warnings
        .iter()
        .map(|w| {
            r.tasks
                .iter()
                .filter_map(|t| t.worktree.as_deref())
                .fold(w.clone(), |s, p| {
                    s.replace(p, "local checkout")
                        .replace(&p.replace('/', "\\"), "local checkout")
                })
        })
        .collect();
    let mut output = json!({"repo":r.repo,"refs":refs,"warnings":warnings,"flags":[],
        "trees":r.tasks.iter().filter(|t|t.worktree.is_some()).count(),
        "prs":r.tasks.iter().filter(|t|t.pr.is_some()).count()});
    let mut bytes = 0;
    for f in &r.flags {
        let row = json!(f);
        bytes += row.to_string().len();
        if bytes > 650000 || output["flags"].as_array().unwrap().len() >= 350 {
            output["warnings"]
                .as_array_mut()
                .unwrap()
                .push(json!("Preview limited. Use the CLI for the complete set."));
            break;
        }
        output["flags"].as_array_mut().unwrap().push(row);
    }
    output
}
pub(super) fn open() -> rusqlite::Result<Connection> {
    let p = std::env::var_os("LOCALAPPDATA").ok_or(rusqlite::Error::InvalidPath(PathBuf::new()))?;
    let dir = PathBuf::from(p).join("STQueue");
    std::fs::create_dir_all(&dir).map_err(|_| rusqlite::Error::InvalidPath(dir.clone()))?;
    let db = Connection::open(dir.join("conflicts-v1.sqlite3"))?;
    schema(&db)?;
    Ok(db)
}
fn schema(db: &Connection) -> rusqlite::Result<()> {
    db.busy_timeout(Duration::from_millis(500))?;
    db.execute_batch("CREATE TABLE IF NOT EXISTS snapshots(id INTEGER PRIMARY KEY AUTOINCREMENT, repo TEXT NOT NULL, first INTEGER NOT NULL, last INTEGER NOT NULL, summary TEXT NOT NULL, data TEXT NOT NULL);
    CREATE INDEX IF NOT EXISTS by_repo ON snapshots(repo,id);")?;
    Ok(())
}
fn record(db: &mut Connection, r: &Report) -> rusqlite::Result<()> {
    let data = report_json(r);
    let body = data.to_string();
    let flags = data["flags"].as_array().unwrap();
    let count = |level: &str| flags.iter().filter(|f| f["level"] == level).count();
    let summary =
        json!({"conflicts":count("conflict"),"reviews":count("review"),"overlaps":count("overlap"),
        "partial":data["warnings"].as_array().is_some_and(|w|!w.is_empty())})
        .to_string();
    let tx = db.transaction()?;
    let latest = tx
        .query_row(
            "SELECT id,data,last FROM snapshots WHERE repo=? ORDER BY id DESC LIMIT 1",
            [&r.repo],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            },
        )
        .optional()?;
    if latest
        .as_ref()
        .is_some_and(|(_, _, last)| *last > r.checked)
    {
        return Ok(());
    }
    if let Some((id, _, _)) = latest.filter(|(_, d, _)| d == &body) {
        tx.execute(
            "UPDATE snapshots SET last=? WHERE id=?",
            params![r.checked, id],
        )?;
    } else {
        tx.execute(
            "INSERT INTO snapshots(repo,first,last,summary,data) VALUES(?,?,?,?,?)",
            params![r.repo, r.checked, r.checked, summary, body],
        )?;
    }
    tx.execute("DELETE FROM snapshots WHERE repo=?1 AND id NOT IN (SELECT id FROM snapshots WHERE repo=?1 ORDER BY id DESC LIMIT 48)",[&r.repo])?;
    tx.commit()
}
fn select(db: &Connection, repos: &[String], id: Option<i64>) -> rusqlite::Result<Value> {
    if let Some(id) = id {
        let v = db
            .query_row("SELECT repo,data FROM snapshots WHERE id=?", [id], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .optional()?;
        return Ok(v
            .filter(|(r, _)| repos.contains(r))
            .and_then(|(_, s)| serde_json::from_str(&s).ok())
            .unwrap_or(Value::Null));
    }
    let mut entries = vec![];
    for repo in repos {
        let mut st = db.prepare(
            "SELECT id,first,last,summary FROM snapshots WHERE repo=? ORDER BY id DESC LIMIT 48",
        )?;
        let rows = st.query_map([repo], |row| {
            let mut v =
                serde_json::from_str::<Value>(&row.get::<_, String>(3)?).unwrap_or(json!({}));
            v["repo"] = json!(repo);
            v["id"] = json!(row.get::<_, i64>(0)?);
            v["first"] = json!(row.get::<_, i64>(1)?);
            v["last"] = json!(row.get::<_, i64>(2)?);
            Ok(v)
        })?;
        for row in rows {
            entries.push(row?)
        }
    }
    Ok(json!({"repos":repos,"snapshots":entries}))
}

#[derive(Clone, Default)]
pub(crate) struct Collector {
    repos: crate::repositories::Scope,
    control: manage::Manager,
    wake: Option<std::sync::mpsc::SyncSender<()>>,
    requested: Arc<Mutex<i64>>,
    mobile: Arc<Mutex<BTreeMap<String, Value>>>,
    current: Arc<Mutex<BTreeMap<String, Vec<u8>>>>,
}
impl Collector {
    pub(crate) fn start(repos: crate::repositories::Scope, api: Client) -> Self {
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let store = Self {
            wake: Some(tx),
            repos,
            ..Default::default()
        };
        let cache = store.clone();
        thread::spawn(move || loop {
            for repo in &cache.repos.get() {
                let mut r = scan(&api, repo.clone(), None);
                if open().and_then(|mut db| record(&mut db, &r)).is_err() {
                    r.warnings
                        .push("Could not save local conflict history".into());
                }
                if let Ok(blob) = serde_json::to_vec(&r) {
                    cache.mobile.lock().unwrap().insert(repo.clone(), phone(&r));
                    cache.current.lock().unwrap().insert(repo.clone(), blob);
                }
            }
            let _ = rx.recv_timeout(Duration::from_secs(300));
        });
        store
    }
    pub(crate) fn added(&self) {
        if let Some(w) = &self.wake {
            let _ = w.try_send(());
        }
    }
    pub(crate) fn phone(&self) -> Value {
        Value::Array(self.mobile.lock().unwrap().values().cloned().collect())
    }
    pub(crate) fn has_pr(&self, repo: &str, pr: u64, sha: &str) -> bool {
        serde_json::from_slice::<Value>(&self.query(&format!("/api/worktrees/{repo}"))).is_ok_and(
            |r| {
                r["tasks"]
                    .as_array()
                    .is_some_and(|tasks| tasks.iter().any(|t| t["pr"] == pr && t["sha"] == sha))
            },
        )
    }
    #[cfg(test)]
    pub(crate) fn holding(repo: &str, report: &Value) -> Self {
        let c = Self::default();
        c.current
            .lock()
            .unwrap()
            .insert(repo.into(), report.to_string().into_bytes());
        c
    }
    pub(crate) fn preflight_path(&self, repo: &str, branch: &str, rev: &str) -> Option<PathBuf> {
        if !self.repos.get().iter().any(|s| s == repo) || branch.is_empty() || rev.is_empty() {
            return None;
        }
        let report: Report =
            serde_json::from_slice(&self.query(&format!("/api/worktrees/{repo}"))).ok()?;
        if report.repo != repo
            || !(0..=600).contains(&crate::model::now().saturating_sub(report.checked))
        {
            return None;
        }
        let mut found = report
            .tasks
            .iter()
            .filter(|t| t.branch == branch && t.sha == rev && t.tracking.is_some());
        let path = PathBuf::from(found.next()?.worktree.as_ref()?);
        (found.next().is_none() && path.is_absolute()).then_some(path)
    }
    pub(crate) fn action(&self, raw: &[u8], api: &Client) -> Value {
        if serde_json::from_slice::<Value>(raw).is_ok_and(|v| v == json!({"action":"rescan"})) {
            let mut last = self.requested.lock().unwrap();
            let now = crate::model::now();
            if now - *last < 30 {
                return json!({"error":"A scan was just requested. Allow 30 seconds between scans."});
            }
            *last = now;
            if let Some(w) = &self.wake {
                let _ = w.try_send(());
            }
            return json!({"scanning":true});
        }
        match self.control.post(raw, api, &self.repos.get()) {
            Ok(v) => {
                if v["done"] == true {
                    if let Some(w) = &self.wake {
                        let _ = w.try_send(());
                    }
                }
                v
            }
            Err(e) => json!({"error":e}),
        }
    }
    pub(crate) fn query(&self, path: &str) -> Vec<u8> {
        if let Some(repo) = path.strip_prefix("/api/worktrees/") {
            return self
                .current
                .lock()
                .unwrap()
                .get(repo)
                .cloned()
                .unwrap_or_else(|| b"null".to_vec());
        }
        let id = if path == "/api/conflicts" {
            None
        } else {
            let Some(id) = path
                .strip_prefix("/api/conflicts/")
                .and_then(|s| s.parse::<i64>().ok())
            else {
                return b"null".to_vec();
            };
            Some(id)
        };
        let result = open()
            .and_then(|db| select(&db, &self.repos.get(), id))
            .unwrap_or_else(|_| json!({"error":"Local conflict history unavailable"}));
        serde_json::to_vec(&result).unwrap_or_default()
    }
}
pub(super) fn viewer_snapshot(api: &Client, repo: &str, force: bool) -> Report {
    if !force {
        for _ in 0..24 {
            let Ok(raw) = crate::dashboard::get(&format!("/api/worktrees/{repo}")) else {
                break;
            };
            if let Ok(r) = serde_json::from_str::<Report>(&raw) {
                if r.repo == repo && crate::model::now() - r.checked < 360 {
                    return r;
                }
                break;
            }
            if raw != "null" {
                break;
            }
            thread::sleep(Duration::from_millis(750));
        }
    }
    let mut r = scan(api, repo.to_string(), None);
    if open().and_then(|mut db| record(&mut db, &r)).is_err() {
        r.warnings.push("Could not save conflict history".into())
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mobile_has_no_checkout_locations_or_working_files() {
        let task = Task {
            branch: "test".into(),
            worktree: Some("C:/private/live/checkout".into()),
            tracking: Some("local-only".into()),
            paths: BTreeSet::from(["secret-notes".to_string()]),
            ..Default::default()
        };
        let r = Report {
            tasks: vec![task],
            warnings: vec!["private detail".into()],
            ..Default::default()
        };
        let v = phone(&r);
        assert_eq!(v["partial"], true);
        assert_eq!(v["tasks"][0]["local"], true);
        for secret in ["C:/", "private", "local-only", "secret-notes"] {
            assert!(!v.to_string().contains(secret))
        }
    }
    fn branches() -> (Task, Task) {
        let a = Task {
            pr: Some(2),
            sha: "a".repeat(40),
            branch: "drop-profile".into(),
            local_repo: true,
            ..Task::default()
        };
        let b = Task {
            pr: Some(3),
            sha: "b".repeat(40),
            branch: "checkout".into(),
            local_repo: true,
            ..Task::default()
        };
        (a, b)
    }
    #[test]
    fn line_numbers_and_direction_survive_reversed_order() {
        let (mut a, mut b) = branches();
        a.patch(
            "profile.py",
            "@@ -30,4 +30,2 @@\n # account layer\n-def load_profile(account):\n-    return account",
        );
        b.patch("checkout.py","@@ -60,1 +83,2 @@ def checkout_member(account):\n # use the stored account\n+    return load_profile(account)");
        let mut r = Report {
            tasks: vec![b, a],
            ..Report::default()
        };
        r.finish();
        let result = report_json(&r);
        let e = &result["flags"][0]["edge"];
        assert_eq!(e["left"]["name"], "checkout_member");
        assert_eq!(e["left"]["value"], "load_profile");
        assert_eq!(e["left"]["line"], 84);
        assert_eq!(e["right"]["line"], 31);
        assert_eq!(e["right"]["role"], "Removes");
        let cached: Report = serde_json::from_value(json!(&r)).unwrap();
        assert_eq!(cached.flags.len(), 1);
    }
    #[test]
    fn agent_review_requires_matching_revisions_and_touched_files() {
        let (mut a, mut b) = branches();
        let text=format!("STQ RISK #3 {} {} | a.ts:19#emit | b.py:82#consume | count is a string | parse numerically",a.sha,b.sha);
        let risk = Risk::parse(&text).unwrap();
        a.patch("a.ts", "");
        b.note("STQ PATH b.py", "proposal");
        assert!(!risk.matches(&a, &b));
        b.patch("b.py", "");
        assert!(risk.matches(&a, &b));
        assert!(Risk::parse(&text.replace("a.ts", "../a.ts")).is_none());
        assert!(Risk::parse(&text.replace("19#", "0#")).is_none());
        a.risks.push(risk);
        let mut flags = vec![];
        compare(&b, &a, &mut flags);
        assert_eq!(flags[0].edge.left.name, "consume");
        assert_eq!(flags[0].level, "review");
        b.sha = "f".repeat(40);
        flags.clear();
        compare(&b, &a, &mut flags);
        assert!(flags.is_empty());
    }
    #[test]
    fn history_groups_identical_scans_and_scopes_revisions() {
        let mut db = Connection::open_in_memory().unwrap();
        schema(&db).unwrap();
        let (mut a, mut b) = branches();
        a.worktree = Some("C:/private-checkout".into());
        a.note("STQ SET policy=off", "PR");
        b.note("STQ NEED policy=on", "PR");
        let repos = vec![String::from("test/one")];
        let mut r = Report {
            repo: repos[0].clone(),
            warnings: vec!["Git status unavailable in C:/private-checkout".into()],
            tasks: vec![a, b],
            ..Report::default()
        };
        r.finish();
        record(&mut db, &r).unwrap();
        r.checked += 9;
        record(&mut db, &r).unwrap();
        let list = select(&db, &repos, None).unwrap();
        assert_eq!(list["snapshots"].as_array().unwrap().len(), 1);
        assert_eq!(list["snapshots"][0]["conflicts"], 1);
        assert_eq!(list["snapshots"][0]["last"], r.checked);
        let id = list["snapshots"][0]["id"].as_i64().unwrap();
        assert!(select(&db, &["test/other".into()], Some(id))
            .unwrap()
            .is_null());
        let data = select(&db, &repos, Some(id)).unwrap();
        assert!(!data.to_string().contains("private-checkout"));
        assert_eq!(data["flags"][0]["edge"]["left"]["value"], "off");
        for n in 0..50 {
            r.checked += 1;
            r.tasks[0].sha = format!("{n:040x}");
            record(&mut db, &r).unwrap();
        }
        let list = select(&db, &repos, None).unwrap();
        assert_eq!(list["snapshots"].as_array().unwrap().len(), 48);
        assert!(select(&db, &repos, Some(id)).unwrap().is_null());
    }
}
