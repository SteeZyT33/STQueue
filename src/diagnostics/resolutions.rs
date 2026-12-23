//! Pair the nearest observed failure and pass within one CI context.
//! A passing revision is evidence for review. Only local confirmation makes it a fix.
use super::{incidents::WEEK, Failure};
use rusqlite::{params, Connection, OptionalExtension, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::Path;

pub(super) const WINDOW: i64 = 90 * 86400;
pub(super) fn init(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS ci_reviews(
        repo TEXT NOT NULL, incident TEXT NOT NULL, failed INTEGER NOT NULL,
        passed INTEGER NOT NULL, before_sha TEXT NOT NULL, after_sha TEXT NOT NULL,
        kind TEXT NOT NULL, reviewed INTEGER NOT NULL,
        PRIMARY KEY(repo, incident, failed, passed, before_sha, after_sha))",
    )
}

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or_default()
}

fn complete(v: &Value) -> bool {
    let sha = text(v, "sha");
    [40, 64].contains(&sha.len())
        && sha.bytes().all(|b| b.is_ascii_hexdigit())
        && !sha.bytes().all(|b| b == b'0')
        && ["id", "run_id", "attempt", "end"]
            .iter()
            .all(|k| v[k].as_u64().is_some_and(|i| i > 0))
        && ["branch", "pool", "runner"]
            .iter()
            .all(|k| !text(v, k).is_empty())
        && (v["self_hosted"] == true
            || (v["self_hosted"] == false
                && (v["runner_group"] == "GitHub Actions"
                    || text(v, "runner")
                        .strip_prefix("GitHub Actions ")
                        .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())))))
        && match text(v, "event") {
            "pull_request" => {
                v["pr"].as_u64().is_some_and(|p| p > 0) && !text(v, "base").is_empty()
            }
            "push" => v["pr"].is_null(),
            _ => false,
        }
}

fn same_lane(a: &Value, b: &Value) -> bool {
    [
        "repo",
        "workflow",
        "job",
        "event",
        "branch",
        "base",
        "pr",
        "pool",
        "self_hosted",
    ]
    .iter()
    .all(|k| a[k] == b[k])
}

fn endpoint(v: &Value) -> Value {
    json!({"job_id":v["id"],"run_id":v["run_id"],"attempt":v["attempt"],"sha":v["sha"],"end":v["end"]})
}

// Match in event time, including backfills. An intervening failure or incomplete
// result blocks the match. Never search past one for a convenient green revision.
fn next_pass(db: &Connection, a: &Value, machine: &str, t: i64) -> Result<Option<Value>> {
    if a["status"] != "failure" || !complete(a) {
        return Ok(None);
    }
    let end = a["end"].as_i64().unwrap();
    let mut stmt = db.prepare_cached(
        "SELECT details, failed, job, run, attempt, ended FROM jobs
       WHERE repo=? AND json_extract(details,'$.branch')=? AND ended>? AND ended<=?
         AND json_extract(details,'$.workflow')=? AND json_extract(details,'$.job')=?
       ORDER BY ended,job",
    )?;
    let mut rows = stmt.query(params![
        text(a, "repo"),
        text(a, "branch"),
        end,
        t.min(end + WEEK),
        text(a, "workflow"),
        text(a, "job")
    ])?;
    while let Some(row) = rows.next()? {
        let Ok(b) = serde_json::from_str::<Value>(&row.get::<_, String>(0)?) else {
            return Ok(None);
        };
        if !same_lane(a, &b) || (!machine.is_empty() && b["runner"] != machine) {
            continue;
        }
        if b["status"] == "cancelled" || b["status"] == "skipped" {
            continue;
        }
        let Some(start) = b["end"]
            .as_i64()
            .and_then(|e| e.checked_sub(b["duration_s"].as_i64()?))
        else {
            return Ok(None);
        };
        let same_sha = text(a, "sha").eq_ignore_ascii_case(text(&b, "sha"));
        if !complete(&b)
            || b["status"] != "success"
            || row.get::<_, bool>(1)?
            || b["id"] != row.get::<_, u64>(2)?
            || b["run_id"] != row.get::<_, u64>(3)?
            || b["attempt"] != row.get::<_, u64>(4)?
            || b["end"] != row.get::<_, i64>(5)?
            || start <= end
            || b["duration_s"].as_i64().unwrap() <= 0
            || b["id"] == a["id"]
            || text(a, "sha").len() != text(&b, "sha").len()
            || (a["run_id"] == b["run_id"]
                && (!same_sha || b["attempt"].as_u64() <= a["attempt"].as_u64()))
            || (a["run_id"] != b["run_id"] && b["run_id"].as_u64() < a["run_id"].as_u64())
            || (!machine.is_empty() && a["runner_id"] != b["runner_id"])
        {
            return Ok(None);
        }
        return Ok(Some(b));
    }
    Ok(None)
}

pub(super) fn history(
    db: &Connection,
    rows: &[&Failure],
    machine: &str,
    id: &str,
    t: i64,
) -> Result<Value> {
    let mut pairs = Vec::new();
    let mut retries = 0;
    let mut verified = 0;
    let mut returned = 0;
    for f in rows {
        let a = &f.info;
        let Some(b) = next_pass(db, a, machine, t)? else {
            continue;
        };
        let same = text(a, "sha").eq_ignore_ascii_case(text(&b, "sha"));
        let review:Option<(String,i64)>=db.query_row(
            "SELECT kind,reviewed FROM ci_reviews WHERE repo=? AND incident=? AND failed=? AND passed=? AND before_sha=? AND after_sha=?",
            params![text(a,"repo"),id,a["id"].as_u64(),b["id"].as_u64(),text(a,"sha"),text(&b,"sha")],
            |r|Ok((r.get(0)?,r.get(1)?))).optional()?;
        let (kind, reviewed) = review.unwrap_or_default();
        let again = rows
            .iter()
            .any(|r| r.info["end"].as_i64() > b["end"].as_i64() && same_lane(&r.info, a));
        let status = if same {
            retries += 1;
            "retry"
        } else if reviewed > 0 {
            verified += 1;
            "verified"
        } else {
            "candidate"
        };
        returned += usize::from(again);
        pairs.push(
            json!({"pr":a["pr"],"failed":endpoint(a),"passed":endpoint(&b),"status":status,
            "kind":kind,"reviewed":reviewed,"returned":again}),
        );
    }
    // Count opportunities before display truncation. This is timing evidence only.
    let first_change = pairs
        .iter()
        .filter(|p| p["status"] != "retry")
        .filter_map(|p| p["passed"]["end"].as_i64())
        .min();
    let prior_matches = rows
        .iter()
        .filter(|f| {
            f.info["end"]
                .as_i64()
                .is_some_and(|at| at >= t - WEEK && first_change.is_some_and(|pass| pass < at))
        })
        .count();
    // Bound the three categories independently, so retries can't obscure a
    // reviewed fix and older reviews can't crowd out new candidates.
    let count = pairs.len();
    pairs.sort_by_key(|v| {
        (
            v["status"] != "verified",
            v["status"] == "retry",
            std::cmp::Reverse(v["passed"]["end"].as_i64()),
        )
    });
    let mut seen = [0; 3];
    pairs.retain(|p| {
        let i = match text(p, "status") {
            "verified" => 0,
            "candidate" => 1,
            _ => 2,
        };
        seen[i] += 1;
        seen[i] <= 8
    });
    Ok(
        json!({"total":count,"verified":verified,"candidates":count-verified-retries,
        "retries":retries,"returned":returned,"prior_matches":prior_matches,"pairs":pairs}),
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Review {
    repo: String,
    incident: String,
    failed: u64,
    passed: u64,
    from: String,
    to: String,
    kind: String,
    previous: i64,
}
impl Review {
    fn matches(&self, series: &[Value]) -> bool {
        series.iter().any(|s| {
            s["repo"] == self.repo
                && s["id"] == self.incident
                && s["resolutions"]["pairs"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|p| {
                        p["failed"]["job_id"] == self.failed
                            && p["passed"]["job_id"] == self.passed
                            && p["failed"]["sha"] == self.from
                            && p["passed"]["sha"] == self.to
                            && p["reviewed"] == self.previous
                            && if self.kind == "undo" {
                                p["status"] == "verified"
                            } else {
                                p["status"] == "candidate"
                            }
                    })
        })
    }
}

fn apply(db: &mut Connection, r: &Review, t: i64) -> Result<bool> {
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    if !r.matches(&super::store::read_incidents(
        &tx,
        std::slice::from_ref(&r.repo),
        t,
    )?) {
        return Ok(false);
    }
    let n = if r.kind == "undo" {
        tx.execute("DELETE FROM ci_reviews WHERE repo=? AND incident=? AND failed=? AND passed=? AND before_sha=? AND after_sha=? AND reviewed=?",
            params![r.repo,r.incident,r.failed,r.passed,r.from,r.to,r.previous])?
    } else {
        tx.execute("INSERT OR IGNORE INTO ci_reviews(repo,incident,failed,passed,before_sha,after_sha,kind,reviewed) VALUES(?,?,?,?,?,?,?,?)",
            params![r.repo,r.incident,r.failed,r.passed,r.from,r.to,r.kind,t])?
    };
    tx.commit()?;
    Ok(n == 1)
}

pub(crate) fn review(path: Option<&Path>, inbox: &[u8], raw: &[u8]) -> bool {
    let (Some(path), Ok(r), Ok(view)) = (
        path,
        serde_json::from_slice::<Review>(raw),
        serde_json::from_slice::<Value>(inbox),
    ) else {
        return false;
    };
    let t = crate::model::now();
    if view["stale"] != false
        || view["incident_history_persistent"] != true
        || !view["github_at"]
            .as_i64()
            .is_some_and(|ts| (0..=300).contains(&(t - ts)))
        || !crate::model::valid_repo(&r.repo)
        || !matches!(
            r.kind.as_str(),
            "code" | "test" | "workflow" | "runner" | "undo"
        )
        || !view["incidents"].as_array().is_some_and(|s| r.matches(s))
    {
        return false;
    }
    let Ok(mut db) = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)
    else {
        return false;
    };
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA busy_timeout=1000;")
        .is_ok()
        && apply(&mut db, &r, t).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diagnostics::{
        classify,
        store::{carry_forward, read_incidents, Store},
    };
    const REPO: &str = "example/widget";
    fn job(id: u64, end: i64, ok: bool) -> Value {
        json!({"repo":REPO,"id":id,"run_id":100+id,"attempt":1,"end":end,"duration_s":10,
            "job":"checks","workflow":"CI","pool":"linux","self_hosted":true,"runner":"linux-1","runner_id":1,
            "event":"pull_request","branch":"fix","base":"main","pr":5,
            "sha":format!("{id:040x}"),"status":if ok {"success"}else{"failure"}})
    }
    fn insert(db: &Connection, j: &Value) {
        let failed = j["status"] == "failure";
        let finding = failed.then(|| {
            serde_json::to_string(&classify::analyze(
                "failure",
                b"FAILED tests/test_a.py::test_b\nprivate diagnostic bytes",
                "log",
            ))
            .unwrap()
        });
        db.execute("INSERT INTO jobs(repo,job,run,attempt,ended,failed,details,finding) VALUES(?,?,?,?,?,?,?,?)",
            params![text(j,"repo"),j["id"].as_u64(),j["run_id"].as_u64(),j["attempt"].as_i64(),j["end"].as_i64(),failed,j.to_string(),finding]).unwrap();
    }
    fn database(path: &Path) -> Connection {
        drop(Store::open(Some(path), vec![REPO.to_owned()]).unwrap());
        Connection::open(path).unwrap()
    }
    fn temp() -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "stq-resolution-{}.sqlite3",
            getrandom::u64().unwrap()
        ))
    }
    fn view(db: &Connection, t: i64) -> Value {
        json!({"incidents":read_incidents(db,&[REPO.into()],t).unwrap(),"incident_history_persistent":true,"github_at":t,"stale":false})
    }
    fn packet(view: &Value, kind: &str) -> Value {
        let s = &view["incidents"][0];
        let p = &s["resolutions"]["pairs"][0];
        json!({"repo":REPO,"incident":s["id"],"failed":p["failed"]["job_id"],"passed":p["passed"]["job_id"],"from":p["failed"]["sha"],"to":p["passed"]["sha"],"previous":p["reviewed"],"kind":kind})
    }
    fn post(path: &Path, v: &Value, request: &Value) -> bool {
        review(
            Some(path),
            v.to_string().as_bytes(),
            request.to_string().as_bytes(),
        )
    }
    #[test]
    fn matching_rejects_unrelated_overlapping_incomplete_or_out_of_order_jobs() {
        let path = temp();
        let db = database(&path);
        let t = crate::model::now();
        let a = job(1, t - 90, false);
        for (key, wrong) in [
            ("repo", json!("example/other")),
            ("pr", json!(6)),
            ("base", json!("dev")),
            ("workflow", json!("tests")),
            ("job", json!("build")),
            ("branch", json!("other")),
            ("event", json!("push")),
            ("pool", json!("windows")),
            ("self_hosted", json!(false)),
            ("duration_s", json!(60)),
            ("duration_s", json!(-1)),
            ("sha", json!("abcd")),
            ("sha", json!("z".repeat(40))),
            ("attempt", json!(0)),
            ("run_id", json!(99)),
            ("run_id", json!(101)),
            ("status", json!("cancelled")),
        ] {
            let mut b = job(2, t - 30, true);
            b[key] = wrong;
            insert(&db, &b);
            assert!(next_pass(&db, &a, "", t).unwrap().is_none(), "{key}");
            db.execute("DELETE FROM jobs", []).unwrap();
        }
        let mut b = job(2, t - 30, true);
        b["runner"] = "linux-2".into();
        insert(&db, &b);
        assert!(next_pass(&db, &a, "linux-1", t).unwrap().is_none());
        assert!(next_pass(&db, &a, "", t).unwrap().is_some());
        drop(db);
        std::fs::remove_file(path).unwrap();
    }
    #[test]
    fn retries_are_never_reviewable_and_late_failures_replace_old_pair() {
        let path = temp();
        let db = database(&path);
        let t = crate::model::now();
        let a = job(1, t - 180, false);
        let mut b = job(3, t - 60, true);
        b["sha"] = a["sha"].clone();
        b["run_id"] = a["run_id"].clone();
        b["attempt"] = 2.into();
        insert(&db, &a);
        insert(&db, &b);
        let v = view(&db, t);
        assert_eq!(v["incidents"][0]["resolutions"]["retries"], 1);
        assert!(!post(&path, &v, &packet(&v, "test")));
        db.execute("DELETE FROM jobs WHERE job=3", []).unwrap();
        insert(&db, &job(3, t - 60, true));
        let candidate = view(&db, t);
        insert(&db, &job(2, t - 120, false));
        assert!(!post(&path, &candidate, &packet(&candidate, "code")));
        let latest = view(&db, t);
        assert_eq!(latest["incidents"][0]["resolutions"]["total"], 1);
        assert_eq!(packet(&latest, "code")["failed"], 2);
        drop(db);
        std::fs::remove_file(path).unwrap();
    }
    #[test]
    fn verified_history_survives_scope_change_reappears_on_first_recurrence_and_can_be_revoked() {
        let path = temp();
        let target = temp();
        let db = database(&path);
        let t = crate::model::now();
        insert(&db, &job(1, t - 200, false));
        insert(&db, &job(2, t - 100, true));
        let v = view(&db, t);
        let req = packet(&v, "test");
        assert!(!v.to_string().contains("private diagnostic"));
        for (k, val) in [
            ("repo", json!("example/other")),
            ("passed", json!(55)),
            ("to", json!("a".repeat(40))),
            ("kind", json!("arbitrary")),
            ("extra", json!(1)),
        ] {
            let mut bad = req.clone();
            bad[k] = val;
            assert!(!post(&path, &v, &bad));
        }
        for (k, val) in [
            ("stale", json!(true)),
            ("github_at", json!(t - 301)),
            ("incident_history_persistent", json!(false)),
        ] {
            let mut bad = v.clone();
            bad[k] = val;
            assert!(!post(&path, &bad, &req));
        }
        assert!(post(&path, &v, &req));
        assert!(!post(&path, &v, &req));
        // The destination already tracks this pattern under another ID.
        let pattern: String = db
            .query_row("SELECT pattern FROM ci_incidents", [], |r| r.get(0))
            .unwrap();
        drop(db);
        database(&target)
            .execute(
                "INSERT INTO ci_incidents VALUES(?,?,'INC-OTHER',?,?)",
                params![REPO, pattern, t - 200, t - 200],
            )
            .unwrap();
        carry_forward(&path, &target, &[REPO.into()]).unwrap();
        let db = Connection::open(&target).unwrap();
        let verified = view(&db, t);
        assert_eq!(verified["incidents"][0]["id"], "INC-OTHER");
        assert_eq!(verified["incidents"][0]["resolutions"]["verified"], 1);
        assert_eq!(
            verified["incidents"][0]["resolutions"]["pairs"][0]["kind"],
            "test"
        );
        insert(&db, &job(3, t + WEEK + 60, false));
        let later = view(&db, t + WEEK + 61);
        assert_eq!(later["incidents"][0]["jobs"], 1);
        assert_eq!(later["incidents"][0]["resolutions"]["returned"], 1);
        assert_eq!(later["incidents"][0]["resolutions"]["prior_matches"], 1);
        assert_eq!(verified["incidents"][0]["resolutions"]["prior_matches"], 0);
        assert_eq!(later["incidents"][0]["resolutions"]["verified"], 1);
        assert!(post(&target, &verified, &packet(&verified, "undo")));
        assert_eq!(view(&db, t)["incidents"][0]["resolutions"]["verified"], 0);
        drop(db);
        std::fs::remove_file(path).unwrap();
        std::fs::remove_file(target).unwrap();
    }
}
