use super::{
    classify::{self, Finding},
    Failure, Report,
};
use crate::{github::Client, metrics::job_info, model::*};
use rusqlite::{params, Connection, Result};
use serde_json::Value;
use std::{path::Path, sync::Arc, time::Duration};

#[derive(Clone, Default)]
pub(crate) struct Catchup {
    pub(crate) revision: String,
    pub(crate) bytes: Arc<Vec<u8>>,
}

pub(super) struct Store {
    db: Connection,
    repos: Vec<String>,
    pub(super) fleet: crate::usage::Fleet,
    usage: crate::usage::Usage,
    catchup: Catchup,
}
fn decode<T: serde::de::DeserializeOwned>(s: String) -> Result<T> {
    serde_json::from_str(&s).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(s.len(), rusqlite::types::Type::Text, Box::new(e))
    })
}
// Both the live list and offline replay must agree about superseded attempts.
const FAILURE_SELECT: &str = "SELECT j.details,j.finding,
              EXISTS(SELECT 1 FROM attempts a WHERE a.repo=j.repo AND a.run=j.run AND a.attempt>j.attempt AND json_extract(a.summary,'$.result')='success')
              OR EXISTS(SELECT 1 FROM jobs k WHERE k.repo=j.repo AND k.run=j.run AND k.attempt>j.attempt
                  AND json_extract(k.details,'$.job')=json_extract(j.details,'$.job'))
             FROM jobs j";

fn failure_row(r: &rusqlite::Row<'_>) -> Result<Failure> {
    let mut info: Value = decode(r.get(0)?)?;
    // Keep historical failures visible in Diagnose after their retry leaves the live window.
    info["superseded"] = r.get::<_, bool>(2)?.into();
    let text: Option<String> = r.get(1)?;
    let diagnosis = match text {
        Some(s) => decode(s)?,
        None => Finding {
            category: "Pending".into(),
            title: "Awaiting scan".into(),
            confidence: "Pending".into(),
            evidence: "Reading evidence from GitHub.".into(),
            next: "Wait for the scan to complete.".into(),
            source: "pending".into(),
            signature: String::new(),
            failed_tests: None,
            signals: vec![],
        },
    };
    Ok(Failure {
        info,
        diagnosis,
        ..Failure::default()
    })
}

pub(crate) fn replay_failures(path: &Path, since: i64, end: i64) -> Result<Vec<Failure>> {
    let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let mut stmt = db.prepare(&format!(
        "{FAILURE_SELECT}
        WHERE j.failed=1 AND j.ended BETWEEN ?1 AND ?2 ORDER BY j.ended DESC,j.job DESC"
    ))?;
    let rows = stmt.query_map([since, end], failure_row)?;
    rows.collect()
}

/// Seed the expanded scope without renaming the database in use by running readers.
pub(crate) fn carry_forward(source: &Path, destination: &Path, repos: &[String]) -> Result<()> {
    if source == destination
        || !source
            .try_exists()
            .map_err(|_| rusqlite::Error::InvalidPath(source.to_owned()))?
    {
        return Ok(());
    }
    let mut target = Store::open(Some(destination), repos.to_vec())?;
    target.db.execute(
        "ATTACH DATABASE ?1 AS previous",
        [source
            .to_str()
            .ok_or_else(|| rusqlite::Error::InvalidPath(source.to_owned()))?],
    )?;
    let tx = target.db.transaction()?;
    let has_incidents:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM previous.sqlite_master WHERE type='table' AND name='ci_incidents')",[],|r|r.get(0))?;
    let has_reviews:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM previous.sqlite_master WHERE type='table' AND name='ci_reviews')",[],|r|r.get(0))?;
    for repo in repos {
        if has_reviews {
            tx.execute("INSERT OR IGNORE INTO main.ci_reviews(repo,incident,failed,passed,before_sha,after_sha,kind,reviewed)
                SELECT repo,incident,failed,passed,before_sha,after_sha,kind,reviewed FROM previous.ci_reviews WHERE repo=?1",[repo])?;
        }
        if has_incidents {
            tx.execute("INSERT OR IGNORE INTO main.ci_incidents(repo,pattern,id,first_seen,last_seen)
                SELECT repo,pattern,id,first_seen,last_seen FROM previous.ci_incidents WHERE repo=?1",[repo])?;
        }
        tx.execute("INSERT OR IGNORE INTO main.attempts(repo,run,attempt,ended,failed,summary,tries,checked)
            SELECT repo,run,attempt,ended,failed,summary,tries,checked FROM previous.attempts WHERE repo=?1 ORDER BY rowid",[repo])?;
        tx.execute("INSERT OR IGNORE INTO main.jobs(repo,job,run,attempt,ended,failed,details,finding,tries,checked)
            SELECT repo,job,run,attempt,ended,failed,details,finding,tries,checked FROM previous.jobs WHERE repo=?1 ORDER BY rowid",[repo])?;
    }
    tx.commit()
}
impl Store {
    pub fn open(path: Option<&Path>, repos: Vec<String>) -> Result<Self> {
        let db = match path {
            Some(p) => Connection::open(p)?,
            None => Connection::open_in_memory()?,
        };
        db.busy_timeout(Duration::from_secs(2))?;
        db.execute_batch(
            "PRAGMA trusted_schema=OFF;
          CREATE TABLE IF NOT EXISTS attempts (
            repo TEXT, run INTEGER, attempt INTEGER, ended INTEGER, failed INTEGER,
            summary TEXT NOT NULL, tries INTEGER DEFAULT 0, checked INTEGER DEFAULT 0,
            PRIMARY KEY(repo,run,attempt));
          CREATE TABLE IF NOT EXISTS jobs (
            repo TEXT, job INTEGER, run INTEGER, attempt INTEGER, ended INTEGER, failed INTEGER,
            details TEXT NOT NULL, finding TEXT, tries INTEGER DEFAULT 0, checked INTEGER DEFAULT 0,
            PRIMARY KEY(repo,job));
          CREATE INDEX IF NOT EXISTS recent_jobs ON jobs(ended DESC);
          CREATE INDEX IF NOT EXISTS ci_branch_jobs ON jobs(repo,json_extract(details,'$.branch'),ended);
          CREATE INDEX IF NOT EXISTS job_attempt ON jobs(repo,run,attempt,failed);
          CREATE INDEX IF NOT EXISTS recent_attempts ON attempts(ended DESC);",
        )?;
        super::incidents::init(&db)?;
        Ok(Self {
            db,
            repos,
            fleet: Default::default(),
            usage: Default::default(),
            catchup: Default::default(),
        })
    }
    // Once per poll on the background worker, never on each screen refresh.
    pub fn refresh_usage(&mut self) {
        self.catchup = self.catchup(now()).unwrap_or_default();
        self.usage =
            crate::usage::summarize(&self.db, &self.repos, &self.fleet, now()).unwrap_or_default();
    }
    // This runs on the history worker. No new GitHub calls or per-viewer queries.
    // A late import keeps its arrival sequence even if the run ended hours ago.
    fn catchup(&self, t: i64) -> Result<Catchup> {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut q = self.db.prepare(
            "SELECT a.rowid,a.summary,
                (SELECT max(f.attempt) FROM attempts f WHERE f.repo=a.repo AND f.run=a.run
                    AND f.attempt<a.attempt AND f.failed=1)
             FROM attempts a WHERE a.ended>?1 AND a.ended<=?2
                AND NOT EXISTS (SELECT 1 FROM attempts b WHERE b.repo=a.repo AND b.run=a.run
                    AND b.attempt>a.attempt AND b.ended<=?2)
             ORDER BY a.ended DESC, a.rowid DESC",
        )?;
        let mut data = q.query([t - 86400, t])?;
        let mut runs = Vec::new();
        let mut seq = 0;
        while let Some(row) = data.next()? {
            let f: Finish = decode(row.get(1)?)?;
            if !self.repos.contains(&f.repo) || !valid_repo(&f.repo) {
                continue;
            }
            let arrival = row.get::<_, i64>(0)?;
            seq = seq.max(arrival);
            let previous = row.get::<_, Option<u64>>(2)?;
            let outcome = if f.result == "success" {
                if previous.is_some() {
                    "recovered"
                } else {
                    "passed"
                }
            } else if failed_status(&f.result) {
                "failed"
            } else {
                "other"
            };
            runs.push(
                serde_json::json!({"seq":arrival,"repo":f.repo,"id":f.id,"attempt":f.attempt.max(1),
                "sha":f.sha,"start":f.duration_s.and_then(|v|f.end.checked_sub(v)).filter(|s|*s>0&&*s<=f.end),
                "workflow":safe(&f.workflow).chars().take(100).collect::<String>(),
                "branch":safe(&f.branch).chars().take(96).collect::<String>(),
                "pr":f.pr,"end":f.end,"result":f.result,"outcome":outcome,"previous":previous}),
            );
        }
        let (stored, oldest): (usize, Option<i64>) =
            self.db
                .query_row("SELECT count(*),min(ended) FROM attempts", [], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })?;
        let mut view = serde_json::json!({"schema":1,"seq":seq,"runs":runs,"oldest":oldest,"capped":stored>=5000});
        let mut hash = DefaultHasher::new();
        view.hash(&mut hash);
        let revision = format!("{:016x}", hash.finish());
        view["revision"] = revision.clone().into();
        view["at"] = t.into();
        Ok(Catchup {
            revision,
            bytes: Arc::new(serde_json::to_vec(&view).unwrap_or_default()),
        })
    }
    pub fn record(&mut self, runs: &[Finish], jobs: &[Job], t: i64) -> Result<()> {
        let tx = self.db.transaction()?;
        let since = t - 90 * 86400;
        {
            let mut save=tx.prepare_cached("INSERT OR IGNORE INTO attempts(repo,run,attempt,ended,failed,summary) VALUES(?,?,?,?,?,?)")?;
            for r in runs
                .iter()
                .filter(|r| self.repos.contains(&r.repo) && r.end >= since && r.id != 0)
            {
                let fail = failed_status(&r.result);
                save.execute(params![
                    r.repo,
                    r.id,
                    r.attempt.max(1),
                    r.end,
                    fail,
                    serde_json::to_string(r).unwrap()
                ])?;
            }
            let mut save=tx.prepare_cached("INSERT OR IGNORE INTO jobs(repo,job,run,attempt,ended,failed,details) VALUES(?,?,?,?,?,?,?)")?;
            for j in jobs.iter().filter(|j| {
                self.repos.contains(&j.repo) && j.finished() && j.end >= since && j.data.id != 0
            }) {
                let mut details = job_info(j, t);
                if self.fleet.contains(&(j.repo.clone(), j.runner().into())) {
                    details["self_hosted"] = true.into();
                }
                save.execute(params![
                    j.repo,
                    j.data.id,
                    j.run.id,
                    j.run.run_attempt.max(1),
                    j.end,
                    j.failed(),
                    details.to_string()
                ])?;
            }
        }
        for table in ["jobs", "attempts"] {
            let cap = if table == "jobs" { 20000 } else { 5000 };
            tx.execute(&format!("DELETE FROM {table} WHERE ended<?"), [since])?;
            tx.execute(&format!("DELETE FROM {table} WHERE rowid IN (SELECT rowid FROM {table} ORDER BY ended DESC,rowid DESC LIMIT -1 OFFSET {cap})"),[])?;
        }
        tx.commit()
    }
    pub fn missing(&self, t: i64) -> Result<Vec<Finish>> {
        let mut q=self.db.prepare("SELECT a.summary FROM attempts a WHERE a.failed=1 AND a.tries<3 AND a.checked<? AND NOT EXISTS
          (SELECT 1 FROM jobs j WHERE j.repo=a.repo AND j.run=a.run AND j.attempt=a.attempt AND j.failed=1)
          ORDER BY a.ended DESC LIMIT 8")?;
        let results = q.query_map([t - 300], |r| decode(r.get(0)?))?;
        results.collect()
    }
    pub fn backfill(&mut self, api: &Client) -> Result<()> {
        for f in self.missing(now())? {
            if api.cooling_down() {
                break;
            }
            if !self.repos.contains(&f.repo) || !valid_repo(&f.repo) {
                continue;
            }
            let run = Run {
                id: f.id,
                event: f.event.clone(),
                repository: f.private.map(|private| RepoInfo {
                    private: Some(private),
                }),
                name: Some(f.workflow.clone()),
                run_attempt: f.attempt.max(1),
                head_branch: Some(f.branch.clone()),
                head_sha: f.sha.clone(),
                pull_requests: f
                    .pr
                    .map(|number| Pr { number, base: None })
                    .into_iter()
                    .collect(),
                status: "completed".into(),
                ..Run::default()
            };
            let result = api.jobs(&f.repo, &run);
            if api.cooling_down() && result.is_err() {
                break;
            }
            self.db.execute(
                "UPDATE attempts SET tries=tries+1,checked=? WHERE repo=? AND run=? AND attempt=?",
                params![now(), f.repo, f.id, f.attempt.max(1)],
            )?;
            if let Ok(jobs) = result {
                self.record(&[], &jobs, now())?
            }
        }
        Ok(())
    }
    pub fn pending(&self, t: i64) -> Result<Vec<(String, u64, String)>> {
        let mut q=self.db.prepare("SELECT repo,job,details FROM jobs WHERE failed=1 AND tries<3 AND checked<? ORDER BY ended DESC LIMIT 12")?;
        let rows = q.query_map([t - 300], |row| {
            let meta: Value = decode(row.get(2)?)?;
            Ok((
                row.get(0)?,
                row.get(1)?,
                meta["status"].as_str().unwrap_or("failure").to_owned(),
            ))
        })?;
        rows.collect()
    }
    pub fn save(&self, repo: &str, id: u64, f: &Finding, t: i64) -> Result<()> {
        let retry =
            matches!(f.source.as_str(), "metadata" | "annotation") && f.category == "Unknown";
        self.db.execute("UPDATE jobs SET finding=?,checked=?,tries=CASE WHEN ? THEN tries+1 ELSE 3 END WHERE repo=? AND job=?",
            params![serde_json::to_string(f).unwrap(),t,retry,repo,id])?;
        Ok(())
    }
}
pub(super) fn read_incidents(db: &Connection, repos: &[String], t: i64) -> Result<Vec<Value>> {
    let mut q = db.prepare(&format!(
        "{FAILURE_SELECT}
          WHERE j.failed=1 AND j.finding IS NOT NULL AND j.ended BETWEEN ? AND ?"
    ))?;
    let mut failures = q
        .query_map([t - super::resolutions::WINDOW, t], failure_row)?
        .collect::<Result<Vec<_>>>()?;
    failures.retain(|f| repos.iter().any(|repo| repo == f.field("repo")));
    super::incidents::build(db, &failures, t)
}
impl Store {
    pub fn snapshot(&self) -> Result<(Report, Vec<Value>)> {
        let mut q = self.db.prepare(&format!(
            "{FAILURE_SELECT} WHERE j.rowid IN (SELECT item FROM
                 (SELECT rowid AS item,row_number() OVER(PARTITION BY repo ORDER BY ended DESC,job DESC) AS pos
                  FROM jobs WHERE failed=1) WHERE pos<=50 ORDER BY pos LIMIT 200)
             ORDER BY j.ended DESC,j.job DESC"
        ))?;
        let mut cases = q.query_map([], failure_row)?.collect::<Result<Vec<_>>>()?;
        for i in 0..cases.len() {
            let current = &cases[i];
            let matches: Vec<_> = cases
                .iter()
                .filter(|c| {
                    current.info["repo"] == c.info["repo"]
                        && !matches!(current.diagnosis.category.as_str(), "Unknown" | "Pending")
                        && current.diagnosis.signature == c.diagnosis.signature
                })
                .collect();
            let count = matches.len();
            let runners = matches
                .iter()
                .map(|f| f.field("runner"))
                .filter(|s| !s.is_empty())
                .collect::<std::collections::BTreeSet<_>>();
            let prs = matches
                .iter()
                .filter_map(|f| f.info["pr"].as_u64())
                .collect::<std::collections::BTreeSet<_>>();
            let context = if count > 1 {
                let mut note = format!(" Seen in {count} jobs");
                if prs.len() > 1 {
                    note.push_str(&format!(" across {} PRs", prs.len()))
                }
                if runners.len() == 1 && matches.iter().all(|f| !f.field("runner").is_empty()) {
                    note.push_str(", all on the same runner");
                } else if runners.len() > 1 {
                    note.push_str(&format!(" on {} runners", runners.len()))
                }
                note.push('.');
                note
            } else {
                String::new()
            };
            cases[i].diagnosis.evidence.push_str(&context);
            cases[i].similar = count.saturating_sub(1);
            cases[i].handoff = cases[i].brief();
        }
        let history = self
            .db
            .prepare("SELECT details FROM jobs WHERE rowid IN (SELECT item FROM
                (SELECT rowid AS item,row_number() OVER(PARTITION BY repo ORDER BY ended DESC,job DESC) AS pos
                 FROM jobs) WHERE pos<=50 ORDER BY pos LIMIT 200)
              ORDER BY ended DESC,job DESC")?
            .query_map([], |r| decode(r.get(0)?))?
            .collect::<Result<Vec<Value>>>()?;
        let (jobs,runs,pending,missing)=self.db.query_row("SELECT (SELECT COUNT(*) FROM jobs),(SELECT COUNT(*) FROM attempts),
            (SELECT COUNT(*) FROM jobs WHERE failed=1 AND finding IS NULL),
            (SELECT COUNT(*) FROM attempts a WHERE failed=1 AND NOT EXISTS (SELECT 1 FROM jobs j WHERE j.repo=a.repo AND j.run=a.run AND j.attempt=a.attempt AND j.failed=1))",
            [],|r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?;
        Ok((
            Report {
                catchup: self.catchup.clone(),
                usage: self.usage.clone(),
                incidents: read_incidents(&self.db, &self.repos, now())?,
                failures: cases,
                jobs,
                runs,
                pending,
                missing,
                updated: now(),
                ..Report::default()
            },
            history,
        ))
    }
    // Older installations retained named test failures before we extracted
    // signal tags. Only revisit two of the latest 24 test jobs per cycle.
    fn legacy_tests(&self, t: i64) -> Result<Vec<(String, u64, Finding)>> {
        let mut stmt = self.db.prepare(
            "SELECT repo,job,finding FROM
              (SELECT repo,job,finding FROM jobs WHERE failed=1 AND ended>=?
               AND json_extract(finding,'$.category')='Tests' ORDER BY ended DESC LIMIT 24)
             WHERE json_type(finding,'$.signals') IS NULL LIMIT 2",
        )?;
        let rows = stmt.query_map([t - 7 * 86400], |r| {
            Ok((r.get(0)?, r.get(1)?, decode(r.get(2)?)?))
        })?;
        rows.collect()
    }
    pub fn refresh_test_signals(&self, api: &Client) -> Result<bool> {
        let mut changed = false;
        for (repo, id, mut finding) in self.legacy_tests(now())? {
            if api.cooling_down() {
                break;
            }
            if !self.repos.contains(&repo) {
                continue;
            }
            finding.signals = super::review_signals(api, &repo, id);
            if api.cooling_down() {
                break;
            }
            self.save(&repo, id, &finding, now())?;
            changed = true;
        }
        Ok(changed)
    }
    pub fn scan(&self, api: &Client, callback: impl Fn() -> Result<()>) -> Result<()> {
        for (repo, id, status) in self.pending(now())? {
            if api.cooling_down() {
                break;
            }
            if !self.repos.contains(&repo) {
                continue;
            }
            let (bytes, source) = api.evidence(&repo, id);
            if source == "metadata" && api.cooling_down() {
                break;
            }
            self.save(
                &repo,
                id,
                &classify::analyze(&status, &bytes, source),
                now(),
            )?;
            callback()?;
        }
        Ok(())
    }
}

/// Query older jobs without requiring a collector or a network connection.
pub fn history(repos: &[String], flags: &[String]) -> std::result::Result<(), String> {
    let (mut pr, mut run, mut limit, mut json, mut failed) = (None, None, 50, false, false);
    let mut args = flags.iter();
    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--json" => json = true,
            "--failed" => failed = true,
            "--pr" | "--run" | "--limit" => {
                let value = args
                    .next()
                    .and_then(|v| v.parse::<i64>().ok())
                    .filter(|v| *v > 0)
                    .ok_or("Expected a positive number")?;
                match flag.as_str() {
                    "--pr" => pr = Some(value),
                    "--run" => run = Some(value),
                    _ if value <= 1000 => limit = value,
                    _ => return Err("History limit must be 1 to 1000".into()),
                }
            }
            _ => return Err("Unknown history option".into()),
        }
    }
    let path = crate::metrics::Metrics::open(repos)
        .history_path()
        .ok_or("No history location")?;
    let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|_| {
            "No saved STQueue history for this repository list. Start the collector first."
        })?;
    let query = || -> Result<Vec<Value>> {
        db.execute_batch("PRAGMA trusted_schema=OFF")?;
        let mut q = db.prepare(
            "SELECT details,finding FROM jobs WHERE (?1 IS NULL OR json_extract(details,'$.pr')=?1)
           AND (?2 IS NULL OR run=?2) AND (?3=0 OR failed=1) ORDER BY ended DESC,job DESC LIMIT ?4",
        )?;
        let rows = q.query_map(params![pr, run, failed, limit], |r| {
            let mut row: Value = decode(r.get(0)?)?;
            if let Some(f) = r.get::<_, Option<String>>(1)? {
                row["diagnosis"] = decode(f)?;
            }
            Ok(row)
        })?;
        rows.collect()
    };
    let rows = query().map_err(|e| e.to_string())?;
    if json {
        println!("{}", serde_json::to_string(&rows).unwrap())
    } else {
        println!("STQueue · {} recorded jobs", rows.len());
        for row in rows {
            let s = |k: &str| safe(row[k].as_str().unwrap_or(""));
            let reference = row["pr"]
                .as_u64()
                .map(|p| format!("#{p}"))
                .unwrap_or_else(|| s("branch"));
            let stamp = time::OffsetDateTime::from_unix_timestamp(row["end"].as_i64().unwrap_or(0))
                .ok()
                .and_then(|t| {
                    t.format(&time::format_description::well_known::Rfc3339)
                        .ok()
                })
                .unwrap_or_default();
            println!(
                "{stamp}   {:<12}  {}  {}  {} / {}   {}",
                s("status"),
                reference,
                s("repo"),
                s("workflow"),
                s("job"),
                s("url")
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn catchup_keeps_one_result_per_repo_run_and_a_late_arrival() {
        let t = now();
        let mut s = Store::open(None, vec!["team/alpha".into(), "team/beta".into()]).unwrap();
        let run = |repo: &str, id, attempt, result: &str, end| Finish {
            repo: repo.into(),
            id,
            attempt,
            result: result.into(),
            end,
            workflow: "CI".into(),
            url: "private fixture".into(),
            ..Default::default()
        };
        s.record(
            &[
                run("team/alpha", 1, 1, "failure", t - 86410),
                run("team/alpha", 1, 2, "success", t - 100),
                run("team/beta", 1, 1, "failure", t - 10),
                run("team/alpha", 2, 1, "cancelled", t - 12),
                run("team/alpha", 3, 1, "success", t + 10),
                run("team/alpha", 4, 1, "failure", t - 86400),
                run("team/other", 5, 1, "success", t - 3),
            ],
            &[],
            t,
        )
        .unwrap();
        let get =
            |s: &Store| serde_json::from_slice::<Value>(&s.catchup(t).unwrap().bytes).unwrap();
        let before = get(&s);
        assert_eq!(before["runs"].as_array().unwrap().len(), 3);
        assert_eq!(before["runs"][0]["outcome"], "failed");
        assert_eq!(before["runs"][1]["outcome"], "other");
        assert_eq!(before["runs"][2]["outcome"], "recovered");
        assert_eq!(before["runs"][2]["previous"], 1);
        assert!(!before.to_string().contains("private fixture"));
        s.record(&[run("team/alpha", 1, 2, "success", t - 100)], &[], t)
            .unwrap();
        assert_eq!(get(&s)["revision"], before["revision"]);
        s.record(&[run("team/beta", 6, 1, "success", t - 900)], &[], t)
            .unwrap();
        let after = get(&s);
        assert!(after["runs"][3]["seq"].as_i64() > before["seq"].as_i64());
        assert_eq!(after["runs"][3]["outcome"], "passed");
    }
    /// Read-only replay of the collector's most recent failures. No workflow re-runs.
    #[test]
    #[ignore = "requires a local collector and authenticated GitHub CLI"]
    fn replay_recent_failures() {
        let audit: Value =
            serde_json::from_str(&crate::dashboard::get("/api/audit").unwrap()).unwrap();
        let repos: Vec<String> = serde_json::from_value(audit["repos"].clone()).unwrap();
        let attempts: Vec<Finish> = serde_json::from_value(audit["runs"].clone()).unwrap();
        let batch: Vec<_> = attempts
            .into_iter()
            .filter(|a| a.result == "failure")
            .take(8)
            .collect();
        assert!(!batch.is_empty());
        let mut store = Store::open(None, repos).unwrap();
        let api = Client::default();
        store.record(&batch, &[], now()).unwrap();
        store.backfill(&api).unwrap();
        store.scan(&api, || Ok(())).unwrap();
        let r = store.snapshot().unwrap().0;
        let r: Report = serde_json::from_slice(&serde_json::to_vec(&r).unwrap()).unwrap();
        for case in &r.failures {
            println!(
                "{} {} {} · {} · {} · {} · {} other matches",
                case.info["run_id"],
                case.info["id"],
                case.reference(),
                case.diagnosis.source,
                case.diagnosis.title,
                case.diagnosis.evidence,
                case.similar
            );
            assert!(case.handoff.contains(case.field("url")));
        }
        assert_eq!(r.pending + r.missing, 0);
        assert!(batch.iter().all(|a| r
            .failures
            .iter()
            .any(|c| c.info["run_id"] == a.id && c.info["attempt"] == a.attempt)));
    }

    #[test]
    fn retries_survive_the_recent_job_window() {
        let mut s = Store::open(None, vec!["team/widget".into()]).unwrap();
        let mut j = crate::tests::board()
            .jobs
            .into_iter()
            .find(Job::failed)
            .unwrap();
        let t = now();
        j.end = t;
        j.run.run_attempt = 1;
        s.record(&[], &[j.clone()], t).unwrap();
        assert_eq!(
            s.snapshot().unwrap().0.failures[0].info["superseded"],
            false
        );
        j.run.run_attempt = 2;
        j.data.id += 1;
        j.data.conclusion = Some("success".into());
        s.record(&[], &[j], t).unwrap();
        assert_eq!(s.snapshot().unwrap().0.failures[0].info["superseded"], true);
    }
    #[test]
    fn retry_unavailable_evidence_then_stop() {
        let mut store = Store::open(None, vec!["team/widget".into()]).unwrap();
        let mut j = crate::tests::board()
            .jobs
            .into_iter()
            .find(Job::failed)
            .unwrap();
        let t = now();
        j.end = t;
        store.record(&[], &[j.clone()], t).unwrap();
        for offset in [0, 301, 602] {
            assert_eq!(store.pending(t + offset).unwrap().len(), 1);
            store
                .save(
                    &j.repo,
                    j.data.id,
                    &classify::analyze("failure", &[], "metadata"),
                    t + offset,
                )
                .unwrap();
            assert!(store.pending(t + offset + 240).unwrap().is_empty());
        }
        assert!(store.pending(t + 999).unwrap().is_empty());
    }
    #[test]
    fn incident_identity_survives_scope_change_and_does_not_mix_repositories() {
        let base = std::env::temp_dir().join(format!("stq-group-{}", getrandom::u64().unwrap()));
        let a = base.with_extension("first.sqlite3");
        let b = base.with_extension("second.sqlite3");
        let repo = "demo/project";
        let repos = vec![repo.to_string()];
        let t = now();
        let id = {
            let store = Store::open(Some(&a), repos.clone()).unwrap();
            for i in 1..=3 {
                let details = serde_json::json!({"repo":repo,"run_id":i,"attempt":1,"id":i,"job":"server","workflow":"CI","pr":i,
                   "pool":"ubuntu-latest","end":t-60,"runner":"GitHub Actions 42","self_hosted":false});
                store.db.execute("INSERT INTO jobs(repo,job,run,attempt,ended,failed,details) VALUES(?,?,?,1,?,1,?)",
                    params![repo,i,i,t-60,details.to_string()]).unwrap();
                store
                    .save(
                        repo,
                        i,
                        &classify::analyze("failure", b"##[error]No space left on device", "log"),
                        t,
                    )
                    .unwrap();
            }
            let snapshot = store.snapshot().unwrap().0;
            assert_eq!(snapshot.incidents[0]["jobs"], 3);
            snapshot.incidents[0]["id"].clone()
        };
        carry_forward(&a, &b, &repos).unwrap();
        let next = Store::open(Some(&b), repos).unwrap().snapshot().unwrap().0;
        assert_eq!(next.incidents[0]["id"], id);
        let other = Store::open(Some(&b), vec!["demo/work".into()]).unwrap();
        assert!(other.snapshot().unwrap().0.incidents.is_empty());
        drop(other);
        std::fs::remove_file(a).unwrap();
        std::fs::remove_file(b).unwrap();
    }

    #[test]
    fn persists_attempts_and_distinct_jobs_without_logs() {
        let path =
            std::env::temp_dir().join(format!("stq-{}-{}.sqlite3", std::process::id(), now()));
        let t = now();
        let mut j = crate::tests::board()
            .jobs
            .into_iter()
            .find(Job::failed)
            .unwrap();
        j.end = t;
        j.run.run_attempt = 2;
        let f = Finish {
            repo: j.repo.clone(),
            id: j.run.id,
            attempt: 1,
            result: "failure".into(),
            end: t,
            ..Default::default()
        };
        let open = || Store::open(Some(&path), vec![f.repo.clone()]).unwrap();
        {
            let mut s = open();
            s.record(
                &[
                    f.clone(),
                    Finish {
                        attempt: 2,
                        ..f.clone()
                    },
                ],
                &[j.clone(), j.clone()],
                t,
            )
            .unwrap();
            assert_eq!(s.missing(t).unwrap().len(), 1);
            assert_eq!(s.missing(t).unwrap()[0].attempt, 1);
            let log = b"FAILED a/test_demo.py::test_contract[private_param] - private_body";
            s.save(
                &j.repo,
                j.data.id,
                &classify::analyze("failure", log, "job log"),
                t,
            )
            .unwrap();
        }
        {
            let mut s = open();
            s.record(&[], &[j], t).unwrap();
            let (r, h) = s.snapshot().unwrap();
            assert_eq!((r.jobs, r.runs, r.pending, h.len()), (1, 2, 0, 1));
            assert_eq!(r.failures[0].diagnosis.category, "Tests");
            assert_eq!(r.failures[0].info["attempt"], 2);
            let history = replay_failures(&path, t, t).unwrap();
            assert_eq!(history.len(), 1);
            assert_eq!(history[0].info, r.failures[0].info);
            assert!(replay_failures(&path, t + 1, t + 2).unwrap().is_empty());
            assert!(replay_failures(&path, t - 10, t - 1).unwrap().is_empty());
            assert!(s.legacy_tests(t).unwrap().is_empty());
            s.db.execute(
                "UPDATE jobs SET finding=json_remove(finding,'$.signals')",
                [],
            )
            .unwrap();
            assert_eq!(s.legacy_tests(t).unwrap().len(), 1);
            assert!(s.legacy_tests(t + 8 * 86400).unwrap().is_empty());
            assert!(s.pending(t + 500).unwrap().is_empty());
            assert!(!String::from_utf8_lossy(&std::fs::read(&path).unwrap()).contains("private_"));
            s.record(&[], &[], t + 91 * 86400).unwrap();
            assert_eq!(s.snapshot().unwrap().0.jobs, 0);
        }
        std::fs::remove_file(path).unwrap();
    }
}
