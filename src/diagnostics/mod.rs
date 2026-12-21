mod classify;
mod doctor;
pub(crate) mod incidents;
pub(crate) mod resolutions;
mod store;
pub use store::history;
pub(crate) use store::{carry_forward, replay_failures};

/// Refresh legacy test evidence for a local model review. Return only
/// classifier-owned signal names, never paths, test identifiers or raw bytes.
pub(crate) fn review_signals(api: &crate::github::Client, repo: &str, id: u64) -> Vec<String> {
    if api.cooling_down() {
        return Vec::new();
    }
    let (bytes, source) = api.evidence(repo, id);
    classify::analyze("failure", &bytes, source).signals
}

use crate::{github::Client, host::Host, model::*};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    path::PathBuf,
    sync::mpsc::{self, Receiver, SyncSender},
};

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Failure {
    #[serde(flatten)]
    pub info: Value,
    pub diagnosis: classify::Finding,
    pub similar: usize,
    pub handoff: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ai: Option<crate::local_ai::View>,
}
impl Failure {
    pub fn field(&self, name: &str) -> &str {
        self.info[name].as_str().unwrap_or("")
    }
    pub fn runner_display(&self) -> &str {
        self.info["runner_display"]
            .as_str()
            .unwrap_or_else(|| self.field("runner"))
    }
    pub fn reference(&self) -> String {
        self.info["pr"]
            .as_u64()
            .map(|p| format!("#{p}"))
            .unwrap_or_else(|| self.field("branch").to_owned())
    }
    fn brief(&self) -> String {
        let d = &self.diagnosis;
        let field = |k: &str| safe(self.field(k)).chars().take(150).collect::<String>();
        format!("STQueue · CI failure · {} {} (attempt {})\nWorkflow / job    {} / {}\nBranch / SHA      {} / {}\nRunner / step     {} / {}\nFinding           {} · {} confidence\nEvidence          {} ({})\nOther matches     {} in recent repository failures\nNext check        {}\n{}",
        field("repo"),safe(&self.reference()),self.info["attempt"],field("workflow"),field("job"),field("branch"),field("sha"),safe(self.runner_display()),field("step"),
        d.title,d.confidence,d.evidence,d.source,self.similar,d.next,field("url"))
    }
}
#[derive(Default, Clone, Serialize, Deserialize)]
pub struct Report {
    #[serde(skip)]
    pub(crate) catchup: store::Catchup,
    #[serde(skip)]
    pub usage: crate::usage::Usage,
    pub updated: i64,
    pub persistent: bool,
    pub jobs: usize,
    pub runs: usize,
    pub pending: usize,
    pub missing: usize,
    pub failures: Vec<Failure>,
    #[serde(skip)]
    pub(crate) incidents: Vec<Value>,
    pub doctor: Vec<doctor::Check>,
    pub warning: String,
}
struct Batch {
    fleet: Vec<(String, String)>,
    runs: Vec<Finish>,
    jobs: Vec<Job>,
}
type Snapshot = (Report, Vec<Value>);
pub struct Engine {
    send: SyncSender<Batch>,
    results: Receiver<Snapshot>,
    saved: Snapshot,
    last: i64,
}
impl Engine {
    pub fn new(path: Option<PathBuf>, repos: &[String], api: Client, local_ai: bool) -> Self {
        let (send, rx) = mpsc::sync_channel::<Batch>(1);
        let (out, results) = mpsc::channel();
        let allowed = repos.to_vec();
        std::thread::spawn(move || {
            let file = path.as_deref().filter(|p| {
                p.parent()
                    .is_some_and(|d| std::fs::create_dir_all(d).is_ok())
            });
            let (mut db, persistent) = match store::Store::open(file, allowed.clone()) {
                Ok(db) => (db, file.is_some()),
                Err(_) => match store::Store::open(None, allowed) {
                    Ok(db) => (db, false),
                    Err(_) => return,
                },
            };
            let publish = |store: &store::Store| -> rusqlite::Result<()> {
                let (mut report, jobs) = store.snapshot()?;
                report.persistent = persistent;
                if !persistent {
                    report.warning = "SQLite file unavailable. Using session history.".into()
                }
                let _ = out.send((report, jobs));
                Ok(())
            };
            db.refresh_usage();
            let _ = publish(&db);
            for batch in rx {
                let result = (|| {
                    db.fleet.extend(batch.fleet);
                    db.record(&batch.runs, &batch.jobs, now())?;
                    db.refresh_usage();
                    publish(&db)?;
                    db.backfill(&api)?;
                    publish(&db)?;
                    db.scan(&api, || publish(&db))?;
                    if local_ai && db.refresh_test_signals(&api)? {
                        publish(&db)?;
                    }
                    Ok::<_, rusqlite::Error>(())
                })();
                if result.is_err() {
                    let _ = out.send((
                        Report {
                            warning: "SQLite history unavailable. Check local storage.".into(),
                            ..Report::default()
                        },
                        vec![],
                    ));
                }
            }
        });
        Self {
            send,
            results,
            saved: Snapshot::default(),
            last: -1,
        }
    }
    pub fn refresh(
        &mut self,
        b: &mut Board,
        h: &Host,
        runs: &[Finish],
        t: i64,
        capacity: &Value,
    ) -> bool {
        if b.updated != self.last && (b.updated != 0 || !runs.is_empty()) {
            let batch = Batch {
                fleet: b
                    .runners
                    .iter()
                    .map(|r| (r.repo.clone(), r.name.clone()))
                    .collect(),
                runs: runs.to_vec(),
                jobs: b.jobs.iter().filter(|j| j.finished()).cloned().collect(),
            };
            match self.send.try_send(batch) {
                Ok(_) => self.last = b.updated,
                Err(mpsc::TrySendError::Disconnected(_)) => {
                    self.saved.0.warning = "Diagnostic worker unavailable".into()
                }
                Err(mpsc::TrySendError::Full(_)) => {}
            }
        }
        let mut changed = false;
        for result in self.results.try_iter() {
            self.saved = result;
            changed = true
        }
        let mut checks = doctor::checks(h, b, t);
        if let Some(c) = doctor::load_check(capacity) {
            checks.push(c)
        }
        if !self.saved.0.warning.is_empty() {
            checks.push(doctor::Check {
                name: "History".into(),
                state: "warn".into(),
                detail: self.saved.0.warning.clone(),
            })
        }
        changed |= checks != b.diagnostics.doctor || b.diagnostics.updated != self.saved.0.updated;
        if changed {
            b.diagnostics = self.saved.0.clone();
            b.diagnostics.doctor = checks;
            for f in &mut b.diagnostics.failures {
                Runner::label_job(&b.runners, &mut f.info);
                f.handoff = f.brief();
            }
        }
        changed
    }
    pub fn merge_history(&self, status: &mut Value) {
        let mut keep = crate::metrics::share(status["repos"].as_array().map_or(1, Vec::len), 50);
        if let Some(rows) = status["jobs"].as_array_mut() {
            for old in &self.saved.1 {
                if !rows
                    .iter()
                    .any(|j| j["repo"] == old["repo"] && j["id"] == old["id"])
                {
                    rows.push(old.clone())
                }
            }
            rows.sort_by_key(|v| std::cmp::Reverse((v["end"].as_i64(), v["id"].as_u64())));
            rows.retain(|r| r["repo"].as_str().is_some_and(&mut keep))
        }
    }
}

pub fn cli(args: &[String]) -> Result<(), String> {
    let mut report: Report = serde_json::from_str(&crate::dashboard::get("/api/diagnostics")?)
        .map_err(|_| "Start the STQueue v0.4 collector first.")?;
    let mut json = false;
    let doctor = args[0] == "doctor";
    let mut flags = args.iter().skip(1);
    while let Some(arg) = flags.next() {
        match arg.as_str(){
            "--json"=>json=true,
            "--repo" if !doctor=>{
                let name=flags.next().ok_or("Missing owner/repo")?;
                if !valid_repo(name){return Err("Use owner/repo".into())}
                report.failures.retain(|f|f.field("repo").eq_ignore_ascii_case(name))
            }
            "--pr"|"--job"|"--run" if !doctor=>{
                let id=flags.next().and_then(|v|v.parse::<u64>().ok()).ok_or("Expected a numeric ID")?;
                let k=match arg.as_str(){"--pr"=>"pr","--job"=>"id",_=>"run_id"};
                report.failures.retain(|f|f.info[k].as_u64()==Some(id))
            }
            _=>return Err("Use stq doctor [--json] or stq diagnose [--repo owner/repo] [--pr N] [--job ID] [--run ID] [--json]".into()),
        }
    }
    if json {
        if doctor {
            println!("{}", serde_json::to_string(&report.doctor).unwrap())
        } else {
            println!("{}", serde_json::to_string(&report).unwrap())
        }
    } else if doctor {
        for c in &report.doctor {
            println!(
                "{:<7} {:<20} {}",
                c.state.to_uppercase(),
                c.name,
                safe(&c.detail)
            )
        }
    } else {
        println!(
            "STQueue · {} recent matching failures · {} pending · {} attempts without job details",
            report.failures.len(),
            report.pending,
            report.missing
        );
        if !report.warning.is_empty() {
            println!("{}", report.warning)
        }
        for f in report.failures {
            println!("\n{}", safe_brief(&f.handoff));
            if let Some(ai) = f.ai {
                for (label, a) in [("9B", ai.quick), ("27B", ai.deep)] {
                    if let Some(a) = a {
                        println!(
                            "Local {label} · {}\nCheck · {}",
                            safe(&a.why),
                            safe(&a.check)
                        )
                    }
                }
            }
        }
    }
    Ok(())
}
fn safe_brief(text: &str) -> String {
    text.lines().map(safe).collect::<Vec<_>>().join("\n")
}
