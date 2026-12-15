//! Session-only maintenance. GitHub owns job dispatch. We can change the availability
//! of a reviewed local service, never transfer it or mutate a workflow.
use super::*;
#[cfg(test)]
mod tests;
use crate::model::Board;
use std::collections::{BTreeMap, BTreeSet};

const WINDOW: i64 = 8 * 3600;
const IDLE: i64 = 600;
const LOST: i64 = 90;
const STEP: i64 = 60;
const MAX_ACTIONS: u8 = 8;
#[derive(Debug, Clone, Copy, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub(super) enum Mode {
    After,
    Drain,
    Recover,
    Balance,
    Resume,
}
impl Mode {
    fn draining(self) -> bool {
        matches!(self, Self::Drain | Self::After)
    }
    fn name(self) -> &'static str {
        match self {
            Self::Drain => "Drain",
            Self::After => "Stop after job",
            Self::Recover => "Recover",
            Self::Balance => "Balance",
            Self::Resume => "Resume",
        }
    }
    fn impact(self) -> &'static str {
        match self{
 Self::Drain|Self::After=>"Stop each listed service after two fresh idle checks. GitHub may still assign jobs between checks. Stopped services stay offline until started again.",
 Self::Recover=>"Try to start a previously online service after 90 seconds offline. One failed attempt pauses that runner. An external stop can look like an outage.",
 Self::Balance=>"Stop surplus idle services under pressure or after 10 minutes idle. Start matching capacity for queued work when resources permit. Includes recovery. Parked services may stay offline when the session ends.",
 Self::Resume=>"Start only services this STQ session stopped. Wait for sufficient host resources."
 }
    }
}
#[derive(Clone, Debug)]
struct Node {
    plan: Plan,
    online: bool,
    busy: bool,
    labels: Vec<String>,
}
impl Node {
    fn same(&self, p: &Plan) -> bool {
        self.plan.repo == p.repo
            && self.plan.rid == p.rid
            && self.plan.id == p.id
            && self.plan.registered == p.registered
            && self.plan.target.display == p.target.display
    }
}
#[derive(Default, Clone, Serialize)]
struct Demand {
    repo: String,
    online: usize,
    busy: usize,
    slots: usize,
    queued: usize,
    matching: usize,
    unmatched: usize,
    oldest_s: i64,
}
#[derive(Default)]
struct Frame {
    at: i64,
    sample: i64,
    ok: bool,
    load: String,
    reason: String,
    nodes: Vec<Node>,
    lanes: BTreeMap<String, Demand>,
    // Oldest first. A single queued job can wake at most one additional runner.
    waiting: Vec<(String, i64, Vec<String>)>,
}
impl Frame {
    fn read(b: &Board, status: &Value, distro: &str, t: i64) -> Self {
        let mut f = Self {
            sample: t,
            at: b.updated,
            ok: !b.stale(t) && b.updated <= t && b.notices.is_empty() && t - b.updated <= 150,
            load: status["capacity"]["headroom"]
                .as_str()
                .unwrap_or("check")
                .to_owned(),
            reason: status["capacity"]["headroom_reason"]
                .as_str()
                .unwrap_or("Waiting for samples")
                .to_owned(),
            ..Self::default()
        };
        for repo in &b.repos {
            f.lanes.insert(
                repo.clone(),
                Demand {
                    repo: repo.clone(),
                    ..Default::default()
                },
            );
        }
        let mut slots = BTreeSet::new();
        for r in &b.runners {
            let Some(target) = identity(&r.repo, r.id, &r.name, &r.os) else {
                continue;
            };
            let Some(profile) = b
                .artifacts
                .inventories
                .iter()
                .find(|p| p.repo == r.repo && p.rid > 0)
            else {
                f.ok = false;
                continue;
            };
            if r.id == 0
                || !matches!(r.status.as_str(), "online" | "offline")
                || !safe_arg(&r.name)
                || !valid_repo(&r.repo)
                || !r.repo.split('/').all(safe_arg)
                || !slots.insert(target.display.clone())
                || target.legacy
                    && profiles::current()
                        .find(&r.repo)
                        .is_none_or(|p| p.id != profile.rid)
            {
                f.ok = false;
                continue;
            }
            let dist = if target.platform == "WIN" {
                "Windows"
            } else {
                distro
            };
            if !safe_arg(dist) {
                f.ok = false;
                continue;
            }
            let plan = Plan {
                op: String::new(),
                repo: r.repo.clone(),
                id: r.id,
                rid: profile.rid,
                registered: r.name.clone(),
                target,
                distro: dist.into(),
                until: 0,
                template: None,
            };
            let busy = r.busy || b.assignment(r).is_some();
            let mut labels: Vec<_> = r
                .labels
                .iter()
                .map(|l| l.name.to_ascii_lowercase())
                .collect();
            labels.sort();
            labels.dedup();
            let Some(lane) = f.lanes.get_mut(&r.repo) else {
                f.ok = false;
                continue;
            };
            lane.slots += 1;
            lane.online += usize::from(r.online());
            lane.busy += usize::from(busy);
            f.nodes.push(Node {
                plan,
                online: r.online(),
                busy,
                labels,
            });
        }
        let mut available = BTreeSet::new();
        for j in b
            .queued()
            .into_iter()
            .filter(|j| j.data.status == "queued" && j.runner().is_empty())
        {
            let Some(lane) = f.lanes.get_mut(&j.repo) else {
                continue;
            };
            lane.queued += 1;
            let labels = &j.data.labels;
            let mut possible: Vec<_> = f
                .nodes
                .iter()
                .filter(|r| {
                    r.plan.repo == j.repo
                        && !labels.is_empty()
                        && labels
                            .iter()
                            .all(|l| r.labels.contains(&l.to_ascii_lowercase()))
                })
                .collect();
            if possible.is_empty() {
                lane.unmatched += 1;
                continue;
            }
            lane.matching += 1;
            let age = if j.created > 0 { j.wait(t).max(0) } else { 0 };
            lane.oldest_s = lane.oldest_s.max(age);
            possible.sort_by_key(|r| r.labels.len());
            if possible
                .iter()
                .any(|r| r.online && !r.busy && available.insert(r.plan.target.display.clone()))
            {
                continue;
            }
            let offline: Vec<_> = possible
                .into_iter()
                .filter(|r| !r.online && !r.busy)
                .map(|r| r.plan.target.display.clone())
                .collect();
            if !offline.is_empty() {
                f.waiting.push((j.repo.clone(), age, offline));
            }
        }
        f
    }
    fn fresh(&self, t: i64) -> bool {
        self.ok && (0..=5).contains(&(t - self.sample)) && (0..=150).contains(&(t - self.at))
    }
    fn find(&self, p: &Plan) -> Option<&Node> {
        self.nodes.iter().find(|n| n.same(p))
    }
}
#[derive(Serialize, Clone)]
pub(super) struct Review {
    mode: Mode,
    targets: Vec<Plan>,
    until: i64,
    confirmation: String,
    detail: String,
}
#[derive(Clone)]
struct Watch {
    plan: Plan,
    group: String,
    mode: Mode,
    until: i64,
    count: u8,
    observed: i64,
    since: i64,
    polls: u8,
    phase: &'static str,
    why: String,
    paused: bool,
    expected: Option<bool>,
    changed: i64,
}
impl Watch {
    fn reset(&mut self, why: &str) {
        self.since = 0;
        self.polls = 0;
        self.observed = 0;
        self.phase = "checking";
        self.why = why.into()
    }
    fn pause(&mut self, why: &str) {
        self.paused = true;
        self.phase = "paused";
        self.why = why.to_owned()
    }
    fn observe(&mut self, n: &Node, at: i64) {
        if at <= self.observed {
            return;
        }
        let phase = if n.busy {
            "busy"
        } else if n.online {
            "idle"
        } else {
            "offline"
        };
        if self.phase != phase || at - self.observed > 150 {
            self.polls = 0;
            self.since = at;
        }
        self.phase = phase;
        self.observed = at;
        self.polls = self.polls.saturating_add(1);
    }
}
#[derive(Default)]
pub(super) struct Engine {
    frame: Frame,
    rules: Vec<Watch>,
    parked: Vec<Plan>,
    last_start: BTreeMap<String, i64>,
    next: i64,
    last_poll: i64,
    high_since: i64,
    pub(super) pending: Option<(String, Review)>,
}
#[derive(Clone)]
struct Decision {
    plan: Plan,
    reason: String,
    group: String,
    mode: Mode,
}
impl Engine {
    pub(super) fn subjects(&self) -> impl Iterator<Item = health::Subject<'_>> {
        let t = now();
        self.frame.nodes.iter().map(move |node| health::Subject {
            plan: &node.plan,
            online: node.online,
            labels: &node.labels,
            parked: self.parked(&node.plan),
            fresh: self.frame.ok && (0..=150).contains(&(t - self.frame.at)),
        })
    }
    pub(super) fn provisioning_ready(&self, platform: &str, t: i64) -> Result<(), String> {
        if !self.frame.ok || !(0..=150).contains(&(t - self.frame.at)) {
            return Err("Wait for a fresh runner inventory before changing this host.".into());
        }
        if self
            .rules
            .iter()
            .any(|w| w.plan.target.platform == platform)
        {
            return Err(
                "End active maintenance on this platform before installing dependencies.".into(),
            );
        }
        if self
            .frame
            .nodes
            .iter()
            .any(|n| n.busy && n.plan.target.platform == platform)
        {
            return Err("Wait until the local runners on this platform are idle.".into());
        }
        Ok(())
    }
    pub(super) fn owns(&self, p: &Plan) -> bool {
        self.rules
            .iter()
            .any(|w| w.plan.repo == p.repo && w.plan.id == p.id)
    }
    fn parked(&self, p: &Plan) -> bool {
        self.parked.iter().any(|r| {
            r.repo == p.repo
                && r.id == p.id
                && r.rid == p.rid
                && r.registered == p.registered
                && r.target.display == p.target.display
        })
    }
    pub(super) fn manual(&mut self, p: &Plan) {
        self.parked.retain(|r| r.repo != p.repo || r.id != p.id)
    }
    pub(super) fn preview(
        &mut self,
        mode: Mode,
        repo: &str,
        id: u64,
        t: i64,
    ) -> Result<Value, String> {
        self.pending = None;
        if !self.frame.fresh(t) {
            return Err("Wait for a complete, fresh GitHub poll.".into());
        }
        if (mode == Mode::After) != (id != 0)
            || id != 0 && repo.is_empty()
            || !repo.is_empty() && !self.frame.lanes.contains_key(repo)
        {
            return Err("Choose a valid scope.".into());
        }
        let mut targets = Vec::new();
        for n in &self.frame.nodes {
            let p = &n.plan;
            if !repo.is_empty() && p.repo != repo || id != 0 && p.id != id {
                continue;
            }
            if self.owns(p) {
                return Err("End the existing session for these runners first.".into());
            }
            if mode == Mode::Resume {
                if !self.parked(p) || n.online || n.busy {
                    continue;
                }
            } else if !n.online {
                continue;
            }
            if mode == Mode::After && !n.busy {
                return Err("The job finished. Review an immediate stop instead.".into());
            }
            targets.push(p.clone());
        }
        if targets.is_empty() || targets.len() > 32 {
            return Err("Choose 1–32 eligible local runners. Resume applies only to services stopped by this collector.".into());
        }
        let confirmation = if targets.len() == 1 {
            targets[0].target.display.clone()
        } else {
            format!("{} {}", mode.name().to_ascii_uppercase(), targets.len())
        };
        let review = Review {
            mode,
            targets,
            until: t + 120,
            confirmation,
            detail: mode.impact().into(),
        };
        let token = nonce()?;
        let response = json!({"review":review,"token":token});
        self.pending = Some((token, review));
        Ok(response)
    }
    fn valid(&self, r: &Review, t: i64) -> bool {
        r.until > t
            && self.frame.fresh(t)
            && r.targets.iter().all(|p| {
                !self.owns(p)
                    && self.frame.find(p).is_some_and(|n| {
                        if r.mode == Mode::Resume {
                            self.parked(p) && !n.online && !n.busy
                        } else {
                            n.online && (r.mode != Mode::After || n.busy)
                        }
                    })
            })
    }
    fn arm(&mut self, review: &Review, group: &str, t: i64) -> Result<(), String> {
        if !self.valid(review, t) {
            return Err("Fleet or approval changed. Review again.".into());
        }
        for p in &review.targets {
            self.rules.push(Watch {
                plan: p.clone(),
                group: group.into(),
                mode: review.mode,
                until: t + WINDOW,
                count: 0,
                observed: self.frame.at,
                since: 0,
                polls: 0,
                phase: "checking",
                why: "Waiting for the next GitHub poll".into(),
                paused: false,
                expected: None,
                changed: 0,
            });
        }
        Ok(())
    }
    fn view(&self, t: i64) -> Value {
        let rules:Vec<_>=self.rules.iter().map(|w|json!({"group":w.group,"repo":w.plan.repo,"id":w.plan.id,"name":w.plan.target.display,"mode":w.mode,"until":w.until,"reason":w.why,"phase":w.phase,"changes":w.count})).collect();
        let parked: Vec<_> = self
            .parked
            .iter()
            .filter(|p| self.frame.find(p).is_some_and(|n| !n.online))
            .map(|p| json!({"repo":p.repo,"id":p.id,"name":p.target.display}))
            .collect();
        json!({"fresh":self.frame.fresh(t),"checked":self.frame.at,"load":self.frame.load,"reason":self.frame.reason,
 "lanes":self.frame.lanes.values().collect::<Vec<_>>(),"rules":rules,"parked":parked,"next":self.next,"window_s":WINDOW})
    }
}
pub(super) fn nonce() -> Result<String, String> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|_| "Unable to prepare review")?;
    Ok(format!("{:032x}", u128::from_le_bytes(bytes)))
}

impl Engine {
    fn update(&mut self, f: Frame, t: i64, blocked: bool) -> Option<Decision> {
        let fresh = f.fresh(t);
        // Forget our stop when a later observation shows an external restart.
        if fresh && self.frame.ok && f.at > self.frame.at {
            self.parked.retain(|p| {
                !(self.frame.find(p).is_some_and(|n| !n.online)
                    && f.find(p).is_some_and(|n| n.online))
            });
        }
        if !fresh || f.load != "hold" || t - self.frame.sample > 5 || t < self.frame.sample {
            self.high_since = 0
        }
        if fresh && f.load == "hold" && self.high_since == 0 {
            self.high_since = t
        }
        self.frame = f;
        let f = &self.frame;
        if !fresh {
            for w in &mut self.rules {
                if !w.paused {
                    w.reset("Waiting for complete GitHub data")
                }
            }
            return None;
        }
        if f.at <= self.last_poll {
            return None;
        }
        self.last_poll = f.at;
        let mut choices = Vec::new();
        for w in &mut self.rules {
            if w.paused || t >= w.until {
                continue;
            }
            let p = w.plan.clone();
            let Some(node) = f.find(&p) else {
                w.pause("Registration changed or disappeared. Review before continuing.");
                continue;
            };
            if f.at <= w.observed || f.at <= w.changed {
                continue;
            }
            if let Some(expected) = w.expected {
                if node.online != expected {
                    if t - w.changed > 180 {
                        w.pause("Change did not settle. Check the service.")
                    } else {
                        w.why = "Verifying service state".into()
                    }
                    continue;
                }
                w.expected = None;
            }
            w.observe(node, f.at);
            let lane = &f.lanes[&p.repo];
            let parked = self.parked.iter().any(|v| node.same(v));
            let elapsed = f.at - w.since;
            let mut candidate = None;
            let mut priority = 3;
            let mut age = 0;
            let reason = if node.busy {
                "Waiting for the current job to finish"
            } else if w.polls < 2 || elapsed < 10 {
                "Confirming on a second GitHub poll"
            } else if w.mode.draining() {
                if node.online {
                    priority = 0;
                    candidate = Some("stop");
                    "Idle confirmed · ready to stop"
                } else {
                    "Already offline"
                }
            } else if !node.online {
                let demand = f
                    .waiting
                    .iter()
                    .find(|(_, _, names)| names.contains(&p.target.display));
                if f.load != "ready" {
                    "Waiting for host headroom"
                } else if w.mode == Mode::Resume {
                    if parked {
                        priority = 1;
                        candidate = Some("start");
                        "Resuming a parked service"
                    } else {
                        "No recorded STQ stop"
                    }
                } else if parked && demand.is_none() {
                    "Parked until matching work arrives"
                } else if !parked && elapsed < LOST {
                    "Confirming outage for 90 seconds"
                } else {
                    if let Some((_, seconds, _)) = demand {
                        age = *seconds;
                        priority = 1
                    } else {
                        priority = 2
                    }
                    candidate = Some("start");
                    if parked {
                        "Matching work is waiting"
                    } else {
                        "Recovering an offline service"
                    }
                }
            } else if w.mode == Mode::Resume {
                "Already online"
            } else if w.mode == Mode::Recover {
                "Healthy · watching for outages"
            } else if lane.matching > 0 {
                "Keeping capacity for queued work"
            } else if node.labels.is_empty()
                || !f.nodes.iter().any(|other| {
                    other.plan.repo == p.repo
                        && other.plan.id != p.id
                        && other.online
                        && other.plan.target.platform == p.target.platform
                        && other.labels == node.labels
                })
            {
                "Keeping one warm runner for these labels"
            } else if f.load == "check" {
                "Waiting for host measurements"
            } else if self.high_since > 0 && t - self.high_since >= 30 || elapsed >= IDLE {
                candidate = Some("stop");
                if elapsed >= IDLE {
                    "Parking an extra idle runner"
                } else {
                    "Parking spare capacity during host pressure"
                }
            } else {
                "Warm · spare capacity parks after 10 idle minutes"
            };
            w.why = reason.into();
            if let Some(op) = candidate {
                if w.until - t < 120 {
                    w.why = "Session ends soon · no new changes".into();
                    continue;
                }
                if blocked || t < self.next {
                    w.why = "Waiting for the next change window".into();
                    continue;
                }
                let mut plan = p;
                plan.op = op.into();
                plan.until = w.until.min(t + 120);
                // Recover queued work first. Prefer fewer running jobs, then less recently
                // served repositories. A tie goes to the longest waiting compatible queue.
                let rank = (
                    priority,
                    if op == "start" { lane.busy } else { 0 },
                    self.last_start.get(&plan.repo).copied().unwrap_or_default(),
                    std::cmp::Reverse(age),
                    plan.target.display.clone(),
                );
                choices.push((
                    rank,
                    Decision {
                        plan,
                        reason: w.why.clone(),
                        group: w.group.clone(),
                        mode: w.mode,
                    },
                ));
            }
        }
        choices
            .into_iter()
            .min_by_key(|(rank, _)| rank.clone())
            .map(|(_, d)| d)
    }
    fn finish(&mut self, d: &Decision, success: bool, t: i64) {
        let p = &d.plan;
        let starting = p.op == "start";
        self.next = t + if d.mode.draining() { 10 } else { STEP };
        if success {
            self.manual(p);
            if starting {
                self.last_start.insert(p.repo.clone(), t);
            } else {
                self.parked.push(p.clone())
            }
        }
        if let Some(w) = self
            .rules
            .iter_mut()
            .find(|w| w.group == d.group && w.plan.repo == p.repo && w.plan.id == p.id)
        {
            if !success {
                w.pause("Check the change history. End this session to retry.");
                return;
            }
            w.count += 1;
            w.changed = t;
            w.expected = Some(starting);
            w.reset("Waiting for service verification");
            if w.count >= MAX_ACTIONS {
                w.pause("Change limit reached. Review before continuing.")
            }
        }
        if success && (d.mode.draining() || d.mode == Mode::Resume) {
            self.rules
                .retain(|w| w.group != d.group || w.plan.id != p.id || w.plan.repo != p.repo)
        }
    }
}

fn event(state: &mut State, p: &Plan, action: &str, ok: bool, msg: &str) {
    let mut plan = p.clone();
    plan.op = action.into();
    state.last = json!({"plan":plan,"ok":ok,"status":msg,"at":now()});
    super::record(&state.last);
}
fn ask(review: &Review) -> bool {
    let mut prompt = format!(
        "{} on {} for up to 8 hours?\n\n{}\n\n",
        review.mode.name(),
        machine(),
        review.detail
    );
    for p in &review.targets {
        prompt.push_str(&format!("{}   {}   #{}\n", p.target.display, p.repo, p.id))
    }
    prompt.push_str("\nOnly the listed services may change without additional STQ prompts. Windows can still ask for administrator approval. End the session in Manage runners.");
    consent(&prompt)
}
#[cfg(windows)]
pub(super) fn consent(text: &str) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        MessageBoxW, IDYES, MB_DEFBUTTON2, MB_ICONWARNING, MB_SETFOREGROUND, MB_YESNO,
    };
    let body: Vec<_> = text.encode_utf16().chain([0]).collect();
    let title: Vec<_> = "STQueue · Host approval"
        .encode_utf16()
        .chain([0])
        .collect();
    // The strings outlive this synchronous native confirmation.
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            body.as_ptr(),
            title.as_ptr(),
            MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2 | MB_SETFOREGROUND,
        ) == IDYES
    }
}
#[cfg(not(windows))]
pub(super) fn consent(_: &str) -> bool {
    false
}

fn confirm_github(r: &Review) -> Result<(), String> {
    let api = Client::default();
    let repos: BTreeSet<_> = r.targets.iter().map(|p| p.repo.as_str()).collect();
    for repo in repos {
        let meta: Value = api
            .get(&format!("repos/{repo}"))
            .map_err(|_| "Unable to verify repository access.")?;
        if meta["full_name"] != repo
            || meta["private"] != true
            || meta["archived"] != false
            || meta["permissions"]["admin"] != true
        {
            return Err(
                "Maintenance requires an active private repository and admin access.".into(),
            );
        }
        let data: Value = api
            .get(&format!("repos/{repo}/actions/runners?per_page=100"))
            .map_err(|_| "Unable to verify registrations.")?;
        let rows: Vec<Runner> = serde_json::from_value(data["runners"].clone())
            .map_err(|_| "Incomplete runner list.")?;
        if data["total_count"].as_u64() != Some(rows.len() as u64) {
            return Err("Incomplete runner list.".into());
        }
        for p in r.targets.iter().filter(|p| p.repo == repo) {
            if meta["id"] != p.rid
                || !rows.iter().any(|n| {
                    n.id == p.id
                        && n.name == p.registered
                        && platform(&n.os) == Some(p.target.platform.as_str())
                        && match r.mode {
                            Mode::After => n.online() && n.busy,
                            Mode::Resume => n.status == "offline" && !n.busy,
                            _ => n.online(),
                        }
                })
            {
                return Err(
                    "Registration or availability changed. Refresh and review again.".into(),
                );
            }
        }
    }
    Ok(())
}
impl Manager {
    pub(super) fn authorize(
        &self,
        state: &mut State,
        token: String,
        confirm: String,
    ) -> Result<Value, String> {
        let (key, r) = state
            .engine
            .pending
            .take()
            .ok_or("Review the maintenance scope first.")?;
        if key != token || r.confirmation != confirm || !state.engine.valid(&r, now()) {
            return Err("Review expired or the fleet changed.".into());
        }
        let group = nonce()?;
        state.running = true;
        state.last = json!({"plan":r.targets[0],"status":"Checking registrations and awaiting desktop approval","at":now()});
        let shared = self.state.clone();
        thread::spawn(move || {
            let mut result = confirm_github(&r);
            if result.is_ok() && (now() >= r.until || !ask(&r)) {
                result = Err("Desktop approval declined or expired.".into())
            }
            let mut s = shared.lock().unwrap();
            s.running = false;
            let outcome = result.and_then(|_| s.engine.arm(&r, &group, now()));
            let msg = outcome.as_ref().err().cloned().unwrap_or_else(|| {
                format!(
                    "{} session approved for {} runner(s) · up to 8 hours",
                    r.mode.name(),
                    r.targets.len()
                )
            });
            for p in &r.targets {
                event(&mut s, p, "maintenance", outcome.is_ok(), &msg)
            }
        });
        Ok(json!({"accepted":true}))
    }
    pub(super) fn cancel(state: &mut State, group: &str) -> Result<Value, String> {
        let before = state.engine.rules.len();
        let mut plans = vec![];
        state.engine.rules.retain(|w| {
            if w.group == group {
                plans.push(w.plan.clone());
                false
            } else {
                true
            }
        });
        if before == state.engine.rules.len() {
            return Err("Session ended. Refresh to see current status.".into());
        }
        for p in plans {
            event(
                state,
                &p,
                "maintenance",
                true,
                "Session ended. Stopped services remain stopped.",
            )
        }
        Ok(json!({"cancelled":true}))
    }
    pub(crate) fn tick(&self, b: &Board, status: &Value, t: i64) -> Value {
        let Ok(mut state) = self.state.try_lock() else {
            return Value::Null;
        };
        let expired: BTreeSet<_> = state
            .engine
            .rules
            .iter()
            .filter(|w| t >= w.until)
            .map(|w| w.group.clone())
            .collect();
        for id in expired {
            let _ = Self::cancel(&mut state, &id);
        }
        let blocked = state.running
            || state.pending.as_ref().is_some_and(|(_, p)| p.until > t)
            || state
                .engine
                .pending
                .as_ref()
                .is_some_and(|(_, p)| p.until > t);
        let next = state
            .engine
            .update(Frame::read(b, status, &self.distro, t), t, blocked);
        if let Some(d) = next {
            state.running = true;
            event(
                &mut state,
                &d.plan,
                &d.plan.op,
                true,
                &format!("{} · {}", d.mode.name(), d.reason),
            );
            let shared = self.state.clone();
            thread::spawn(move || {
                let result = execute(&d.plan, true);
                let mut s = shared.lock().unwrap();
                s.running = false;
                let ok = result.is_ok();
                s.engine.finish(&d, ok, now());
                event(
                    &mut s,
                    &d.plan,
                    &d.plan.op,
                    ok,
                    &format!("{} · {}", d.mode.name(), result.unwrap_or_else(|e| e)),
                );
            });
        }
        state.engine.view(t)
    }
}
