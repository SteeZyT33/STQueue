//! Workload share and gross USD estimates from completed jobs in the local audit.
use crate::artifacts::Summary;
use rusqlite::{Connection, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use time::OffsetDateTime;

pub type Fleet = HashSet<(String, String)>;
const TARGET: u8 = 99;
const DAY: i64 = 86400;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Usage {
    pub as_of: i64,
    pub target_pct: u8,
    pub storage_at: i64,
    pub scopes: Vec<Scope>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Scope {
    pub repo: String, // empty for the combined view
    pub day: Window,
    pub week: Window,
    pub month: Window,
    pub artifact_bytes: Option<u64>,
    pub artifact_month_usd: Option<f64>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Window {
    pub since: i64,
    pub first_end: Option<i64>,
    pub local_s: u64,
    pub hosted_s: u64,
    pub unknown_s: u64,
    pub local_jobs: u64,
    pub hosted_jobs: u64,
    pub unknown_jobs: u64,
    pub blocked: u64,
    pub unassigned: u64,
    pub missing_attempts: u64,
    pub missing_time: u64,
    pub local_pct: Option<f64>,
    pub local_job_pct: Option<f64>,
    pub on_target: Option<bool>,
    pub priced_minutes: u64,
    pub free_jobs: u64,
    pub unpriced_jobs: u64,
    pub assumed_private: u64,
    pub compute_usd: Option<f64>,
    pub top_hosted: Option<HostedJob>,
    #[serde(skip)]
    milli_usd: u64,
}

// Give the user a direct audit link without sending full job history to the phone.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HostedJob {
    pub repo: String,
    pub id: u64,
    pub run_id: u64,
    pub job: String,
    pub duration_s: u64,
    pub compute_usd: f64,
    pub reason: String,
}

impl Usage {
    pub fn print(&self) -> std::result::Result<(), String> {
        if self.scopes.is_empty() {
            return Err("Waiting for audit history".into());
        }
        println!(
            "Recorded job time · {}% local goal · USD estimates before allowances",
            self.target_pct
        );
        for s in &self.scopes {
            if self.scopes.len() == 2 && s.repo.is_empty() {
                continue;
            }
            let repo = if s.repo.is_empty() {
                "All repositories"
            } else {
                &s.repo
            };
            let storage = s
                .artifact_month_usd
                .map_or("unavailable".into(), |v| format!("${v:.2}/mo"));
            println!("\n{repo}    GitHub artifacts at current size  {storage}");
            for (name, w) in [("24h", &s.day), ("7d", &s.week), ("MTD", &s.month)] {
                let share = w.local_pct.map_or("—".into(), |n| format!("{n:.2}%"));
                let cost = w.compute_usd.map_or("—".into(), |v| format!("${v:.3}"));
                let goal = match w.on_target {
                    Some(true) => "met",
                    Some(false) => "below",
                    None => "n/a",
                };
                println!("{name:3}  {share:>7} {goal:5}   {} local   {} GH   {cost} compute   {} blocked   {} unpriced   {} runs without jobs",
                    w.local_jobs,w.hosted_jobs,w.blocked,w.unpriced_jobs,w.missing_attempts);
            }
        }
        Ok(())
    }
    pub fn add_storage(&mut self, summary: &Summary) {
        if summary.updated == 0 || !summary.notes.is_empty() || self.as_of - summary.updated > 3900
        {
            return;
        }
        self.storage_at = summary.updated;
        for scope in &mut self.scopes {
            let bytes = summary
                .groups
                .iter()
                .filter(|g| g.source == "github" && (scope.repo.is_empty() || g.repo == scope.repo))
                .map(|g| g.bytes)
                .sum::<u64>();
            scope.artifact_bytes = Some(bytes);
            // Constant footprint for one month. Keep separate from window compute.
            scope.artifact_month_usd = Some(bytes as f64 / 1_000_000_000.0 * 0.25);
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Sample {
    repo: String,
    id: u64,
    run_id: u64,
    runner: String,
    runner_group: Option<String>,
    self_hosted: bool,
    pool: String,
    status: String,
    duration_s: Option<u64>,
    private: Option<bool>,
    event: String,
    workflow: String,
    job: String,
    pr: Option<u64>,
}

// Standard GitHub-hosted images only. A custom or larger SKU needs its own rate.
// https://docs.github.com/en/billing/reference/actions-runner-pricing
fn rate(pool: &str) -> Option<u64> {
    match pool {
        "ubuntu-slim" => Some(2),
        "ubuntu-latest" | "ubuntu-22.04" | "ubuntu-24.04" | "ubuntu-26.04" => Some(6),
        "ubuntu-22.04-arm" | "ubuntu-24.04-arm" | "ubuntu-26.04-arm" => Some(5),
        "windows-latest" | "windows-2022" | "windows-2025" | "windows-11-arm" => Some(10),
        "macos-latest" | "macos-13" | "macos-14" | "macos-15" | "macos-15-intel" | "macos-26"
        | "macos-26-intel" => Some(62),
        _ => None,
    }
}
impl Sample {
    fn dependabot_update(&self) -> bool {
        // Older STQueue history lacks event. Only match the generated update job,
        // never ordinary CI on a Dependabot pull request.
        self.pr.is_none()
            && self.job == "Dependabot"
            && (self.event == "dynamic"
                || (self.event.is_empty()
                    && self
                        .workflow
                        .rsplit_once(" - Update #")
                        .is_some_and(|(_, n)| n.parse::<u64>().is_ok())))
    }
}
impl Window {
    fn record(&mut self, end: i64, j: &Sample, local: bool, blocked: bool) {
        if j.status == "skipped" {
            return;
        }
        if blocked {
            self.blocked += 1;
            return;
        }
        if j.runner.trim().is_empty() {
            self.unassigned += 1;
            return;
        }
        self.first_end = Some(self.first_end.map_or(end, |t| t.min(end)));
        let seconds = j.duration_s.unwrap_or_default();
        if seconds == 0 {
            self.missing_time += 1
        }
        if local {
            self.local_s += seconds;
            self.local_jobs += 1;
        } else if j.runner_group.as_deref() == Some("GitHub Actions")
            || j.runner.starts_with("GitHub Actions ")
        {
            self.hosted_s += seconds;
            self.hosted_jobs += 1;
            if let Some(price) = rate(&j.pool) {
                let (charge, reason) = if j.private == Some(false) || j.dependabot_update() {
                    self.free_jobs += 1;
                    (
                        0,
                        if j.private == Some(false) {
                            "Public repo"
                        } else {
                            "Dependabot update"
                        },
                    )
                } else if seconds == 0 {
                    self.unpriced_jobs += 1;
                    return;
                } else {
                    let minutes = seconds.div_ceil(60);
                    self.assumed_private += u64::from(j.private.is_none());
                    self.priced_minutes += minutes;
                    self.milli_usd += minutes * price;
                    (minutes * price, j.pool.as_str())
                };
                let usd = charge as f64 / 1000.0;
                if self.top_hosted.as_ref().is_none_or(|top| {
                    (top.compute_usd, top.duration_s, top.id) < (usd, seconds, j.id)
                }) {
                    self.top_hosted = Some(HostedJob {
                        repo: j.repo.clone(),
                        id: j.id,
                        run_id: j.run_id,
                        job: j.job.chars().take(100).collect(),
                        duration_s: seconds,
                        compute_usd: usd,
                        reason: reason.into(),
                    });
                }
            } else {
                self.unpriced_jobs += 1
            }
        } else {
            self.unknown_s += seconds;
            self.unknown_jobs += 1;
            self.unpriced_jobs += 1;
        }
    }
    fn finish(&mut self) {
        let total = self.local_s + self.hosted_s + self.unknown_s;
        let jobs = self.local_jobs + self.hosted_jobs + self.unknown_jobs;
        if total > 0 && self.local_s + self.hosted_s > 0 {
            self.local_pct = Some(100.0 * self.local_s as f64 / total as f64);
            self.on_target = Some(100 * self.local_s >= u64::from(TARGET) * total);
        }
        if jobs > 0 {
            self.local_job_pct = Some(100.0 * self.local_jobs as f64 / jobs as f64);
            if jobs > self.unpriced_jobs {
                self.compute_usd = Some(self.milli_usd as f64 / 1000.0);
            }
        }
    }
}
impl Scope {
    fn windows(&mut self) -> [&mut Window; 3] {
        [&mut self.day, &mut self.week, &mut self.month]
    }
}

pub fn summarize(db: &Connection, repos: &[String], fleet: &Fleet, t: i64) -> Result<Usage> {
    let now = OffsetDateTime::from_unix_timestamp(t).unwrap_or(OffsetDateTime::UNIX_EPOCH);
    let month = now
        .date()
        .replace_day(1)
        .unwrap()
        .midnight()
        .assume_utc()
        .unix_timestamp();
    let since = month.min(t - 7 * DAY);
    let mut scopes = vec![Scope::default(); repos.len() + 1];
    for (i, s) in scopes.iter_mut().enumerate() {
        if i > 0 {
            s.repo = repos[i - 1].clone()
        }
        s.day.since = t - DAY;
        s.week.since = t - 7 * DAY;
        s.month.since = month;
    }
    // One row per (repository, job ID) includes retries as distinct executions.
    let mut stmt = db.prepare(
        "SELECT repo,ended,details,COALESCE(json_extract(finding,'$.title')='Actions budget',0)
        FROM jobs WHERE ended BETWEEN ? AND ?",
    )?;
    let mut rows = stmt.query([since, t])?;
    while let Some(r) = rows.next()? {
        let repo: String = r.get(0)?;
        let Some(i) = repos.iter().position(|name| *name == repo) else {
            continue;
        };
        let end = r.get(1)?;
        let blocked = r.get(3)?;
        let j: Sample = serde_json::from_slice(r.get_ref(2)?.as_bytes()?).map_err(|e| {
            rusqlite::Error::FromSqlConversionFailure(2, rusqlite::types::Type::Text, Box::new(e))
        })?;
        let local = j.self_hosted
            || j.pool.eq_ignore_ascii_case("self-hosted")
            || fleet.contains(&(repo, j.runner.clone()));
        for index in [0, i + 1] {
            for w in scopes[index].windows() {
                if end >= w.since {
                    w.record(end, &j, local, blocked)
                }
            }
        }
    }
    let mut gaps=db.prepare("SELECT a.repo,a.ended FROM attempts a WHERE a.ended BETWEEN ? AND ?
        AND NOT EXISTS (SELECT 1 FROM jobs j WHERE j.repo=a.repo AND j.run=a.run AND j.attempt=a.attempt)")?;
    let mut rows = gaps.query([since, t])?;
    while let Some(r) = rows.next()? {
        let repo: String = r.get(0)?;
        let Some(i) = repos.iter().position(|name| *name == repo) else {
            continue;
        };
        let end: i64 = r.get(1)?;
        for index in [0, i + 1] {
            for w in scopes[index].windows() {
                if end >= w.since {
                    w.missing_attempts += 1
                }
            }
        }
    }
    for s in &mut scopes {
        for w in s.windows() {
            w.finish()
        }
    }
    Ok(Usage {
        as_of: t,
        target_pct: TARGET,
        storage_at: 0,
        scopes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::artifacts::Group;

    fn hosted(pool: &str, seconds: u64) -> Sample {
        Sample {
            pool: pool.into(),
            runner: "GitHub Actions 123".into(),
            duration_s: Some(seconds),
            private: Some(true),
            ..Default::default()
        }
    }
    #[test]
    fn private_rates_are_rounded_per_job_and_known_free_jobs_are_separate() {
        let mut w = Window::default();
        for (pool, s) in [
            ("ubuntu-latest", 61),
            ("ubuntu-latest", 1),
            ("windows-2025", 60),
            ("macos-15", 60),
            ("ubuntu-slim", 1),
            ("ubuntu-24.04-arm", 1),
        ] {
            w.record(1, &hosted(pool, s), false, false);
        }
        let mut j = hosted("ubuntu-latest", 76);
        j.job = "Dependabot".into();
        j.event = "dynamic".into();
        w.record(2, &j, false, false);
        j.event.clear();
        j.workflow = "pip in /backend for lib - Update #123".into();
        w.record(3, &j, false, false);
        j.event = "pull_request".into();
        j.pr = Some(4);
        w.record(4, &j, false, false);
        j.private = Some(false);
        w.record(5, &j, false, false);
        j.pool = "ubuntu-large".into();
        w.record(6, &j, false, false);
        w.finish();
        assert_eq!((w.priced_minutes, w.free_jobs, w.unpriced_jobs), (9, 3, 1));
        assert_eq!(w.compute_usd, Some(0.109));
        let top = w.top_hosted.unwrap();
        assert_eq!((top.reason.as_str(), top.compute_usd), ("macos-15", 0.062));
    }
    #[test]
    fn only_assigned_jobs_count_and_unknown_time_cannot_pass_target() {
        let mut w = Window::default();
        w.record(
            1,
            &Sample {
                duration_s: Some(20),
                ..Default::default()
            },
            false,
            true,
        );
        w.record(1, &Sample::default(), false, false);
        w.record(
            1,
            &Sample {
                status: "skipped".into(),
                ..hosted("ubuntu-latest", 50)
            },
            false,
            false,
        );
        w.record(1, &hosted("ubuntu-latest", 0), false, false);
        w.finish();
        assert_eq!((w.blocked, w.unassigned, w.missing_time), (1, 1, 1));
        assert_eq!((w.on_target, w.compute_usd), (None, None));
        w.record(2, &hosted("local", 9900), true, false);
        w.record(2, &hosted("windows-latest", 100), false, false);
        w.finish();
        assert_eq!(w.on_target, Some(true));
        w.record(
            2,
            &Sample {
                runner: "other".into(),
                duration_s: Some(1),
                ..Default::default()
            },
            false,
            false,
        );
        w.finish();
        assert_eq!(w.on_target, Some(false));
        assert_eq!(w.unpriced_jobs, 2);
        assert_eq!(w.local_job_pct, Some(25.0));
    }
    #[test]
    fn audit_windows_include_retries_once_and_isolate_repos_and_storage() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE jobs(repo,job,run,attempt,ended,details,finding,PRIMARY KEY(repo,job));
            CREATE TABLE attempts(repo,run,attempt,ended);",
        )
        .unwrap();
        let t = OffsetDateTime::from_unix_timestamp(1735776000)
            .unwrap()
            .unix_timestamp(); // Jan 2 UTC
        for (repo, id, end, name) in [
            ("a", 1, t - 2 * DAY, "pc"),
            ("a", 2, t, "pc"),
            ("a", 2, t, "pc"),
            ("b", 1, t, "GitHub Actions 12"),
            ("b", 2, t - 8 * DAY, "pc"),
            ("c", 1, t, "pc"),
        ] {
            let details = serde_json::json!({"runner":name,"pool":"ubuntu-latest","duration_s":60})
                .to_string();
            db.execute(
                "INSERT OR IGNORE INTO jobs VALUES(?,?,1,?,?,?,NULL)",
                rusqlite::params![repo, id, id, end, details],
            )
            .unwrap();
        }
        db.execute("INSERT INTO attempts VALUES('a',1,3,?)", [t])
            .unwrap();
        db.execute("INSERT INTO attempts VALUES('a',1,2,?)", [t])
            .unwrap();
        let mut u = summarize(
            &db,
            &["a".into(), "b".into()],
            &Fleet::from([("a".into(), "pc".into())]),
            t,
        )
        .unwrap();
        let all = &u.scopes[0];
        assert_eq!(
            (
                all.week.local_jobs,
                all.week.hosted_jobs,
                all.week.missing_attempts
            ),
            (2, 1, 1)
        );
        assert_eq!(
            (all.day.local_pct, all.month.local_pct),
            (Some(50.0), Some(50.0))
        );
        assert_eq!(all.week.assumed_private, 1);
        assert_eq!(u.scopes[1].week.local_pct, Some(100.0));
        assert_eq!(u.scopes[2].week.local_pct, Some(0.0));
        let mut a = Summary {
            updated: t,
            notes: vec!["incomplete".into()],
            groups: vec![
                Group {
                    repo: "a".into(),
                    source: "local".into(),
                    bytes: 9000000000,
                    ..Default::default()
                },
                Group {
                    repo: "b".into(),
                    source: "github".into(),
                    bytes: 1000000000,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        u.add_storage(&a);
        assert_eq!(u.scopes[0].artifact_month_usd, None);
        a.notes.clear();
        u.add_storage(&a);
        assert_eq!(u.scopes[0].artifact_month_usd, Some(0.25));
        assert_eq!(u.scopes[1].artifact_month_usd, Some(0.0));
    }
}
