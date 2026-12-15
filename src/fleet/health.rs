//! One bounded, read-only host sample per platform. Never execute job tools or accept
//! guest paths, account names or commands from a client.
use super::*;
use crate::github::limited_output;
use templates::Template;
#[derive(Default, Deserialize, Debug)]
#[serde(default)]
struct Service {
    name: String,
    state: String,
    sub: String,
    startup: String,
    account: String,
    location: String,
    pid: u32,
    restarts: u32,
    result: String,
}
#[derive(Default, Deserialize, Debug)]
#[serde(default)]
struct Host {
    services: Vec<Service>,
    tools: Vec<String>,
    worker: Option<bool>,
    disk: Option<u64>,
    memory: Option<u64>,
    #[serde(skip)]
    error: &'static str,
}
fn output(cmd: &mut Command) -> Option<String> {
    let (success, raw) = limited_output(cmd, 10, 512 * 1024).ok()?;
    success.then(|| String::from_utf8(raw).ok()).flatten()
}
impl Host {
    fn missing(&self, profile: &Template, require_idle: bool) -> Result<Vec<String>, String> {
        if !self.error.is_empty() {
            return Err(self.error.into());
        }
        if require_idle && self.worker != Some(false) {
            return Err(
                "A local worker is active or its state is unavailable. Try again when idle.".into(),
            );
        }
        for (name, value, limit) in [
            ("disk", self.disk, profile.disk_gib),
            ("RAM", self.memory, profile.ram_gib),
        ] {
            if limit > 0 && value.is_none_or(|v| v < limit) {
                return Err(format!(
                    "Free at least {limit} GiB of {name} before provisioning."
                ));
            }
        }
        Ok(profile
            .tools
            .iter()
            .filter(|x| !self.tools.contains(x))
            .cloned()
            .collect())
    }
}
pub(super) fn direct(p: &Template, distro: &str, idle: bool) -> Result<Vec<String>, String> {
    let h = if p.platform == "WIN" {
        windows()
    } else {
        linux(distro)
    };
    h.missing(p, idle)
}
fn windows() -> Host {
    let mut cmd = Command::new(r"C:\Program Files\PowerShell\7\pwsh.exe");
    cmd.args([
        "-NoLogo",
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        include_str!("inspect.ps1"),
    ]);
    output(&mut cmd)
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_else(|| Host {
            error: "Windows service data unavailable. Check PowerShell 7 and CIM access.",
            ..Host::default()
        })
}
fn parse_linux(out: &str) -> Option<Host> {
    if !out.trim_end().ends_with("Complete=yes") {
        return None;
    }
    let mut host = Host::default();
    let mut s = Service::default();
    for line in out.lines() {
        if line.is_empty() && !s.name.is_empty() {
            host.services.push(std::mem::take(&mut s));
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        match k {
            "Tool" => {
                if let Some((key, _)) = v.split_once(':') {
                    host.tools.push(key.to_string())
                }
            }
            "Worker" => {
                host.worker = match v {
                    "busy" => Some(true),
                    "idle" => Some(false),
                    _ => None,
                }
            }
            "Disk" => host.disk = v.parse().ok(),
            "Memory" => host.memory = v.parse().ok(),
            "Id" => s.name = v.into(),
            "User" => s.account = v.into(),
            "ActiveState" => s.state = v.into(),
            "SubState" => s.sub = v.into(),
            "UnitFileState" => s.startup = v.into(),
            "MainPID" => s.pid = v.parse().ok()?,
            "WorkingDirectory" => s.location = v.into(),
            "NRestarts" => s.restarts = v.parse().unwrap_or(0),
            "Result" => s.result = v.into(),
            _ => {}
        }
    }
    Some(host)
}
fn linux(distro: &str) -> Host {
    let err = |error| Host {
        error,
        ..Host::default()
    };
    if !safe_arg(distro) {
        return err("Configure a WSL distribution on this host.");
    }
    let wsl = || {
        let mut c = Command::new(r"C:\Windows\System32\wsl.exe");
        c.env("WSL_UTF8", "1");
        c
    };
    let Some(list) = output(wsl().args(["--list", "--running", "--quiet"])) else {
        return err("WSL inventory unavailable.");
    };
    if !list.lines().any(|s| s.trim() == distro) {
        return err("WSL distribution is stopped or unavailable. Start it on the host.");
    }
    output(wsl().args([
        "-d",
        distro,
        "--exec",
        "/bin/sh",
        "-c",
        &include_str!("inspect.sh").replace('\r', ""),
    ]))
    .and_then(|s| parse_linux(&s))
    .unwrap_or_else(|| err("Guest inspection failed. Check systemd and WSL access."))
}
#[derive(Default)]
struct Sample {
    win: Host,
    linux: Host,
    at: i64,
    started: i64,
    checking: bool,
}
#[derive(Clone, Default)]
pub(super) struct Cache(Arc<Mutex<Sample>>);
impl Cache {
    pub(super) fn missing(&self, p: &Template, t: i64) -> Result<Vec<String>, String> {
        let sample = self.0.lock().unwrap();
        if !sample.fresh(t) {
            return Err("Refresh Health before preparing the host.".into());
        }
        sample.host(&p.platform).missing(p, false)
    }
    pub(super) fn rescan(&self, distro: &str) {
        // The first sample after an install must include the new files.
        let s = self.clone();
        let distro = distro.to_owned();
        thread::spawn(move || {
            let mut sample = s.0.lock().unwrap();
            while sample.checking {
                drop(sample);
                thread::sleep(std::time::Duration::from_millis(200));
                sample = s.0.lock().unwrap();
            }
            sample.at = 0;
            sample.started = 0;
            drop(sample);
            s.refresh(&distro, now(), true)
        });
    }
    pub fn refresh(&self, distro: &str, t: i64, force: bool) {
        let mut sample = self.0.lock().unwrap();
        if sample.checking || (0..if force { 10 } else { 90 }).contains(&(t - sample.started)) {
            return;
        }
        sample.started = t;
        sample.checking = true;
        let dest = self.clone();
        let distro = distro.to_owned();
        thread::spawn(move || {
            let win = windows();
            let linux = linux(&distro);
            *dest.0.lock().unwrap() = Sample {
                win,
                linux,
                at: now(),
                started: t,
                checking: false,
            };
        });
    }
    pub fn check(&self, p: &Template, t: i64) -> Result<(), String> {
        let sample = self.0.lock().unwrap();
        let issues = sample.requirements(p, t);
        if issues.is_empty() {
            Ok(())
        } else {
            Err(format!("Preflight · {}", issues.join(" · ")))
        }
    }
    pub fn view(&self, state: &State, t: i64) -> Value {
        let s = self.0.lock().unwrap();
        let hosts=["LINUX","WIN"].map(|os| {
            let h=s.host(os);
            json!({"platform":os,"error":h.error,"tools":h.tools,"disk":h.disk,"memory":h.memory,"count":h.services.len()})
        });
        let rows: Vec<_> = state
            .engine
            .subjects()
            .map(|r| {
                let item = state.library.assigned(r.plan);
                s.inspect(&r, item, t)
            })
            .collect();
        json!({"at":s.at,"checking":s.checking,"fresh":s.fresh(t),"hosts":hosts,"rows":rows})
    }
}
pub(super) struct Subject<'a> {
    pub plan: &'a Plan,
    pub online: bool,
    pub labels: &'a [String],
    pub parked: bool,
    pub fresh: bool,
}
fn expected(p: &Plan) -> (String, String, String) {
    let slot = p.target.slot;
    let d = &p.target.display;
    let win = p.target.platform == "WIN";
    let account = if p.target.legacy {
        "smci".into()
    } else {
        format!("stq{}{}{slot:02}", machine(), if win { "w" } else { "l" }).to_ascii_lowercase()
    };
    let service = if win || p.target.legacy {
        format!(
            "actions.runner.{}.{}{}",
            p.repo.replace('/', "-"),
            p.registered,
            if win { "" } else { ".service" }
        )
    } else {
        format!("stqueue-{d}.service")
    };
    let folder = match (win, p.target.legacy) {
        (false, true) => format!("/home/smci/runner-{slot}"),
        (false, false) => format!("/opt/stqueue/{d}"),
        (true, true) => format!(
            r"C:\smci\runner-win{}\bin\RunnerService.exe",
            if slot == 1 {
                String::new()
            } else {
                format!("-{slot}")
            }
        ),
        (true, false) => format!(r"C:\Program Files\STQueue-Runners\{d}\bin\RunnerService.exe"),
    };
    (service, account, folder)
}
impl Sample {
    fn host(&self, os: &str) -> &Host {
        if os == "WIN" {
            &self.win
        } else {
            &self.linux
        }
    }
    fn fresh(&self, t: i64) -> bool {
        self.at > 0 && (0..=150).contains(&(t - self.at))
    }
    fn requirements(&self, item: &Template, t: i64) -> Vec<String> {
        let h = self.host(&item.platform);
        if !self.fresh(t) {
            return vec!["Refresh the host checks before installing.".into()];
        }
        if !h.error.is_empty() {
            return vec![h.error.into()];
        }
        let mut issues = Vec::new();
        for tool in &item.tools {
            if !h.tools.contains(tool) {
                issues.push(format!("No {tool} found in standard system locations"))
            }
        }
        for (key, free, min) in [
            ("disk", h.disk, item.disk_gib),
            ("RAM", h.memory, item.ram_gib),
        ] {
            if min > 0 && free.is_none_or(|v| v < min) {
                issues.push(format!("Need {min} GiB free {key}"))
            }
        }
        issues
    }
    fn inspect(&self, r: &Subject, item: Option<&Template>, t: i64) -> Value {
        let p = r.plan;
        let (unit, account, dir) = expected(p);
        let host = self.host(&p.target.platform);
        let win = p.target.platform == "WIN";
        // GitHub can truncate long Windows service names. The verified install path
        // is also used by the service broker. Never match a display alias alone.
        let candidates: Vec<_> = host
            .services
            .iter()
            .filter(|s| {
                if win {
                    s.location.eq_ignore_ascii_case(&dir) || s.name.eq_ignore_ascii_case(&unit)
                } else {
                    s.name == unit
                }
            })
            .collect();
        let mut issues: Vec<String> = Vec::new();
        let mut status = "healthy";
        let mut meta = Value::Null;
        if !self.fresh(t) || !host.error.is_empty() {
            status = "unknown";
            issues.push(
                if host.error.is_empty() {
                    "Waiting for a fresh service sample."
                } else {
                    host.error
                }
                .into(),
            );
        } else if let [s] = candidates.as_slice() {
            let acct_ok = if win {
                s.account
                    .strip_prefix(r".\")
                    .unwrap_or(&s.account)
                    .eq_ignore_ascii_case(&account)
            } else {
                s.account == account
            };
            let folder_ok = if win {
                s.location.eq_ignore_ascii_case(&dir)
            } else {
                s.location == dir
            };
            let running = if win {
                s.state == "running"
            } else {
                s.state == "active" && s.sub == "running"
            };
            let auto = matches!(s.startup.as_str(), "auto" | "enabled");
            let stopped = matches!(s.state.as_str(), "stopped" | "inactive") && s.pid == 0;
            meta = json!({"name":s.name,"state":s.state,"startup":s.startup,"pid":s.pid,"restarts":s.restarts,
                "account_ok":acct_ok,"path_ok":folder_ok,"auto":auto});
            if !acct_ok || !folder_ok {
                issues.push("Unexpected service account or install folder. Verify ownership before starting.".into());
                status = "error";
            }
            if r.parked && !r.online && stopped {
                if status == "healthy" {
                    status = "parked"
                }
            } else if !running || s.pid == 0 {
                status = "error";
                issues.push(
                    if r.fresh && r.online {
                        "GitHub reports online. Check the local service binding and refresh."
                    } else {
                        "Service is down. Review its service log before starting."
                    }
                    .into(),
                );
            } else if r.fresh && !r.online {
                status = "error";
                issues.push("Running locally but offline on GitHub. Check connectivity and runner registration.".into())
            }
            if !auto {
                issues
                    .push("Automatic startup is disabled. Review service startup settings.".into())
            }
            if s.restarts >= 3 {
                issues.push(format!(
                    "{} automatic restarts. Check systemd logs for repeated exits.",
                    s.restarts
                ))
            }
            if !s.result.is_empty() && s.result != "success" {
                issues.push(format!("Last service result was {}.", s.result))
            }
        } else {
            status = "error";
            issues.push(
                if candidates.is_empty() {
                    "Service missing. Verify this registration belongs on this host."
                } else {
                    "Multiple services match. Review the local installation."
                }
                .into(),
            );
        }
        if !r.fresh {
            if status != "error" {
                status = "unknown"
            }
            issues.push("GitHub snapshot incomplete or stale. Wait for a fresh poll.".into())
        }
        if r.fresh {
            let mut expected = Vec::new();
            if !p.target.legacy {
                expected.push(if win { "stq-win" } else { "stq-linux" })
            }
            if let Some(profile) = item {
                expected.extend(profile.labels.iter().map(String::as_str))
            }
            for label in expected {
                if !r.labels.iter().any(|s| s == label) {
                    issues.push(format!("Missing GitHub label {label}"))
                }
            }
        }
        if let Some(profile) = item {
            for issue in self.requirements(profile, t) {
                if !issues.contains(&issue) {
                    issues.push(issue)
                }
            }
        }
        if !issues.is_empty() && matches!(status, "healthy" | "parked") {
            status = "review"
        }
        json!({"repo":p.repo,"id":p.id,"display":p.target.display,"platform":p.target.platform,"registered":p.registered,
            "online":r.online,"fresh":r.fresh,"parked":r.parked,"template":item.map(|v|v.id),"profile":item.map(|v|&v.name),
            "status":status,"service":meta,"issues":issues})
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn plan(win: bool) -> Plan {
        let platform = if win { "WIN" } else { "LINUX" };
        Plan {
            op: "install".into(),
            repo: "team/project".into(),
            rid: 12,
            id: 5,
            registered: "Runner01".into(),
            target: Identity {
                legacy: true,
                display: name(platform, 1),
                platform: platform.into(),
                slot: 1,
            },
            distro: String::new(),
            until: 0,
            template: None,
        }
    }
    fn subject(p: &Plan) -> Subject<'_> {
        Subject {
            plan: p,
            online: true,
            fresh: true,
            parked: false,
            labels: &[],
        }
    }
    fn sample() -> Sample {
        let h=parse_linux("Tool=git:git\nMemory=5\nDisk=40\nMainPID=9\nWorkingDirectory=/home/smci/runner-1\nUser=smci\nId=actions.runner.team-project.Runner01.service\nActiveState=active\nSubState=running\nUnitFileState=enabled\nResult=success\n\nComplete=yes\n").unwrap();
        Sample {
            linux: h,
            at: 1000,
            ..Sample::default()
        }
    }
    #[test]
    fn diagnoses_disconnect_and_intentional_park() {
        let mut s = sample();
        let p = plan(false);
        let mut r = subject(&p);
        assert_eq!(s.inspect(&r, None, 1001)["status"], "healthy");
        r.online = false;
        assert_eq!(s.inspect(&r, None, 1001)["status"], "error");
        r.parked = true;
        s.linux.services[0].state = "inactive".into();
        s.linux.services[0].pid = 0;
        assert_eq!(s.inspect(&r, None, 1001)["status"], "parked");
        r.parked = false;
        assert_eq!(s.inspect(&r, None, 1001)["status"], "error");
        assert_eq!(s.inspect(&r, None, 1200)["status"], "unknown");
        assert!(parse_linux("Id=partial").is_none());
    }
    #[test]
    fn windows_inventory_format() {
        let wire = r#"{"memory":7,"tools":["pwsh","git","python"],"disk":720,"services":[{"state":"running","pid":16284,"name":"actions.runner.team-project.Runner01","startup":"auto","location":"C:\\smci\\runner-win\\bin\\RunnerService.exe","account":".\\smci"}]}"#;
        let win: Host = serde_json::from_str(wire).unwrap();
        assert_eq!((win.memory, win.disk), (Some(7), Some(720)));
        let s = Sample {
            win,
            at: 1000,
            ..Sample::default()
        };
        assert_eq!(
            s.inspect(&subject(&plan(true)), None, 1001)["status"],
            "healthy"
        );
    }
    #[test]
    fn windows_path_account_and_pid_must_agree() {
        let p = plan(true);
        let mut s = sample();
        let mut r = subject(&p);
        let (name, _, location) = expected(&p);
        s.win.services.push(Service {
            name,
            location,
            account: r".\smci".into(),
            state: "running".into(),
            startup: "auto".into(),
            pid: 3,
            ..Service::default()
        });
        assert_eq!(s.inspect(&r, None, 1001)["status"], "healthy");
        r.fresh = false;
        assert_eq!(s.inspect(&r, None, 1001)["status"], "unknown");
        r.fresh = true;
        s.win.services[0].startup = "manual".into();
        assert_eq!(s.inspect(&r, None, 1001)["status"], "review");
        s.win.services[0].account = "wrong".into();
        assert_eq!(s.inspect(&r, None, 1001)["status"], "error");
        s.win.services.clear();
        assert_eq!(s.inspect(&r, None, 1001)["status"], "error");
        s.win.error = "CIM unavailable";
        assert_eq!(s.inspect(&r, None, 1001)["status"], "unknown");
    }
    #[test]
    fn required_tools_capacity_and_label_drift() {
        let mut s = sample();
        let p = plan(false);
        let mut r = subject(&p);
        let profile = Template {
            id: 1,
            name: "Web".into(),
            platform: "LINUX".into(),
            tools: vec!["git".into()],
            labels: vec!["build".into()],
            ram_gib: 5,
            disk_gib: 40,
        };
        assert!(s.requirements(&profile, 1001).is_empty());
        assert!(s.linux.missing(&profile, true).is_err());
        s.linux.worker = Some(true);
        assert!(s.linux.missing(&profile, true).is_err());
        s.linux.worker = Some(false);
        assert!(s.linux.missing(&profile, true).unwrap().is_empty());
        let mut need = profile.clone();
        need.tools.push("rust".into());
        assert_eq!(s.linux.missing(&need, true).unwrap(), vec!["rust"]);
        need.ram_gib = 42;
        assert!(s.linux.missing(&need, false).is_err());
        assert_eq!(s.inspect(&r, Some(&profile), 1001)["status"], "review");
        let labels = vec!["build".into()];
        r.labels = &labels;
        assert_eq!(s.inspect(&r, Some(&profile), 1001)["status"], "healthy");
        assert!(!s.requirements(&profile, 1151).is_empty());
        s.linux.tools.clear();
        s.linux.disk = None;
        s.linux.memory = Some(1);
        assert_eq!(s.requirements(&profile, 1001).len(), 3);
    }
}
