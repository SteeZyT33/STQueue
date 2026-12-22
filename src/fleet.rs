//! Only the PC can plan service changes. A sealed one-use plan never accepts a path,
// shell argument, label or name from the client. The broker checks local ownership again.
use crate::{
    github::Client,
    model::{now, valid_repo, Runner},
    profiles,
    repositories::Scope,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    process::Command,
    sync::{Arc, Mutex},
    thread,
};
mod health;
mod maintenance;
mod provision;
mod templates;
const SCRIPT: &str = include_str!("fleet/manage.ps1");
#[derive(Clone, Serialize, Debug)]
pub(crate) struct Identity {
    pub display: String,
    legacy: bool,
    platform: String,
    slot: u8,
}
fn platform(os: &str) -> Option<&'static str> {
    if os.eq_ignore_ascii_case("linux") {
        Some("LINUX")
    } else if os.eq_ignore_ascii_case("windows") {
        Some("WIN")
    } else {
        None
    }
}
fn machine() -> &'static str {
    let m = &profiles::current().machine;
    if m.is_empty() {
        "DEV01"
    } else {
        m
    }
}
fn name(platform: &str, slot: u8) -> String {
    format!("STQ-{}-{platform}-{slot:02}", machine())
}
// The legacy cache adapter records a folder, not a GitHub registration.
// Only map folders explicitly owned by this repository's local profile.
pub(crate) fn cache_display(repo: &str, rid: u64, folder: &str) -> Option<String> {
    let project = profiles::current().find(repo).filter(|p| p.id == rid)?;
    let binding = cache_binding(project, folder)?;
    Some(name(&binding.platform, binding.slot))
}
fn cache_binding<'a>(
    project: &'a profiles::Project,
    folder: &str,
) -> Option<&'a profiles::Binding> {
    project
        .runners
        .iter()
        .find(|b| match (b.platform.as_str(), b.slot) {
            ("WIN", 1) => folder == "runner-win",
            ("WIN", n) => folder == format!("runner-win-{n}"),
            ("LINUX", n) => folder == format!("runner-{n}"),
            _ => false,
        })
}

pub(crate) fn identity(repo: &str, id: u64, registered: &str, os: &str) -> Option<Identity> {
    let platform = platform(os)?;
    let binding = profiles::current().find(repo).and_then(|p| {
        p.runners
            .iter()
            .find(|b| b.id == id && b.name == registered && b.platform == platform)
    });
    let slot = if let Some(b) = binding {
        b.slot
    } else {
        let slot = registered.rsplit_once('-')?.1.parse::<u8>().ok()?;
        if !(1..=99).contains(&slot) || registered != name(platform, slot) {
            return None;
        }
        slot
    };
    Some(Identity {
        display: name(platform, slot),
        legacy: binding.is_some(),
        platform: platform.into(),
        slot,
    })
}
#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
enum Request {
    Templates {
        revision: u64,
        edit: templates::Edit,
    },
    Inspect {},
    Prepare {
        template: u64,
        revision: u64,
        platform: String,
    },
    Provision {
        token: String,
        confirm: String,
    },
    Schedule {
        mode: maintenance::Mode,
        repo: String,
        #[serde(default)]
        id: u64,
    },
    Authorize {
        token: String,
        confirm: String,
    },
    Cancel {
        group: String,
    },
    Plan {
        repo: String,
        op: String,
        #[serde(default)]
        id: u64,
        #[serde(default)]
        os: String,
        #[serde(default)]
        slot: u8,
        #[serde(default)]
        template: u64,
        #[serde(default)]
        revision: u64,
    },
    Apply {
        token: String,
        confirm: String,
    },
}
#[derive(Clone, Debug, Serialize)]
struct Plan {
    op: String,
    repo: String,
    rid: u64,
    id: u64,
    registered: String,
    target: Identity,
    distro: String,
    until: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    template: Option<templates::Template>,
}
#[derive(Default)]
struct State {
    engine: maintenance::Engine,
    library: templates::Library,
    pending: Option<(String, Plan)>,
    prepared: Option<(String, provision::Review)>,
    running: bool,
    last: Value,
}
#[derive(Clone, Default)]
pub(crate) struct Manager {
    scope: Scope,
    distro: String,
    state: Arc<Mutex<State>>,
    health: health::Cache,
    resolving: Arc<Mutex<()>>,
}
fn validate(op: &str, busy: bool, online: bool, legacy: bool) -> Result<(), String> {
    if busy {
        return Err("Runner is busy. Wait until it is idle.".into());
    }
    match op {
        "stop" if online => Ok(()),
        "start" if !online => Ok(()),
        "remove" if !online && !legacy => Ok(()),
        "remove" if legacy => Err(
            "Existing registrations are protected. Only STQ installations can be removed.".into(),
        ),
        _ => Err("Runner state changed. Refresh the fleet and try again.".into()),
    }
}
fn safe_arg(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 100
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && s.bytes()
            .all(|x| x.is_ascii_alphanumeric() || b"-_.".contains(&x))
}
fn slot_taken(os: &str, slot: u8, rows: &[Runner]) -> bool {
    profiles::current().reserved(os, slot)
        || rows
            .iter()
            .any(|r| r.name.eq_ignore_ascii_case(&name(os, slot)))
}
impl Manager {
    pub fn new(scope: Scope, wsl: &str) -> Self {
        Self {
            scope,
            distro: wsl.into(),
            state: Arc::new(Mutex::new(State {
                library: templates::Library::open(),
                ..State::default()
            })),
            health: health::Cache::default(),
            resolving: Arc::default(),
        }
    }
    pub fn diagnostics(&self, t: i64) -> Value {
        self.health.refresh(&self.distro, t, false);
        self.state
            .try_lock()
            .map(|state| self.health.view(&state, t))
            .unwrap_or_default()
    }
    pub fn info(&self) -> Value {
        let state = self.state.lock().unwrap();
        let events: Vec<Value> = std::env::current_exe()
            .ok()
            .and_then(|exe| {
                use std::io::{Read, Seek, SeekFrom};
                let mut file =
                    std::fs::File::open(exe.with_file_name(".local").join("fleet-events.jsonl"))
                        .ok()?;
                let size = file.metadata().ok()?.len();
                file.seek(SeekFrom::Start(size.saturating_sub(32768)))
                    .ok()?;
                let mut buf = Vec::new();
                file.take(32768).read_to_end(&mut buf).ok()?;
                Some(
                    buf.rsplit(|b| *b == b'\n')
                        .filter_map(|row| serde_json::from_slice::<Value>(row).ok())
                        .filter(|e| e["plan"]["target"]["display"].is_string())
                        .take(12)
                        .collect(),
                )
            })
            .unwrap_or_default();
        json!({"library":state.library.view(),"health":self.health.view(&state,now()),"events":events,"machine":machine(),"distro":self.distro,"running":state.running,"last":state.last,
 "reserved":(["LINUX","WIN"]).iter().flat_map(|os|(1..=99).filter(move |slot|profiles::current().reserved(os,*slot)).map(move |slot|name(os,slot))).collect::<Vec<_>>()})
    }
    pub fn handle(&self, raw: &[u8]) -> Value {
        self.request(raw)
            .unwrap_or_else(|error| json!({"error":error}))
    }
    fn request(&self, raw: &[u8]) -> Result<Value, String> {
        let request: Request =
            serde_json::from_slice(raw).map_err(|_| "Unexpected runner request.")?;
        if let Request::Prepare {
            template,
            revision,
            platform,
        } = request
        {
            return self.prepare(template, revision, platform);
        }
        let mut state = self
            .state
            .try_lock()
            .map_err(|_| "Checking another operation.")?;
        if state.running {
            return Err("A runner change is already in progress.".into());
        }
        match request {
            Request::Prepare { .. } => unreachable!(),
            Request::Provision { token, confirm } => self.provision(&mut state, token, confirm),
            Request::Inspect {} => {
                self.health.refresh(&self.distro, now(), true);
                Ok(json!({"health":self.health.view(&state,now())}))
            }
            Request::Templates { revision, edit } => {
                let State {
                    library, engine, ..
                } = &mut *state;
                library.edit(revision, edit, engine)?;
                state.prepared = None;
                state.pending = None;
                Ok(json!({"library":state.library.view(),"health":self.health.view(&state,now())}))
            }
            Request::Schedule { mode, repo, id } => {
                state.pending = None;
                state.engine.preview(mode, &repo, id, now())
            }
            Request::Authorize { token, confirm } => self.authorize(&mut state, token, confirm),
            Request::Cancel { group } => Self::cancel(&mut state, &group),
            Request::Plan {
                repo,
                op,
                id,
                os,
                slot,
                template,
                revision,
            } => {
                state.pending = None;
                state.engine.pending = None;
                if !valid_repo(&repo)
                    || !self.scope.get().contains(&repo)
                    || !repo.split('/').all(safe_arg)
                {
                    return Err("Select a monitored repository.".into());
                }
                let selected = if template == 0 {
                    None
                } else {
                    if op != "install" || revision != state.library.revision {
                        return Err("Review the latest template before installing.".into());
                    }
                    let profile = state.library.find(template, &os)?;
                    self.health.check(profile, now())?;
                    Some(profile.clone())
                };
                let api = Client::default();
                let meta: Value = api.get(&format!("repos/{repo}"))?;
                let rid = meta["id"].as_u64().unwrap_or(0);
                if rid == 0
                    || meta["full_name"] != repo
                    || meta["private"] != true
                    || meta["archived"] != false
                    || meta["permissions"]["admin"] != true
                {
                    return Err(
                        "Service changes require a private active repository with admin access."
                            .into(),
                    );
                }
                let list: Value = api.get(&format!("repos/{repo}/actions/runners?per_page=100"))?;
                let fleet: Vec<Runner> = serde_json::from_value(list["runners"].clone())
                    .map_err(|_| "Invalid runner list")?;
                if list["total_count"].as_u64() != Some(fleet.len() as u64) {
                    return Err("Incomplete fleet. Refresh or use GitHub.".into());
                }
                let (target, registered) = if op == "install" {
                    if id != 0
                        || !matches!(os.as_str(), "LINUX" | "WIN")
                        || !(1..=99).contains(&slot)
                        || slot_taken(&os, slot, &fleet)
                    {
                        return Err("Select an unused runner slot from 01 to 99.".into());
                    }
                    let display = name(&os, slot);
                    (
                        Identity {
                            display: display.clone(),
                            legacy: false,
                            platform: os,
                            slot,
                        },
                        display,
                    )
                } else {
                    let r = fleet
                        .iter()
                        .find(|r| id != 0 && r.id == id)
                        .ok_or("Registration changed.")?;
                    let t = identity(&repo, id, &r.name, &r.os).ok_or("No local binding.")?;
                    if !safe_arg(&r.name)
                        || t.legacy && profiles::current().find(&repo).is_none_or(|p| p.id != rid)
                    {
                        return Err("Runner binding changed.".into());
                    }
                    validate(&op, r.busy, r.online(), t.legacy)?;
                    (t, r.name.clone())
                };
                let distro = if target.platform == "LINUX" {
                    if !safe_arg(&self.distro) {
                        return Err("Configure a local WSL distribution first.".into());
                    }
                    self.distro.clone()
                } else {
                    "Windows".into()
                };
                let p = Plan {
                    op,
                    repo,
                    rid,
                    id,
                    registered,
                    target,
                    distro,
                    until: now() + 120,
                    template: selected,
                };
                if state.engine.owns(&p) {
                    return Err("End this maintenance session before manual changes.".into());
                }
                let mut data = [0; 16];
                getrandom::fill(&mut data).map_err(|_| "Review unavailable")?;
                let token = format!("{:032x}", u128::from_le_bytes(data));
                let v = json!({"plan":p,"token":token});
                state.pending = Some((token, p));
                Ok(v)
            }
            Request::Apply { token, confirm } => {
                let (key, p) = state.pending.take().ok_or("Review this change again.")?;
                if key != token
                    || now() >= p.until
                    || p.target.display != confirm
                    || state.engine.owns(&p)
                    || !self.scope.get().contains(&p.repo)
                {
                    return Err("Confirmation expired or did not match.".into());
                }
                if let Some(item) = &p.template {
                    if state.library.find(item.id, &p.target.platform)? != item {
                        return Err("Review the changed template.".into());
                    }
                    self.health.check(item, now())?;
                }
                state.running = true;
                state.last =
                    json!({"plan":p,"status":"Waiting for confirmation on the PC","at":now()});
                let s = self.state.clone();
                thread::spawn(move || {
                    let result = execute(&p, false);
                    let mut state = s.lock().unwrap();
                    state.running = false;
                    let mut message = result.clone().unwrap_or_else(|e| e);
                    if result.is_ok()
                        && matches!(p.op.as_str(), "install" | "remove")
                        && state.library.installed(&p).is_err()
                    {
                        message.push_str(
                            " Template link could not be saved. Review comparisons in Health.",
                        );
                    }
                    state.last = json!({"plan":p,"ok":result.is_ok(),"status":message,"at":now()});
                    if result.is_ok() {
                        state.engine.manual(&p)
                    }
                    record(&state.last);
                });
                Ok(json!({"accepted":true}))
            }
        }
    }
}
fn record(row: &Value) {
    use std::io::Write;
    if let Ok(path) = std::env::current_exe() {
        let folder = path.with_file_name(".local");
        if std::fs::create_dir_all(&folder).is_ok() {
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(folder.join("fleet-events.jsonl"))
            {
                let _ = writeln!(f, "{row}");
            }
        }
    }
}
fn execute(p: &Plan, scheduled: bool) -> Result<String, String> {
    if scheduled && (!matches!(p.op.as_str(), "start" | "stop") || p.id == 0 || now() >= p.until) {
        return Err("Invalid or expired maintenance action".into());
    }
    let path = std::env::current_exe()
        .map_err(|_| "Install directory unavailable")?
        .with_file_name("src")
        .join("fleet/manage.ps1");
    if std::fs::read_to_string(&path)
        .map_err(|_| "Reinstall the STQueue service helper.")?
        .replace("\r\n", "\n")
        != SCRIPT.replace("\r\n", "\n")
    {
        return Err("Service helper changed. Rebuild STQueue.".into());
    }
    let mut cmd = Command::new(r"C:\Program Files\PowerShell\7\pwsh.exe");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd.args(["-NoLogo", "-NoProfile", "-NonInteractive", "-STA", "-File"])
        .arg(path)
        .args([
            p.op.as_str(),
            &p.repo,
            &p.rid.to_string(),
            &p.id.to_string(),
            &p.registered,
            &p.target.display,
            &p.target.platform,
            &p.target.slot.to_string(),
            if p.target.legacy { "legacy" } else { "managed" },
            &p.distro,
            &p.until.to_string(),
        ]);
    if let Some(item) = &p.template {
        if scheduled || p.op != "install" || p.target.platform != item.platform {
            return Err("Unexpected template.".into());
        }
        cmd.arg("-LabelCode").arg(item.encoded()?);
    }
    if scheduled {
        cmd.arg("-Scheduled");
    }
    let status = cmd
        .status()
        .map_err(|_| "Install PowerShell 7 in Program Files on this computer.")?;
    match status.code(){
 Some(0)=>Ok("Change verified. The overview updates on its next poll.".into()),
 Some(2)=>Err("Cancelled on the PC or review expired.".into()),
 Some(3)=>Err("GitHub identity, access, or idle state changed. Refresh the fleet.".into()),
 Some(4)=>Err("Local service check failed. Check the runner ID, installation folder, and WSL distribution.".into()),
 Some(5)=>Err("Slot or service is already in use. Select another slot.".into()),
 Some(6)=>Err("Package or checksum unavailable. Nothing was registered.".into()),
 Some(7)=>Err("Registration or service change incomplete. Inspect the retained installation before retrying.".into()),
 Some(8)=>Err("GitHub has not confirmed the new state. Refresh before retrying.".into()),
 _=>Err("Service helper failed or elevation was declined. Check local permissions.".into())
 }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn identity_is_exact() {
        let a = name("WIN", 3);
        assert!(a.ends_with("-WIN-03"));
        assert!(identity("a/b", 7, &a, "Windows").is_some());
        assert!(identity("a/b", 7, &a, "Linux").is_none());
        assert!(identity("a/b", 7, "remote-03", "Windows").is_none());
        assert!(!safe_arg("-NoProfile"));
        assert!(!safe_arg("a b"));
        assert!(!safe_arg("x;foo"));
    }
    #[test]
    fn cache_names_resolve_only_profile_slots() {
        let mut p = profiles::Project::default();
        for (platform, slot) in [("WIN", 1), ("WIN", 2), ("LINUX", 1)] {
            p.runners.push(profiles::Binding {
                platform: platform.into(),
                slot,
                ..Default::default()
            });
        }
        assert_eq!(cache_binding(&p, "runner-win").unwrap().slot, 1);
        assert_eq!(cache_binding(&p, "runner-win-2").unwrap().slot, 2);
        assert_eq!(cache_binding(&p, "runner-1").unwrap().platform, "LINUX");
        for folder in ["runner-win-1", "runner-2", "worker", "runner-01"] {
            assert!(cache_binding(&p, folder).is_none())
        }
    }
    #[test]
    fn lifecycle_guards() {
        for op in ["stop", "start", "remove"] {
            assert!(validate(op, true, true, false).is_err())
        }
        assert!(validate("remove", false, true, false).is_err());
        assert!(validate("remove", false, false, true).is_err());
        assert!(validate("remove", false, false, false).is_ok());
        assert!(validate("stop", false, true, true).is_ok());
        assert!(validate("start", false, false, true).is_ok());
    }
    #[test]
    fn arbitrary_or_unreviewed_changes_fail() {
        let m = Manager::default();
        for raw in [
            r#"{"action":"apply","token":"forged","confirm":"x"}"#,
            r#"{"action":"plan","repo":"a/b","op":"install","path":"x"}"#,
            r#"{"action":"plan","repo":"a/b","op":"install"}"#,
        ] {
            assert!(m.handle(raw.as_bytes())["error"].is_string())
        }
    }
}
