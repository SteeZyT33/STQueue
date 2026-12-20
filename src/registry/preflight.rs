//! Proposal review only. Never invoke a runtime, consume a credential or persist a proposal.
use super::{access, json, Deserialize, Path, PathBuf, Serialize, Value};
use std::collections::{BTreeMap, BTreeSet};

const USAGE: &str = "stq agent preflight --task review|edit|test|ci|diagnostics [--json] [--gate]
  --agent ID_OR_KEY                       Inspect an existing registry snapshot
  OR a new proposal
  --workspace DIRECTORY                   Local filename check, never a network path
  --read none|workspace|machine           --write none|scratch|workspace|machine
  --network restricted|scoped|allowed     --admin no|yes
  --secrets none|scoped|broad             Scope only. Never pass a token.
Omitted permissions are unknown. --gate fails on hold, review or invalid input.
Read-only comparison. Confirm the actual runtime settings separately.";

#[derive(Deserialize)]
struct Policy {
    version: u32,
    tasks: Vec<Task>,
    fields: Vec<Field>,
    checks: BTreeMap<String, (String, String)>,
}
#[derive(Deserialize)]
struct Task {
    id: String,
    name: String,
    target: BTreeMap<String, String>,
}
#[derive(Deserialize)]
struct Field {
    id: String,
    name: String,
    choices: Vec<[String; 4]>,
}

#[derive(Default, Serialize)]
struct Workspace {
    scanned: bool,
    partial: bool,
    broad: bool,
    markers: BTreeSet<String>,
}
fn workspace(path: &Path) -> Result<Workspace, String> {
    use std::path::Component;
    // Reject device paths, UNC, relative drive syntax and traversal before doing I/O.
    let bad = "Use a plain local directory without links or parent references.";
    for c in path.components() {
        if matches!(c, Component::ParentDir) {
            return Err(bad.into());
        }
        #[cfg(windows)]
        match c {
            Component::Prefix(p)
                if !path.is_absolute() || !matches!(p.kind(), std::path::Prefix::Disk(_)) =>
            {
                return Err(bad.into())
            }
            Component::RootDir if !path.is_absolute() => return Err(bad.into()),
            Component::Normal(n)
                if n.to_string_lossy().ends_with([' ', '.'])
                    || n.to_string_lossy().contains(':') =>
            {
                return Err(bad.into())
            }
            _ => {}
        }
    }
    let path = std::env::current_dir().map_err(|_| bad)?.join(path);
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        #[link(name = "kernel32")]
        extern "system" {
            fn GetDriveTypeW(root: *const u16) -> u32;
        }
        let root = path.ancestors().last().ok_or(bad)?;
        let drive: Vec<u16> = root.as_os_str().encode_wide().chain(Some(0)).collect();
        // SAFETY: NUL-terminated drive root, kept alive throughout this call.
        if !matches!(unsafe { GetDriveTypeW(drive.as_ptr()) }, 2 | 3 | 6) {
            return Err(bad.into());
        }
    }
    if !access::plain(&path) || !path.is_dir() {
        return Err(bad.into());
    }
    let canonical = path.canonicalize().map_err(|_| bad)?;
    let broad = canonical.parent().is_none()
        || ["USERPROFILE", "HOME"]
            .iter()
            .filter_map(std::env::var_os)
            .filter_map(|p| PathBuf::from(p).canonicalize().ok())
            .any(|home| {
                home.ancestors()
                    .any(|p| p.as_os_str().eq_ignore_ascii_case(canonical.as_os_str()))
            });
    if broad {
        return Ok(Workspace {
            broad: true,
            ..Default::default()
        });
    }
    let mut a = access::Access::default();
    a.scan(&path);
    Ok(Workspace {
        scanned: a.scanned,
        partial: a.partial,
        broad: false,
        markers: a.markers,
    })
}

// The dashboard supplies an inventory identity only. Resolve the path locally.
pub(crate) fn check(raw: &[u8], inventory: &crate::worktrees::trace::Collector) -> Value {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Selection {
        repo: String,
        branch: String,
        rev: String,
    }
    static SCAN: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let Ok(_scan) = SCAN.try_lock() else {
        return json!({"error":"Another check is running. Retry shortly."});
    };
    let Ok(s) = serde_json::from_slice::<Selection>(raw) else {
        return json!({"error":"Select one known worktree."});
    };
    let Some(path) = inventory.preflight_path(&s.repo, &s.branch, &s.rev) else {
        return json!({"error":"Refresh worktrees and reselect the checkout."});
    };
    match workspace(&path) {
        Ok(w) => json!(w),
        Err(e) => json!({"error":e}),
    }
}

#[derive(Serialize)]
struct Finding<'a> {
    code: &'a str,
    field: String,
    level: &'a str,
    message: &'a str,
}
fn evaluate(
    policy: &Policy,
    task: &Task,
    proposed: &BTreeMap<String, String>,
    w: &Workspace,
    source: &str,
    stale: bool,
) -> Value {
    let mut issues = vec![];
    let check = |code: &'static str, field: &str| {
        let (level, message) = &policy.checks[code];
        Finding {
            code,
            field: field.to_owned(),
            level,
            message,
        }
    };
    for field in &policy.fields {
        let id = &field.id;
        let value = &proposed[id];
        if value == &task.target[id] {
            continue;
        }
        if let Some([_, _, level, message]) = field.choices.iter().find(|c| &c[0] == value) {
            issues.push(Finding {
                code: "scope",
                field: id.to_owned(),
                level,
                message,
            });
        } else {
            issues.push(check("unknown", id))
        }
    }
    if w.broad {
        issues.push(check("broad", ""))
    }
    if !w.markers.is_empty() {
        issues.push(check("markers", ""))
    }
    if proposed["read"] == "none" && matches!(proposed["write"].as_str(), "workspace" | "machine") {
        issues.push(check("no_read", ""))
    }
    if !w.broad && (w.partial || proposed["read"] != "none" || proposed["write"] != "none") {
        if !w.scanned {
            issues.push(check("missing", ""))
        } else if w.partial {
            issues.push(check("partial", ""))
        }
    }
    if stale {
        issues.push(check("stale", ""))
    }
    if source == "reported" {
        issues.push(check("reported", ""))
    }
    if source == "observed" {
        issues.push(check("observed", ""))
    }
    issues.sort_by_key(|i| i.level != "hold");
    let decision = issues.first().map_or("match", |i| i.level);
    json!({"schema":policy.version,"task":task.id,"name":task.name,"decision":decision,"source":source,
        "proposed":proposed,"recommended":task.target,"workspace":w,"findings":issues})
}

// Match the capabilities of the embedded Pi adapter to the same policy shown in preflight.
pub(crate) fn local_review_allowed() -> bool {
    let Ok(p) = serde_json::from_str::<Policy>(include_str!("policy.json")) else {
        return false;
    };
    let Some(task) = p.tasks.iter().find(|t| t.id == "diagnostics") else {
        return false;
    };
    let scope = BTreeMap::from(
        [
            ("read", "none"),
            ("write", "none"),
            ("network", "restricted"),
            ("admin", "no"),
            ("secrets", "none"),
        ]
        .map(|(k, v)| (k.to_owned(), v.to_owned())),
    );
    task.target == scope
        && p.fields.iter().all(|f| scope.contains_key(&f.id))
        && evaluate(&p, task, &scope, &Workspace::default(), "proposal", false)["decision"]
            == "match"
}

fn assess(
    args: &[String],
    lookup: impl FnOnce() -> Result<Value, String>,
) -> Result<Value, String> {
    let policy: Policy =
        serde_json::from_str(include_str!("policy.json")).map_err(|_| "Invalid policy")?;
    let mut options = BTreeMap::new();
    let mut it = args.iter();
    while let Some(k) = it.next() {
        let key = k.strip_prefix("--").ok_or(USAGE)?;
        if !matches!(key, "gate" | "json" | "workspace" | "agent" | "task")
            && !policy.fields.iter().any(|f| f.id == key)
        {
            return Err(USAGE.into());
        }
        let val = if matches!(key, "gate" | "json") {
            ""
        } else {
            it.next()
                .filter(|s| !s.trim().is_empty() && !s.starts_with("--"))
                .ok_or(USAGE)?
                .as_str()
        };
        if options.insert(key, val).is_some() {
            return Err("Duplicate option".into());
        }
    }
    let task = policy
        .tasks
        .iter()
        .find(|t| options.get("task") == Some(&t.id.as_str()))
        .ok_or(USAGE)?;
    let mut source = "proposal";
    let mut stale = false;
    let mut proposed = BTreeMap::new();
    let mut w = Workspace::default();
    if let Some(id) = options.get("agent") {
        if options.contains_key("workspace")
            || policy
                .fields
                .iter()
                .any(|f| options.contains_key(f.id.as_str()))
        {
            return Err("Use --agent by itself or provide a separate proposal.".into());
        }
        let registry = lookup()?;
        let mut matches = registry["agents"]
            .as_array()
            .ok_or("Registry unavailable")?
            .iter()
            .filter(|a| {
                ["id", "key"]
                    .iter()
                    .any(|k| a[*k].as_str().is_some_and(|v| v.eq_ignore_ascii_case(id)))
            });
        let a = matches
            .next()
            .ok_or("No such agent. Check stq agent list.")?;
        if matches.next().is_some() {
            return Err("Multiple matches. Use the unique key from stq agent list --json.".into());
        }
        source = if a["source"] == "observed" {
            "observed"
        } else {
            "reported"
        };
        stale = !matches!(a["health"].as_str(), Some("fresh" | "observed"));
        let access = &a["access"];
        w.broad = access["drive_root"] == true;
        w.scanned = access["scanned"] == true;
        w.partial = access["partial"] == true;
        w.markers = serde_json::from_value(access["markers"].clone()).unwrap_or_default();
        let injected = w.markers.remove("Injected secret");
        for field in &policy.fields {
            let value = if field.id == "secrets" && injected {
                "broad"
            } else {
                access[&field.id]
                    .as_str()
                    .filter(|s| field.choices.iter().any(|c| c[0] == *s))
                    .unwrap_or("unknown")
            };
            proposed.insert(field.id.clone(), value.to_string());
        }
    } else {
        for field in &policy.fields {
            let value = options.get(field.id.as_str()).copied().unwrap_or("unknown");
            if value != "unknown" && !field.choices.iter().any(|c| c[0] == value) {
                return Err(format!(
                    "Invalid {}. See stq agent preflight --help.",
                    field.name
                ));
            }
            proposed.insert(field.id.clone(), value.to_string());
        }
        if let Some(path) = options.get("workspace") {
            w = workspace(Path::new(path))?
        }
    }
    Ok(evaluate(&policy, task, &proposed, &w, source, stale))
}

pub(super) fn cli(args: &[String]) -> Result<(), String> {
    if args == ["--help"] {
        println!("{USAGE}");
        return Ok(());
    }
    let report = assess(args, || {
        let raw = crate::dashboard::get("/api/agents")?;
        serde_json::from_str(&raw).map_err(|_| "Start the STQueue collector first.".into())
    })?;
    if args.iter().any(|s| s == "--json") {
        println!("{report}")
    } else {
        println!(
            "{}  /  {}  /  {}",
            report["decision"].as_str().unwrap().to_uppercase(),
            report["name"].as_str().unwrap(),
            report["source"].as_str().unwrap()
        );
        println!("{:12} {:15} Task target", "Permission", "Proposed");
        for key in ["read", "write", "network", "admin", "secrets"] {
            println!(
                "{:12} {:15} {}",
                key,
                report["proposed"][key].as_str().unwrap(),
                report["recommended"][key].as_str().unwrap()
            )
        }
        for marker in report["workspace"]["markers"].as_array().unwrap() {
            println!("Possible exposure · {}", marker.as_str().unwrap())
        }
        for i in report["findings"].as_array().unwrap() {
            let field = i["field"].as_str().unwrap();
            println!(
                "- {}{}",
                if field.is_empty() {
                    String::new()
                } else {
                    format!("{field} · ")
                },
                i["message"].as_str().unwrap()
            )
        }
        println!("Comparison only. Verify actual runtime settings before launch.");
    }
    if args.iter().any(|s| s == "--gate") && report["decision"] != "match" {
        return Err("Preflight needs attention.".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn args(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }
    fn offline(a: &[String]) -> Result<Value, String> {
        assess(a, || {
            panic!("offline proposals cannot request registry data")
        })
    }
    const EXACT:&str="--task edit --read workspace --write workspace --network restricted --admin no --secrets none";
    #[test]
    fn preset_targets_and_every_difference() {
        let p: Policy = serde_json::from_str(include_str!("policy.json")).unwrap();
        let clean = Workspace {
            scanned: true,
            ..Default::default()
        };
        assert_eq!(p.tasks.len(), 5);
        for t in &p.tasks {
            assert_eq!(
                evaluate(&p, t, &t.target, &clean, "proposal", false)["decision"],
                "match"
            );
            for f in &p.fields {
                let mut proposal = t.target.clone();
                assert!(f.choices.iter().any(|c| c[0] == proposal[&f.id]));
                for [v, _, level, _] in &f.choices {
                    if v == &t.target[&f.id] {
                        continue;
                    }
                    proposal.insert(f.id.clone(), v.clone());
                    let r = evaluate(&p, t, &proposal, &clean, "proposal", false);
                    assert_eq!(r["decision"], *level);
                    assert_eq!(r["findings"][0]["field"], f.id);
                }
            }
        }
    }
    #[test]
    fn missing_and_partial_evidence_do_not_pass() {
        assert_eq!(offline(&args(EXACT)).unwrap()["decision"], "review");
        assert_eq!(
            offline(&args("--task review --gate")).unwrap()["decision"],
            "review"
        );
        assert_eq!(
            offline(&args(
                "--task ci --read none --write none --network scoped --admin no --secrets scoped"
            ))
            .unwrap()["decision"],
            "match"
        );
        assert_eq!(
            offline(&args("--task review --admin yes --write machine")).unwrap()["decision"],
            "hold"
        );
        let p: Policy = serde_json::from_str(include_str!("policy.json")).unwrap();
        let t = &p.tasks[0];
        let partial = Workspace {
            scanned: true,
            partial: true,
            ..Default::default()
        };
        assert_eq!(
            evaluate(&p, t, &t.target, &partial, "proposal", false)["decision"],
            "review"
        );
    }
    #[test]
    fn workspace_reports_categories_only_and_skips_samples() {
        let folder = std::env::temp_dir().join(format!(
            "stq-review-test-{}-{}",
            std::process::id(),
            crate::model::now()
        ));
        std::fs::create_dir(&folder).unwrap();
        let mut a = args(EXACT);
        a.push("--workspace".into());
        a.push(folder.display().to_string());
        let sample = folder.join(".env.example");
        let marker = folder.join(".env.private");
        std::fs::write(&sample, []).unwrap();
        assert_eq!(offline(&a).unwrap()["decision"], "match");
        std::fs::write(&marker, "synthetic-canary").unwrap();
        let r = offline(&a).unwrap();
        std::fs::remove_file(sample).unwrap();
        std::fs::remove_file(marker).unwrap();
        std::fs::remove_dir(&folder).unwrap();
        assert_eq!(r["decision"], "hold");
        assert_eq!(r["workspace"]["markers"], json!(["Environment file"]));
        for word in ["stq-review-test", ".env.private", "synthetic-canary"] {
            assert!(!r.to_string().contains(word))
        }
    }
    #[test]
    fn snapshots_stay_advisory_and_cannot_be_overridden() {
        let lookup = || {
            Ok(
                json!({"agents":[{"id":"CI","key":"one","health":"stale","source":"reported","access":{
            "read":"workspace","write":"workspace","network":"restricted","admin":"no","scanned":true,"markers":[]}}]}),
            )
        };
        let a = args("--agent ci --task edit");
        let result = assess(&a, lookup).unwrap();
        assert_eq!(result["decision"], "review");
        for reason in ["stale", "reported", "unknown"] {
            assert!(result["findings"]
                .as_array()
                .unwrap()
                .iter()
                .any(|x| x["code"] == reason))
        }
        let observed=assess(&a,||Ok(json!({"agents":[{"id":"ci","source":"observed","health":"observed","access":{
            "read":"machine","write":"machine","drive_root":true,"markers":["Credential configuration"]}}]}))).unwrap();
        assert_eq!(observed["decision"], "hold");
        assert_eq!(observed["workspace"]["broad"], true);
        assert!(assess(&a, || Ok(json!({"agents":[{"id":"ci"},{"key":"CI"}]}))).is_err());
        for invalid in [
            "--task bad",
            "--task edit --admin yes --admin no",
            "--task review --secrets value",
            "--task edit --agent CI --write none",
            "--agent CI --task edit --workspace .",
            "--task ci --gate --gate",
        ] {
            assert!(offline(&args(invalid)).is_err())
        }
    }
    #[test]
    fn desktop_scan_requires_inventory_identity() {
        let c = crate::worktrees::trace::Collector::default();
        for raw in [
            r#"{"repo":"x/y","branch":"main","rev":"abc","path":"."}"#,
            r#"{"repo":"x/y","branch":"main","rev":"abc"}"#,
        ] {
            assert!(check(raw.as_bytes(), &c)["error"].is_string());
        }
    }
    #[cfg(windows)]
    #[test]
    fn broad_roots_are_held_without_traversal() {
        for invalid in [
            r"\\server\share",
            r"\\?\C:\",
            r"C:folder",
            r"..\project",
            r"\root",
        ] {
            assert!(workspace(Path::new(invalid)).is_err())
        }
        let drive = std::env::current_dir().unwrap();
        let w = workspace(drive.ancestors().last().unwrap()).unwrap();
        assert!(w.broad && !w.scanned);
    }
}
