//! A run is identified by repository, run ID and attempt, never its row number.
use crate::{github::Client, metrics::job_info, model::*};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Clone, PartialEq, Debug)]
pub(crate) struct Key {
    pub repo: String,
    pub id: u64,
    pub attempt: u64,
}
impl Key {
    pub fn new(repo: &str, id: u64, attempt: u64) -> Option<Self> {
        (valid_repo(repo) && id > 0).then(|| Self {
            repo: repo.into(),
            id,
            attempt,
        })
    }
    pub fn parse(path: &str) -> Option<Self> {
        let (prefix, attempt) = path.strip_prefix("/api/run/")?.rsplit_once('/')?;
        let (repo, id) = prefix.rsplit_once('/')?;
        Self::new(repo, id.parse().ok()?, attempt.parse().ok()?)
    }
    pub fn path(&self) -> String {
        format!("/api/run/{}/{}/{}", self.repo, self.id, self.attempt)
    }
    pub fn url(&self) -> String {
        let mut u = format!("https://github.com/{}/actions/runs/{}", self.repo, self.id);
        if self.attempt > 0 {
            u += &format!("/attempts/{}", self.attempt)
        }
        u
    }
    pub fn matches(&self, j: &Value) -> bool {
        j["repo"] == self.repo && j["run_id"] == self.id && j["attempt"] == self.attempt
    }
    pub fn snapshot(&self, b: &Board) -> Option<Detail> {
        let finish = b
            .runs
            .iter()
            .find(|r| r.id == self.id && r.repo == self.repo && r.attempt == self.attempt);
        let jobs: Vec<_> = b
            .jobs
            .iter()
            .filter(|j| {
                j.repo == self.repo
                    && j.run.id == self.id
                    && j.run.run_attempt.max(1) == self.attempt
            })
            .collect();
        let run = jobs.first().map(|j| &j.run);
        let mut d = Detail::default();
        if let Some(r) = finish {
            d.run = json!(r)
        }
        if let Some(r) = run {
            if finish.is_none() {
                d.run = summary(&self.repo, r, b.updated)
            }
            d.run["title"] = json!(r.display_title);
        }
        d.jobs = jobs.into_iter().map(|j| record(j, b.updated)).collect();
        d.source = if b.stale(now()) {
            "Last snapshot"
        } else {
            "Local snapshot"
        }
        .into();
        if d.run.is_null() && !b.diagnostics.failures.iter().any(|f| self.matches(&f.info)) {
            return None;
        }
        d.findings(self, b);
        Some(d)
    }
    pub fn fetch(&self, api: &Client, b: &Board) -> Option<Detail> {
        let mut endpoint = format!("repos/{}/actions/runs/{}", self.repo, self.id);
        if self.attempt > 0 {
            endpoint += &format!("/attempts/{}", self.attempt)
        }
        let r: Run = api.get(&endpoint).ok()?;
        if r.id != self.id
            || r.run_attempt == 0
            || (self.attempt > 0 && r.run_attempt != self.attempt)
        {
            return None;
        }
        let jobs = api.jobs(&self.repo, &r).ok()?;
        let t = now();
        let mut d = Detail {
            run: summary(&self.repo, &r, t),
            jobs: jobs.iter().map(|j| record(j, t)).collect(),
            source: if self.attempt == 0 {
                "GitHub · latest attempt"
            } else {
                "GitHub snapshot"
            }
            .into(),
        };
        d.findings(
            &Key {
                attempt: r.run_attempt,
                ..self.clone()
            },
            b,
        );
        Some(d)
    }
}
fn summary(repo: &str, r: &Run, t: i64) -> Value {
    let mut v = json!(Finish::from_run(repo, r));
    v["title"] = json!(r.display_title);
    if !r.finished() {
        v["result"] = json!(r.status);
        v["end"] = Value::Null;
        let start = timestamp(&r.run_started_at);
        v["duration_s"] = json!((start > 0 && t >= start).then_some(t - start));
    }
    v
}
fn record(j: &Job, t: i64) -> Value {
    let mut v = job_info(j, t);
    v["steps"] = json!(j.data.steps);
    v
}
#[derive(Default, Serialize, Deserialize)]
pub(crate) struct Detail {
    pub run: Value,
    pub jobs: Vec<Value>,
    pub source: String,
}
impl Detail {
    fn findings(&mut self, key: &Key, b: &Board) {
        for f in b
            .diagnostics
            .failures
            .iter()
            .filter(|f| key.matches(&f.info))
        {
            if self.run.is_null() {
                self.run = f.info.clone();
                self.run["id"] = json!(key.id);
                self.run["result"] = json!("Unknown");
                self.run["duration_s"] = Value::Null;
                self.run["end"] = Value::Null;
            }
            if let Some(j) = self.jobs.iter_mut().find(|j| j["id"] == f.info["id"]) {
                j["diagnosis"] = json!(f.diagnosis);
                if let Some(ai) = &f.ai {
                    j["ai"] = json!(ai)
                }
            } else {
                self.jobs.push(json!(f))
            }
        }
        for job in &mut self.jobs {
            Runner::label_job(&b.runners, job);
        }
    }
    pub fn incomplete(&self) -> bool {
        self.jobs.is_empty() || self.jobs.iter().all(|j| j.get("steps").is_none())
    }
}
