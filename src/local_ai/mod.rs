//! Optional, local-only explanations. No model input comes from the action request.
mod audit;
pub(crate) mod benchmark;
mod decision;
mod inference;
mod inspector;
mod phone;
pub(crate) use phone::packet;
mod pi;
use crate::{
    diagnostics::Failure,
    model::{now, Board},
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    completion: PathBuf,
    pi: Option<PathBuf>,
    quick: PathBuf,
    deep: Option<PathBuf>,
    wsl: Option<String>,
}
impl Config {
    fn valid(&self) -> bool {
        let file =
            |p: &Path| p.is_absolute() && !p.to_string_lossy().starts_with(r"\\") && p.is_file();
        file(&self.completion)
            && self
                .completion
                .file_name()
                .is_some_and(|v| v.eq_ignore_ascii_case("llama-completion.exe"))
            && file(&self.quick)
            && self.quick.extension().is_some_and(|v| v == "gguf")
            && self
                .deep
                .as_ref()
                .is_none_or(|p| file(p) && p.extension().is_some_and(|v| v == "gguf"))
            && self.wsl.as_ref().is_none_or(|s| {
                !s.is_empty()
                    && !s.starts_with('-')
                    && s.bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
            })
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Answer {
    pub why: String,
    pub check: String,
}
#[derive(Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct View {
    pub quick: Option<Answer>,
    pub deep: Option<Answer>,
    pub state: String,
    pub message: String,
    pub deep_block: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Key {
    repo: String,
    id: u64,
    run_id: u64,
    attempt: u64,
}
impl Key {
    fn from_failure(f: &Failure) -> Option<Self> {
        Some(Self {
            repo: f.field("repo").to_owned(),
            id: f.info["id"].as_u64()?,
            run_id: f.info["run_id"].as_u64()?,
            attempt: f.info["attempt"].as_u64()?,
        })
    }
}

// No branch, repository, user-supplied job text, URLs, environment, test names or log lines
// go on the command line. Convert metadata to coarse hints from a closed vocabulary.
fn facts(f: &Failure, deep: bool) -> String {
    let d = &f.diagnosis;
    let context = format!(
        "{} {} {} {}",
        f.field("workflow"),
        f.field("job"),
        f.field("step"),
        d.signature
    )
    .to_ascii_lowercase();
    let hints: Vec<_> = [
        "pytest",
        "cargo",
        "windows",
        "linux",
        "docker",
        "postgres",
        "migration",
        "fixture",
        "node",
        "python",
        "npm",
        "audit",
        "semgrep",
        "release",
        "artifact",
        "install",
        "integration",
        "schema",
        "pipeline",
        "update",
        "web",
        "upload",
        "preflight",
        "validation",
        "lifecycle",
        "startup",
        "auth",
        "permission",
        "version",
        "uninstall",
        "socket",
        "timeout",
        "build",
    ]
    .into_iter()
    .filter(|word| context.contains(word))
    .collect();
    let mut input = json!({
        "finding":d.title,"confidence":d.confidence,"source":d.source,
        "observations":d.signals,"context_keywords":hints,
        "failed_tests":if d.category=="Tests"{d.evidence.split_whitespace().next().and_then(|n|n.parse::<u32>().ok())}else{None},
        "self_hosted":f.info["self_hosted"].as_bool(),"timed_out":f.field("status")=="timed_out"
    });
    if deep {
        input["history"] = json!({"other_matching_failures":f.similar,
            "duration_seconds":f.info["duration_s"].as_u64(),"median_seconds":f.info["median_s"].as_u64(),
            "median_samples":f.info["sample_count"].as_u64(),"attempt":f.info["attempt"].as_u64(),
            "superseded":f.info["superseded"].as_bool()});
    }
    input.to_string()
}
fn model_versions(config: &Config) -> [u64; 2] {
    let stamp = |file: &Path| {
        (
            file.to_path_buf(),
            fs::metadata(file).ok().and_then(|m| m.modified().ok()),
        )
    };
    [false, true].map(|deep| {
        digest((
            inference::instruction(deep),
            stamp(&config.completion),
            stamp(if deep {
                config.deep.as_ref().unwrap_or(&config.quick)
            } else {
                &config.quick
            }),
        ))
    })
}

fn review_hash(version: u64, deep: bool, key: &Key, input: &str) -> u64 {
    digest((version, deep, &key.repo, deep.then_some(key), input))
}

fn digest(val: impl Hash) -> u64 {
    let mut h = DefaultHasher::new();
    val.hash(&mut h);
    h.finish()
}
#[derive(Clone, PartialEq)]
struct Task {
    key: Key,
    input: String,
    deep: bool,
    hash: u64,
    pi: Vec<pi::Tool>,
    from_phone: bool,
}
impl Task {
    fn large(&self) -> bool {
        self.deep && self.pi.is_empty()
    }
    fn label(&self) -> &'static str {
        if !self.pi.is_empty() {
            "Pi · 9B"
        } else if self.deep {
            "27B"
        } else {
            "9B"
        }
    }
}
struct Item {
    quick: Task,
    deep: Task,
    automatic: bool,
}
#[derive(Clone, Default)]
struct Gate {
    sampled: i64,
    free: u64,
    cpu: u64,
    fresh: bool,
    idle: bool,
    pressure: bool,
}
impl Gate {
    fn read(b: &Board, s: &Value, t: i64) -> Self {
        let c = &s["current"];
        Self {
            sampled: t,
            cpu: c["cpu_pct"].as_u64().unwrap_or(0),
            free: c["ram_free_mib"].as_u64().unwrap_or(0),
            fresh: !b.stale(t) && b.updated <= t + 5 && c["stale"] == false,
            idle: !b.runners.is_empty()
                && b.runners
                    .iter()
                    .all(|r| r.online() && !r.busy && !b.occupied(r))
                && c["waiting"] == 0
                && c["busy"] == 0
                && !b.jobs.iter().any(|j| !j.finished() && b.local(j)),
            pressure: c["cpu_pct"].as_u64().is_none_or(|n| n >= 85)
                || c["disk_busy_pct"].as_u64().is_some_and(|n| n >= 95),
        }
    }
    // Pi runs two 9B calls sequentially. Both need quiet runners, neither loads 27B.
    fn pi_block(&self, starting: bool, t: i64) -> Option<&'static str> {
        self.block(false, starting, t).or_else(|| {
            (!self.idle).then_some("Pi needs all runners online and idle with no waiting jobs")
        })
    }
    fn block(&self, deep: bool, starting: bool, t: i64) -> Option<&'static str> {
        if !self.fresh || !(0..=5).contains(&(t - self.sampled)) {
            Some("Waiting for fresh runner data")
        } else if deep && !self.idle {
            Some("27B needs all runners online and idle with no waiting jobs")
        } else if self.free < 3072 {
            Some("Low available RAM")
        } else if starting && self.pressure {
            Some("Waiting for host load to drop")
        } else if starting && deep && self.free < 16384 {
            Some("27B needs 16 GiB of free RAM")
        } else if starting && self.free < 6144 {
            Some("9B needs 6 GiB of free RAM")
        } else {
            None
        }
    }
}

#[derive(Default)]
struct Queue {
    gate: Gate,
    items: Vec<Item>,
    answers: HashMap<u64, Answer>,
    errors: HashMap<u64, String>,
    requested: Option<Task>,
    phone_reviews: HashMap<String, phone::Review>,
    active: Option<Task>,
    cancel: bool,
    saving: bool,
    cooldown: i64,
    reason: String,
}
impl Queue {
    fn contains(&self, task: &Task) -> bool {
        self.items.iter().any(|i| {
            if task.deep {
                i.deep.key == task.key && i.deep.hash == task.hash && i.deep.input == task.input
            } else {
                &i.quick == task
            }
        })
    }
    fn blocked(&self, task: &Task, starting: bool) -> Option<&'static str> {
        if !self.contains(task) {
            return Some("The failure changed");
        }
        if self.cancel && self.active.as_ref() == Some(task) {
            return Some("Stopped by operator");
        }
        if !task.deep && self.requested.is_some() {
            return Some("Giving priority to a manual review");
        }
        if task.pi.is_empty() {
            self.gate.block(task.deep, starting, now())
        } else {
            self.gate.pi_block(starting, now())
        }
    }
    fn deep_block(&self, t: i64) -> Option<&str> {
        self.manual_block(t, false)
    }
    fn manual_block(&self, t: i64, pi: bool) -> Option<&str> {
        if self.active.as_ref().is_some_and(|x| x.deep) || self.requested.is_some() {
            return Some("Another manual review is in progress");
        }
        if self.cooldown > t {
            return Some(&self.reason);
        }
        if pi {
            self.gate.pi_block(true, t)
        } else {
            self.gate.block(true, true, t)
        }
    }
    fn request(&mut self, key: Key, t: i64) -> Result<(), String> {
        let row = self
            .items
            .iter()
            .find(|i| i.deep.key == key)
            .ok_or("Failure is no longer available. Refresh STQueue.")?;
        if self.answers.contains_key(&row.deep.hash) {
            return Ok(());
        }
        if let Some(reason) = self.deep_block(t) {
            return Err(reason.into());
        }
        self.errors.remove(&row.deep.hash);
        self.requested = Some(row.deep.clone());
        Ok(())
    }
    fn take(&mut self, t: i64) -> Option<Task> {
        if self.active.is_some() || self.saving {
            return None;
        }
        if let Some(task) = self.requested.take() {
            // Always pass accepted requests to the worker so even a last-moment
            // refusal gets a receipt before any model or tool starts.
            return Some(task);
        }
        if self.cooldown > t || self.gate.block(false, true, t).is_some() {
            return None;
        }
        self.items
            .iter()
            .filter(|i| i.automatic)
            .map(|i| &i.quick)
            .find(|task| {
                !self.answers.contains_key(&task.hash) && !self.errors.contains_key(&task.hash)
            })
            .cloned()
    }
    fn view(&self, i: &Item, t: i64, has_deep: bool) -> View {
        let mut v = View {
            quick: self.answers.get(&i.quick.hash).cloned(),
            deep: self.answers.get(&i.deep.hash).cloned(),
            deep_block: if has_deep {
                self.deep_block(t).unwrap_or_default().into()
            } else {
                "27B is not configured".into()
            },
            ..View::default()
        };
        let active = self.active.as_ref();
        if active == Some(&i.deep) || self.requested.as_ref() == Some(&i.deep) {
            v.state = "deep".into()
        } else if active.is_some_and(|a| a.hash == i.quick.hash) {
            v.state = "quick".into()
        } else if v.quick.is_none() && i.automatic {
            v.state = "waiting".into();
            v.message = if self.cooldown > t {
                self.reason.clone()
            } else {
                self.gate
                    .block(false, true, t)
                    .unwrap_or("Queued for 9B")
                    .into()
            };
        } else if v.quick.is_none() && v.deep.is_none() {
            v.message = "A later attempt replaced this job".into()
        }
        if let Some(e) = self
            .errors
            .get(&i.deep.hash)
            .or_else(|| self.errors.get(&i.quick.hash).filter(|_| v.state != "deep"))
        {
            v.message = e.clone();
            v.state = "stopped".into();
        }
        v
    }
}

struct Local {
    queue: Mutex<Queue>,
    config: Config,
    cache: PathBuf,
    versions: [u64; 2],
    api: crate::github::Client,
}
#[derive(Clone, Default)]
pub(crate) struct Service {
    local: Option<Arc<Local>>,
    invalid: bool,
}
impl Service {
    pub(crate) fn enabled(&self) -> bool {
        self.local.is_some()
    }
    pub(crate) fn start(api: crate::github::Client) -> Self {
        let Some(base) = std::env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("STQueue"))
        else {
            return Self::default();
        };
        let raw = match fs::read(base.join("local-ai.json")) {
            Ok(raw) => raw,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Self::default(),
            Err(_) => {
                return Self {
                    local: None,
                    invalid: true,
                }
            }
        };
        let Some(config) = serde_json::from_slice::<Config>(&raw)
            .ok()
            .filter(Config::valid)
        else {
            return Self {
                local: None,
                invalid: true,
            };
        };
        let versions = model_versions(&config);
        let cache = base.join("explanations.sqlite");
        let queue = Queue {
            answers: load_cache(&cache),
            ..Default::default()
        };
        Self {
            local: Some(Arc::new(Local {
                queue: Mutex::new(queue),
                config,
                cache,
                versions,
                api,
            })),
            invalid: false,
        }
    }
    pub(crate) fn request(&self, raw: &[u8]) -> Value {
        let result = (|| -> Result<(), String> {
            let local = self
                .local
                .as_ref()
                .filter(|l| l.config.deep.is_some())
                .ok_or("27B is not configured")?;
            let key = serde_json::from_slice::<Key>(raw)
                .map_err(|_| "Select a recorded failure and attempt")?;
            local.queue.lock().unwrap().request(key, now())
        })();
        match result {
            Ok(()) => json!({"accepted":true}),
            Err(e) => json!({"error":e}),
        }
    }
    pub(crate) fn tick(&self, b: &mut Board, status: &Value, t: i64, refresh: bool) -> bool {
        let Some(local) = &self.local else {
            if self.invalid && b.diagnostics.warning.is_empty() {
                b.diagnostics.warning = "Check local-ai.json and local model paths.".into()
            }
            return false;
        };
        let mut q = local.queue.lock().unwrap();
        q.gate = Gate::read(b, status, t);
        if refresh || q.items.is_empty() {
            q.items = b
                .diagnostics
                .failures
                .iter()
                .filter(|f| {
                    f.diagnosis.source != "pending" && b.repos.iter().any(|r| r == f.field("repo"))
                })
                .filter_map(|f| {
                    let key = Key::from_failure(f)?;
                    let task = |deep: bool| {
                        let input = facts(f, deep);
                        // Only identical prompts in one repository can share a quick result.
                        let hash = review_hash(local.versions[deep as usize], deep, &key, &input);
                        Task {
                            key: key.clone(),
                            input,
                            deep,
                            hash,
                            pi: vec![],
                            from_phone: false,
                        }
                    };
                    Some(Item {
                        quick: task(false),
                        deep: task(true),
                        automatic: f.info["superseded"] != true,
                    })
                })
                .collect();
            let keep: std::collections::HashSet<_> = q
                .items
                .iter()
                .flat_map(|i| [i.quick.hash, i.deep.hash])
                .collect();
            q.errors.retain(|k, _| keep.contains(k));
            if q.answers.len() > 1000 {
                q.answers.retain(|k, _| keep.contains(k))
            }
        }
        let work = q.take(t);
        if let Some(task) = &work {
            q.cancel = false;
            q.active = Some(task.clone())
        }
        let mut changed = false;
        for f in &mut b.diagnostics.failures {
            let view = Key::from_failure(f)
                .and_then(|k| q.items.iter().find(|i| i.quick.key == k))
                .map(|i| q.view(i, t, local.config.deep.is_some()));
            if view != f.ai {
                changed = true;
                f.ai = view
            }
        }
        drop(q);
        if let Some(task) = work {
            let l = local.clone();
            std::thread::spawn(move || l.run(task));
        }
        changed
    }
}
impl Local {
    fn runtime(&self) -> PathBuf {
        self.cache.with_file_name("pi").join("runtime")
    }

    fn execute(&self, task: &Task, log: &mut audit::Log) -> Result<Answer, inference::Stop> {
        if let Some(s) = self.queue.lock().unwrap().blocked(task, true) {
            return Err(inference::Stop::Interrupted(s));
        }
        if !task.pi.is_empty() {
            return pi::run(self, task, log);
        }
        let mut input: Value = serde_json::from_str(&task.input).unwrap_or_default();
        if task.deep
            && input["observations"].as_array().is_some_and(Vec::is_empty)
            && matches!(
                input["finding"].as_str(),
                Some(
                    "Pytest failure" | "Assertion failed" | "Inconclusive" | "Disk space exhausted"
                )
            )
        {
            input["observations"] = json!(crate::diagnostics::review_signals(
                &self.api,
                &task.key.repo,
                task.key.id
            ));
            log.event("Refresh diagnostic signals", input["observations"].clone())?;
        }
        log.event("Diagnostic facts", input.clone())?;
        inference::explain(self, task, log, &input.to_string())
    }
    fn run(&self, task: Task) {
        use inference::Stop;
        let gate = self.queue.lock().unwrap().gate.clone();
        let mut log = audit::Log::start(&self.cache, &task, &self.config, &gate).ok();
        let mut outcome = match &mut log {
            Some(l) => self.execute(&task, l),
            None => Err(Stop::Failed("Local review history unavailable")),
        };
        {
            let mut q = self.queue.lock().unwrap();
            if let Some(reason) = q.blocked(&task, false) {
                outcome = Err(Stop::Interrupted(reason))
            }
            q.active = None;
            q.cancel = false;
            q.saving = true;
        }
        if let Some(l) = &mut log {
            if let Err(e) = l.finish(&outcome) {
                outcome = Err(e)
            }
        }
        let mut q = self.queue.lock().unwrap();
        q.saving = false;
        if !q.contains(&task) {
            return;
        }
        if !task.pi.is_empty() {
            if let Err(Stop::Busy(s)) = outcome {
                q.cooldown = now() + 45;
                q.reason = s.into()
            }
            return;
        }
        match outcome {
            Ok(a) => {
                q.errors.remove(&task.hash);
                q.answers.insert(task.hash, a.clone());
                drop(q);
                save_cache(&self.cache, task.hash, &a);
            }
            Err(Stop::Interrupted(reason)) => {
                if task.deep {
                    q.errors.insert(
                        task.hash,
                        format!("27B stopped. {reason}. Try again when idle."),
                    );
                }
            }
            Err(Stop::Busy(reason)) => {
                q.cooldown = now() + 45;
                q.reason = reason.into();
                if task.deep {
                    q.errors
                        .insert(task.hash, format!("27B stopped. {reason}."));
                }
            }
            Err(Stop::Failed(reason)) => {
                q.errors.insert(
                    task.hash,
                    format!("{} unavailable. {reason}.", task.label()),
                );
            }
        }
    }
}

fn recent_answers(db: &rusqlite::Connection, since: i64) -> rusqlite::Result<HashMap<u64, Answer>> {
    let mut stmt = db.prepare(
        "SELECT id,result FROM answers WHERE created>=? ORDER BY created DESC LIMIT 1000",
    )?;
    let rows = stmt.query_map([since], |r| {
        Ok((r.get::<_, i64>(0)? as u64, r.get::<_, String>(1)?))
    })?;
    Ok(rows
        .flatten()
        .filter_map(|(id, raw)| Some((id, inference::parse(raw.as_bytes())?)))
        .collect())
}

fn load_cache(path: &Path) -> HashMap<u64, Answer> {
    fn read(path: &Path) -> rusqlite::Result<HashMap<u64, Answer>> {
        let db = rusqlite::Connection::open(path)?;
        db.execute_batch("CREATE TABLE IF NOT EXISTS answers(id INTEGER PRIMARY KEY, result TEXT, created INTEGER)")?;
        audit::prepare(&db)?;
        let since = now() - 14 * 86400;
        db.execute("DELETE FROM answers WHERE created<?", [since])?;
        recent_answers(&db, since)
    }
    read(path).unwrap_or_default()
}
fn save_cache(path: &Path, id: u64, a: &Answer) {
    if let Ok(db) = rusqlite::Connection::open(path) {
        let _ = db.execute(
            "INSERT OR REPLACE INTO answers VALUES (?,?,?)",
            rusqlite::params![id as i64, json!(a).to_string(), now()],
        );
    }
}

#[cfg(test)]
mod tests;
