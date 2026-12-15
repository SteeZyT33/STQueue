//! Metadata only. A policy indicates potential reach, not effective OS access.
use super::*;
use std::collections::{BTreeSet, VecDeque};
use std::time::Instant;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Access {
    pub(super) read: String,
    pub(super) write: String,
    pub(super) network: String,
    pub(super) admin: String,
    pub(super) markers: BTreeSet<String>,
    pub(super) scanned: bool,
    pub(super) partial: bool,
    #[serde(skip)]
    drive_root: bool,
    #[serde(skip)]
    exceptions: usize,
    #[serde(skip)]
    marker_areas: BTreeSet<&'static str>,
}
fn level(s: &str) -> bool {
    matches!(s, "" | "unknown" | "none" | "workspace" | "machine")
}
impl Access {
    pub(super) fn valid(&self) -> bool {
        level(&self.read)
            && level(&self.write)
            && matches!(
                self.network.as_str(),
                "" | "unknown" | "allowed" | "restricted"
            )
            && matches!(self.admin.as_str(), "" | "unknown" | "yes" | "no")
            && self.markers.iter().all(|m| {
                matches!(
                    m.as_str(),
                    "Environment file"
                        | "Key material"
                        | "Credential configuration"
                        | "Agent profile"
                        | "Injected secret"
                )
            })
    }
    pub(super) fn view(&self, source: &str, at: i64) -> Value {
        let mut reasons = Vec::new();
        if self.admin == "yes" {
            reasons.push("Administrator access")
        }
        if self.write == "machine" {
            reasons.push(if self.drive_root {
                "Drive root writable"
            } else {
                "Machine-wide writes"
            })
        }
        if self.read == "machine" {
            reasons.push("Machine-wide reads")
        }
        if !self.markers.is_empty() {
            reasons.push("Potential secret exposure")
        }
        let risk = if self.admin == "yes" || self.write == "machine" || !self.markers.is_empty() {
            "high"
        } else if self.read == "machine" {
            "review"
        } else if self.read.is_empty() || self.read == "unknown" || !self.scanned {
            "unknown"
        } else {
            "limited"
        };
        let mut v = json!(self);
        if source == "Codex policy" {
            v["drive_root"] = self.drive_root.into();
            v["read_only_rules"] = self.exceptions.into();
            v["areas"] = json!(self.marker_areas);
        }
        v["source"] = source.into();
        v["at"] = at.into();
        v["risk"] = risk.into();
        v["reasons"] = json!(reasons);
        v
    }
    fn policy(p: &Value, root: &Path) -> Self {
        Self::inspect_policy(p, root, std::env::var_os("USERPROFILE").map(PathBuf::from))
    }
    fn inspect_policy(p: &Value, root: &Path, home: Option<PathBuf>) -> Self {
        Self::parse_policy(p, root, home, true)
    }
    fn parse_policy(p: &Value, root: &Path, home: Option<PathBuf>, scan: bool) -> Self {
        let sandbox = &p["sandbox_policy"];
        let mut a = Self::default();
        let fs = &p["permission_profile"]["file_system"];
        let entries = &fs["entries"];
        let drive = |s: &str| {
            s == "/" || s.len() == 3 && s.as_bytes()[1] == b':' && s.ends_with(['\\', '/'])
        };
        let mut here = false;
        let mut other = false;
        match sandbox["type"].as_str() {
            Some("danger-full-access") => {
                a.read = "machine".into();
                a.write = "machine".into();
                a.network = "allowed".into()
            }
            Some("workspace-write" | "read-only") => {
                if sandbox["type"] == "read-only" {
                    a.write = "none".into()
                }
                for rule in entries.as_array().into_iter().flatten() {
                    let path = &rule["path"];
                    let local = path["path"].as_str().unwrap_or("");
                    let wide = (path["type"] == "special" && path["value"]["kind"] == "root")
                        || drive(local);
                    let write = rule["access"] == "write";
                    if !write && rule["access"] != "read" {
                        continue;
                    }
                    if wide {
                        a.read = "machine".into();
                        if write {
                            a.drive_root = drive(local) && local != "/";
                            a.write = "machine".into()
                        }
                    } else if !local.is_empty() {
                        let folder = Path::new(local);
                        if root.starts_with(folder) {
                            here = true
                        }
                        if !folder.starts_with(root) {
                            other = true
                        }
                        if write && a.write != "machine" {
                            a.write = "workspace".into()
                        }
                    }
                }
                for path in sandbox["writable_roots"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                {
                    if drive(path) {
                        a.drive_root = path != "/";
                        a.write = "machine".into();
                        a.read = "machine".into()
                    } else if a.write != "machine" {
                        a.write = "workspace".into()
                    }
                    if root.starts_with(path) {
                        here = true
                    }
                    if !Path::new(path).starts_with(root) {
                        other = true
                    }
                }
                if a.read.is_empty() && here {
                    a.read = "workspace".into()
                }
                a.network = match p["permission_profile"]["network"].as_str() {
                    Some("restricted") => "restricted",
                    Some("enabled") => "allowed",
                    _ => match sandbox["network_access"].as_bool() {
                        Some(true) => "allowed",
                        Some(false) => "restricted",
                        None => "unknown",
                    },
                }
                .into();
            }
            _ => {}
        }
        a.partial = other || a.read == "machine" || !here;
        if a.write == "machine" {
            a.exceptions = entries
                .as_array()
                .into_iter()
                .flatten()
                .filter(|r| r["access"] == "read" && r["path"]["type"] == "path")
                .count();
        }
        if !scan {
            return a;
        }
        if here || a.read == "machine" {
            a.scan(root);
            if !a.markers.is_empty() {
                a.marker_areas.insert("Workspace");
            }
        }
        if a.read == "machine" {
            // Only check a small set of metadata under the current user's profile.
            // Do not walk a drive or accept scan paths from remote reporters.
            if let Some(home) = home {
                let mut profile = Access::default();
                for dir in [
                    "",
                    ".ssh",
                    ".aws",
                    ".kube",
                    "AppData/Roaming/GitHub CLI",
                    "AppData/Local/STQueue",
                ] {
                    let p = home.join(dir);
                    if !plain(&p) {
                        continue;
                    }
                    if let Ok(entries) = fs::read_dir(p) {
                        for entry in entries.flatten().take(512) {
                            if !entry.file_type().is_ok_and(|ty| ty.is_file()) {
                                continue;
                            }
                            let n = entry.file_name().to_string_lossy().to_ascii_lowercase();
                            if (dir == ".aws" && n == "credentials")
                                || (dir == ".kube" && n == "config")
                                || (dir.ends_with("GitHub CLI") && n == "hosts.yml")
                            {
                                profile.markers.insert("Credential configuration".into());
                            }
                            profile.flag(&n);
                        }
                    }
                }
                if !profile.markers.is_empty() {
                    a.marker_areas.insert("User profile");
                    a.markers.extend(profile.markers);
                }
            }
        }
        a
    }
    fn flag(&mut self, name: &str) {
        let n = name.to_ascii_lowercase();
        let tag = if n == ".env"
            || n.starts_with(".env.")
                && ![".example", ".sample", ".template"]
                    .iter()
                    .any(|x| n.ends_with(x))
        {
            "Environment file"
        } else if matches!(n.as_str(), "id_rsa" | "id_ecdsa" | "id_ed25519" | "id_dsa")
            || [".p12", ".pfx", ".pem", ".key"]
                .iter()
                .any(|x| n.ends_with(x))
        {
            "Key material"
        } else if matches!(
            n.as_str(),
            ".git-credentials"
                | ".npmrc"
                | ".pypirc"
                | ".netrc"
                | "credentials.json"
                | "secrets.json"
                | "service-account.json"
                | "secrets.yaml"
                | "secrets.yml"
        ) {
            "Credential configuration"
        } else if n.starts_with("agent-") && n.ends_with(".json") {
            "Agent profile"
        } else {
            return;
        };
        self.markers.insert(tag.into());
    }
    pub(super) fn scan(&mut self, root: &Path) {
        let started = Instant::now();
        let mut count = 0;
        let mut queue = VecDeque::from([(root.to_owned(), 0)]);
        while let Some((p, depth)) = queue.pop_front() {
            if !plain(&p) {
                self.partial = true;
                continue;
            }
            let Ok(dir) = p.read_dir() else {
                self.partial = true;
                continue;
            };
            self.scanned = true;
            for entry in dir {
                count += 1;
                if count > 3000 || started.elapsed() > Duration::from_millis(150) {
                    self.partial = true;
                    return;
                }
                let Ok(e) = entry else {
                    self.partial = true;
                    continue;
                };
                let n = e.file_name().to_string_lossy().to_ascii_lowercase();
                let Ok(ty) = e.file_type() else {
                    self.partial = true;
                    continue;
                };
                if ty.is_symlink() {
                    self.partial = true;
                    continue;
                }
                if ty.is_dir() {
                    if depth >= 4
                        || matches!(
                            n.as_str(),
                            ".git" | "target" | "node_modules" | ".venv" | "vendor"
                        )
                    {
                        self.partial = true;
                    } else {
                        queue.push_back((e.path(), depth + 1))
                    }
                } else if ty.is_file() {
                    self.flag(&n)
                }
            }
        }
    }
}
pub(super) fn plain(path: &Path) -> bool {
    path.is_absolute()
        && path
            .ancestors()
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .all(|p| {
                let Ok(m) = p.symlink_metadata() else {
                    return false;
                };
                #[cfg(windows)]
                {
                    use std::os::windows::fs::MetadataExt;
                    m.file_attributes() & 0x400 == 0
                }
                #[cfg(not(windows))]
                {
                    !m.is_symlink()
                }
            })
}

#[derive(Default)]
pub(crate) struct Audit {
    intermediate: Vec<(Value, Option<u64>)>,
    policy: Option<Value>,
    at: i64,
    last: i64,
    access: Value,
    events: Vec<Value>,
}
impl Audit {
    // Compare sets of grants, independent of ordering. This tag stays in local storage.
    pub(crate) fn scope_tag(&self) -> Option<u64> {
        let p = self.policy.as_ref()?;
        let fs = &p["permission_profile"]["file_system"]["entries"];
        let mut grants = BTreeSet::new();
        for rule in fs.as_array().into_iter().flatten() {
            if let Some(mode @ ("read" | "write")) = rule["access"].as_str() {
                grants.insert(format!("{}:{}", mode, rule["path"]));
            }
        }
        for path in p["sandbox_policy"]["writable_roots"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            grants.insert(format!("root:{path}"));
        }
        Some(super::drift::fingerprint(grants))
    }
    #[cfg(test)]
    pub(crate) fn inspect(&mut self, line: &[u8]) {
        self.inspect_turn(line, None);
    }
    pub(crate) fn take_intermediate(&mut self) -> Vec<(Value, Option<u64>)> {
        std::mem::take(&mut self.intermediate)
    }
    pub(crate) fn inspect_turn(&mut self, line: &[u8], live_root: Option<&Path>) {
        if !line.windows(14).any(|w| w == b"\"turn_context\"") {
            return;
        }
        let Ok(v) = serde_json::from_slice::<Value>(line) else {
            return;
        };
        if v["type"] != "turn_context" {
            return;
        }
        // Preserve rapid policy transitions within a single live tail read.
        // Never re-create old observations from the startup window. Only the
        // final policy gets a fresh filename scan.
        if self.last == 0 {
            if let (Some(root), Some(policy)) = (live_root, &self.policy) {
                let mut sample =
                    Access::parse_policy(policy, root, None, false).view("Codex policy", self.at);
                sample["approval"] = policy["approval_policy"].clone();
                let entry = (sample, self.scope_tag());
                if self.intermediate.last() != Some(&entry) && self.intermediate.len() < 128 {
                    self.intermediate.push(entry);
                }
            }
        }
        let p = &v["payload"];
        self.at = crate::model::timestamp(v["timestamp"].as_str().unwrap_or(""));
        self.policy = Some(
            json!({"sandbox_policy":p["sandbox_policy"],"permission_profile":p["permission_profile"],"approval_policy":p["approval_policy"]}),
        );
        self.last = 0;
    }
    pub(crate) fn record(&mut self, at: i64, kind: &str, label: &str, line: &[u8], root: &Path) {
        if !matches!(kind, "finished" | "failed") {
            return;
        }
        let mut resources = BTreeSet::new();
        let mut add = |raw: &str| {
            if resources.len() >= 5 {
                return;
            }
            let clean = raw.trim_start_matches("file:///");
            let path = Path::new(clean);
            let relative = if path.is_absolute() {
                let Ok(p) = path.strip_prefix(root) else {
                    return;
                };
                p
            } else {
                path
            };
            let normalized = relative.to_string_lossy().replace('\\', "/");
            if !path_key(&normalized) || !public_text(&normalized, 100) {
                return;
            }
            let mut scan = Access::default();
            scan.flag(&relative.file_name().unwrap_or_default().to_string_lossy());
            if !scan.markers.is_empty() {
                resources.insert("Sensitive filename".to_string());
            } else if !normalized.split('/').any(|s| s.starts_with('.')) {
                resources.insert(normalized);
            }
        };
        let mut structured_edit = false;
        if let Ok(v) = serde_json::from_slice::<Value>(line) {
            let p = &v["payload"];
            let item = if p["item"].is_object() { &p["item"] } else { p };
            if matches!(
                item["type"].as_str(),
                Some("FileChange" | "PatchApply" | "patch_apply_end")
            ) {
                structured_edit = kind == "finished";
                for row in item["changes"].as_array().into_iter().flatten() {
                    if let Some(path) = row["path"].as_str() {
                        add(path)
                    }
                }
                if let Some(map) = item["changes"].as_object() {
                    for path in map.keys() {
                        add(path)
                    }
                }
            }
            for part in item["parsed_cmd"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|_| !structured_edit)
            {
                if part["type"] == "read" {
                    if let Some(path) = part["path"].as_str() {
                        add(path)
                    }
                }
            }
        }
        let row = json!({"at":at,"action":label,"outcome":kind,"resources":resources,"edit":structured_edit});
        if self.events.first() != Some(&row) {
            self.events.insert(0, row);
            self.events.truncate(24)
        }
    }
    pub(crate) fn projection(&mut self, root: Option<&Path>, t: i64) -> Value {
        if self.last == 0 || t - self.last >= 300 {
            self.access = match (&self.policy, root) {
                (Some(p), Some(path)) => {
                    let mut out = Access::policy(p, path).view("Codex policy", self.at);
                    if let Some(mode @ ("on-request" | "never" | "on-failure" | "untrusted")) =
                        p["approval_policy"].as_str()
                    {
                        out["approval"] = mode.into()
                    }
                    out["checked"] = t.into();
                    out
                }
                _ => Access::default().view("Unavailable", 0),
            };
            self.last = t;
        }
        json!({"access":self.access,"events":self.events})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn workspace_scan_redacts_marker_names_paths_and_contents() {
        let root = std::env::temp_dir().join(format!("stq-audit-{}-{}", std::process::id(), now()));
        fs::create_dir(&root).unwrap();
        let marker = root.join(".env.test-private");
        let example = root.join(".env.example");
        fs::write(&example, "EXAMPLE").unwrap();
        let mut scan = Access::default();
        scan.scan(&root);
        assert!(scan.scanned);
        assert!(scan.markers.is_empty());
        fs::write(&marker, "PRIVATE_VALUE").unwrap();
        let policy = json!({"sandbox_policy":{"type":"workspace-write","writable_roots":[&root],"network_access":false}});
        let output = Access::policy(&policy, &root).view("Codex policy", 1);
        fs::remove_file(&marker).unwrap();
        fs::remove_file(&example).unwrap();
        fs::remove_dir(&root).unwrap();
        assert_eq!(output["read"], "workspace");
        assert_eq!(output["network"], "restricted");
        assert_eq!(output["markers"], json!(["Environment file"]));
        assert_eq!(output["risk"], "high");
        for field in ["test-private", "PRIVATE_VALUE", "stq-audit-"] {
            assert!(!output.to_string().contains(field))
        }
    }
    #[test]
    fn drive_root_override_and_read_only_rules_are_visible() {
        let p = json!({"sandbox_policy":{"type":"workspace-write","writable_roots":["project"]},
        "permission_profile":{"network":"restricted","file_system":{"entries":[
            {"access":"read","path":{"type":"special","value":{"kind":"root"}}},
            {"access":"write","path":{"type":"path","path":"C:\\"}},
            {"access":"read","path":{"type":"path","path":"C:\\protected"}}
        ]}}});
        let a = Access::inspect_policy(&p, Path::new("project"), None).view("Codex policy", 1);
        assert_eq!(a["drive_root"], true);
        assert_eq!(a["read_only_rules"], 1);
        assert_eq!(a["write"], "machine");
        assert_eq!(a["network"], "restricted");
        assert_eq!(a["risk"], "high");
        assert!(!a.to_string().contains("protected"));
    }
    #[test]
    fn machine_risk_survives_an_empty_scan() {
        let a = Access {
            read: "machine".into(),
            write: "machine".into(),
            ..Default::default()
        };
        assert_eq!(a.view("Agent report", 1)["risk"], "high");
        assert_eq!(Access::default().view("Unavailable", 0)["risk"], "unknown");
    }
    #[test]
    fn structured_changes_only_keep_safe_relative_targets() {
        let root = Path::new("project");
        let v = json!({"payload":{"item":{"type":"FileChange","changes":[{"path":"src/auth.rs","diff":"private content"},{"path":".env.local"},{"path":"../../private"},{"path":".git/config"}]}}});
        let mut audit = Audit::default();
        audit.record(
            33,
            "finished",
            "Edit files",
            &serde_json::to_vec(&v).unwrap(),
            root,
        );
        let row = audit.projection(None, 34);
        assert_eq!(row["events"][0]["edit"], true);
        assert_eq!(
            row["events"][0]["resources"],
            json!(["Sensitive filename", "src/auth.rs"])
        );
        assert!(!row.to_string().contains("private"));
    }
    #[test]
    fn context_is_projected_without_model_or_path() {
        let mut audit = Audit::default();
        let v = json!({"timestamp":"2026-12-13T08:40:00Z","type":"turn_context","payload":{"model":"private_model","sandbox_policy":{"type":"read-only","network_access":false},"approval_policy":"on-request"}});
        audit.inspect(&serde_json::to_vec(&v).unwrap());
        let row = audit.projection(Some(Path::new("root")), 90);
        assert_eq!(row["access"]["write"], "none");
        assert_eq!(row["access"]["approval"], "on-request");
        assert!(!row.to_string().contains("private_model"));
    }
}
