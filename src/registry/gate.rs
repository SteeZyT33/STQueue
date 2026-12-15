//! Cooperative, per-tool decisions. Reporter capabilities cannot decide requests.
//! The collector never opens the target and never executes the proposed operation.
use super::*;
pub(super) fn init(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS gates(
        id TEXT PRIMARY KEY COLLATE NOCASE, reads TEXT NOT NULL, writes TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS pauses(
        ticket TEXT PRIMARY KEY, caller TEXT UNIQUE NOT NULL, agent TEXT COLLATE NOCASE NOT NULL,
        revision INTEGER NOT NULL, action TEXT NOT NULL, target TEXT NOT NULL,
        created INTEGER NOT NULL, ping INTEGER NOT NULL, state TEXT NOT NULL, decided INTEGER);
        CREATE INDEX IF NOT EXISTS pause_agent ON pauses(agent,created);
        CREATE TABLE IF NOT EXISTS pause_reasons(ticket TEXT PRIMARY KEY, reason TEXT NOT NULL);
        CREATE TRIGGER IF NOT EXISTS remove_reason AFTER DELETE ON pauses BEGIN
          DELETE FROM pause_reasons WHERE ticket=OLD.ticket; END;
        CREATE TRIGGER IF NOT EXISTS remove_gate AFTER DELETE ON reporters BEGIN
          DELETE FROM gates WHERE id=OLD.id; DELETE FROM pauses WHERE agent=OLD.id; END;
        CREATE TRIGGER IF NOT EXISTS invalidate_pause AFTER UPDATE OF revision ON reporters
        BEGIN UPDATE pauses SET state='superseded' WHERE agent=OLD.id AND state IN ('waiting','approved'); END;")
}
pub(crate) fn valid_path(s: &str) -> bool {
    path_key(s)
        && public_text(s, 100)
        && s.split('/').all(|name| {
            let n = name.to_ascii_lowercase();
            !name.starts_with('.')
                && !name.ends_with('.')
                && !matches!(
                    n.as_str(),
                    "credentials"
                        | "credentials.json"
                        | "credential.json"
                        | "service-account.json"
                        | "secrets.json"
                        | "secrets.yml"
                        | "secrets.yaml"
                        | "id_rsa"
                        | "id_ed25519"
                        | "id_dsa"
                        | "id_ecdsa"
                        | "hosts.yml"
                        | "stq-agent.py"
                )
                && ![".key", ".pfx", ".p12", ".pem", ".kdbx"]
                    .iter()
                    .any(|x| n.ends_with(x))
                && !(n.starts_with("agent-") && n.ends_with(".json"))
        })
}
fn permitted(path: &str, scope: &str) -> bool {
    scope == "."
        || (scope != "none"
            && (scope == path || path.strip_prefix(scope).is_some_and(|s| s.starts_with('/'))))
}
pub(super) fn configure(args: &[String]) -> Result<(), String> {
    let [id, r, reads, w, writes] = args else {
        return Err(USAGE.into());
    };
    if !label(id)
        || r != "--read"
        || w != "--write"
        || [reads, writes]
            .iter()
            .any(|v| !matches!(v.as_str(), "." | "none") && !valid_path(v))
    {
        return Err(USAGE.into());
    }
    let mut db = open(&folder()?).map_err(|_| "Storage unavailable")?;
    let tx = db.transaction().map_err(|_| "Storage busy")?;
    if tx.execute("INSERT OR REPLACE INTO gates(id,reads,writes) SELECT id,?2,?3 FROM reporters WHERE id=?1",params![id,reads,writes]).map_err(|_|"Configuration failed")?!=1{return Err("Enroll this agent first.".into())}
    tx.execute(
        "UPDATE pauses SET state='superseded' WHERE agent=? AND state IN ('waiting','approved')",
        [id],
    )
    .map_err(|_| "Storage busy")?;
    tx.commit().map_err(|_| "Storage busy")?;
    println!("File scope saved for {id}. Reads {reads} · writes {writes}. Install the pre-tool hook on that agent's host.");
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Check {
    schema: u8,
    agent: String,
    op: String,
    caller: String,
    #[serde(default)]
    action: String,
    #[serde(default)]
    target: String,
}
fn hex(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit())
}
const TTL: i64 = 90;
const LIVENESS: i64 = 12;
pub(super) fn check(db: &Connection, repos: &[String], token: &str, m: Check, t: i64) -> Reply {
    if m.schema != 1 || !label(&m.agent) || !hex(&m.caller) {
        return Err(400);
    }
    let tx = db.unchecked_transaction().map_err(|_| 503u16)?;
    let Some((secret,repo,rev,reads,writes))=tx.query_row(
        "SELECT secret,repo,revision,reads,writes FROM reporters JOIN gates USING(id) WHERE id=?",[&m.agent],
        |r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,i64>(2)?,r.get::<_,String>(3)?,r.get::<_,String>(4)?)))
        .optional().map_err(|_|503u16)? else{return Err(403)};
    if !bool::from(secret.as_bytes().ct_eq(token.as_bytes())) || !repos.contains(&repo) {
        return Err(403);
    }
    let mut result = "deny";
    match m.op.as_str() {
        "check"
            if matches!(m.action.as_str(), "read" | "edit" | "write") && valid_path(&m.target) =>
        {
            let read_ok = permitted(&m.target, &reads);
            let write_ok = m.action == "read" || permitted(&m.target, &writes);
            if read_ok && write_ok {
                result = "within"
            } else {
                // Record the failed check at request time. The configured scopes can
                // change later. Older requests deliberately have no inferred reason.
                let reason = match (read_ok, write_ok) {
                    (false, false) => "both",
                    (false, true) => "read",
                    _ => "write",
                };
                tx.execute("DELETE FROM pauses WHERE agent=?1 AND (created<?2 OR rowid IN
                    (SELECT rowid FROM pauses WHERE agent=?1 AND state NOT IN ('waiting','approved') ORDER BY rowid DESC LIMIT -1 OFFSET 19))",
                    params![m.agent,t-86400]).map_err(|_|503u16)?;
                tx.execute("UPDATE pauses SET state='expired' WHERE agent=?1 AND state IN ('waiting','approved') AND (created<=?2 OR ping<?3)",
                    params![m.agent,t-TTL,t-LIVENESS]).map_err(|_|503u16)?;
                let inserted=tx.query_row("INSERT INTO pauses(ticket,caller,agent,revision,action,target,created,ping,state)
                    SELECT lower(hex(randomblob(16))),?1,?2,?3,?4,?5,?6,?6,'waiting'
                    WHERE NOT EXISTS(SELECT 1 FROM pauses WHERE agent=?2 AND state IN ('waiting','approved'))
                    RETURNING ticket",
                    params![m.caller,m.agent,rev,m.action,m.target,t], |r| r.get::<_,String>(0)).optional().map_err(|_|409u16)?;
                if let Some(ticket) = inserted {
                    tx.execute(
                        "INSERT INTO pause_reasons(ticket,reason) VALUES(?,?)",
                        params![ticket, reason],
                    )
                    .map_err(|_| 503u16)?;
                    result = "wait"
                }
            }
        }
        "poll" if m.action.is_empty() && m.target.is_empty() => {
            let updated=tx.query_row("UPDATE pauses SET ping=?1,state=CASE state WHEN 'approved' THEN 'consumed' ELSE state END
                WHERE caller=?2 AND agent=?3 AND revision=?4 AND state IN ('waiting','approved')
                AND ?1>=ping AND ping>=?5 AND created>?6 RETURNING state",
                params![t,m.caller,m.agent,rev,t-LIVENESS,t-TTL],|r|r.get::<_,String>(0)).optional().map_err(|_|503u16)?;
            result = match updated.as_deref() {
                Some("consumed") => "once",
                Some("waiting") => "wait",
                _ => "deny",
            };
        }
        _ => return Err(400),
    }
    tx.commit().map_err(|_| 503u16)?;
    Ok(json!({"schema":1,"decision":result}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Decision {
    ticket: String,
    decision: String,
}
fn decide(db: &Connection, d: Decision, t: i64) -> rusqlite::Result<bool> {
    let state = match d.decision.as_str() {
        "approve" => "approved",
        "deny" => "denied",
        _ => return Ok(false),
    };
    if !hex(&d.ticket) {
        return Ok(false);
    }
    let n=db.execute("UPDATE pauses SET state=?1,decided=?2 WHERE ticket=?3 AND state='waiting'
        AND created>?4 AND ping BETWEEN ?5 AND ?2 AND revision=(SELECT revision FROM reporters WHERE id=agent)",
        params![state,t,d.ticket,t-TTL,t-LIVENESS])?;
    Ok(n == 1)
}
pub(crate) fn answer(raw: &[u8]) -> bool {
    let Ok(d) = serde_json::from_slice::<Decision>(raw) else {
        return false;
    };
    let Ok(dir) = folder() else { return false };
    open(&dir)
        .and_then(|db| decide(&db, d, now()))
        .unwrap_or(false)
}
pub(super) fn decorate(db: &Connection, rows: &mut [Value], t: i64) -> rusqlite::Result<()> {
    let mut q=db.prepare("SELECT g.id,g.reads,g.writes,p.ticket,p.action,p.target,p.created,p.ping,p.state,p.decided,r.reason,p.revision
        FROM gates g LEFT JOIN pauses p ON p.agent=g.id AND p.rowid IN
          (SELECT rowid FROM pauses WHERE agent=g.id ORDER BY rowid DESC LIMIT 20)
        LEFT JOIN pause_reasons r ON r.ticket=p.ticket ORDER BY p.rowid DESC")?;
    let mut idx: std::collections::HashMap<String, &mut Value> = rows
        .iter_mut()
        .map(|a| (a["id"].as_str().unwrap_or_default().to_ascii_lowercase(), a))
        .collect();
    let mut result = q.query([])?;
    while let Some(row) = result.next()? {
        let Some(agent) = idx.get_mut(&row.get::<_, String>(0)?.to_ascii_lowercase()) else {
            continue;
        };
        let latest = agent.get("guard").is_none();
        if latest {
            agent["guard"] =
                json!({"read":row.get::<_,String>(1)?,"write":row.get::<_,String>(2)?});
            agent["requests"] = json!([]);
        }
        let Some(created) = row.get::<_, Option<i64>>(6)? else {
            continue;
        };
        if created < t - 86400 {
            continue;
        }
        let mut state = row.get::<_, String>(8)?;
        let ping = row.get::<_, i64>(7)?;
        if matches!(state.as_str(), "waiting" | "approved")
            && (!(0..TTL).contains(&(t - created)) || !(0..=LIVENESS).contains(&(t - ping)))
        {
            state = "expired".into()
        }
        let mut action = json!({"state":state,"created":created,"revision":row.get::<_,i64>(11)?,"reason":row.get::<_,Option<String>>(10)?,"action":row.get::<_,String>(4)?,
            "target":row.get::<_,String>(5)?,"decided":row.get::<_,Option<i64>>(9)?});
        if state == "consumed" {
            action["released"] = ping.into();
        }
        if let Some(items) = agent["requests"].as_array_mut() {
            items.push(action.clone());
        }
        if latest {
            action["expires"] = (created + TTL).into();
            if state == "waiting" {
                action["ticket"] = row.get::<_, String>(3)?.into();
            }
            agent["pause"] = action;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn setup() -> Connection {
        let db = super::super::init(Connection::open_in_memory().unwrap()).unwrap();
        db.execute("INSERT INTO reporters(id,repo,node,provider,location,secret) VALUES('dev','team/test','laptop','Claude','remote','fixture')",[]).unwrap();
        db.execute("INSERT INTO gates VALUES('dev','.','src')", [])
            .unwrap();
        db
    }
    fn run(db: &Connection, t: i64, caller: u8, op: &str, target: &str) -> String {
        let m = Check {
            schema: 1,
            op: op.into(),
            caller: format!("{caller:032x}"),
            agent: "dev".into(),
            action: if op == "check" {
                "edit".into()
            } else {
                String::new()
            },
            target: target.into(),
        };
        check(db, &["team/test".into()], "fixture", m, t).unwrap()["decision"]
            .as_str()
            .unwrap()
            .into()
    }
    fn pending(db: &Connection, t: i64) -> Value {
        super::super::view::rows(db, &["team/test".into()], t)
            .unwrap()
            .remove(0)
    }
    fn answer(db: &Connection, pause: &Value, yes: bool, t: i64) -> bool {
        decide(
            db,
            Decision {
                ticket: pause["ticket"].as_str().unwrap().into(),
                decision: if yes { "approve" } else { "deny" }.into(),
            },
            t,
        )
        .unwrap()
    }
    #[test]
    fn scoped_requests_and_one_time_release() {
        let db = setup();
        assert_eq!(run(&db, 100, 1, "check", "src/main.rs"), "within");
        assert_eq!(run(&db, 100, 2, "check", "src2/main.rs"), "wait");
        let row = pending(&db, 101);
        assert_eq!(row["pause"]["state"], "waiting");
        assert_eq!(row["guard"]["write"], "src");
        assert!(!row.to_string().contains("caller"));
        assert_eq!(run(&db, 102, 3, "check", "docs/news.md"), "deny");
        assert!(answer(&db, &row["pause"], true, 103));
        assert!(!answer(&db, &row["pause"], true, 103));
        assert_eq!(run(&db, 104, 3, "poll", ""), "deny");
        assert_eq!(run(&db, 104, 2, "poll", ""), "once");
        assert_eq!(run(&db, 105, 2, "poll", ""), "deny");
        assert_eq!(pending(&db, 106)["pause"]["state"], "consumed");
        assert_eq!(run(&db, 107, 4, "check", "docs/news.md"), "wait");
        assert!(answer(&db, &pending(&db, 108)["pause"], false, 109));
        assert_eq!(run(&db, 110, 4, "poll", ""), "deny");
        let log = pending(&db, 110)["requests"].clone();
        assert_eq!(log[0]["state"], "denied");
        assert_eq!(log[0]["decided"], 109);
        assert_eq!(log[1]["state"], "consumed");
        assert_eq!(log[1]["released"], 104);
        assert_eq!(log[1]["reason"], "write");
        assert!(log[0].get("released").is_none());
        assert!(!log.to_string().contains("ticket"));
    }
    #[test]
    fn scoped_history_is_bounded_and_independent_of_current_rules() {
        let db = setup();
        for i in 1..=22 {
            let t = 100 + i as i64;
            assert_eq!(run(&db, t, i, "check", "docs/file.txt"), "wait");
            let row = pending(&db, t);
            assert!(!row["requests"].to_string().contains("ticket"));
            assert!(answer(&db, &row["pause"], false, t));
        }
        db.execute("UPDATE gates SET reads='none',writes='.'", [])
            .unwrap();
        assert_eq!(run(&db, 130, 23, "check", "docs/new.txt"), "wait");
        let row = pending(&db, 131);
        assert_eq!(row["requests"].as_array().unwrap().len(), 20);
        assert_eq!(row["requests"][0]["reason"], "read");
        assert_eq!(row["requests"][1]["reason"], "write");
        assert_eq!(pending(&db, 144)["requests"][0]["state"], "expired");
        db.execute("DELETE FROM pause_reasons", []).unwrap();
        assert!(pending(&db, 144)["requests"][0]["reason"].is_null());
        assert_eq!(pending(&db, 86600)["requests"], json!([]));
        db.execute("UPDATE gates SET writes='none'", []).unwrap();
        assert_eq!(run(&db, 86601, 24, "check", "docs/file.txt"), "wait");
        assert_eq!(pending(&db, 86601)["pause"]["reason"], "both");
        db.execute("DELETE FROM reporters", []).unwrap();
        assert_eq!(
            db.query_row("SELECT count(*) FROM pause_reasons", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }
    #[test]
    fn expiry_loss_of_caller_and_revision_invalidate_approval() {
        let db = setup();
        for (i, delay) in [13, 90].into_iter().enumerate() {
            let t = 100 + i as i64 * 100;
            assert_eq!(run(&db, t, i as u8, "check", "test/main.rs"), "wait");
            let row = pending(&db, t);
            if delay == 90 {
                for j in 1..9 {
                    assert_eq!(run(&db, t + j * 10, i as u8, "poll", ""), "wait")
                }
            }
            assert!(!answer(&db, &row["pause"], true, t + delay));
            assert_eq!(run(&db, t + delay, i as u8, "poll", ""), "deny");
            assert_eq!(pending(&db, t + delay)["pause"]["state"], "expired");
        }
        assert_eq!(run(&db, 300, 4, "check", "docs/intro.md"), "wait");
        assert!(answer(&db, &pending(&db, 301)["pause"], true, 302));
        db.execute("UPDATE reporters SET revision=revision+1", [])
            .unwrap();
        assert_eq!(run(&db, 303, 4, "poll", ""), "deny");
        assert_eq!(pending(&db, 303)["pause"]["state"], "superseded");
    }
    #[test]
    fn scope_protects_profile_and_private_paths() {
        for path in [
            "../local",
            "foo/.env",
            "credentials",
            "folder/file.pem",
            "C:/unsafe",
            "agent-abc.json",
            "a/../../outside",
            "foo//bar",
            "docs/.git/config",
            "folder/id_rsa",
        ] {
            assert!(!valid_path(path), "{path}")
        }
        assert!(!permitted("src2/a", "src"));
        assert!(!permitted("none", "none"));
        assert!(permitted("src/a", "src"));
        let db = setup();
        let packet = || Check {
            schema: 1,
            agent: "dev".into(),
            op: "check".into(),
            caller: "a".repeat(32),
            action: "edit".into(),
            target: "src/data".into(),
        };
        assert_eq!(
            check(&db, &["team/test".into()], "wrong", packet(), 10),
            Err(403)
        );
        assert_eq!(check(&db, &[], "fixture", packet(), 10), Err(403));
    }
}
