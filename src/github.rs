use crate::model::*;
use serde::{de::DeserializeOwned, Deserialize};
use std::{
    collections::{HashMap, HashSet},
    io::Read,
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicI64, Ordering},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};

pub fn quiet(cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd.stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped());
}

pub fn output(cmd: &mut Command, seconds: u64) -> Result<(bool, Vec<u8>), String> {
    limited_output(cmd, seconds, u64::MAX)
}
pub(crate) fn limited_output(
    cmd: &mut Command,
    seconds: u64,
    limit: u64,
) -> Result<(bool, Vec<u8>), String> {
    process_output(cmd, seconds, limit, None)
}
pub(crate) fn process_output(
    cmd: &mut Command,
    seconds: u64,
    limit: u64,
    input: Option<Vec<u8>>,
) -> Result<(bool, Vec<u8>), String> {
    quiet(cmd);
    if input.is_some() {
        cmd.stdin(Stdio::piped());
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Cannot start {}: {e}", cmd.get_program().to_string_lossy()))?;
    let mut pipe = child.stdout.take().unwrap();
    if let Some(data) = input {
        let mut stream = child.stdin.take().unwrap();
        thread::spawn(move || {
            use std::io::Write;
            let _ = stream.write_all(&data);
        });
    }
    let reader = thread::spawn(move || {
        let mut bytes = Vec::new();
        (&mut pipe).take(limit).read_to_end(&mut bytes)?;
        // Drain excess without buffering it or exposing raw lines on a terminal.
        std::io::copy(&mut pipe, &mut std::io::sink())?;
        Ok::<_, std::io::Error>(bytes)
    });
    let deadline = Instant::now() + Duration::from_secs(seconds);
    let ok = loop {
        match child.try_wait() {
            Ok(Some(code)) => break code.success(),
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(40)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("Request timed out".into());
            }
        }
    };
    let bytes = reader
        .join()
        .map_err(|_| "Output thread stopped")?
        .map_err(|e| e.to_string())?;
    Ok((ok, bytes))
}

#[derive(Default, Clone)]
pub(crate) struct Client {
    resume: Arc<AtomicI64>,
}
impl Client {
    pub(crate) fn get<T: DeserializeOwned>(&self, endpoint: &str) -> Result<T, String> {
        let data = self.request("GET", endpoint)?;
        serde_json::from_slice(&data).map_err(|e| format!("GitHub response: {e}"))
    }
    pub(crate) fn delete_artifact(&self, repo: &str, id: u64) -> Result<(), String> {
        if !valid_repo(repo) || id == 0 {
            return Err("Invalid artifact".into());
        }
        self.request("DELETE", &format!("repos/{repo}/actions/artifacts/{id}"))
            .map(|_| ())
    }
    pub(crate) fn check_assignee(&self, repo: &str, login: &str) -> bool {
        // This endpoint confirms eligibility with a 204 and no JSON body.
        matches!(
            self.exchange("GET", &format!("repos/{repo}/assignees/{login}"), None),
            Ok((204, _))
        )
    }
    fn request(&self, method: &str, endpoint: &str) -> Result<Vec<u8>, String> {
        self.exchange(method, endpoint, None).map(|(_, body)| body)
    }
    pub(crate) fn workflow_post(
        &self,
        endpoint: &str,
        body: Option<&serde_json::Value>,
    ) -> Result<Vec<u8>, String> {
        self.exchange("POST", endpoint, body.map(|v| v.to_string().into_bytes()))
            .map(|(_, body)| body)
    }
    pub(crate) fn edit_report(
        &self,
        repo: &str,
        id: u64,
        body: &str,
    ) -> Result<serde_json::Value, String> {
        if !valid_repo(repo) || id == 0 {
            return Err("Invalid report target".into());
        }
        let endpoint = format!("repos/{repo}/issues/comments/{id}");
        let (code, raw) = self.exchange(
            "PATCH",
            &endpoint,
            Some(serde_json::json!({"body":body}).to_string().into_bytes()),
        )?;
        if code != 200 {
            return Err("Report edit unconfirmed".into());
        }
        serde_json::from_slice(&raw).map_err(|_| "Report edit unconfirmed".into())
    }
    fn exchange(
        &self,
        method: &str,
        endpoint: &str,
        body: Option<Vec<u8>>,
    ) -> Result<(u16, Vec<u8>), String> {
        if now() < self.resume.load(Ordering::Relaxed) {
            return Err("GitHub rate limit cooldown".into());
        }
        let mut cmd = Command::new("gh");
        cmd.args([
            "api",
            "--hostname",
            "github.com",
            "--method",
            method,
            "--include",
            endpoint,
        ])
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("NO_COLOR", "1")
        .env_remove("GH_DEBUG");
        if body.is_some() {
            cmd.args(["--input", "-"]);
        }
        if matches!(method, "POST" | "PATCH") {
            cmd.args(["-H", "X-GitHub-Api-Version: 2026-03-10"]);
        }
        let (ok, buf) = process_output(&mut cmd, 18, u64::MAX, body)?;
        let pos = buf
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .map(|n| n + 4)
            .or_else(|| buf.windows(2).position(|w| w == b"\n\n").map(|n| n + 2))
            .unwrap_or(buf.len());
        let headers = String::from_utf8_lossy(&buf[..pos]).to_ascii_lowercase();
        let header = |key: &str| {
            headers
                .lines()
                .find_map(|l| l.strip_prefix(key)?.trim().parse::<i64>().ok())
        };
        if header("x-ratelimit-remaining:").is_some_and(|n| n <= 150) {
            self.resume.fetch_max(
                header("x-ratelimit-reset:").unwrap_or(now() + 300) + 2,
                Ordering::Relaxed,
            );
        }
        if !ok {
            let code = headers.lines().next().unwrap_or("");
            let msg = if code.contains("401") {
                "GitHub authentication needed. Check gh auth status"
            } else if code.contains("404") {
                "Repository unavailable. Check name and Actions permissions"
            } else if code.contains("422") {
                "GitHub rejected the workflow inputs, ref or retry. Check the run on GitHub."
            } else if code.contains("409") {
                "Run state changed. Refresh the board and review again."
            } else if code.contains("429") || code.contains("403") {
                self.resume.fetch_max(
                    now() + header("retry-after:").unwrap_or(120),
                    Ordering::Relaxed,
                );
                "GitHub access denied or rate limited. Backing off"
            } else {
                "GitHub unavailable. Check network and gh auth status"
            };
            return Err(msg.into());
        }
        let status = headers
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse().ok())
            .unwrap_or_default();
        if method == "DELETE" && status != 204 {
            return Err("Deletion was not confirmed by GitHub".into());
        }
        if method == "POST" && !matches!(status, 200 | 201 | 202 | 204) {
            return Err("No confirmation from GitHub. Check GitHub before retrying.".into());
        }
        Ok((status, buf[pos..].to_vec()))
    }
}
#[derive(Deserialize)]
struct Fleet {
    runners: Vec<Runner>,
    total_count: usize,
}
#[derive(Deserialize)]
struct Runs {
    workflow_runs: Vec<Run>,
    total_count: usize,
}
impl Runs {
    fn truncated_page(&self) -> bool {
        // Jobs may change state between GitHub's count and page queries.
        self.total_count > 100 && self.workflow_runs.len() == 100
    }
}
#[cfg(test)]
mod pagination {
    use super::*;
    #[test]
    fn count_mismatch_on_a_short_page_is_not_a_hundred_runs() {
        let page = |total_count, n| Runs {
            total_count,
            workflow_runs: vec![Run::default(); n],
        };
        assert!(!page(5, 4).truncated_page());
        assert!(!page(100, 100).truncated_page());
        assert!(page(101, 100).truncated_page());
    }
}
#[derive(Deserialize)]
struct Jobs {
    jobs: Vec<ApiJob>,
    total_count: usize,
}

impl Client {
    pub(crate) fn cooling_down(&self) -> bool {
        now() < self.resume.load(Ordering::Relaxed)
    }
    pub(crate) fn evidence(&self, repo: &str, id: u64) -> (Vec<u8>, &'static str) {
        if self.cooling_down() || !valid_repo(repo) || id == 0 {
            return (vec![], "metadata");
        }
        let mut cmd = Command::new("gh");
        // Piped bytes only. gh would otherwise refuse ANSI-coloured test output.
        cmd.args([
            "api",
            "--hostname",
            "github.com",
            "--method",
            "GET",
            "--allow-escape-sequences",
            &format!("repos/{repo}/actions/jobs/{id}/logs"),
        ])
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("NO_COLOR", "1")
        .env_remove("GH_DEBUG");
        const LIMIT: usize = 8 * 1024 * 1024;
        if let Ok((true, mut bytes)) = limited_output(&mut cmd, 24, (LIMIT + 1) as u64) {
            if !bytes.is_empty() {
                let truncated = bytes.len() > LIMIT;
                bytes.truncate(LIMIT);
                return (bytes, if truncated { "partial log" } else { "job log" });
            }
        }
        let notes: Vec<serde_json::Value> = self
            .get(&format!(
                "repos/{repo}/check-runs/{id}/annotations?per_page=50"
            ))
            .unwrap_or_default();
        let text = notes
            .iter()
            .filter(|n| n["annotation_level"] == "failure")
            .filter_map(|n| n["message"].as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let source = if text.is_empty() {
            "metadata"
        } else {
            "annotation"
        };
        (text.into_bytes(), source)
    }
    pub(crate) fn jobs(&self, repo: &str, run: &Run) -> Result<Vec<Job>, String> {
        let mut result = vec![];
        for page in 1..=10 {
            let batch: Jobs = self.get(&format!(
                "repos/{repo}/actions/runs/{}/attempts/{}/jobs?per_page=100&page={page}",
                run.id,
                run.run_attempt.max(1)
            ))?;
            let n = batch.jobs.len();
            result.extend(batch.jobs);
            if n == 0 || result.len() >= batch.total_count {
                break;
            }
        }
        Ok(result
            .into_iter()
            .filter(|j| j.conclusion.as_deref() != Some("skipped"))
            .map(|j| Job::new(repo, run, j))
            .collect())
    }
}
#[derive(Default)]
struct RepoState {
    cache: HashMap<(u64, u64), Vec<Job>>,
    last: Option<Board>,
    turn: usize,
}
#[derive(Default)]
pub struct Poller {
    client: Client,
    states: HashMap<String, RepoState>,
}

impl RepoState {
    fn fetch(&mut self, api: &Client, repo: &str, calls: &mut i64) -> Result<Board, String> {
        let mut b = Board::default();
        let prefix = format!("repos/{repo}/actions");
        *calls += 2;
        let (fleet, runs) = thread::scope(|s| {
            let worker = s.spawn(|| api.get::<Fleet>(&format!("{prefix}/runners?per_page=100")));
            let runs = api.get::<Runs>(&format!("{prefix}/runs?per_page=100"));
            (worker.join().unwrap(), runs)
        });
        let fleet = fleet?;
        if fleet.total_count > fleet.runners.len() {
            b.notices.push("Only first 100 runners shown".into())
        }
        b.runners = fleet.runners;
        for r in &mut b.runners {
            r.repo = repo.into()
        }
        let runs = runs?;
        let mut list = runs.workflow_runs;
        b.runs = list
            .iter()
            .filter(|r| r.finished() && r.conclusion.as_deref() != Some("skipped"))
            .map(|r| Finish::from_run(repo, r))
            .collect();
        // Busy PR bursts can push an active job outside the most recent page.
        if runs.total_count > list.len() {
            for state in ["in_progress", "queued"] {
                *calls += 1;
                let active: Runs =
                    api.get(&format!("{prefix}/runs?per_page=100&status={state}"))?;
                if active.truncated_page() {
                    b.notices.push(format!("More than 100 {state} workflows"))
                }
                let existing: HashSet<_> = list.iter().map(|r| r.id).collect();
                list.extend(
                    active
                        .workflow_runs
                        .into_iter()
                        .filter(|r| !existing.contains(&r.id)),
                );
            }
        }
        let key = |r: &Run| (r.id, r.run_attempt);
        let keys: HashSet<_> = list.iter().map(key).collect();
        self.cache.retain(|k, _| keys.contains(k));
        let mut todo: Vec<_> = list.iter().filter(|r| !r.finished()).collect();
        if todo.len() > 45 {
            b.notices
                .push("High load: sampling 45 active workflows per poll".into());
            let n = todo.len();
            todo.rotate_left((self.turn * 45) % n);
            todo.truncate(45);
        }
        let active = todo.len();
        // Warm the timing baselines across workflows, then keep recently completed
        // attempts without redownloading their job lists on every poll.
        let mut done: Vec<_> = list
            .iter()
            .filter(|r| r.finished() && r.conclusion.as_deref() != Some("skipped"))
            .collect();
        done.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        let mut per = HashMap::new();
        let mut recent = Vec::new();
        for r in done {
            let n = per.entry(r.workflow_id).or_insert(0);
            *n += 1;
            if *n > 5 && r.conclusion.as_deref() != Some("failure") {
                continue;
            }
            let prior = self.cache.get(&key(r));
            let just_ended =
                prior.is_some_and(|jobs| jobs.first().is_some_and(|j| !j.run.finished()));
            if just_ended || prior.is_none() {
                let priority = if just_ended { 0 } else { *n };
                recent.push((priority, r));
            }
        }
        recent.sort_by_key(|x| x.0);
        let quota = if self.turn == 0 { 15 } else { 6 };
        todo.extend(recent.into_iter().take(quota).map(|(_, r)| r));
        self.turn += 1;
        *calls += todo.len() as i64;
        let mut refreshed = HashSet::new();
        for group in todo.chunks(4) {
            let batch: Vec<_> = thread::scope(|s| {
                let tasks: Vec<_> = group
                    .iter()
                    .map(|&r| s.spawn(move || (r, api.jobs(repo, r))))
                    .collect();
                tasks.into_iter().map(|h| h.join().unwrap()).collect()
            });
            for (r, answer) in batch {
                match answer {
                    Ok(jobs) => {
                        refreshed.insert(key(r));
                        self.cache.insert(key(r), jobs);
                    }
                    Err(e) => {
                        b.error = true;
                        if b.notices.len() < 3 {
                            b.notices.push(format!("{}: {e}", r.flow()))
                        }
                    }
                }
            }
        }
        for r in &list {
            if let Some(cached) = self.cache.get(&key(r)) {
                for job in cached {
                    if refreshed.contains(&key(r)) || job.finished() || (!r.finished() && b.error) {
                        b.jobs.push(job.clone())
                    }
                }
            }
        }
        if active > 0 && b.jobs.is_empty() {
            b.notices
                .push("Workflow running; waiting for GitHub job details".into())
        }
        b.updated = now();
        if !b.error {
            self.last = Some(b.clone())
        }
        Ok(b)
    }
}

impl Poller {
    pub(crate) fn client(&self) -> Client {
        self.client.clone()
    }
    pub fn refresh(&mut self, repos: &[String]) -> Board {
        let mut board = Board {
            repos: repos.to_vec(),
            ..Default::default()
        };
        let mut calls = 0;
        for repo in repos {
            let state = self.states.entry(repo.clone()).or_default();
            match state.fetch(&self.client, repo, &mut calls) {
                Ok(b) => {
                    board.runs.extend(b.runs);
                    board.runners.extend(b.runners);
                    board.jobs.extend(b.jobs);
                    board.error |= b.error;
                    board
                        .notices
                        .extend(b.notices.into_iter().map(|n| format!("{repo}: {n}")));
                }
                Err(e) => {
                    board.error = true;
                    board.notices.push(format!("{repo}: {e}"));
                    if let Some(last) = &state.last {
                        // Cached assignments keep their original timestamp during an outage.
                        board.updated = if board.updated == 0 {
                            last.updated
                        } else {
                            board.updated.min(last.updated)
                        };
                        board.runs.extend(last.runs.clone());
                        board.runners.extend(last.runners.clone());
                        board.jobs.extend(last.jobs.clone());
                    }
                }
            }
        }
        board
            .runners
            .sort_by(|a, b| (&a.repo, &a.os, &a.name).cmp(&(&b.repo, &b.os, &b.name)));
        board.runs.sort_by_key(|r| std::cmp::Reverse((r.end, r.id)));
        add_estimates(&mut board.jobs);
        if board.updated == 0 {
            board.updated = now();
        }
        let active =
            board.runners.iter().any(|r| r.busy) || board.jobs.iter().any(|j| !j.finished());
        let floor = if board.error || !active { 60 } else { 12 };
        board.poll = floor
            .max(calls * 2)
            .max(self.client.resume.load(Ordering::Relaxed) - now());
        board
    }
}
