use crate::{host::Host, model::*};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{HashSet, VecDeque},
    fs,
    path::PathBuf,
};
const GIB: u64 = 1 << 30;
pub(crate) fn share(repos: usize, per_repo: usize) -> impl FnMut(&str) -> bool {
    let mut counts = std::collections::HashMap::<String, usize>::new();
    let max = per_repo.min((per_repo * 4 / repos.max(1)).max(1));
    move |repo| {
        let n = counts.entry(repo.to_owned()).or_default();
        *n += 1;
        *n <= max
    }
}
#[test]
fn quiet_repository_has_its_own_history() {
    let mut keep = share(2, 50);
    for _ in 0..50 {
        assert!(keep("busy"))
    }
    assert!(!keep("busy"));
    assert!(keep("quiet"));
}
#[derive(Default, Clone, Copy, Serialize, Deserialize, Debug)]
pub struct Sample {
    pub time: i64,
    pub cpu_pct: Option<u64>,
    pub disk_busy_pct: Option<u64>,
    pub ram_used_pct: Option<u64>,
    pub ram_free_mib: Option<u64>,
    pub disk_free_gib: Option<u64>,
    pub read_mib_s: Option<f64>,
    pub write_mib_s: Option<f64>,
    pub busy: usize,
    pub waiting: usize,
    pub stale: bool,
}
impl Sample {
    fn take(t: i64, h: &Host, b: &Board) -> Self {
        let mut ids = HashSet::new();
        Self {
            time: t,
            cpu_pct: h.cpu,
            disk_busy_pct: h.io.busy,
            ram_used_pct: h.ram.and_then(|(u, m)| (100 * u).checked_div(m)),
            ram_free_mib: h.ram.map(|(u, m)| m.saturating_sub(u) >> 20),
            disk_free_gib: h.disk.map(|f| f / GIB),
            read_mib_s: h.io.read,
            write_mib_s: h.io.write,
            busy: b
                .runners
                .iter()
                .filter(|r| b.occupied(r) && (r.id == 0 || ids.insert(r.id)))
                .count(),
            waiting: b.queued().len(),
            stale: b.stale(t),
        }
    }
}
#[derive(Default, Serialize, Deserialize)]
struct Archive {
    repos: Vec<String>,
    minutes: VecDeque<Value>,
    runs: Vec<Finish>,
}
#[derive(Default)]
pub struct Metrics {
    samples: VecDeque<Sample>,
    archive: Archive,
    path: Option<PathBuf>,
    pub save_error: bool,
    last_write: i64,
    last_board: i64,
}
fn avg(xs: impl Iterator<Item = Option<u64>>) -> Option<u64> {
    let (sum, n) = xs.flatten().fold((0, 0), |(sum, n), x| (sum + x, n + 1));
    (sum + n / 2).checked_div(n)
}
fn pool(b: &Board, os: &str, t: i64) -> Value {
    let mut ids = HashSet::new();
    let fleet: Vec<_> = b
        .runners
        .iter()
        .filter(|r| r.os.eq_ignore_ascii_case(os))
        .collect();
    let unique: Vec<_> = fleet
        .iter()
        .filter(|r| r.id == 0 || ids.insert(r.id))
        .collect();
    let idle = unique
        .iter()
        .filter(|r| r.online() && !b.occupied(r))
        .count();
    let offline = unique.iter().filter(|r| !r.online()).count();
    let waiting =
        b.queued()
            .into_iter()
            .filter(|j| {
                !j.data.labels.is_empty()
                    && fleet.iter().any(|r| {
                        r.repo == j.repo
                            && j.data.labels.iter().all(|tag| {
                                r.labels.iter().any(|x| x.name.eq_ignore_ascii_case(tag))
                            })
                    })
            })
            .count();
    json!({"total":unique.len(),"idle":idle,"busy":unique.len()-idle-offline,"offline":offline,
        "waiting":waiting,"unclaimed":if b.stale(t) {0}else{idle.saturating_sub(waiting)}})
}
pub(crate) fn job_info(j: &Job, t: i64) -> Value {
    let (percent, progress, eta) = j.progress(t);
    json!({"repo":j.repo,"id":j.data.id,"job":j.data.name,"workflow":j.run.flow(),"runner":j.runner(),"runner_id":j.data.runner_id,
        "event":j.run.event,"runner_group":j.data.runner_group_name,
        "private":j.run.repository.as_ref().and_then(|r|r.private),
        "self_hosted":j.data.labels.iter().any(|s|s.eq_ignore_ascii_case("self-hosted")),
        "run_id":j.run.id,"attempt":j.run.run_attempt.max(1),"pool":j.pool(),"branch":j.branch(),"base":j.base(),"pr":j.pr(),"sha":j.run.head_sha,
        "url":j.url(),"pr_url":j.pr_url(),"status":j.conclusion(),"step":j.step(),"duration_s":j.elapsed(t),"wait_s":j.wait(t),
        "end":j.end,"progress":progress,"percent":percent,"eta":eta,"median_s":j.expected.map(|x|x.0),
        "sample_count":j.expected.map_or(0,|x|x.1)})
}
fn advice(
    s: &Sample,
    cpu: Option<u64>,
    disk: Option<u64>,
    samples: usize,
    unclaimed: u64,
) -> (&'static str, &'static str) {
    if s.stale {
        return ("check", "GitHub data is incomplete or stale");
    }
    if s.disk_free_gib.is_some_and(|v| v < 20) {
        return ("hold", "Less than 20 GiB of disk space is free");
    }
    if s.ram_free_mib.is_some_and(|v| v < 3072) {
        return ("hold", "Less than 3 GiB of RAM is free");
    }
    if cpu.is_some_and(|v| v >= 85) || s.cpu_pct.is_some_and(|v| v >= 95) {
        return ("hold", "CPU use is high");
    }
    if disk.is_some_and(|v| v >= 85) || s.disk_busy_pct.is_some_and(|v| v >= 95) {
        return ("hold", "Disk activity is high");
    }
    if unclaimed == 0 {
        return ("busy", "No unclaimed runner slots");
    }
    if samples < 20 {
        return ("check", "Collecting 20 seconds of host samples");
    }
    if s.disk_free_gib.is_none()
        || s.ram_free_mib.is_none()
        || s.cpu_pct.is_none()
        || s.disk_busy_pct.is_none()
        || cpu.is_none()
        || disk.is_none()
    {
        return ("check", "Host counters are incomplete");
    }
    if cpu >= Some(70) || disk >= Some(70) || s.ram_free_mib < Some(6144) {
        return ("watch", "Limited CPU, disk or memory headroom");
    }
    ("ready", "Consider one more job on a matching idle runner")
}
impl Metrics {
    pub fn archive_runs(&self) -> &[Finish] {
        &self.archive.runs
    }
    pub fn history_path(&self) -> Option<PathBuf> {
        self.path.as_ref().map(|p| p.with_extension("sqlite3"))
    }
    pub(crate) fn expand_history(active: &[String], next: &[String]) -> Result<(), String> {
        let old = Self::open(active);
        let mut new = Self::open(next);
        if let (Some(src), Some(dest)) = (old.history_path(), new.history_path()) {
            crate::diagnostics::carry_forward(&src, &dest, active).map_err(|_| {
                "Could not carry over run history. Check local storage and try again."
            })?;
            if new.path.as_ref().is_some_and(|p| !p.exists())
                && old.path.as_ref().is_some_and(|p| p.is_file())
            {
                new.archive.minutes = old.archive.minutes;
                new.archive.runs = old.archive.runs;
                new.save()
                    .map_err(|_| "Could not copy local metrics. Check available disk space.")?;
            }
        }
        Ok(())
    }
    pub fn open(repos: &[String]) -> Self {
        let mut repos = repos.to_vec();
        repos.sort();
        let path = std::env::var_os("LOCALAPPDATA").map(|p| {
            use std::hash::{DefaultHasher, Hash, Hasher};
            let mut h = DefaultHasher::new();
            repos.hash(&mut h);
            PathBuf::from(p)
                .join("STQueue")
                .join(format!("audit-{:016x}.json", h.finish()))
        });
        let mut archive: Archive = path
            .as_ref()
            .and_then(|p| fs::read(p).ok())
            .and_then(|s| serde_json::from_slice(&s).ok())
            .unwrap_or_default();
        if archive.repos != repos {
            archive = Archive {
                repos,
                ..Default::default()
            };
        }
        Self {
            archive,
            path,
            ..Default::default()
        }
    }
    fn save(&self) -> std::io::Result<()> {
        if let Some(p) = &self.path {
            fs::create_dir_all(p.parent().unwrap())?;
            let tmp = p.with_extension(format!("{}.tmp", std::process::id()));
            fs::write(&tmp, serde_json::to_vec(&self.archive)?)?;
            fs::rename(tmp, p)?;
        }
        Ok(())
    }
    pub fn audit(&self) -> Vec<u8> {
        serde_json::to_vec(&self.archive).unwrap_or_default()
    }
    pub fn tick(&mut self, h: &Host, b: &Board, t: i64) -> Value {
        let s = Sample::take(t, h, b);
        if self
            .samples
            .back()
            .is_some_and(|a| t <= a.time || t - a.time > 5)
        {
            self.samples.clear()
        }
        self.samples.push_back(s);
        self.samples.retain(|a| t - a.time < 300);
        let recent: Vec<_> = self.samples.iter().filter(|a| t - a.time < 60).collect();
        let cpu = avg(recent.iter().map(|a| a.cpu_pct));
        let disk = avg(recent.iter().map(|a| a.disk_busy_pct));
        let linux = pool(b, "Linux", t);
        let windows = pool(b, "Windows", t);
        let free =
            linux["unclaimed"].as_u64().unwrap_or(0) + windows["unclaimed"].as_u64().unwrap_or(0);
        let (status, reason) = advice(&s, cpu, disk, recent.len(), free);
        // Host headroom is independent of whether a runner is already available.
        let (headroom, headroom_reason) = advice(&s, cpu, disk, recent.len(), 1);
        let mut dirty = false;
        if self.last_board != b.updated {
            self.last_board = b.updated;
            let runs = &mut self.archive.runs;
            let newest = runs.first().map(|r| (r.id, r.attempt, r.end));
            let mut seen = HashSet::new();
            runs.splice(..0, b.runs.iter().cloned());
            runs.retain(|r| seen.insert((r.repo.clone(), r.id, r.attempt)));
            runs.sort_by_key(|r| std::cmp::Reverse((r.end, r.id)));
            let mut retain = share(b.repos.len(), 150);
            runs.retain(|r| retain(&r.repo));
            dirty = newest != runs.first().map(|r| (r.id, r.attempt, r.end));
        }
        if t - self.last_write >= 60 && b.updated != 0 && recent.len() >= 20 {
            self.last_write = t;
            self.archive.minutes.retain(|m| {
                m["time"]
                    .as_i64()
                    .is_some_and(|ts| ts <= t && t - ts < 86400)
            });
            self.archive.minutes.push_back(json!({
                "time":t,"samples":recent.len(),"cpu_avg_pct":cpu,"cpu_peak_pct":recent.iter().filter_map(|v|v.cpu_pct).max(),
                "disk_avg_pct":disk,"disk_peak_pct":recent.iter().filter_map(|v|v.disk_busy_pct).max(),
                "ram_avg_pct":avg(recent.iter().map(|a|a.ram_used_pct)),
                "ram_min_mib":recent.iter().filter_map(|v|v.ram_free_mib).min(),"disk_free_gib":s.disk_free_gib,
                "linux":linux,"windows":windows,"busy":s.busy,"waiting":s.waiting,"stale":s.stale,"advice":status
            }));
            while self.archive.minutes.len() > 1440 {
                self.archive.minutes.pop_front();
            }
            dirty = true;
        }
        if dirty {
            self.save_error = self.save().is_err()
        }
        let clock = if s.stale && b.updated > 0 {
            b.updated
        } else {
            t
        };
        let runners: Vec<_> = b
            .runners
            .iter()
            .map(|r| {
                json!({"name":r.name,"id":r.id,"display":r.display_name(),"binding":crate::fleet::identity(&r.repo,r.id,&r.name,&r.os),"labels":r.labels.iter().map(|l|&l.name).collect::<Vec<_>>(),"repo":r.repo,"os":r.os,"online":r.online(),"busy":b.occupied(r),
            "job":b.assignment(r).map(|j|job_info(j,clock))})
            })
            .collect();
        let waiting: Vec<_> = b
            .queued()
            .iter()
            .take(40)
            .map(|j| job_info(j, clock))
            .collect();
        let mut jobs_quota = share(b.repos.len(), 50);
        let mut runs_quota = share(b.repos.len(), 50);
        let jobs: Vec<_> = b
            .history()
            .iter()
            .filter(|j| jobs_quota(&j.repo))
            .map(|j| job_info(j, clock))
            .collect();
        let series: Vec<_> = self.samples.iter().filter(|v| v.time % 5 == 0).collect();
        json!({"schema":1,"version":env!("CARGO_PKG_VERSION"),"repos":b.repos,"github_at":b.updated,"poll_s":b.poll,
            "error":b.error,"notices":b.notices,"host":{"name":h.name,"wsl":h.wsl,"wsl_memory":h.memory,"docker":h.docker,"wsl_checked":h.sampled},
            "current":s,"capacity":{"headroom":headroom,"headroom_reason":headroom_reason,"advice":status,"reason":reason,"linux":linux,"windows":windows,
                "cpu_avg_pct":cpu,"disk_avg_pct":disk,"samples":recent.len(),"window_s":60},
            "runners":runners,"waiting":waiting,"jobs":jobs,"runs":self.archive.runs.iter().filter(|r|runs_quota(&r.repo)).collect::<Vec<_>>(),
            "series":series,"audit_saved":self.path.is_some()&&!self.save_error})
    }
}
