//! Local change history. Store only controlled labels, times and opaque comparison
//! keys. A comparison reference never authorizes access in an agent runtime.
use super::*;
use std::collections::{BTreeMap, BTreeSet};
use std::hash::{DefaultHasher, Hash, Hasher};

const LIMIT: usize = 32;
type Fields = BTreeMap<String, String>;
const UNKNOWN: &str = "Unknown";
const INDICATORS: &str = "Sensitive indicators";
const RULES: &str = "Folder rules";

// Local equality comparison only. No paths, raw session identifiers or rule hashes
// go into the JSON views.
pub(crate) fn fingerprint(v: impl Hash) -> u64 {
    let mut h = DefaultHasher::new();
    v.hash(&mut h);
    h.finish()
}
#[derive(Default, Serialize, Deserialize, Clone, PartialEq, Eq)]
struct Sample {
    values: Fields,
    folders: Option<u64>,
}
impl Sample {
    fn read(v: &Value, folders: Option<u64>) -> Self {
        let mut values = Fields::new();
        for (key, label) in [
            ("read", "File reads"),
            ("write", "File writes"),
            ("network", "Network"),
            ("admin", "Administrator"),
        ] {
            let val = match v[key].as_str() {
                Some("machine") if key == "write" && v["drive_root"] == true => "Drive root",
                Some("machine") => "System-wide",
                Some("none") => "None",
                Some("workspace") => "Scoped folders",
                Some("restricted") => "Restricted",
                Some("allowed") => "Allowed",
                Some("yes") => "Yes",
                Some("no") => "No",
                _ => UNKNOWN,
            };
            values.insert(label.into(), val.into());
        }
        if v["source"] == "Codex policy" {
            let approval = match v["approval"].as_str() {
                Some("on-request") => "On request",
                Some("untrusted") => "Untrusted",
                Some("on-failure") => "On failure",
                Some("never") => "Never",
                _ => UNKNOWN,
            };
            values.insert("Approval mode".into(), approval.into());
            values.insert(
                "Read-only rules".into(),
                v["read_only_rules"]
                    .as_u64()
                    .unwrap_or_default()
                    .to_string(),
            );
        }
        let tags = v["markers"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|m| match m.as_str() {
                Some(
                    s @ ("Credential configuration"
                    | "Key material"
                    | "Environment file"
                    | "Agent profile"
                    | "Injected secret"),
                ) => Some(s),
                _ => None,
            })
            .collect::<BTreeSet<_>>();
        let markers = if !tags.is_empty() {
            tags.into_iter().collect::<Vec<_>>().join(" · ")
        } else if v["scanned"] == true {
            "None seen".into()
        } else {
            "Unverified".into()
        };
        values.insert(INDICATORS.into(), markers);
        Self { values, folders }
    }
    fn meaningful(&self) -> bool {
        self.values.iter().any(|(k, v)| match k.as_str() {
            "Read-only rules" => v != "0",
            INDICATORS => !matches!(v.as_str(), "None seen" | "Unverified"),
            _ => v != UNKNOWN,
        })
    }
}
#[derive(Serialize, Deserialize, Clone, Debug)]
struct Delta {
    field: String,
    from: String,
    to: String,
    kind: String,
}
impl Delta {
    fn summary(&self) -> String {
        format!("{} · {} → {}", self.field, self.from, self.to)
    }
}
fn direction(field: &str, a: &str, b: &str) -> &'static str {
    if field == INDICATORS {
        return if b.split(" · ").any(|tag| {
            !matches!(tag, "None seen" | "Unverified") && !a.split(" · ").any(|x| x == tag)
        }) {
            "exposure"
        } else {
            "evidence"
        };
    }
    if b == UNKNOWN {
        return "unknown";
    }
    if a == UNKNOWN {
        return "evidence";
    }
    let order = match field {
        "File reads" | "File writes" => {
            &["None", "Scoped folders", "Drive root", "System-wide"][..]
        }
        "Network" => &["Restricted", "Allowed"][..],
        "Administrator" => &["No", "Yes"][..],
        // Counts don't identify which folders are covered. Approval modes are not ordered.
        _ => return "review",
    };
    match (
        order.iter().position(|v| *v == a),
        order.iter().position(|v| *v == b),
    ) {
        (Some(x), Some(y)) if x < y => "expanded",
        (Some(_), Some(_)) => "reduced",
        _ => "review",
    }
}
fn changes(a: &Sample, b: &Sample) -> Vec<Delta> {
    let mut out = Vec::new();
    for (field, to) in &b.values {
        let from = a.values.get(field).map(String::as_str).unwrap_or(UNKNOWN);
        if from != to {
            out.push(Delta {
                field: field.clone(),
                from: from.into(),
                to: to.clone(),
                kind: direction(field, from, to).into(),
            })
        }
    }
    if a.folders.is_some() && b.folders.is_some() && a.folders != b.folders {
        out.push(Delta {
            field: RULES.into(),
            from: "Previous set".into(),
            to: "Different set".into(),
            kind: "review".into(),
        });
    }
    out.sort_by_key(|c| match c.kind.as_str() {
        "expanded" => 0,
        "exposure" => 1,
        "review" => 2,
        "unknown" => 3,
        "reduced" => 4,
        _ => 5,
    });
    out
}
#[derive(Serialize, Deserialize)]
struct Event {
    at: i64,
    kind: String,
    changes: Vec<Delta>,
}
#[derive(Serialize, Deserialize)]
struct Track {
    reference: Sample,
    current: Sample,
    reference_at: i64,
    reviewed: bool,
    events: Vec<Event>,
    count: u64,
    pending: u64,
    alert: String,
    alert_at: i64,
    summary: String,
}
impl Track {
    fn new(current: Sample, t: i64) -> Self {
        Self {
            reference: current.clone(),
            current,
            reference_at: t,
            reviewed: false,
            events: vec![],
            count: 0,
            pending: 0,
            alert: String::new(),
            alert_at: 0,
            summary: String::new(),
        }
    }
    fn push(&mut self, event: Event) {
        self.count += 1;
        self.events.insert(0, event);
        self.events.truncate(LIMIT);
    }
    fn update(&mut self, next: Sample, t: i64) -> bool {
        if next == self.current {
            return false;
        }
        let diff = changes(&self.current, &next);
        self.current = next;
        if diff.is_empty() {
            return false;
        }
        let mut kind = diff[0].kind.clone();
        // A previously unknown value may return above the reviewed scope.
        // Keep the actual transition in the timeline and compare separately.
        let vs_reference = changes(&self.reference, &self.current);
        let issue = diff
            .iter()
            .chain(
                vs_reference
                    .iter()
                    .filter(|r| diff.iter().any(|d| d.field == r.field && d.from == UNKNOWN)),
            )
            .filter(|d| {
                matches!(
                    d.kind.as_str(),
                    "expanded" | "exposure" | "review" | "unknown"
                )
            })
            .min_by_key(|d| priority(&d.kind));
        if let Some(c) = issue {
            if priority(&c.kind) <= priority(&self.alert) {
                self.alert = c.kind.clone();
                self.alert_at = t;
                self.summary = c.summary();
            }
            if priority(&c.kind) < priority(&kind) {
                kind = c.kind.clone()
            }
            self.pending += 1;
        }
        self.push(Event {
            at: t,
            kind,
            changes: diff,
        });
        true
    }
    fn review(&mut self, t: i64) {
        let delta = changes(&self.reference, &self.current);
        self.reference = self.current.clone();
        self.reference_at = t;
        self.reviewed = true;
        self.pending = 0;
        self.alert.clear();
        self.summary.clear();
        self.alert_at = 0;
        self.push(Event {
            at: t,
            kind: "reference".into(),
            changes: delta,
        });
    }
    fn view(&self, version: &str) -> Value {
        json!({"version":version,"reference":self.reference.values,"reference_at":self.reference_at,
         "reviewed":self.reviewed,"current":self.current.values,"changes":changes(&self.reference,&self.current),
         "pending":self.pending,"alert":self.alert,"summary":self.summary,"alert_at":self.alert_at,
         "events":self.events,"count":self.count,"can_review":self.current.meaningful()})
    }
}
fn priority(kind: &str) -> u8 {
    match kind {
        "expanded" => 0,
        "exposure" => 1,
        "review" => 2,
        "unknown" => 3,
        _ => 4,
    }
}

fn decode(raw: &str) -> rusqlite::Result<Track> {
    serde_json::from_str(raw).map_err(|_| rusqlite::Error::InvalidQuery)
}
fn save(db: &Connection, id: &str, track: &Track) -> rusqlite::Result<String> {
    let version: String = db.query_row("SELECT lower(hex(randomblob(16)))", [], |r| r.get(0))?;
    let raw = serde_json::to_string(track).map_err(|_| rusqlite::Error::InvalidQuery)?;
    db.execute(
        "INSERT INTO permission_history(identity,version,data) VALUES(?1,?2,?3)
        ON CONFLICT(identity) DO UPDATE SET version=excluded.version,data=excluded.data",
        params![id, version, raw],
    )?;
    Ok(version)
}
fn load(db: &Connection, id: &str) -> rusqlite::Result<Option<(String, Track)>> {
    db.query_row(
        "SELECT version,data FROM permission_history WHERE identity=?",
        [id],
        |row| Ok((row.get(0)?, decode(&row.get::<_, String>(1)?)?)),
    )
    .optional()
}
fn reporter(id: &str) -> String {
    format!("reporter:{}", id.to_ascii_lowercase())
}
pub(super) fn report(
    db: &Connection,
    id: &str,
    access: &access::Access,
    t: i64,
) -> rusqlite::Result<()> {
    let id = reporter(id);
    let sample = Sample::read(&access.view("Agent report", t), None);
    let track = if let Some((_, mut track)) = load(db, &id)? {
        if !track.update(sample, t) {
            return Ok(());
        }
        track
    } else {
        if !sample.meaningful() {
            return Ok(());
        }
        Track::new(sample, t)
    };
    save(db, &id, &track)?;
    Ok(())
}
pub(super) fn reported(raw: Option<String>, version: Option<String>) -> Value {
    match (raw, version) {
        (Some(raw), Some(version)) => decode(&raw)
            .map(|d| d.view(&version))
            .unwrap_or_else(|_| json!({"error":true})),
        _ => Value::Null,
    }
}
// Bring forward the current reported policy on upgrade. Older sparse audit entries
// cannot establish a reliable comparison point.
pub(super) fn seed(db: &Connection) -> rusqlite::Result<()> {
    let missing = {
        let mut q=db.prepare("SELECT id,report FROM reporters WHERE report IS NOT NULL
            AND NOT EXISTS(SELECT 1 FROM permission_history WHERE identity='reporter:'||lower(reporters.id))")?;
        let rows = q.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for (id, raw) in missing {
        if let Ok(r) = serde_json::from_str::<Report>(&raw) {
            if !r.valid() {
                continue;
            }
            let sample = Sample::read(&r.access.view("Agent report", now()), None);
            if sample.meaningful() {
                let tx = db.unchecked_transaction()?;
                let current: Option<String> = tx
                    .query_row("SELECT report FROM reporters WHERE id=?", [&id], |row| {
                        row.get(0)
                    })
                    .optional()?;
                if current.as_ref() == Some(&raw) && load(&tx, &reporter(&id))?.is_none() {
                    save(&tx, &reporter(&id), &Track::new(sample, now()))?;
                }
                tx.commit()?;
            }
        }
    }
    Ok(())
}

#[derive(Default)]
pub(crate) struct Linked(Option<Connection>);
impl Linked {
    pub(crate) fn attach(
        &mut self,
        key: &str,
        view: &mut Value,
        audit: &mut access::Audit,
        t: i64,
    ) {
        if self.0.is_none() {
            self.0 = folder().ok().and_then(|dir| open(&dir).ok())
        }
        let id = format!("linked:{:016x}", fingerprint(key));
        let state = self.0.as_ref().and_then(|db| {
            if view["available"] != true || view["audit"]["access"]["source"] != "Codex policy" {
                return load(db, &id).ok().map(|d| {
                    d.map_or(Value::Null, |(v, track)| {
                        let mut view = track.view(&v);
                        view["can_review"] = false.into();
                        view
                    })
                });
            }
            let sample = Sample::read(&view["audit"]["access"], audit.scope_tag());
            linked_batch(db, &id, audit.take_intermediate(), sample, t).ok()
        });
        if state.is_none() {
            self.0 = None;
        }
        view["audit"]["drift"] = state.unwrap_or_else(|| json!({"error":true}));
    }
}
#[cfg(test)]
fn linked(db: &Connection, id: &str, sample: Sample, t: i64) -> rusqlite::Result<Value> {
    linked_batch(db, id, vec![], sample, t)
}
fn linked_batch(
    db: &Connection,
    id: &str,
    intermediate: Vec<(Value, Option<u64>)>,
    sample: Sample,
    t: i64,
) -> rusqlite::Result<Value> {
    let tx = db.unchecked_transaction()?;
    let mut state = load(&tx, id)?;
    for (raw, tag) in intermediate {
        let mut next = Sample::read(&raw, tag);
        if let Some((version, track)) = &mut state {
            next.values
                .insert(INDICATORS.into(), track.current.values[INDICATORS].clone());
            if track.update(next, t) {
                version.clear()
            }
        } else if next.meaningful() {
            state = Some((String::new(), Track::new(next, t)));
        }
    }
    let (mut v, mut track) = match state {
        Some(s) => s,
        None if sample.meaningful() => (String::new(), Track::new(sample.clone(), t)),
        None => return Ok(Value::Null),
    };
    if track.update(sample, t) {
        v.clear()
    }
    if v.is_empty() {
        v = save(&tx, id, &track)?
    }
    tx.commit()?;
    Ok(track.view(&v))
}

pub(crate) fn pending(a: &Value) -> bool {
    a["drift"]["pending"].as_u64().unwrap_or(0) > 0
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Review {
    key: String,
    version: String,
}

pub(crate) fn review(raw: &[u8], full: &[u8]) -> Value {
    let Ok(request) = serde_json::from_slice::<Review>(raw) else {
        return json!({"error":"Select a current policy."});
    };
    let Ok(snapshot) = serde_json::from_slice::<Value>(full) else {
        return json!({"error":"Registry unavailable."});
    };
    let Some(rows) = snapshot["agents"].as_array() else {
        return json!({"error":"Registry unavailable."});
    };
    let Some(a) = rows
        .iter()
        .find(|a| a["key"] == request.key && a["drift"]["version"] == request.version)
    else {
        return json!({"error":"The policy changed. Refresh and review it again."});
    };
    let t = now();
    if !matches!(a["health"].as_str(), Some("observed" | "fresh"))
        || a["drift"]["can_review"] != true
        || !(0..=15).contains(&t.saturating_sub(snapshot["time"].as_i64().unwrap_or(0)))
    {
        return json!({"error":"Wait for a fresh policy before setting a reference."});
    }
    let Ok(db) = folder().and_then(|d| open(&d).map_err(|_| "Storage unavailable".into())) else {
        return json!({"error":"Storage unavailable."});
    };
    match confirm(&db, &request.version, t) {
        Ok(true) => json!({"ok":true}),
        Ok(false) => {
            json!({"error":"Access changed or the agent is offline. Review the latest snapshot."})
        }
        Err(_) => json!({"error":"Reference could not be saved. Try again."}),
    }
}
fn confirm(db: &Connection, version: &str, t: i64) -> rusqlite::Result<bool> {
    let tx = db.unchecked_transaction()?;
    let Some((id, mut track)) = tx
        .query_row(
            "SELECT identity,data FROM permission_history WHERE version=?",
            [version],
            |r| Ok((r.get::<_, String>(0)?, decode(&r.get::<_, String>(1)?)?)),
        )
        .optional()?
    else {
        return Ok(false);
    };
    if let Some(name) = id.strip_prefix("reporter:") {
        let active = tx
            .query_row(
                "SELECT seen,report FROM reporters WHERE id=?",
                [name],
                |r| {
                    let seen = r.get::<_, i64>(0)?;
                    let rep = serde_json::from_str::<Report>(&r.get::<_, String>(1)?).ok();
                    Ok((0..STALE).contains(&t.saturating_sub(seen))
                        && rep.is_some_and(|r| r.state != "done"))
                },
            )
            .optional()?;
        if active != Some(true) {
            return Ok(false);
        }
    }
    if !track.current.meaningful() {
        return Ok(false);
    }
    track.review(t);
    save(&tx, &id, &track)?;
    tx.commit()?;
    Ok(true)
}

pub(super) fn cli(args: &[String]) -> Result<(), String> {
    let mut id = None;
    let mut as_json = false;
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--json" if !as_json => as_json = true,
            "--agent" if id.is_none() => {
                id = Some(it.next().filter(|v| !v.starts_with("--")).ok_or(USAGE)?)
            }
            "--help" => {
                println!("stq agent drift [--agent ID_OR_KEY] [--json]");
                return Ok(());
            }
            _ => return Err(USAGE.into()),
        }
    }
    let raw = crate::dashboard::get("/api/agents")?;
    let source: Value = serde_json::from_str(&raw).map_err(|_| "Registry unavailable")?;
    let mut agents = vec![];
    for a in source["agents"].as_array().ok_or("Registry unavailable")? {
        if id.is_some_and(|s| {
            !["id", "key"]
                .iter()
                .any(|k| a[*k].as_str().is_some_and(|v| v.eq_ignore_ascii_case(s)))
        }) {
            continue;
        }
        let mut history = a["drift"].clone();
        if let Some(m) = history.as_object_mut() {
            m.remove("version");
        }
        agents.push(json!({"id":a["id"],"key":a["key"],"source":a["source"],"repo":a["repo"],"health":a["health"],"drift":history}));
    }
    if id.is_some() && agents.len() != 1 {
        return Err("Choose one agent by ID or unique key from stq agent list --json.".into());
    }
    let pending = agents.iter().filter(|a| pending(a)).count();
    if as_json {
        println!(
            "{}",
            json!({"schema":1,"time":source["time"],"warning":source["warning"],"pending":pending,"agents":agents})
        );
    } else {
        println!(
            "{} agents · {pending} with unreviewed changes",
            agents.len()
        );
        for a in agents {
            let d = &a["drift"];
            let state = if self::pending(&a) {
                d["summary"].as_str().unwrap_or("Review changes")
            } else if d["error"] == true {
                "History unavailable"
            } else if d["reference_at"].is_null() {
                "Waiting for policy"
            } else {
                "No pending changes"
            };
            println!(
                "{} · {} · {state}",
                a["id"].as_str().unwrap_or("?"),
                a["health"].as_str().unwrap_or("?")
            );
            if id.is_some() {
                for event in d["events"].as_array().into_iter().flatten() {
                    let stamp = event["at"]
                        .as_i64()
                        .and_then(|v| time::OffsetDateTime::from_unix_timestamp(v).ok())
                        .map(|v| v.to_string())
                        .unwrap_or_default();
                    println!("  {stamp}  {}", event["kind"].as_str().unwrap_or(""));
                    for change in event["changes"].as_array().into_iter().flatten() {
                        if let Ok(c) = serde_json::from_value::<Delta>(change.clone()) {
                            println!("    {}", c.summary())
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn scoped() -> Sample {
        Sample::read(
            &json!({"read":"workspace","write":"none","network":"restricted","admin":"no","scanned":true}),
            None,
        )
    }
    fn broad() -> Sample {
        Sample::read(
            &json!({"read":"machine","write":"machine","drive_root":true,"network":"allowed","admin":"yes","scanned":true}),
            None,
        )
    }
    #[test]
    fn changes_can_revert_before_the_next_poll() {
        let mut track = Track::new(scoped(), 1);
        assert!(!track.update(scoped(), 2));
        assert!(track.update(broad(), 3));
        assert!(track.update(scoped(), 3));
        let v = track.view("v");
        assert_eq!(v["events"][1]["kind"], "expanded");
        assert_eq!(v["events"][1]["changes"].as_array().unwrap().len(), 4);
        assert_eq!(v["events"][0]["kind"], "reduced");
        assert_eq!(v["changes"], json!([]));
        assert_eq!(v["pending"], 1);
        assert_eq!(v["alert"], "expanded");
        track.review(5);
        assert_eq!(track.pending, 0);
        assert!(track.reviewed);
        assert_eq!(track.events.len(), 3);
    }
    #[test]
    fn lost_evidence_never_claims_narrower_access() {
        let mut track = Track::new(scoped(), 1);
        let unknown = Sample::read(
            &json!({"read":"workspace","write":"none","admin":"no","scanned":true}),
            None,
        );
        track.update(unknown.clone(), 2);
        assert_eq!(track.alert, "unknown");
        assert_eq!(track.events[0].changes[0].kind, "unknown");
        track.update(Sample::read(&json!({"network":"allowed","read":"workspace","write":"none","admin":"no","scanned":true}),None),3);
        assert_eq!(track.alert, "expanded");
        assert_eq!(track.events[0].changes[0].kind, "evidence");
        assert_eq!(track.summary, "Network · Restricted → Allowed");
        let mut first = Track::new(unknown, 0);
        first.update(scoped(), 3);
        assert_eq!(first.pending, 0);
        assert_eq!(first.events[0].kind, "evidence");
    }
    #[test]
    fn first_seen_and_sensitive_indicators_are_distinct() {
        let mut track = Track::new(broad(), 1);
        assert_eq!(track.pending, 0);
        let mut sample = broad();
        sample
            .values
            .insert(INDICATORS.into(), "Key material".into());
        track.update(sample, 2);
        assert_eq!(track.alert, "exposure");
        assert_eq!(track.events[0].changes[0].kind, "exposure");
        assert_eq!(direction("Approval mode", "On request", "Never"), "review");
        assert_eq!(direction("Read-only rules", "3", "1"), "review");
    }
    #[test]
    fn opaque_scope_changes_expose_no_paths_or_identifiers() {
        let mut audit = access::Audit::default();
        let mut record = |roots: Vec<&str>| {
            audit.inspect(&serde_json::to_vec(&json!({"type":"turn_context","payload":{"sandbox_policy":{"writable_roots":roots}}})).unwrap());
            audit.scope_tag()
        };
        let mut x = scoped();
        x.folders = record(vec!["PRIVATE_A", "PRIVATE_B"]);
        let mut d = Track::new(x.clone(), 3);
        x.folders = record(vec!["PRIVATE_B", "PRIVATE_A"]);
        assert!(!d.update(x.clone(), 4));
        x.folders = record(vec!["PRIVATE_B", "PRIVATE_C"]);
        assert!(d.update(x, 5));
        assert_eq!(d.alert, "review");
        let v = d.view("v");
        assert_eq!(v["changes"][0]["field"], RULES);
        assert!(!v.to_string().contains("PRIVATE_"));
        assert!(!v.to_string().contains("\"folders\":"));
        assert!(!v
            .to_string()
            .contains(&d.current.folders.unwrap().to_string()));
    }
    #[test]
    fn history_survives_reopen_rejects_stale_review_and_separates_sessions() {
        let path = std::env::temp_dir().join(format!(
            "stq-drift-{}-{}.sqlite3",
            std::process::id(),
            now()
        ));
        {
            let db = init(Connection::open(&path).unwrap()).unwrap();
            let a = linked(&db, "link1", scoped(), 5).unwrap();
            linked(&db, "link1", broad(), 6).unwrap();
            assert!(!confirm(&db, a["version"].as_str().unwrap(), 7).unwrap());
            assert_eq!(linked(&db, "link2", broad(), 8).unwrap()["pending"], 0);
        }
        {
            let db = init(Connection::open(&path).unwrap()).unwrap();
            let d = linked(&db, "link1", broad(), 9).unwrap();
            assert_eq!(d["pending"], 1);
            let version = d["version"].as_str().unwrap();
            assert!(confirm(&db, version, 10).unwrap());
            assert!(!confirm(&db, version, 10).unwrap());
            let after = linked(&db, "link1", broad(), 11).unwrap();
            assert_eq!(after["pending"], 0);
            assert_eq!(after["reference_at"], 10);
            assert_eq!(after["events"][1]["kind"], "expanded");
            assert!(load(&db, "link2").unwrap().is_some());
        }
        std::fs::remove_file(path).unwrap();
    }
    #[test]
    fn linked_turns_between_refreshes_and_missed_sources() {
        let db = init(Connection::open_in_memory().unwrap()).unwrap();
        let mut linked = Linked(Some(db));
        let mut audit = access::Audit::default();
        let mut view = json!({"available":true,"audit":{"access":{"source":"Codex policy","read":"workspace","write":"none","network":"restricted","scanned":true}}});
        let turn = |v| {
            serde_json::to_vec(&json!({"type":"turn_context","payload":{"sandbox_policy":{"type":"read-only","network_access":v}}})).unwrap()
        };
        audit.inspect(&turn(true));
        audit.inspect(&turn(false));
        assert!(audit.take_intermediate().is_empty());
        let root = Path::new("unused");
        audit.projection(Some(root), 5);
        linked.attach("local", &mut view, &mut audit, 5);
        assert_eq!(view["audit"]["drift"]["count"], 0);
        audit.inspect_turn(&turn(true), Some(root));
        audit.inspect_turn(&turn(false), Some(root));
        linked.attach("local", &mut view, &mut audit, 6);
        assert_eq!(view["audit"]["drift"]["alert"], "expanded");
        assert_eq!(view["audit"]["drift"]["count"], 2);
        view["available"] = false.into();
        linked.attach("local", &mut view, &mut audit, 7);
        assert_eq!(view["audit"]["drift"]["pending"], 1);
        assert_eq!(view["audit"]["drift"]["can_review"], false);
    }
    #[test]
    fn long_history_preserves_the_reference_and_the_pending_expansion() {
        let mut track = Track::new(scoped(), 1);
        track.update(broad(), 2);
        for t in 3..103 {
            let mut a = broad();
            if t % 2 == 1 {
                a.values.insert(INDICATORS.into(), "Unverified".into());
            }
            track.update(a, t);
        }
        assert_eq!(track.events.len(), LIMIT);
        assert_eq!(track.pending, 1);
        assert_eq!(track.alert_at, 2);
        assert_eq!(track.reference_at, 1);
        assert_eq!(track.count, 101);
    }
}
