//! Main archive operations are separate from the PR-only deletion path.
use super::{nonce, Item, State, Store, WEEK};
use crate::{
    github::quiet,
    model::{now, valid_repo},
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, HashSet},
    io::{BufRead, BufReader, Write},
    process::{Command, Stdio},
};

const WORKER: &str = include_str!("archive.py");

#[derive(Default, Clone, Debug, Serialize, Deserialize)]
pub struct Metrics {
    pub repo: String,
    pub archive_files: u64,
    pub archive_bytes: u64,
    pub duplicate_payloads: u64,
    pub duplicate_github: u64,
    pub expiring_week: u64,
    pub expiring_bytes: u64,
    pub after_week_bytes: u64,
    pub avoided_est_usd: f64,
}

pub(super) fn metrics(items: &[Item], t: i64) -> Vec<Metrics> {
    let mut reports = BTreeMap::new();
    let mut seen = HashSet::new();
    for i in items {
        let m = reports.entry(&i.repo).or_insert_with(|| Metrics {
            repo: i.repo.clone(),
            ..Default::default()
        });
        match i.source.as_str() {
            "archive" => {
                m.archive_files += 1;
                m.archive_bytes += i.bytes;
                if !i.payload.is_empty() && !seen.insert((&i.repo, "local", &i.payload)) {
                    m.duplicate_payloads += 1
                }
            }
            "github" if i.expires > t => {
                if !i.stamp.is_empty() && !seen.insert((&i.repo, "github", &i.stamp)) {
                    m.duplicate_github += 1
                }
                if i.expires <= t + WEEK {
                    m.expiring_week += 1;
                    m.expiring_bytes += i.bytes
                } else {
                    m.after_week_bytes += i.bytes
                }
                if i.eligible(7) {
                    m.avoided_est_usd +=
                        i.bytes as f64 / 1e9 * 0.25 * (i.expires - t) as f64 / (86400. * 30.);
                }
            }
            _ => {}
        }
    }
    reports.into_values().collect()
}

fn invoke(req: Value, mut progress: impl FnMut(&str)) -> Result<Value, String> {
    let mut cmd = Command::new("python");
    quiet(&mut cmd);
    let mut child = cmd
        .args(["-I", "-B", "-c", WORKER])
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|_| "Cannot start Python 3.12 for archive checks")?;
    let sent = child
        .stdin
        .take()
        .unwrap()
        .write_all(req.to_string().as_bytes());
    let mut result = None;
    for line in BufReader::new(child.stdout.take().unwrap())
        .lines()
        .map_while(Result::ok)
    {
        let Ok(v) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if let Some(msg) = v["progress"].as_str() {
            progress(msg)
        } else if let Some(e) = v["error"].as_str() {
            result = Some(Err(e.to_owned()))
        } else if v["result"].is_object() {
            result = Some(Ok(v["result"].clone()))
        }
    }
    let ok = child.wait().is_ok_and(|s| s.success());
    match result {
        Some(Ok(data)) if ok && sent.is_ok() => Ok(data),
        Some(Err(e)) => Err(e),
        _ => Err("Archive worker unavailable. Check Python 3.12 and storage.".into()),
    }
}

pub(super) fn inventory(repo: &str, rid: u64) -> Result<(Vec<Item>, usize), String> {
    let v = invoke(json!({"op":"inventory","repo":repo,"rid":rid}), |_| {})?;
    let items: Vec<Item> =
        serde_json::from_value(v["items"].clone()).map_err(|_| "Invalid archive inventory")?;
    if items.iter().any(|x| {
        x.source != "archive" || x.verified || x.repo != repo || x.rid != rid || x.branch != "main"
    }) {
        return Err("Archive identity mismatch".into());
    }
    Ok((
        items,
        v["issues"]
            .as_array()
            .ok_or("Missing archive health")?
            .len(),
    ))
}

pub(super) struct Task {
    op: &'static str,
    repo: String,
    rid: u64,
    days: i64,
    items: Vec<Item>,
}
pub(super) struct Review {
    pub(super) until: i64,
    pub(super) info: Value,
    task: Task,
}

impl State {
    fn schedule(&mut self, t: Task) -> Result<Value, &'static str> {
        if !self.managed(&t.repo, t.rid)
            || t.items.iter().any(|i| i.rid != t.rid || i.repo != t.repo)
        {
            return Err("This repository is inventory only.");
        }
        self.plan = None;
        self.review = None;
        self.summary.result.clear();
        self.summary.busy = "Starting archive checks".into();
        self.work = Some(t);
        Ok(json!({"ok":true}))
    }
    pub(super) fn prepare_archive(
        &mut self,
        revision: &str,
        repo: String,
        days: i64,
    ) -> Result<Value, &'static str> {
        if !matches!(days, 7 | 14 | 30 | 60)
            || !valid_repo(&repo)
            || self.summary.revision != revision
            || self.summary.updated == 0
            || now() - self.summary.updated > 3900
            || !self.summary.notes.is_empty()
        {
            return Err("Refresh the complete inventory and select one repository.");
        }
        let mut pairs = BTreeMap::new();
        let archived: HashSet<_> = self
            .items
            .iter()
            .filter(|x| x.repo == repo && x.source == "archive")
            .map(|x| x.run)
            .collect();
        for i in &self.items {
            if i.repo == repo
                && i.source == "github"
                && i.branch == super::adapter::BRANCH
                && !i.verified
                && i.pr == 0
                && i.expires > now()
                && i.created <= now() - 86400 * days
                && !archived.contains(&i.run)
                && super::adapter::package(&i.name)
            {
                pairs.entry(i.run).or_insert_with(Vec::new).push(i.clone());
            }
        }
        let items: Vec<_> = pairs
            .into_values()
            .rev()
            .filter(|p| p.len() == 2 && p[0].name != p[1].name)
            .take(100)
            .flatten()
            .collect();
        let rid = items
            .first()
            .ok_or("No new complete main pairs at this age.")?
            .rid;
        self.schedule(Task {
            op: "plan",
            repo,
            rid,
            days,
            items,
        })
    }
    pub(super) fn queue_archive(
        &mut self,
        token: &str,
        runs: Vec<u64>,
    ) -> Result<Value, &'static str> {
        let Review {
            info,
            until,
            mut task,
        } = self.review.take().ok_or("Run the archive review first.")?;
        let wanted: HashSet<_> = runs.iter().copied().collect();
        task.items.retain(|i| wanted.contains(&i.run));
        if token != info["token"]
            || now() >= until
            || runs.is_empty()
            || wanted.len() != runs.len()
            || task.items.len() != runs.len() * 2
            || task.op != "plan"
        {
            return Err("Invalid or expired archive selection.");
        }
        task.op = "copy";
        self.schedule(task)
    }
    pub(super) fn verify_archive(&mut self, repo: String) -> Result<Value, &'static str> {
        let rid = self
            .items
            .iter()
            .find(|x| x.repo == repo)
            .ok_or("Unknown repository")?
            .rid;
        self.schedule(Task {
            op: "verify",
            repo,
            rid,
            days: 7,
            items: vec![],
        })
    }
}

impl Store {
    pub(super) fn archive_task(&self, mut task: Task) {
        let req = if task.op == "verify" {
            json!({"op":"verify","repo":task.repo,"rid":task.rid})
        } else {
            json!({"repo":task.repo,"rid":task.rid,"days":task.days,"op":task.op,"items":task.items})
        };
        let outcome = if crate::profiles::enabled(&task.repo, task.rid) {
            invoke(req, |msg| self.progress(msg.into()))
        } else {
            Err("Integration disabled.".into())
        };
        let mut s = self.0.lock().unwrap();
        s.summary.busy.clear();
        if task.op == "copy" {
            s.summary.local_at = 0
        }
        let data = match outcome {
            Ok(v) => v,
            Err(e) => {
                s.summary.result = format!("Stopped. {e} GitHub unchanged.");
                return;
            }
        };
        if task.op == "plan" {
            let allowed: Vec<u64> =
                serde_json::from_value(data["eligible"].clone()).unwrap_or_default();
            task.items.retain(|i| allowed.contains(&i.run));
            let rows:Vec<_>=allowed.iter().filter_map(|&run|{
                let mut pair=task.items.iter().filter(|i|i.run==run);
                let a=pair.next()?;
                let b=pair.next()?;
                Some(json!({"run":run,"sha":a.sha,"bytes":a.bytes+b.bytes,"created":a.created.max(b.created)}))
            }).collect();
            let blocked = data["blocked"].as_array().map_or(0, Vec::len);
            s.summary.result = format!(
                "{} pairs ready for local copy. {blocked} protected.",
                rows.len()
            );
            if !rows.is_empty() {
                let until = now() + 600;
                let info = json!({"repo":task.repo,"until":until,"token":nonce(),"rows":rows,"blocked":blocked,"policy":data["policy"]});
                s.review = Some(Review { until, info, task });
            }
        } else {
            let issues = data["issues"].as_array().map_or(0, Vec::len);
            if issues > 0 {
                s.summary.local_at = 0;
            }
            if task.op == "verify" && issues == 0 {
                let actual: HashSet<u64> = data["items"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|i| i["id"].as_u64())
                    .collect();
                if s.items.iter().any(|i| {
                    i.source == "archive" && i.repo == task.repo && !actual.contains(&i.id)
                }) {
                    s.summary.local_at = 0;
                    s.summary.result =
                        "Stopped. Previously archived packages are missing. GitHub unchanged."
                            .into();
                    return;
                }
            }
            s.summary.result = if issues > 0 {
                format!("Stopped. {issues} pairs failed verification. Inspect the archive. GitHub unchanged.")
            } else {
                format!(
                    "Verified {} pairs ({:.1} MiB) on disk. GitHub unchanged.",
                    data["runs"],
                    data["bytes"].as_u64().unwrap_or(0) as f64 / 1048576.
                )
            }
        }
    }
}

pub fn cli(args: &[String]) -> Result<(), String> {
    let help="stq archive [--json]  Storage forecast and duplicate counts\nstq archive verify --repo OWNER/REPO --id REPO_ID\nstq archive plan|copy|verify --selection PINNED_ITEMS.json\nArchive operations never delete from GitHub.";
    let op = args.first().map_or("--json", String::as_str);
    if op == "--help" {
        println!("{help}");
        return Ok(());
    }
    if op == "--json" && args.len() <= 1 {
        let status: Value = serde_json::from_str(&crate::dashboard::read_status(false)?)
            .map_err(|e| e.to_string())?;
        let s = &status["artifacts"];
        println!(
            "{}",
            json!({"storage":s["storage"],"notes":s["notes"],"updated":s["updated"],"local_at":s["local_at"],"busy":s["busy"]})
        );
        return Ok(());
    }
    let req = if matches!(op, "plan" | "copy" | "verify")
        && args.len() == 3
        && args[1] == "--selection"
    {
        let items: Vec<Item> =
            serde_json::from_slice(&std::fs::read(&args[2]).map_err(|e| e.to_string())?)
                .map_err(|_| "Invalid selection file")?;
        let i = items.first().ok_or("No packages in selection")?;
        json!({"repo":i.repo,"rid":i.rid,"op":op,"items":items})
    } else if op == "verify" && args.len() == 5 && args[1] == "--repo" && args[3] == "--id" {
        json!({"op":op,"repo":args[2],"rid":args[4].parse::<u64>().map_err(|_|"Invalid repository ID")?})
    } else {
        return Err(help.into());
    };
    if !crate::profiles::enabled(
        req["repo"].as_str().unwrap_or(""),
        req["rid"].as_u64().unwrap_or_default(),
    ) {
        return Err("Archive integration not enabled for this name and ID".into());
    }
    let mut result = invoke(req, |line| eprintln!("{line}"))?;
    if let Some(o) = result.as_object_mut() {
        o.remove("items");
    }
    println!("{result}");
    if result["issues"].as_array().is_some_and(|v| !v.is_empty()) {
        return Err("One or more archived builds failed verification".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::artifacts::Action;

    fn item(run: u64, name: &str) -> Item {
        Item {
            repo: "owner/test".into(),
            rid: 5,
            branch: "main".into(),
            run,
            id: run * 10 + u64::from(name.contains("windows")),
            name: name.into(),
            source: "github".into(),
            created: now() - WEEK - 100,
            expires: now() + WEEK,
            bytes: 80,
            stamp: "sha256:test".into(),
            ..Default::default()
        }
    }
    fn staged() -> State {
        let mut s = State::default();
        let mut rows = vec![];
        for run in [31, 32] {
            for name in ["sm-host-linux-amd64", "sm-host-windows-amd64"] {
                rows.push(item(run, name));
            }
        }
        rows.push(item(33, "sm-host-linux-amd64")); // incomplete pair
        s.summary.inventories.push(super::super::Inventory {
            repo: "owner/test".into(),
            rid: 5,
            managed: true,
            complete: true,
            ..Default::default()
        });
        s.publish(rows);
        s.summary.updated = now();
        let rev = s.summary.revision.clone();
        assert!(s.prepare_archive("wrong", "owner/test".into(), 7).is_err());
        s.prepare_archive(&rev, "owner/test".into(), 7).unwrap();
        let task = s.work.take().unwrap();
        assert_eq!(task.items.len(), 4);
        s.summary.busy.clear();
        s.review = Some(Review {
            until: now() + 600,
            info: json!({"token":"review"}),
            task,
        });
        s
    }
    #[test]
    fn archive_confirmation_is_one_time_and_never_authorizes_cleanup() {
        let mut s = staged();
        assert!(s
            .action(Action::Confirm {
                token: "review".into(),
                confirmation: "DELETE".into()
            })
            .is_err());
        assert!(s.pending.is_none());
        s.queue_archive("review", vec![31]).unwrap();
        let t = s.work.take().unwrap();
        assert_eq!(t.op, "copy");
        assert_eq!(t.items.len(), 2);
        assert!(t.items.iter().all(|i| i.run == 31 && !i.eligible(7)));
        assert!(s.queue_archive("review", vec![31]).is_err());
        assert!(s.pending.is_none());
    }
    #[test]
    fn archive_selection_rejects_duplicates_expiry_and_unreviewed_runs() {
        for runs in [vec![], vec![31, 31], vec![33], vec![31, 34]] {
            assert!(staged().queue_archive("review", runs).is_err());
        }
        let mut s = staged();
        s.review.as_mut().unwrap().until = now() - 1;
        assert!(s.queue_archive("review", vec![31]).is_err());
        assert!(staged().queue_archive("other", vec![31]).is_err());
        let mut s = staged();
        s.publish(s.items.clone());
        assert!(s.queue_archive("review", vec![31]).is_err());
    }
    #[test]
    fn metrics_keep_archive_bytes_out_of_cloud_and_isolate_repos() {
        let t = now();
        let mut x = item(42, "sm-host-linux-amd64");
        x.expires = t + 6 * 86400;
        let mut saved = x.clone();
        saved.source = "archive".into();
        saved.payload = "same".into();
        saved.verified = true;
        assert!(!saved.eligible(7));
        let mut older = x.clone();
        older.expires = t + WEEK + 900;
        let mut other = older.clone();
        other.repo = "zzz/other".into();
        let rows = metrics(&[x, saved.clone(), saved, older, other], t);
        assert_eq!(rows.len(), 2);
        let m = &rows[0];
        assert_eq!(
            (m.expiring_bytes, m.archive_bytes, m.after_week_bytes),
            (80, 160, 80)
        );
        assert_eq!(
            (
                m.duplicate_payloads,
                m.duplicate_github,
                rows[1].duplicate_github
            ),
            (1, 1, 0)
        );
        assert_eq!(m.avoided_est_usd, 0.0)
    }
}
