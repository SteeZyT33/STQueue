//! Resolve missing host tools to a reviewable transaction. The browser only
//! selects a saved template. Package identities and installer arguments stay here.
use super::*;
use crate::github::{limited_output, quiet};
use std::{io::Write, process::Stdio};
use templates::Template;
const CHANGED: &str = "Host, template or packages changed. Review dependencies again.";
const EXPIRED: &str = "Approval expired or did not match. Review dependencies again.";
const RESOLVE: &str = include_str!("resolve.py");
const COMMIT: &str = include_str!("commit.py");
const APT_FAILURE:&str="APT could not plan a new install. Check the Ubuntu index, Python APT and package conflicts. Upgrades, removals and third-party sources require manual review.";
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Package {
    name: String,
    version: String,
    sha256: String,
    direct: bool,
}
impl Package {
    fn valid(&self) -> bool {
        let field = |s: &str| {
            !s.is_empty()
                && s.len() <= 160
                && s.as_bytes()[0].is_ascii_alphanumeric()
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b".+~:_-".contains(&b))
        };
        field(&self.name)
            && field(&self.version)
            && self.sha256.len() == 64
            && self.sha256.bytes().all(|b| b.is_ascii_hexdigit())
    }
}
#[derive(Clone, Serialize)]
pub(super) struct Review {
    template: Template,
    revision: u64,
    host: String,
    source: String,
    missing: Vec<String>,
    packages: Vec<Package>,
    blocked: Option<String>,
    confirmation: String,
    until: i64,
}
impl Review {
    fn valid(&self, state: &State, t: i64) -> Result<(), String> {
        if t >= self.until || self.until - t > 300 {
            return Err(EXPIRED.into());
        }
        if self.revision != state.library.revision
            || state
                .library
                .find(self.template.id, &self.template.platform)?
                != &self.template
        {
            return Err(CHANGED.into());
        }
        state.engine.provisioning_ready(&self.template.platform, t)
    }
    fn event(&self, status: &str, ok: Option<bool>) -> Value {
        let versions = self
            .packages
            .iter()
            .filter(|p| p.direct)
            .map(|p| format!("{} {}", p.name, p.version))
            .collect::<Vec<_>>();
        json!({"at":now(),"status":status,"ok":ok,"plan":{"op":"provision","repo":"Host","target":{"display":self.host},
            "template":self.template.name,"versions":versions,"count":self.packages.len()}})
    }
    fn prompt(&self) -> String {
        let versions = self
            .packages
            .iter()
            .filter(|p| p.direct)
            .map(|p| format!("{}   {}", p.name, p.version))
            .collect::<Vec<_>>()
            .join("\n");
        format!("Install {} reviewed packages on {} / {}?\n\n{}\n{}\n\n{}\n\nThis affects the whole host, including other repositories. Some installers may ask for administrator approval. Existing runner services will not be restarted by STQ.",
        self.packages.len(),machine(),self.host,self.template.name,self.source,versions)
    }
}
fn winget_id(tool: &str) -> Result<&'static str, String> {
    match tool{
        "git"=>Ok("Git.Git"),"python"=>Ok("Python.Python.3.13"),"node"=>Ok("OpenJS.NodeJS.LTS"),
        "java"=>Ok("Microsoft.OpenJDK.21"),"dotnet"=>Ok("Microsoft.DotNet.SDK.10"),
        "rust"=>Ok("Rustlang.Rust.MSVC"),
        _=>Err("PowerShell 7 is required by the Windows service checker. Install it on the host first.".into())
    }
}
fn winget(verb: &str, id: &str) -> Result<Command, String> {
    let root = std::env::var_os("LOCALAPPDATA").ok_or("WinGet unavailable on this PC.")?;
    let mut cmd =
        Command::new(std::path::PathBuf::from(root).join(r"Microsoft\WindowsApps\winget.exe"));
    cmd.args([
        verb,
        "--exact",
        "--id",
        id,
        "--source",
        "winget",
        "--scope",
        "machine",
        "--architecture",
        "x64",
        "--disable-interactivity",
    ]);
    Ok(cmd)
}
fn parse_winget(id: &str, output: &str) -> Result<Package, String> {
    let err = || {
        format!("No verifiable machine-wide WinGet installer for {id}. Check WinGet and its source on this PC.")
    };
    let field = |prefix: &str| {
        let mut vals = output
            .lines()
            .filter_map(|line| line.trim().strip_prefix(prefix));
        let v = vals.next()?.trim();
        vals.next().is_none().then(|| v.to_string())
    };
    let p = Package {
        name: id.into(),
        version: field("Version:").ok_or_else(err)?,
        sha256: field("Installer SHA256:")
            .ok_or_else(err)?
            .to_ascii_lowercase(),
        direct: true,
    };
    if !p.valid()
        || !output
            .lines()
            .any(|s| s.trim_end().ends_with(&format!("[{id}]")))
        || !field("Installer Url:").is_some_and(|s| s.starts_with("https://"))
    {
        return Err(err());
    }
    Ok(p)
}
fn win_package(tool: &str) -> Result<Package, String> {
    let id = winget_id(tool)?;
    let (ok, bytes) = limited_output(&mut winget("show", id)?, 25, 128 * 1024)
        .map_err(|_| "WinGet lookup failed. Check App Installer and try again.")?;
    if !ok {
        return Err(format!(
            "No machine-wide package found for {id}. Check the WinGet source."
        ));
    }
    parse_winget(id, &String::from_utf8_lossy(&bytes))
}
fn wsl(distro: &str, tools: &[String], install: bool) -> Result<Command, String> {
    if !safe_arg(distro)
        || tools.is_empty()
        || tools
            .iter()
            .any(|s| !templates::TOOLS.contains(&s.as_str()))
    {
        return Err("Expected configured WSL host and known tools.".into());
    }
    if tools.iter().any(|s| s == "pwsh") {
        return Err("PowerShell on Linux requires a separate source. Install it manually and refresh Health.".into());
    }
    let mut cmd = Command::new(r"C:\Windows\System32\wsl.exe");
    cmd.env("WSL_UTF8", "1").args(["-d", distro]);
    let end = if install {
        cmd.args(["-u", "root"]);
        COMMIT
    } else {
        "print(json.dumps(changes))"
    };
    cmd.args(["--exec", "/usr/bin/python3", "-I", "-c"])
        .arg(format!("{RESOLVE}\n{end}").replace('\r', ""))
        .args(tools);
    Ok(cmd)
}
fn resolve(platform: &str, distro: &str, tools: &[String]) -> Result<Vec<Package>, String> {
    if tools.is_empty() {
        return Err("All required tools are already detected.".into());
    }
    if platform == "WIN" {
        return tools.iter().map(|s| win_package(s)).collect();
    }
    if platform != "LINUX" {
        return Err(CHANGED.into());
    }
    let (ok, bytes) =
        limited_output(&mut wsl(distro, tools, false)?, 30, 256 * 1024).map_err(|_| APT_FAILURE)?;
    if !ok {
        return Err(APT_FAILURE.into());
    }
    let rows: Vec<Package> = serde_json::from_slice(&bytes).map_err(|_| APT_FAILURE)?;
    if rows.len() > 256 || !rows.iter().any(|p| p.direct) || !rows.iter().all(Package::valid) {
        return Err(APT_FAILURE.into());
    }
    Ok(rows)
}
// Never terminate a system installer on an HTTP timeout or a closed tab.
fn install_wsl(r: &Review) -> Result<(), String> {
    let mut cmd = wsl(&r.host, &r.missing, true)?;
    quiet(&mut cmd);
    let msg = json!({"packages":r.packages,"until":r.until}).to_string();
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .map_err(|_| "Could not start Ubuntu APT.")?;
    let sent = child
        .stdin
        .take()
        .is_some_and(|mut stream| stream.write_all(msg.as_bytes()).is_ok());
    match child.wait().ok().and_then(|s|s.code()){
        Some(0) if sent=>Ok(()),
        Some(3)=>Err(CHANGED.into()),
        _=>Err("APT did not verify the full installation. Check package state and refresh Health before retrying.".into())
    }
}
fn windows_command(tool: &str, p: &Package) -> Result<Command, String> {
    if !p.valid() || p.name != winget_id(tool)? {
        return Err(CHANGED.into());
    }
    let mut cmd = winget("install", &p.name)?;
    quiet(&mut cmd);
    cmd.args([
        "--version",
        &p.version,
        "--silent",
        "--no-upgrade",
        "--skip-dependencies",
    ])
    .stdout(Stdio::null());
    Ok(cmd)
}
fn install_windows(tool: &str, p: &Package) -> Result<(), String> {
    let result = windows_command(tool, p)?.status();
    if !result.is_ok_and(|s| s.success()) {
        return Err(format!("WinGet could not install {} {}. Check administrator prompts, existing versions and package agreements.",p.name,p.version));
    }
    Ok(())
}
impl Manager {
    pub(super) fn prepare(
        &self,
        id: u64,
        revision: u64,
        platform: String,
    ) -> Result<Value, String> {
        let _gate = self
            .resolving
            .try_lock()
            .map_err(|_| "Another package lookup is running.")?;
        let (template, missing) = {
            let mut state = self
                .state
                .try_lock()
                .map_err(|_| "Checking another operation.")?;
            if state.running || state.library.revision != revision {
                return Err(CHANGED.into());
            }
            let profile = state.library.find(id, &platform)?.clone();
            let missing = self.health.missing(&profile, now())?;
            state.prepared = None;
            (profile, missing)
        };
        let win = platform == "WIN";
        let host = if win {
            "Windows".to_owned()
        } else {
            self.distro.clone()
        };
        let packages = resolve(&platform, &host, &missing)?;
        let token = maintenance::nonce()?;
        let mut state = self.state.lock().unwrap();
        if state.running
            || state.library.revision != revision
            || self.health.missing(&template, now())? != missing
        {
            return Err(CHANGED.into());
        }
        let r = Review {
            revision,
            template,
            host,
            packages,
            missing,
            until: now() + 300,
            source: if win {
                "WinGet · winget · x64 · machine"
            } else {
                "APT · authenticated Ubuntu archives"
            }
            .into(),
            confirmation: format!("INSTALL {platform}"),
            blocked: state.engine.provisioning_ready(&platform, now()).err(),
        };
        let data = json!({"token":token,"dependencies":r});
        state.prepared = Some((token, r));
        Ok(data)
    }
    pub(super) fn provision(
        &self,
        state: &mut State,
        token: String,
        confirm: String,
    ) -> Result<Value, String> {
        let (key, r) = state.prepared.take().ok_or(EXPIRED)?;
        if key != token || confirm != r.confirmation || r.blocked.is_some() {
            return Err(EXPIRED.into());
        }
        r.valid(state, now())?;
        state.pending = None;
        state.engine.pending = None;
        state.running = true;
        state.last = r.event("Waiting for approval on the PC", None);
        let manager = self.clone();
        thread::spawn(move || {
            let outcome = if maintenance::consent(&r.prompt()) {
                manager.apply_packages(&r)
            } else {
                Err("Declined on the PC. No packages installed.".into())
            };
            manager.health.rescan(&manager.distro);
            let mut state = manager.state.lock().unwrap();
            let ok = outcome.is_ok();
            let status = outcome.unwrap_or_else(|e| e);
            state.last = r.event(&status, Some(ok));
            state.running = false;
            record(&state.last);
        });
        Ok(json!({"accepted":true}))
    }
    fn apply_packages(&self, r: &Review) -> Result<String, String> {
        let check = |text: &str| {
            let mut state = self.state.lock().unwrap();
            r.valid(&state, now())?;
            state.last = r.event(text, None);
            Ok::<(), String>(())
        };
        check("Rechecking host and reviewed package versions")?;
        let item = &r.template;
        if health::direct(item, &r.host, true)? != r.missing {
            return Err(CHANGED.into());
        }
        if item.platform == "WIN" {
            let mut done = Vec::new();
            for (tool, p) in r.missing.iter().zip(&r.packages) {
                let next = || {
                    if win_package(tool)? != *p {
                        return Err(CHANGED.to_owned());
                    }
                    let missing = health::direct(item, &r.host, true)?;
                    if !missing.contains(tool) {
                        return Err(CHANGED.into());
                    }
                    check(&format!(
                        "Installing {} {} · {} of {}",
                        p.name,
                        p.version,
                        done.len() + 1,
                        r.packages.len()
                    ))?;
                    install_windows(tool, p)
                };
                if let Err(e) = next() {
                    return Err(format!(
                        "{e} Completed {} of {}. Review Health before retrying.",
                        done.len(),
                        r.packages.len()
                    ));
                }
                done.push(tool);
            }
        } else {
            check("Installing the reviewed APT packages")?;
            install_wsl(r)?
        }
        let missing = health::direct(item, &r.host, false)
            .map_err(|e| format!("Installers finished. Verify manually. {e}"))?;
        if !missing.is_empty() {
            return Err(format!(
                "Installers finished. Standard locations still lack {}. Check Health.",
                missing.join(", ")
            ));
        }
        Ok(format!(
            "Verified {} for {}. Review runner installation separately.",
            r.missing.join(", "),
            item.name
        ))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn win_fixture() -> String {
        format!("Found Node.js (LTS) [OpenJS.NodeJS.LTS]\r\nVersion: 24.2.0\r\nInstaller:\r\n  Installer Url: https://nodejs.org/example.msi\r\n  Installer SHA256: {}\r\n","a".repeat(64))
    }
    #[test]
    fn requires_exact_manifest_and_digest() {
        let id = winget_id("node").unwrap();
        let raw = win_fixture();
        let p = parse_winget(id, &raw).unwrap();
        assert_eq!(p.version, "24.2.0");
        for bad in [
            raw.replace("https:", "http:"),
            raw.replace("24.2.0", "--latest"),
            raw.replace(&"a".repeat(64), "123"),
            raw.replace(id, "other"),
            format!("{raw}\nVersion: 0.1"),
        ] {
            assert!(parse_winget(id, &bad).is_err())
        }
        assert!(winget_id("custom").is_err());
        assert!(windows_command("java", &p).is_err())
    }
    #[test]
    #[cfg(windows)]
    fn version_and_machine_scope_are_explicit() {
        let p = parse_winget(winget_id("node").unwrap(), &win_fixture()).unwrap();
        let cmd = windows_command("node", &p).unwrap();
        let args: Vec<_> = cmd.get_args().map(|a| a.to_str().unwrap()).collect();
        for pair in [
            ["--id", "OpenJS.NodeJS.LTS"],
            ["--source", "winget"],
            ["--scope", "machine"],
            ["--version", "24.2.0"],
        ] {
            assert!(args.windows(2).any(|w| w == pair));
        }
        for flag in ["--no-upgrade", "--skip-dependencies", "--exact"] {
            assert!(args.contains(&flag))
        }
    }
    #[test]
    fn simulation_never_includes_commit_or_elevation() {
        let tools = vec!["rust".into(), "java".into()];
        let cmd = wsl("Ubuntu-24.04", &tools, false).unwrap();
        let args: Vec<_> = cmd.get_args().map(|v| v.to_str().unwrap()).collect();
        assert!(!args.contains(&"root"));
        assert!(!args.iter().any(|s| s.contains("cache.commit(")));
        assert!(wsl("Ubuntu", &["cmd".into()], true).is_err());
        assert!(wsl("Ubuntu", &["pwsh".into()], true).is_err());
        assert!(wsl("-d", &tools, true).is_err());
        assert!(wsl("Ubuntu", &[], true).is_err());
    }
    #[test]
    fn client_cannot_supply_install_instructions() {
        let mgr = Manager::default();
        for raw in [
            r#"{"action":"prepare","template":7,"platform":"WIN","revision":0,"packages":["node"]}"#,
            r#"{"action":"prepare","template":7,"platform":"WIN","revision":1}"#,
            r#"{"action":"provision","confirm":"INSTALL WIN","token":"forged","version":"1"}"#,
            r#"{"action":"provision","confirm":"INSTALL WIN","token":"forged"}"#,
        ] {
            assert!(mgr.handle(raw.as_bytes())["error"].is_string())
        }
        assert!(!mgr.state.lock().unwrap().running)
    }
    #[test]
    fn failed_confirmation_consumes_review() {
        let mgr = Manager::default();
        let mut state = State::default();
        let review = Review {
            template: Template {
                id: 1,
                platform: "WIN".into(),
                name: "Test".into(),
                labels: vec![],
                tools: vec!["node".into()],
                disk_gib: 0,
                ram_gib: 0,
            },
            revision: 0,
            host: "Windows".into(),
            source: "WinGet".into(),
            missing: vec!["node".into()],
            packages: vec![],
            blocked: None,
            confirmation: "INSTALL WIN".into(),
            until: 1000,
        };
        assert!(review.valid(&state, 1000).is_err());
        state.prepared = Some(("test".into(), review));
        assert!(mgr
            .provision(&mut state, "test".into(), "bad".into())
            .is_err());
        assert!(state.prepared.is_none() && !state.running)
    }
}
