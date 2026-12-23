//! Durable incident identities. The audit ledger already persists each observation,
//! including replaced attempts. Only the mapping to a short public ID needs a table.
use super::Failure;
use rusqlite::{params, Connection, Result};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

pub(super) const WEEK: i64 = 7 * 86400;
pub(crate) const MAX_SERIES: usize = 64;

pub(super) fn init(db: &Connection) -> Result<()> {
    super::resolutions::init(db)?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS ci_incidents(
      repo TEXT NOT NULL, pattern TEXT NOT NULL,
      id TEXT NOT NULL UNIQUE DEFAULT ('INC-' || hex(randomblob(6))),
      first_seen INTEGER NOT NULL, last_seen INTEGER NOT NULL,
      PRIMARY KEY(repo,pattern))",
    )
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Pattern<'a> {
    repo: &'a str,
    workflow: &'a str,
    job: &'a str,
    pool: &'a str,
    hosting: &'static str,
    machine: &'a str,
    symptom: &'a str,
    signal: &'a str,
    // Set only for shared tests. Short names can repeat across directories and classes.
    test: &'a str,
    shared: bool,
}
impl Pattern<'_> {
    fn key(&self) -> String {
        let mut key = json!([
            1,
            self.workflow,
            self.job,
            self.pool,
            self.hosting,
            self.machine,
            self.symptom,
            self.signal,
            self.shared
        ]);
        if !self.test.is_empty() {
            key.as_array_mut().unwrap().push(self.test.into());
        }
        key.to_string()
    }
}

fn pattern(f: &Failure) -> Option<Pattern<'_>> {
    let d = &f.diagnosis;
    let (repo, workflow, job, pool, runner) = (
        f.field("repo"),
        f.field("workflow"),
        f.field("job"),
        f.field("pool"),
        f.field("runner"),
    );
    if [repo, workflow, job]
        .iter()
        .any(|s| s.is_empty() || s.len() > 256)
        || pool.len() > 128
        || runner.len() > 256
    {
        return None;
    }
    let (hosting, mut machine) = if f.info["self_hosted"] == true && !runner.is_empty() {
        ("Self-hosted", runner)
    } else if f.info["self_hosted"] == false
        && (f.field("runner_group") == "GitHub Actions"
            || runner
                .strip_prefix("GitHub Actions ")
                .is_some_and(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit())))
    {
        ("GitHub-hosted", "")
    } else {
        ("Unknown", "")
    };
    let symptom = d.signature.as_str();
    let mut signal = "";
    let mut identity = "";
    let shared = match (d.category.as_str(), d.title.as_str()) {
        ("GitHub", "Actions budget" | "Artifact storage quota") if d.confidence == "High" => true,
        (
            "Runner",
            "Disk space exhausted"
            | "Windows privilege missing"
            | "Docker unavailable"
            | "PowerShell policy",
        ) if d.confidence == "High" && !pool.is_empty() && hosting != "Unknown" => true,
        ("Tests", "Pytest failure") if !pool.is_empty() && hosting != "Unknown" => {
            let test = symptom.strip_prefix("pytest:")?;
            if test.is_empty()
                || test.len() > 230
                || !test
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.:".contains(&b))
            {
                return None;
            }
            // Group by test and pool, not by which slot happened to run it.
            machine = "";
            let signals: Vec<_> = d
                .signals
                .iter()
                .filter(|s| {
                    matches!(
                        s.as_str(),
                        "Unix socket path too long"
                            | "fixture source mismatch"
                            | "dependent database objects prevent schema change"
                    )
                })
                .collect();
            if signals.len() == 1 {
                signal = signals[0];
            }
            // A name or an assertion alone is never sufficient. Treat old
            // records without a structured count or test key as advisory.
            let shared = !signal.is_empty()
                && test.contains(".py::")
                && d.failed_tests == Some(1)
                && d.test_key.is_some();
            if shared {
                identity = d.test_key.as_deref().unwrap_or_default();
            }
            shared
        }
        _ => return None,
    };
    if symptom.is_empty() || (d.category != "Tests" && symptom != d.title) {
        return None;
    }
    Some(Pattern {
        repo,
        workflow,
        job,
        pool,
        hosting,
        machine,
        symptom,
        signal,
        test: identity,
        shared,
    })
}

// Rebuild a 7-day view from the full ledger, independently of the 50-job UI sample.
// No logs, raw diagnostic evidence, session identifiers or agent secrets are copied.
pub(super) fn build(db: &Connection, failures: &[Failure], t: i64) -> Result<Vec<Value>> {
    let mut groups: BTreeMap<Pattern<'_>, Vec<&Failure>> = BTreeMap::new();
    for f in failures {
        let end = f.info["end"].as_i64().unwrap_or_default();
        if !(t - super::resolutions::WINDOW..=t).contains(&end)
            || ["run_id", "id", "attempt"]
                .iter()
                .any(|k| f.info[k].as_u64().unwrap_or_default() == 0)
        {
            continue;
        }
        if let Some(p) = pattern(f) {
            groups.entry(p).or_default().push(f);
        }
    }
    let mut series = vec![];
    let transaction = db
        .is_autocommit()
        .then(|| db.unchecked_transaction())
        .transpose()?;
    let tx = db;
    tx.execute(
        "DELETE FROM ci_reviews WHERE reviewed < ?",
        [t - super::resolutions::WINDOW],
    )?;
    tx.execute(
        "DELETE FROM ci_incidents WHERE last_seen < ?",
        [t - 90 * 86400],
    )?;
    for (p, mut rows) in groups {
        rows.sort_by_key(|f| std::cmp::Reverse((f.info["end"].as_i64(), f.info["id"].as_u64())));
        let last = rows[0].info["end"].as_i64().unwrap();
        if last < t - WEEK {
            continue;
        }
        let earliest = rows.last().unwrap().info["end"].as_i64().unwrap();
        let key = p.key();
        tx.execute(
            "INSERT INTO ci_incidents(repo,pattern,first_seen,last_seen) VALUES(?,?,?,?)
            ON CONFLICT(repo,pattern) DO UPDATE SET first_seen=min(first_seen,excluded.first_seen),
              last_seen=max(last_seen,excluded.last_seen)
              WHERE first_seen>excluded.first_seen OR last_seen<excluded.last_seen",
            params![p.repo, key, earliest, last],
        )?;
        let (id, since): (String, i64) = tx.query_row(
            "SELECT id,first_seen FROM ci_incidents WHERE repo=? AND pattern=?",
            params![p.repo, key],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let resolutions = super::resolutions::history(tx, &rows, p.machine, &id, t)?;
        rows.retain(|f| f.info["end"].as_i64().unwrap() >= t - WEEK);
        if rows.len() < 2 && resolutions["total"] == 0 {
            continue;
        }
        let first = rows.last().unwrap().info["end"].as_i64().unwrap();
        let mut prs = BTreeSet::new();
        let mut runs = BTreeSet::new();
        let mut history = Vec::new();
        let mut bins = [0u32; 7];
        let mut replaced = 0;
        for f in &rows {
            let v = &f.info;
            if let Some(pr) = v["pr"].as_u64() {
                prs.insert(pr);
            }
            runs.insert(v["run_id"].as_u64().unwrap());
            let age = (t - v["end"].as_i64().unwrap()) / 86400;
            bins[6 - age.min(6) as usize] += 1;
            let superseded = v["superseded"] == true;
            replaced += usize::from(superseded);
            if history.len() < 20 {
                let sha = f.field("sha");
                let rev = sha
                    .get(..8)
                    .filter(|s| s.bytes().all(|b| b.is_ascii_hexdigit()));
                history.push(
                    json!({"run_id":v["run_id"],"attempt":v["attempt"],"job_id":v["id"],
                   "pr":v["pr"],"sha":rev,"end":v["end"],"superseded":superseded}),
                );
            }
        }
        let members: Vec<_> = rows
            .iter()
            .filter(|f| f.info["superseded"] != true && f.info["end"].as_i64().unwrap() > t - 86400)
            .map(|f| json!([f.info["id"], f.info["end"]]))
            .collect();
        let f = rows[0];
        let check = if p.hosting == "GitHub-hosted" && p.symptom == "Disk space exhausted" {
            "Check the first failed write and disk use on the hosted runner. Freeing space on this PC cannot help."
        } else {
            &f.diagnosis.next
        };
        series.push(
            json!({"id":id,"repo":p.repo,"title":f.diagnosis.title,"workflow":p.workflow,
            "job":p.job,"pool":p.pool,"hosting":p.hosting,"shared":p.shared,
            "test":p.symptom.strip_prefix("pytest:"),"signal":p.signal,"check":check,
            "resolutions":resolutions,"since":since,"last":last,"first":first,"jobs":rows.len(),"runs":runs.len(),
            "prs":prs.len(),"bins":bins,"superseded":replaced,"history":history,"members":members}),
        );
    }
    if let Some(tx) = transaction {
        tx.commit()?;
    }
    series.sort_by_key(|v| std::cmp::Reverse(v["last"].as_i64()));
    Ok(series)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diagnostics::{classify, store};
    const T: i64 = 1_800_000_000;

    fn fail(id: u64, msg: &str) -> Failure {
        Failure {
            info: json!({"repo":"team/demo","job":"backend","workflow":"Checks","pool":"ubuntu-latest",
                "runner":format!("GitHub Actions {id}"),"self_hosted":false,"id":id,"end":T-120+id as i64,
                "sha":"abcdef1234567890","run_id":id*10,"pr":id,"attempt":1}),
            diagnosis: classify::analyze("failure", msg.as_bytes(), "log"),
            ..Default::default()
        }
    }
    const DISK: &str = "##[error]no space left on device";
    fn db() -> Connection {
        let c = Connection::open_in_memory().unwrap();
        init(&c).unwrap();
        c
    }
    #[test]
    fn repeat_requires_same_scope_and_evidence() {
        let c = db();
        for (field, value) in [
            ("repo", json!("team/second")),
            ("pool", json!("windows-latest")),
            ("workflow", json!("Coverage")),
            ("job", json!("publish")),
            ("self_hosted", json!(true)),
        ] {
            let mut b = fail(2, DISK);
            b.info[field] = value;
            assert!(build(&c, &[fail(1, DISK), b], T).unwrap().is_empty());
        }
        let mut a = fail(1, DISK);
        let mut b = fail(2, DISK);
        a.info["self_hosted"] = true.into();
        b.info["self_hosted"] = true.into();
        assert!(build(&c, &[a, b], T).unwrap().is_empty());
        assert!(build(&c, &[fail(1, ""), fail(2, "")], T)
            .unwrap()
            .is_empty());
        let mut retry = fail(2, DISK);
        retry.info["superseded"] = true.into();
        let groups = build(&c, &[fail(1, DISK), retry], T).unwrap();
        assert_eq!(groups[0]["members"], json!([[1, T - 119]]));
        assert_eq!(groups[0]["prs"], 2);
        assert_eq!(groups[0]["superseded"], 1);
        assert_eq!(groups[0]["bins"][6], 2);
        assert_eq!(groups[0]["shared"], true);
        assert!(groups[0]["check"].as_str().unwrap().contains("hosted"));
        assert!(build(&c, &[fail(1, DISK), fail(2, DISK)], T + WEEK)
            .unwrap()
            .is_empty());
    }
    #[test]
    fn names_are_advisory_without_a_specific_single_case_signal() {
        let c = db();
        let named = "FAILED tests/test_one.py::test_a";
        let socket = format!("{named}\nE OSError: AF_UNIX path too long");
        for (msg, shared) in [
            (named.to_string(), false),
            (socket.clone(), true),
            (
                format!("{socket}\nFAILED tests/test_other.py::test_b"),
                false,
            ),
        ] {
            let v = build(&c, &[fail(1, &msg), fail(2, &msg)], T).unwrap();
            assert_eq!(v.len(), 1);
            assert_eq!(v[0]["shared"], shared);
            assert!(!v[0].to_string().contains("OSError"));
        }
        assert!(build(&c, &[fail(1, &socket), fail(2, named)], T)
            .unwrap()
            .is_empty());
    }
    #[test]
    fn tests_that_share_a_short_name_never_share_an_investigation() {
        let c = db();
        let socket = |node: &str| format!("FAILED {node}\nE OSError: AF_UNIX path too long");
        let users = socket("tests/unit/test_api.py::TestUsers::test_create");
        let other_file = socket("tests/integration/test_api.py::TestUsers::test_create");
        let other_class = socket("tests/unit/test_api.py::TestProjects::test_create");
        for other in [other_file, other_class] {
            assert!(build(&c, &[fail(1, &users), fail(2, &other)], T)
                .unwrap()
                .is_empty());
        }
        let windows = socket("tests\\unit\\test_api.py::TestUsers::test_create[a]");
        let same = build(&c, &[fail(1, &users), fail(2, &windows)], T).unwrap();
        assert_eq!(same[0]["shared"], true);
        assert!(!same[0].to_string().contains("tests/unit"));
        // Findings saved before the key existed still group, without a shared claim.
        let mut old = [fail(1, &users), fail(2, &users)];
        old.iter_mut().for_each(|f| f.diagnosis.test_key = None);
        assert_eq!(build(&c, &old, T).unwrap()[0]["shared"], false);
    }
    #[test]
    fn identity_survives_restart_and_late_backfill() {
        let path = std::env::temp_dir().join(format!(
            "stq-incidents-{}.sqlite",
            getrandom::u64().unwrap()
        ));
        let open = || {
            let c = Connection::open(&path).unwrap();
            init(&c).unwrap();
            c
        };
        let a = build(&open(), &[fail(2, DISK), fail(3, DISK)], T).unwrap();
        let b = build(&open(), &[fail(3, DISK), fail(1, DISK), fail(2, DISK)], T).unwrap();
        assert_eq!(a[0]["id"], b[0]["id"]);
        assert_eq!(b[0]["since"], T - 119);
        assert_eq!(b[0]["jobs"], 3);
        std::fs::remove_file(path).unwrap();
    }
    #[test]
    #[ignore = "Read-only local audit replay with STQ_INCIDENT_AUDIT"]
    fn replay_incidents() {
        let path = std::path::PathBuf::from(std::env::var_os("STQ_INCIDENT_AUDIT").unwrap());
        let t = crate::model::now();
        let failures =
            store::replay_failures(&path, t - super::super::resolutions::WINDOW, t).unwrap();
        let c = db();
        c.execute(
            "ATTACH DATABASE ? AS audit",
            [format!(
                "file:{}?mode=ro",
                path.to_string_lossy().replace('\\', "/")
            )],
        )
        .unwrap();
        c.execute_batch(
            "CREATE TABLE jobs AS SELECT repo,job,run,attempt,ended,failed,details FROM audit.jobs;
            CREATE INDEX ci_branch_jobs ON jobs(repo,json_extract(details,'$.branch'),ended);
            DETACH DATABASE audit;",
        )
        .unwrap();
        let started = std::time::Instant::now();
        let series = build(&c, &failures, t).unwrap();
        println!("Incident replay took {:?}", started.elapsed());
        assert_eq!(build(&c, &failures, t).unwrap(), series);
        let mut ids = BTreeSet::new();
        let mut matched = 0;
        println!("{} failed jobs, {} series", failures.len(), series.len());
        for s in &series {
            assert!(ids.insert(s["id"].as_str().unwrap()));
            matched += s["jobs"].as_u64().unwrap();
            let r = &s["resolutions"];
            println!(
                "{} changed revisions, {} same SHA, {} returned",
                r["candidates"], r["retries"], r["returned"]
            );
            println!(
                "{}: {} jobs / {} PRs, {} superseded, shared={}",
                s["title"], s["jobs"], s["prs"], s["superseded"], s["shared"]
            );
        }
        let total = |k: &str| {
            series
                .iter()
                .filter_map(|s| s["resolutions"][k].as_u64())
                .sum::<u64>()
        };
        let recent = failures
            .iter()
            .filter(|f| f.info["end"].as_i64().is_some_and(|end| end >= t - WEEK))
            .count();
        println!("Last week {recent} failed jobs, {matched} matched, {} had a prior changed pass. {} changed pairs, {} retries, {} verified.",total("prior_matches"),total("candidates"),total("retries"),total("verified"));
        assert!(matched <= failures.len() as u64);
    }
}
