pub(crate) mod adapter;
pub(crate) mod archive;
mod scan;
#[derive(Default, Clone, Debug, Serialize, Deserialize)]
pub struct Inventory {
    pub repo: String,
    pub rid: u64,
    pub default_branch: String,
    pub managed: bool,
    #[serde(default)]
    pub complete: bool,
}
#[derive(Serialize)]
struct Listed<'a> {
    #[serde(flatten)]
    item: &'a Item,
    family: String,
    archive_candidate: bool,
}
use crate::{github::Client, model::now};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};

const WEEK: i64 = 604800;
const BATCH: usize = 100;
#[derive(Default, Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
struct Item {
    repo: String,
    rid: u64,
    source: String,
    id: u64,
    runner: String,
    name: String,
    bytes: u64,
    created: i64,
    expires: i64,
    run: u64,
    pr: u64,
    branch: String,
    sha: String,
    stamp: String,
    verified: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    payload: String,
    #[serde(skip_serializing_if = "is_zero")]
    archived_at: i64,
}
fn is_zero(n: &i64) -> bool {
    *n == 0
}
impl Item {
    fn eligible(&self, days: i64) -> bool {
        self.verified
            && self.rid > 0
            && self.run > 0
            && self.created > 0
            && self.created <= now() - days * 86400
            && match self.source.as_str() {
                "github" => self.id > 0 && self.expires > now(),
                "local" => !self.stamp.is_empty() && self.pr > 0,
                _ => false,
            }
    }
    fn listed(&self, profiles: &[Inventory]) -> Listed<'_> {
        let managed = profiles
            .iter()
            .any(|p| p.repo == self.repo && p.rid == self.rid && p.managed);
        Listed {
            item: self,
            family: if managed {
                adapter::family(self)
            } else {
                self.name.clone()
            },
            archive_candidate: managed
                && self.source == "github"
                && self.branch == adapter::BRANCH
                && adapter::package(&self.name)
                && !self.verified
                && self.pr == 0
                && self.expires > now(),
        }
    }
}
#[derive(Default, Clone, Debug, Serialize, Deserialize)]
pub struct Group {
    pub repo: String,
    pub source: String,
    pub name: String,
    pub count: u64,
    pub bytes: u64,
    pub ready: u64,
    pub reclaim: u64,
}
#[derive(Default, Clone, Debug, Serialize, Deserialize)]
pub struct Summary {
    #[serde(default)]
    pub inventories: Vec<Inventory>,
    #[serde(default)]
    pub storage: Vec<archive::Metrics>,
    pub updated: i64,
    pub local_at: i64,
    pub revision: String,
    pub busy: String,
    pub notes: Vec<String>,
    pub result: String,
    pub groups: Vec<Group>,
}
fn nonce() -> String {
    let mut data = [0; 16];
    getrandom::fill(&mut data).expect("system randomness");
    format!("{:032x}", u128::from_le_bytes(data))
}
struct Plan {
    token: String,
    until: i64,
    ids: Vec<usize>,
    days: i64,
}
#[derive(Default)]
struct State {
    work: Option<archive::Task>,
    review: Option<archive::Review>,
    items: Vec<Item>,
    summary: Summary,
    plan: Option<Plan>,
    pending: Option<Vec<usize>>,
    refresh: bool,
    started: i64,
    listing: Arc<Vec<u8>>,
}
#[derive(Deserialize)]
#[serde(tag = "action", deny_unknown_fields)]
enum Action {
    Refresh,
    ArchivePlan {
        revision: String,
        repo: String,
        days: i64,
    },
    ArchiveCopy {
        token: String,
        runs: Vec<u64>,
    },
    ArchiveVerify {
        repo: String,
    },
    Preview {
        revision: String,
        ids: Vec<usize>,
        days: i64,
    },
    Confirm {
        token: String,
        confirmation: String,
    },
}
impl State {
    fn managed(&self, repo: &str, rid: u64) -> bool {
        self.summary
            .inventories
            .iter()
            .any(|p| p.repo == repo && p.rid == rid && p.managed && p.complete)
    }
    fn publish(&mut self, mut items: Vec<Item>) {
        for i in &mut items {
            if !self.managed(&i.repo, i.rid) {
                i.verified = false;
            }
        }
        self.plan = None;
        self.review = None;
        self.summary.storage = archive::metrics(&items, now());
        self.summary.revision = nonce();
        items.sort_by_key(|i| (std::cmp::Reverse(i.created), i.id));
        let mut map = HashMap::new();
        for i in &items {
            let name = i.listed(&self.summary.inventories).family;
            let g = map
                .entry((i.repo.clone(), i.source.clone(), name.clone()))
                .or_insert_with(|| Group {
                    repo: i.repo.clone(),
                    source: i.source.clone(),
                    name,
                    ..Default::default()
                });
            g.count += 1;
            g.bytes += i.bytes;
            if i.eligible(7) {
                g.ready += 1;
                g.reclaim += i.bytes;
            }
        }
        self.summary.groups = map.into_values().collect();
        self.summary
            .groups
            .sort_by_key(|g| std::cmp::Reverse(g.bytes));
        self.listing = Arc::new(
            serde_json::to_vec(&json!({"revision":self.summary.revision,"items":items.iter().map(|i|i.listed(&self.summary.inventories)).collect::<Vec<_>>()})).unwrap(),
        );
        self.items = items;
    }
    fn action(&mut self, a: Action) -> Result<Value, &'static str> {
        if !self.summary.busy.is_empty() {
            return Err("Inventory is busy. Wait for completion.");
        }
        match a {
            Action::ArchivePlan {
                revision,
                repo,
                days,
            } => self.prepare_archive(&revision, repo, days),
            Action::ArchiveCopy { token, runs } => self.queue_archive(&token, runs),
            Action::ArchiveVerify { repo } => self.verify_archive(repo),
            Action::Refresh => {
                if now() - self.started < 120 {
                    return Err("Please allow two minutes between scans.");
                }
                self.plan = None;
                self.review = None;
                self.refresh = true;
                self.summary.busy = "Refresh requested".into();
                Ok(json!({"ok":true}))
            }
            Action::Preview {
                revision,
                ids,
                days,
            } => {
                self.review = None;
                if !matches!(days, 7 | 14 | 30 | 60)
                    || ids.is_empty()
                    || ids.len() > BATCH
                    || ids.iter().collect::<HashSet<_>>().len() != ids.len()
                {
                    return Err("Choose up to 100 different packages.");
                }
                if revision != self.summary.revision
                    || self.summary.updated == 0
                    || now() - self.summary.updated > 3900
                {
                    return Err("Inventory changed or expired. Refresh and review again.");
                }
                let first = self.items.get(ids[0]).ok_or("Missing item")?;
                let mut bytes = 0;
                for &id in &ids {
                    let i = self.items.get(id).ok_or("Missing item")?;
                    if !self.managed(&i.repo, i.rid)
                        || i.rid != first.rid
                        || !i.eligible(days)
                        || i.repo != first.repo
                        || i.source != first.source
                    {
                        return Err(
                            "Choose only eligible PR packages from one source and repository.",
                        );
                    }
                    bytes += i.bytes;
                }
                let token = nonce();
                let response = json!({"token":token,"repo":first.repo,"source":first.source,"bytes":bytes,"count":ids.len()});
                self.plan = Some(Plan {
                    token,
                    ids,
                    until: now() + 120,
                    days,
                });
                Ok(response)
            }
            Action::Confirm {
                token,
                confirmation,
            } => {
                let p = self.plan.take().ok_or("Review these files again.")?;
                if confirmation != "DELETE"
                    || token != p.token
                    || now() >= p.until
                    || !p.ids.iter().all(|&id| self.items[id].eligible(p.days))
                {
                    return Err("Confirmation expired or changed. Review the files again.");
                }
                self.pending = Some(p.ids);
                self.summary.busy = "Validating selected packages".into();
                self.summary.result.clear();
                Ok(json!({"ok":true}))
            }
        }
    }
}
#[derive(Clone, Default)]
pub struct Store(Arc<Mutex<State>>);
impl Store {
    pub fn start(repos: crate::repositories::Scope, distro: String, api: Client) -> Self {
        let store = Self::default();
        store.progress("Starting inventory".into());
        let worker = store.clone();
        thread::spawn(move || worker.worker(repos, distro, api));
        store
    }
    fn progress(&self, msg: String) {
        self.0.lock().unwrap().summary.busy = msg
    }
    pub fn summary(&self) -> Summary {
        self.0.lock().unwrap().summary.clone()
    }
    pub fn web_summary(&self) -> Value {
        let s = self.0.lock().unwrap();
        let mut v = json!(&s.summary);
        if let Some(r) = &s.review {
            if r.until > now() {
                v["review"] = r.info.clone()
            }
        }
        v
    }
    pub fn list(&self) -> Arc<Vec<u8>> {
        self.0.lock().unwrap().listing.clone()
    }
    pub(crate) fn has_run(&self, key: &crate::inspect::Key) -> bool {
        self.0.lock().unwrap().items.iter().any(|i| {
            i.run == key.id
                && i.repo == key.repo
                && (key.attempt == 0 || (key.attempt == 1 && i.source == "archive"))
        })
    }
    pub fn post(&self, raw: &[u8]) -> Value {
        let result = serde_json::from_slice(raw)
            .map_err(|_| "Invalid request")
            .and_then(|a| self.0.lock().unwrap().action(a));
        result.unwrap_or_else(|e| json!({"error":e}))
    }
    pub(crate) fn added(&self) {
        self.0.lock().unwrap().refresh = true;
    }
    fn worker(&self, repos: crate::repositories::Scope, distro: String, api: Client) {
        let mut identities: Vec<Inventory> = Vec::new();
        let mut gh_notes = Vec::new();
        loop {
            let (full, local, pending, work) = {
                let mut state = self.0.lock().unwrap();
                let hold = state.plan.as_ref().is_some_and(|p| p.until > now())
                    || state.review.as_ref().is_some_and(|p| p.until > now());
                let full = !hold && (state.refresh || now() - state.summary.updated >= 3600);
                let local = !hold && (full || now() - state.summary.local_at >= 120);
                let pending = state.pending.take();
                let work = state.work.take();
                if local && pending.is_none() && work.is_none() {
                    state.plan = None;
                    if full {
                        state.refresh = false;
                        state.started = now();
                        state.summary.busy = "Checking repositories".into()
                    } else {
                        state.summary.busy = "Checking local packages".into()
                    }
                }
                (full, local, pending, work)
            };
            if let Some(ids) = pending {
                self.cleanup(&api, &distro, ids);
            } else if let Some(task) = work {
                self.archive_task(task);
            } else if local {
                if full {
                    gh_notes.clear();
                    identities.clear();
                    for repo in &repos.get() {
                        match scan::repository(&api, repo) {
                            Ok((rid, default_branch)) => {
                                let (managed, warning) =
                                    crate::profiles::inventory(repo, rid, &default_branch);
                                if let Some(w) = warning {
                                    gh_notes.push(format!("{repo} • {w}"))
                                }
                                identities.push(Inventory {
                                    repo: repo.clone(),
                                    rid,
                                    default_branch,
                                    managed,
                                    complete: false,
                                })
                            }
                            Err(e) => {
                                gh_notes.push(format!("{repo} • {e}"));
                                identities.push(Inventory {
                                    repo: repo.clone(),
                                    ..Default::default()
                                })
                            }
                        }
                    }
                }
                let mut notes = vec![];
                let mut list = Vec::new();
                for identity in identities.iter().filter(|p| p.managed) {
                    let (repo, rid) = (&identity.repo, &identity.rid);
                    match archive::inventory(repo, *rid) {
                        Ok((rows, issues)) => {
                            list.extend(rows);
                            if issues > 0 {
                                notes.push(format!(
                                    "{repo} • {issues} archive pairs need verification"
                                ))
                            }
                        }
                        Err(e) => notes.push(format!("{repo} • Archive • {e}")),
                    }
                    for guest in [None, Some(distro.as_str())] {
                        if guest == Some("") {
                            continue;
                        }
                        match adapter::local(repo, *rid, guest, None) {
                            Ok(rows) => list.extend(rows),
                            Err(e) => {
                                notes.push(format!("{repo} • {} • {e}", guest.unwrap_or("Windows")))
                            }
                        }
                    }
                }
                if full {
                    if self.summary().updated == 0 {
                        let mut state = self.0.lock().unwrap();
                        state.summary.inventories = identities.clone();
                        state.publish(list.clone());
                        state.summary.local_at = now();
                    }
                    for profile in identities.iter_mut().filter(|p| p.rid > 0) {
                        let repo = &profile.repo;
                        match scan::github(&api, self, repo, profile.rid, profile.managed) {
                            Ok((rows, warning)) => {
                                profile.complete = warning.is_none();
                                list.extend(rows);
                                if let Some(reason) = warning {
                                    gh_notes.push(format!(
                                        "{repo} • PR verification incomplete • {reason}"
                                    ))
                                }
                            }
                            Err(e) => gh_notes.push(format!("{repo} • GitHub • {e}")),
                        }
                    }
                }
                let mut state = self.0.lock().unwrap();
                if !full {
                    list.extend(state.items.iter().filter(|i| i.source == "github").cloned());
                }
                list.sort_by_key(|i| (std::cmp::Reverse(i.created), i.id));
                if full || list != state.items {
                    state.summary.inventories = identities.clone();
                    state.publish(list)
                }
                notes.extend_from_slice(&gh_notes);
                state.summary.notes = notes;
                if full {
                    state.summary.updated = now()
                }
                state.summary.local_at = now();
                state.summary.busy.clear();
            }
            thread::sleep(Duration::from_secs(1));
        }
    }
    fn cleanup(&self, api: &Client, distro: &str, ids: Vec<usize>) {
        let mut done = HashSet::new();
        let mut bytes = 0;
        let mut failure = String::new();
        for &id in &ids {
            let i = self.0.lock().unwrap().items[id].clone();
            self.progress(format!(
                "Checking and removing • {} of {}",
                done.len() + 1,
                ids.len()
            ));
            if let Err(e) = scan::remove(api, &i, distro) {
                failure = format!(" Stopped at run {}. {e}. Refresh before retrying.", i.run);
                break;
            }
            done.insert(id);
            bytes += i.bytes;
            if i.source == "github" {
                thread::sleep(Duration::from_secs(1));
            }
        }
        let mut state = self.0.lock().unwrap();
        let kept = std::mem::take(&mut state.items)
            .into_iter()
            .enumerate()
            .filter_map(|(n, i)| (!done.contains(&n)).then_some(i))
            .collect();
        state.publish(kept);
        state.summary.result = format!(
            "Removed {} of {} packages ({:.1} MiB).{}",
            done.len(),
            ids.len(),
            bytes as f64 / 1048576.,
            failure
        );
        state.summary.busy.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lookalike_is_inventory_only() {
        let mut s = sample();
        let mut fake = s.items[0].clone();
        fake.repo = "team/unrelated".into();
        s.publish(vec![fake]);
        assert!(!s.items[0].verified);
        assert!(!s.items[0].listed(&s.summary.inventories).archive_candidate);
        assert!(s.action(request(&s, vec![0])).is_err());
        assert!(s.verify_archive("team/unrelated".into()).is_err());
    }
    fn sample() -> State {
        let i = Item {
            source: "github".into(),
            name: "sm-host-linux-amd64".into(),
            repo: "team/test".into(),
            run: 82,
            rid: 10,
            verified: true,
            bytes: 203,
            id: 7,
            created: now() - WEEK - 100,
            expires: now() + WEEK,
            ..Default::default()
        };
        let mut state = State::default();
        state.summary.inventories.push(Inventory {
            repo: i.repo.clone(),
            rid: i.rid,
            managed: true,
            complete: true,
            ..Default::default()
        });
        state.publish(vec![i]);
        state.summary.updated = now();
        state
    }
    fn request(s: &State, ids: Vec<usize>) -> Action {
        Action::Preview {
            revision: s.summary.revision.clone(),
            ids,
            days: 7,
        }
    }
    fn confirm(v: &Value) -> Action {
        Action::Confirm {
            token: v["token"].as_str().unwrap().into(),
            confirmation: "DELETE".into(),
        }
    }
    #[test]
    fn preview_does_not_queue_and_confirmation_is_scoped_and_single_use() {
        let mut s = sample();
        let r = s.action(request(&s, vec![0])).unwrap();
        assert_eq!(r["bytes"], 203);
        assert!(s.pending.is_none());
        let mut forged = r.clone();
        forged["token"] = json!("tampered");
        assert!(s.action(confirm(&forged)).is_err());
        assert!(s.action(confirm(&r)).is_err());
        let r = s.action(request(&s, vec![0])).unwrap();
        assert!(s.action(confirm(&r)).is_ok());
        assert_eq!(s.pending.take(), Some(vec![0]));
        s.summary.busy.clear();
        assert!(s.action(confirm(&r)).is_err());
    }
    #[test]
    fn stale_protected_young_or_mixed_files_cannot_be_queued() {
        let mut s = sample();
        for bad in [vec![], vec![1], vec![0, 0], vec![9999]] {
            assert!(s.action(request(&s, bad)).is_err())
        }
        let r = s.action(request(&s, vec![0])).unwrap();
        let stale = request(&s, vec![0]);
        s.publish(s.items.clone());
        assert!(s.action(stale).is_err());
        assert!(s.action(confirm(&r)).is_err());
        let mut other = s.items[0].clone();
        other.repo = "team/other".into();
        s.items.push(other);
        assert!(s.action(request(&s, vec![0, 1])).is_err());
        s.items[0].verified = false;
        assert!(s.action(request(&s, vec![0])).is_err());
        s.items[0].verified = true;
        s.items[0].created = now() - 86400;
        assert!(s.action(request(&s, vec![0])).is_err());
        assert!(s.pending.is_none())
    }
    #[test]
    #[ignore = "read-only inventory using the local settings, WSL and gh login"]
    fn live_inventory() {
        let cfg: Value =
            serde_json::from_str(&std::fs::read_to_string("stq.json").unwrap()).unwrap();
        let repo = cfg["repos"][0].as_str().unwrap();
        let api = Client::default();
        let (rid, _) = scan::repository(&api, repo).unwrap();
        let mut list = Vec::new();
        for distro in [None, cfg["wsl"].as_str()] {
            let items = adapter::local(repo, rid, distro, None).unwrap();
            println!(
                "{} local packages in {:?}, {} verified",
                items.len(),
                distro,
                items.iter().filter(|i| i.verified).count()
            );
            list.extend(items);
        }
        let (rows, warning) = scan::github(&api, &Store::default(), repo, rid, true).unwrap();
        assert_eq!(warning, None);
        println!(
            "{} GitHub artifacts, {} verified PR packages old enough",
            rows.len(),
            rows.iter().filter(|i| i.eligible(7)).count()
        );
        list.extend(rows);
        let mut s = State::default();
        s.publish(list);
        s.summary.updated = now();
        let ids: Vec<_> = s
            .items
            .iter()
            .enumerate()
            .filter(|(_, i)| i.eligible(7) && i.source == "github")
            .map(|(n, _)| n)
            .take(10)
            .collect();
        if !ids.is_empty() {
            let first = &s.items[ids[0]];
            let r: Value = api
                .get(&format!("repos/{repo}/actions/runs/{}", first.run))
                .unwrap();
            let a: Value = api
                .get(&format!("repos/{repo}/actions/artifacts/{}", first.id))
                .unwrap();
            assert!(scan::unchanged(first, &a, &r));
            let p = s.action(request(&s, ids)).unwrap();
            println!(
                "Previewed {} GitHub packages, {} bytes. No deletion requested.",
                p["count"], p["bytes"]
            );
            assert!(s.pending.is_none());
        }
    }
}
