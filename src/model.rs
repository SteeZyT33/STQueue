use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use time::{format_description::well_known::Rfc3339, OffsetDateTime, UtcOffset};

pub fn now() -> i64 {
    OffsetDateTime::now_utc().unix_timestamp()
}
pub fn timestamp(text: &str) -> i64 {
    OffsetDateTime::parse(text, &Rfc3339).map_or(0, |t| t.unix_timestamp())
}
fn local_time(t: i64) -> Option<OffsetDateTime> {
    if t <= 0 {
        return None;
    }
    let utc = OffsetDateTime::from_unix_timestamp(t).ok()?;
    utc.checked_to_offset(UtcOffset::local_offset_at(utc).unwrap_or(UtcOffset::UTC))
}
pub fn clock(t: i64) -> String {
    local_time(t).map_or_else(
        || "--:--:--".into(),
        |dt| format!("{:02}:{:02}:{:02}", dt.hour(), dt.minute(), dt.second()),
    )
}
pub fn short_datetime(t: i64) -> String {
    local_time(t).map_or_else(
        || "--/-- --:--".into(),
        |dt| {
            format!(
                "{:02}/{:02} {:02}:{:02}",
                dt.month() as u8,
                dt.day(),
                dt.hour(),
                dt.minute()
            )
        },
    )
}
pub fn full_datetime(t: i64) -> String {
    local_time(t).map_or_else(
        || "—".into(),
        |dt| {
            format!(
                "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
                dt.year(),
                dt.month() as u8,
                dt.day(),
                dt.hour(),
                dt.minute(),
                dt.second()
            )
        },
    )
}
pub fn duration(t: i64) -> String {
    let t = t.max(0);
    if t >= 3600 {
        format!("{}h{:02}m", t / 3600, t % 3600 / 60)
    } else {
        format!("{:02}:{:02}", t / 60, t % 60)
    }
}
pub fn safe(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}') {
                ' '
            } else {
                c
            }
        })
        .collect()
}
pub fn valid_repo(s: &str) -> bool {
    let pieces: Vec<_> = s.split('/').collect();
    pieces.len() == 2
        && pieces.iter().all(|s| {
            !s.is_empty()
                && s.len() <= 100
                && !matches!(*s, "." | "..")
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        })
}
#[derive(Serialize, Debug, Default, Clone, Deserialize)]
pub struct Label {
    pub name: String,
}
#[derive(Serialize, Debug, Default, Clone, Deserialize)]
pub struct Runner {
    #[serde(default)]
    pub id: u64,
    pub name: String,
    pub os: String,
    pub status: String,
    pub busy: bool,
    #[serde(default)]
    pub labels: Vec<Label>,
    #[serde(default)]
    pub repo: String,
}
impl Runner {
    pub(crate) fn display_name(&self) -> String {
        crate::fleet::identity(&self.repo, self.id, &self.name, &self.os)
            .map_or_else(|| self.name.clone(), |i| i.display)
    }
    // Old audit rows have no runner ID. Require one unambiguous registration
    // in this repository and never fall back to a name if a known ID differs.
    pub(crate) fn for_job<'a>(
        all: &'a [Self],
        repo: &str,
        raw: &str,
        id: Option<u64>,
    ) -> Option<&'a Self> {
        if raw.is_empty() || repo.is_empty() {
            return None;
        }
        let mut matches = all
            .iter()
            .filter(|r| r.repo == repo && r.name == raw && id.is_none_or(|id| r.id == id));
        let runner = matches.next()?;
        matches.next().is_none().then_some(runner)
    }

    // Keep runner unchanged for matching, routing, and raw API consumers.
    pub(crate) fn label_job(all: &[Self], job: &mut serde_json::Value) {
        let (Some(repo), Some(raw)) = (job["repo"].as_str(), job["runner"].as_str()) else {
            return;
        };
        if let Some(r) = Self::for_job(all, repo, raw, job["runner_id"].as_u64()) {
            let display = r.display_name();
            if display != raw {
                job["runner_display"] = display.into();
            }
        }
    }

    pub fn online(&self) -> bool {
        self.status == "online"
    }
}
#[derive(Serialize, Debug, Deserialize, Clone, Default)]
#[serde(default)]
pub struct Pr {
    pub number: u64,
    pub base: Option<Base>,
}
#[derive(Serialize, Debug, Deserialize, Clone, Default)]
pub struct Base {
    #[serde(rename = "ref")]
    pub branch: String,
}
#[derive(Serialize, Debug, Deserialize, Default, Clone)]
pub struct RepoInfo {
    pub private: Option<bool>,
}
#[derive(Serialize, Debug, Deserialize, Default, Clone)]
#[serde(default)]
pub struct Run {
    pub repository: Option<RepoInfo>,
    pub id: u64,
    pub name: Option<String>,
    pub head_branch: Option<String>,
    pub head_sha: String,
    pub event: String,
    pub status: String,
    pub display_title: String,
    pub pull_requests: Vec<Pr>,
    pub run_attempt: u64,
    pub conclusion: Option<String>,
    pub workflow_id: u64,
    pub updated_at: String,
    pub run_started_at: String,
}
impl Run {
    pub fn finished(&self) -> bool {
        self.status == "completed"
    }
    pub fn flow(&self) -> &str {
        self.name.as_deref().unwrap_or("Workflow")
    }
}
#[derive(Serialize, Debug, Deserialize, Default, Clone)]
#[serde(default)]
pub struct Step {
    pub name: String,
    pub status: String,
    pub conclusion: Option<String>,
}
#[derive(Serialize, Debug, Deserialize, Default, Clone)]
#[serde(default)]
pub struct ApiJob {
    pub id: u64,
    pub name: String,
    pub status: String,
    pub conclusion: Option<String>,
    pub runner_name: Option<String>,
    pub runner_id: Option<u64>,
    pub runner_group_name: Option<String>,
    pub labels: Vec<String>,
    pub steps: Vec<Step>,
    pub created_at: String,
    pub started_at: Option<String>,
    pub completed_at: Option<String>,
}
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Job {
    pub repo: String,
    pub run: Run,
    pub data: ApiJob,
    pub created: i64,
    pub start: i64,
    pub end: i64,
    pub expected: Option<(i64, usize)>,
}
pub(crate) fn failed_status(status: &str) -> bool {
    matches!(
        status,
        "failure"
            | "failed"
            | "error"
            | "timed_out"
            | "startup_failure"
            | "action_required"
            | "cancelled_by_error"
    )
}
impl Job {
    pub fn new(repo: &str, run: &Run, data: ApiJob) -> Self {
        let created = timestamp(&data.created_at);
        // GitHub sometimes supplies started_at on jobs still waiting for a runner.
        let start = if matches!(data.status.as_str(), "in_progress" | "completed") {
            data.started_at.as_deref().map_or(0, timestamp)
        } else {
            0
        };
        let end = data.completed_at.as_deref().map_or(0, timestamp);
        Self {
            repo: repo.to_owned(),
            run: run.clone(),
            data,
            created,
            start,
            end,
            expected: None,
        }
    }
    fn assigned_to(&self, r: &Runner) -> bool {
        self.repo == r.repo
            && self.runner() == r.name
            && self.data.runner_id.is_none_or(|id| id == r.id)
    }
    pub fn runner(&self) -> &str {
        self.data.runner_name.as_deref().unwrap_or("")
    }
    pub fn finished(&self) -> bool {
        self.data.status == "completed"
    }
    pub fn running(&self) -> bool {
        self.data.status == "in_progress"
    }
    pub fn failed(&self) -> bool {
        failed_status(self.conclusion())
    }
    pub fn conclusion(&self) -> &str {
        self.data.conclusion.as_deref().unwrap_or(&self.data.status)
    }
    pub fn short_sha(&self) -> &str {
        self.run.head_sha.get(..8).unwrap_or(&self.run.head_sha)
    }
    pub fn branch(&self) -> &str {
        self.run.head_branch.as_deref().unwrap_or("(detached)")
    }
    pub fn pr(&self) -> Option<u64> {
        self.run.pull_requests.first().map(|pr| pr.number)
    }
    pub fn base(&self) -> Option<&str> {
        self.run
            .pull_requests
            .first()?
            .base
            .as_ref()
            .map(|b| b.branch.as_str())
    }
    pub fn url(&self) -> String {
        format!(
            "https://github.com/{}/actions/runs/{}/job/{}",
            self.repo, self.run.id, self.data.id
        )
    }
    pub fn pr_url(&self) -> Option<String> {
        Some(format!(
            "https://github.com/{}/pull/{}",
            self.repo,
            self.pr()?
        ))
    }
    pub fn wait(&self, t: i64) -> i64 {
        if self.created == 0 {
            return 0;
        }
        (if self.start > 0 {
            self.start
        } else if self.finished() {
            self.end
        } else {
            t
        } - self.created)
            .max(0)
    }
    pub fn elapsed(&self, t: i64) -> i64 {
        if self.start == 0 {
            return 0;
        }
        let until = if self.finished() { self.end } else { t };
        (until - self.start).max(0)
    }
    pub fn pool(&self) -> &str {
        self.data
            .labels
            .iter()
            .find(|x| {
                !matches!(
                    x.to_ascii_lowercase().as_str(),
                    "self-hosted" | "x64" | "linux" | "windows" | "arm64" | "macos"
                )
            })
            .or(self.data.labels.first())
            .map_or("unassigned", String::as_str)
    }
    pub fn progress(&self, t: i64) -> (u16, String, String) {
        if self.finished() {
            return (
                if self.failed() { 0 } else { 100 },
                self.conclusion().into(),
                "-".into(),
            );
        }
        if !self.running() {
            return (0, "waiting".into(), "-".into());
        }
        if let Some((seconds, _)) = self.expected.filter(|v| v.0 > 0 && self.start > 0) {
            let elapsed = self.elapsed(t);
            let pct = (elapsed * 100 / seconds).clamp(0, 99) as u16;
            if elapsed >= seconds {
                return (
                    pct,
                    "late".into(),
                    format!("+{}", duration(elapsed - seconds)),
                );
            }
            return (
                pct,
                format!("~{pct}%"),
                format!("~{}", duration(seconds - elapsed)),
            );
        }
        let n = self.data.steps.len();
        if n == 0 {
            return (0, "...".into(), "-".into());
        }
        let done = self
            .data
            .steps
            .iter()
            .filter(|s| s.status == "completed")
            .count();
        (
            ((100 * done / n).min(99)) as u16,
            format!("{done}/{n}"),
            "-".into(),
        )
    }
    pub fn step(&self) -> &str {
        let ss = &self.data.steps;
        if self.failed() {
            return ss
                .iter()
                .find(|s| failed_status(s.conclusion.as_deref().unwrap_or(&s.status)))
                .map_or("See GitHub for the failure details", |s| s.name.as_str());
        }
        if self.finished() {
            return self.conclusion();
        }
        if !self.running() {
            return "Waiting for assignment";
        }
        ss.iter()
            .find(|s| s.status == "in_progress")
            .map_or("Runner setup or cleanup", |s| s.name.as_str())
    }
    fn key(&self) -> (u64, &str, &[String]) {
        (self.run.workflow_id, &self.data.name, &self.data.labels)
    }
}
pub fn add_estimates(jobs: &mut [Job]) {
    // Never mix hosted and local runtime samples or jobs from different workflows.
    type TimingKey = (String, u64, String, Vec<String>);
    let mut durations: HashMap<TimingKey, Vec<(i64, i64)>> = HashMap::new();
    for j in jobs
        .iter()
        .filter(|j| j.finished() && j.conclusion() == "success" && j.elapsed(0) > 0)
    {
        let (wf, name, labels) = j.key();
        durations
            .entry((j.repo.clone(), wf, name.into(), labels.to_vec()))
            .or_default()
            .push((j.end, j.elapsed(0)));
    }
    for j in jobs.iter_mut().filter(|j| j.running()) {
        let (wf, name, labels) = j.key();
        let Some(samples) = durations.get_mut(&(j.repo.clone(), wf, name.into(), labels.to_vec()))
        else {
            continue;
        };
        samples.sort_unstable_by_key(|a| std::cmp::Reverse(a.0));
        let mut recent: Vec<_> = samples.iter().take(15).map(|s| s.1).collect();
        recent.sort_unstable();
        let n = recent.len();
        j.expected = Some(((recent[n / 2] + recent[(n - 1) / 2]) / 2, n));
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Finish {
    #[serde(default)]
    pub event: String,
    #[serde(default)]
    pub private: Option<bool>,
    pub repo: String,
    pub id: u64,
    pub attempt: u64,
    pub workflow: String,
    pub result: String,
    pub branch: String,
    pub pr: Option<u64>,
    pub sha: String,
    pub end: i64,
    pub duration_s: Option<i64>,
    pub url: String,
}
impl Finish {
    pub fn from_run(repo: &str, r: &Run) -> Self {
        let start = timestamp(&r.run_started_at);
        let end = timestamp(&r.updated_at);
        let attempt = r.run_attempt.max(1);
        Self {
            repo: repo.into(),
            id: r.id,
            attempt,
            workflow: r.flow().to_string(),
            event: r.event.clone(),
            private: r.repository.as_ref().and_then(|r| r.private),
            result: r.conclusion.clone().unwrap_or_else(|| "unknown".into()),
            branch: r.head_branch.as_deref().unwrap_or("(detached)").into(),
            pr: r.pull_requests.first().map(|p| p.number),
            sha: r.head_sha.clone(),
            end,
            duration_s: (start > 0 && end >= start).then_some(end - start),
            url: format!(
                "https://github.com/{repo}/actions/runs/{}/attempts/{attempt}",
                r.id
            ),
        }
    }
}
/// The Inbox items behind the Board. Missing when an older collector sent the snapshot.
#[derive(Serialize, Deserialize, Default, Clone)]
pub struct Attention {
    pub items: Vec<serde_json::Value>,
    pub notes: Vec<String>,
}
/// A finished run from the last 24 hours, without superseded attempts.
#[derive(Serialize, Deserialize, Default, Clone)]
pub struct DayRun {
    pub repo: String,
    pub workflow: String,
    pub branch: String,
    pub pr: Option<u64>,
    pub end: i64,
    pub outcome: String,
}
#[derive(Serialize, Deserialize, Default, Clone)]
pub struct Board {
    #[serde(default)]
    pub attention: Option<Attention>,
    #[serde(default)]
    pub day: Option<Vec<DayRun>>,
    #[serde(default)]
    pub agent_count: usize,
    #[serde(default)]
    pub attention_count: usize,
    #[serde(default)]
    pub paused_agents: usize,
    #[serde(default)]
    pub usage: crate::usage::Usage,
    #[serde(default)]
    pub artifacts: crate::artifacts::Summary,
    #[serde(default)]
    pub diagnostics: crate::diagnostics::Report,
    pub runs: Vec<Finish>,
    pub repos: Vec<String>,
    pub runners: Vec<Runner>,
    pub jobs: Vec<Job>,
    pub updated: i64,
    pub poll: i64,
    pub notices: Vec<String>,
    pub error: bool,
}
impl Board {
    pub fn occupied(&self, r: &Runner) -> bool {
        r.online() && (r.busy || self.assignment(r).is_some())
    }
    pub fn assignment(&self, r: &Runner) -> Option<&Job> {
        self.jobs
            .iter()
            .filter(|j| j.running() && j.assigned_to(r))
            .max_by_key(|j| j.start)
    }
    pub fn previous(&self, r: &Runner) -> Option<&Job> {
        self.jobs
            .iter()
            .filter(|j| j.finished() && j.assigned_to(r))
            .max_by_key(|j| j.end)
    }
    pub fn local(&self, j: &Job) -> bool {
        self.runners.iter().any(|r| {
            r.repo == j.repo
                && (r.name == j.runner()
                    || (!j.data.labels.is_empty()
                        && j.data
                            .labels
                            .iter()
                            .all(|tag| r.labels.iter().any(|x| x.name.eq_ignore_ascii_case(tag)))))
        }) || j
            .data
            .labels
            .iter()
            .any(|x| x.eq_ignore_ascii_case("self-hosted"))
    }
    pub fn queued(&self) -> Vec<&Job> {
        let mut q: Vec<_> = self
            .jobs
            .iter()
            .filter(|j| !j.running() && !j.finished())
            .collect();
        q.sort_by_key(|j| (j.created, j.data.id));
        q
    }
    pub fn history(&self) -> Vec<&Job> {
        let mut rows: Vec<_> = self.jobs.iter().filter(|j| j.finished()).collect();
        rows.sort_by_key(|j| std::cmp::Reverse((j.end, j.data.id)));
        rows
    }
    pub fn stale(&self, t: i64) -> bool {
        self.error || self.updated == 0 || t - self.updated > self.poll * 2 + 25
    }
}
