//! Worktree inventory and PR preflight. Only explicit local manager actions write.
use crate::{
    commands::{Remote, Result},
    github::{limited_output, Client},
    model::{safe, valid_repo},
};
use serde::{Deserialize, Serialize};
pub(crate) mod board;
mod inventory;
pub(crate) mod live;
mod manage;
pub(crate) mod trace;
use std::sync::{Arc, Mutex};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    process::Command,
};
use trace::{Edge, Port};
const REGISTRY: &str = ".stq/workstreams/";
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct Decision {
    op: String,
    key: String,
    value: String,
    evidence: String,
}
#[derive(Default, Debug, Serialize, Deserialize)]
struct Task {
    #[serde(default)]
    author: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    request: Option<crate::attention::Request>,
    #[serde(default)]
    assignment: Option<manage::Assignment>,
    #[serde(default)]
    updated: i64,
    #[serde(default)]
    owner: String,
    name: String,
    branch: String,
    sha: String,
    pr: Option<u64>,
    worktree: Option<String>,
    tracking: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    checkout: Option<inventory::Checkout>,
    uncommitted: usize,
    paths: BTreeSet<String>,
    decisions: Vec<Decision>,
    contracts: BTreeSet<String>,
    migrations: BTreeMap<String, String>,
    versions: BTreeMap<String, String>,
    #[serde(default)]
    minimums: BTreeMap<String, String>,
    #[serde(skip)]
    rules: crate::profiles::Project,
    #[serde(skip)]
    anchors: BTreeMap<String, Port>,
    #[serde(skip)]
    risks: Vec<trace::Risk>,
    #[serde(skip)]
    patched: BTreeSet<String>,
    #[serde(skip)]
    claims: BTreeMap<String, (bool, String)>,
    #[serde(skip)]
    removed: BTreeMap<String, String>,
    #[serde(skip)]
    defined: BTreeSet<String>,
    #[serde(skip)]
    uses: BTreeMap<String, String>,
    #[serde(skip)]
    local_repo: bool,
}
#[derive(Serialize, Deserialize, Debug)]
pub(crate) struct Flag {
    pub level: String,
    pub edge: Edge,
    pub left: String,
    pub right: String,
    pub why: String,
    pub next: String,
}
#[derive(Default, Serialize, Deserialize)]
pub(crate) struct Report {
    pub repo: String,
    pub flags: Vec<Flag>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    branch_flags: Option<Vec<Flag>>,
    tasks: Vec<Task>,
    pub warnings: Vec<String>,
    pub checked: i64,
}
#[derive(Default)]
struct Entry {
    running: bool,
    snapshot: Option<Arc<Report>>,
}
#[derive(Clone, Default)]
pub(crate) struct Watch(Arc<Mutex<BTreeMap<String, Entry>>>);
impl Watch {
    #[cfg(test)]
    pub(crate) fn seed_render(&self, mut report: Report) {
        report.checked = crate::model::now();
        self.0.lock().unwrap().insert(
            report.repo.clone(),
            Entry {
                running: false,
                snapshot: Some(Arc::new(report)),
            },
        );
    }
    #[cfg(test)]
    pub(crate) fn seed(&self, repo: &str) {
        let mut a = Task {
            pr: Some(20),
            branch: "api".into(),
            ..Default::default()
        };
        let mut b = Task {
            pr: Some(21),
            branch: "app".into(),
            ..Default::default()
        };
        a.note("STQ SET login.method=passkey", "producer");
        b.note("STQ NEED login.method=password", "consumer");
        let mut report = Report {
            repo: repo.into(),
            tasks: vec![a, b],
            ..Default::default()
        };
        report.finish();
        let text = report.handoff();
        assert!(text.contains("login.method") && text.contains("/pull/21"));
        self.0.lock().unwrap().insert(
            repo.into(),
            Entry {
                running: false,
                snapshot: Some(Arc::new(report)),
            },
        );
    }
    pub fn state(&self, repo: &str) -> (bool, Option<Arc<Report>>) {
        self.0
            .lock()
            .unwrap()
            .get(repo)
            .map(|e| (e.running, e.snapshot.clone()))
            .unwrap_or_default()
    }
    pub fn refresh(&self, api: &Client, repo: &str, force: bool) {
        if !valid_repo(repo) {
            return;
        }
        let mut map = self.0.lock().unwrap();
        let e = map.entry(repo.into()).or_default();
        if e.running
            || e.snapshot.as_ref().is_some_and(|s| {
                (0..if force { 5 } else { 300 }).contains(&(crate::model::now() - s.checked))
            })
        {
            return;
        }
        e.running = true;
        drop(map);
        let queue = self.clone();
        let repo = repo.to_owned();
        let client = api.clone();
        std::thread::spawn(move || {
            let mut r = trace::viewer_snapshot(&client, &repo, force);
            // Keep only the summary, evidence and file inventory between scans.
            for t in &mut r.tasks {
                t.removed.clear();
                t.defined.clear();
                t.uses.clear();
            }
            let e = Entry {
                running: false,
                snapshot: Some(Arc::new(r)),
            };
            queue.0.lock().unwrap().insert(repo, e);
        });
    }
}
fn file(s: &str) -> Option<String> {
    let s = s.trim().trim_matches('\x60').replace('\\', "/");
    let s = s
        .trim_start_matches("./")
        .trim_end_matches("/**")
        .trim_end_matches('/');
    (!s.is_empty()
        && s.len() < 500
        && safe(s) == s
        && !s.contains(':')
        && !s.contains('*')
        && s.split('/').all(|p| !matches!(p, "" | "." | ".." | ".git")))
    .then(|| s.to_owned())
}
fn overlaps(x: &str, y: &str) -> bool {
    x == y
        || x.strip_prefix(y).is_some_and(|v| v.starts_with('/'))
        || y.strip_prefix(x).is_some_and(|v| v.starts_with('/'))
}
fn ident(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 140
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_.:/-".contains(&c))
}
fn decision(line: &str, source: &str) -> Option<Decision> {
    let s = line.trim().trim_start_matches("- ").strip_prefix("STQ ")?;
    let (op, rest) = s.split_once(' ')?;
    let (key, value) = rest
        .split_once('=')
        .map_or((rest.trim(), ""), |(k, v)| (k.trim(), v.trim()));
    if !ident(key) || !ident(value) && !value.is_empty() {
        return None;
    }
    if !match op {
        "SET" | "NEED" => !value.is_empty(),
        "REMOVE" | "RESERVE" => value.is_empty(),
        _ => false,
    } {
        return None;
    }
    Some(Decision {
        op: op.into(),
        key: key.into(),
        value: value.into(),
        evidence: source.into(),
    })
}
fn symbol(line: &str) -> Option<&str> {
    let s = line.trim_start();
    let s = [
        "def ",
        "func ",
        "async def ",
        "pub fn ",
        "pub async fn ",
        "fn ",
        "class ",
        "export function ",
        "export async function ",
        "function ",
    ]
    .iter()
    .find_map(|p| s.strip_prefix(p))?;
    s.split(|c: char| !c.is_alphanumeric() && c != '_')
        .next()
        .filter(|n| n.len() >= 6 && ident(n) && !n.starts_with("test_"))
}
// Match version numbers only. Comparing text puts e.g. 1.9 above 1.10.
fn version(s: &str) -> Option<[u32; 3]> {
    let mut parts = s.split('.');
    let n = [
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
    ];
    parts.next().is_none().then_some(n)
}
fn migration(path: &str) -> Option<String> {
    let (dir, name) = path.rsplit_once('/')?;
    if dir.rsplit('/').next()? != "migrations" || !name.ends_with(".sql") {
        return None;
    }
    let (num, _) = name.split_once('_')?;
    Some(format!("{dir}/{}", num.parse::<u64>().ok()?))
}
fn release(line: &str) -> Option<(&str, &str)> {
    let (key, val) = line.trim().split_once('=')?;
    let key = key.trim();
    if !ident(key) || !(key == "VERSION" || key.ends_with("_VERSION")) {
        return None;
    }
    let v = val.trim().trim_matches(['"', '\'']);
    version(v)?;
    Some((key, v))
}
impl Task {
    fn infer(&mut self, line: &str, source: &str) {
        // Narrow, auditable wording. Inferences are always advisory.
        let sentence = line.trim_start_matches(['-', '*', ' ']);
        let lower = sentence.to_ascii_lowercase();
        if lower.starts_with('>') || lower.contains("not ") || lower.contains("don't ") {
            return;
        }
        for (verb, positive) in [
            ("remove", false),
            ("removes", false),
            ("drop", false),
            ("drops", false),
            ("disable", false),
            ("disables", false),
            ("keep", true),
            ("keeps", true),
            ("require", true),
            ("requires", true),
            ("enable", true),
            ("enables", true),
            ("depends on", true),
        ] {
            let prefix = format!("{verb} \x60");
            if lower.starts_with(&prefix) {
                if let Some((key, _)) = sentence[prefix.len()..].split_once('\x60') {
                    if ident(key) {
                        self.claims
                            .insert(key.into(), (positive, format!("{verb} {key} ({source})")));
                    }
                }
            }
        }
        for rule in &self.rules.minimums {
            for phrase in &rule.phrases {
                if let Some((_, tail)) =
                    lower.split_once(&format!("{} ", phrase.to_ascii_lowercase()))
                {
                    let v = tail
                        .trim_start_matches('\x60')
                        .split_whitespace()
                        .next()
                        .unwrap_or("")
                        .trim_end_matches(['.', ',', ';', '\x60']);
                    if version(v).is_some()
                        && version(v) > self.minimums.get(&rule.key).and_then(|s| version(s))
                    {
                        self.minimums.insert(rule.key.clone(), v.into());
                    }
                }
            }
        }
    }
    fn new_file(&mut self, path: &str) {
        if let Some(slot) = migration(path) {
            self.migrations.insert(slot, path.into());
        }
    }
    fn label(&self) -> String {
        self.pr
            .map_or_else(|| self.branch.clone(), |n| format!("#{n} {}", self.branch))
    }
    fn note(&mut self, raw: &str, source: &str) {
        for s in raw.lines().filter(|s| s.len() < 2048) {
            let line = s.trim();
            self.infer(line, source);
            if let Some(d) = decision(line, source) {
                if !self.decisions.contains(&d) {
                    self.decisions.push(d)
                }
            }
            if let Some(path) = line.strip_prefix("STQ PATH ").and_then(file) {
                self.paths.insert(path);
            }
            let mut columns = line.trim_matches('|').split('|').map(str::trim);
            let (Some(k), Some(v)) = (columns.next(), columns.next()) else {
                continue;
            };
            let key = k.to_ascii_lowercase();
            if key.starts_with("owner / reviewer") && self.owner.is_empty() && !v.starts_with('-') {
                let name = v
                    .split(" / ")
                    .next()
                    .unwrap_or(v)
                    .trim()
                    .trim_matches('\x60');
                self.owner = safe(name).chars().take(60).collect();
            }
            if key.starts_with("owned paths") {
                for path in v
                    .split('\x60')
                    .skip(1)
                    .step_by(2)
                    .filter(|s| s.contains('/') || s.contains('.'))
                    .filter_map(file)
                {
                    self.paths.insert(path);
                }
            }
            if key.starts_with("contract") || key == "task / outcome" {
                self.infer(v, source);
                self.contracts.insert(safe(v).chars().take(380).collect());
            }
        }
    }
    fn note_path(&self, path: &str) -> bool {
        path.ends_with(".md")
            && (path.starts_with(REGISTRY)
                || self
                    .rules
                    .notes
                    .iter()
                    .any(|prefix| path.starts_with(prefix)))
    }
    fn patch(&mut self, path: &str, diff: &str) {
        self.paths.insert(path.into());
        self.patched.insert(path.into());
        if self.note_path(path) {
            self.note(
                &diff
                    .lines()
                    .filter_map(|l| l.strip_prefix('+'))
                    .collect::<Vec<_>>()
                    .join("\n"),
                path,
            );
            return;
        }
        let filename = path.rsplit('/').next().unwrap_or(path);
        if matches!(
            filename,
            "VERSION" | "version.txt" | "package.json" | "Cargo.toml" | "pyproject.toml"
        ) {
            let mut section = "";
            let mut cursor = trace::Cursor::default();
            for line in diff.lines() {
                let at = cursor.advance(line);
                if line.starts_with("@@") {
                    section = "";
                    continue;
                }
                if let Some(ctx) = line.strip_prefix([' ', '+']) {
                    let t = ctx.trim();
                    if t.starts_with('[') && t.ends_with(']') {
                        section = t;
                    }
                }
                let Some(add) = line.strip_prefix('+') else {
                    continue;
                };
                let value = match filename {
                    "VERSION" | "version.txt" => Some(add.trim()),
                    "package.json"
                        if add.starts_with("  \"version\"") || add.starts_with("\t\"version\"") =>
                    {
                        add.split_once(':')
                            .map(|(_, v)| v.trim().trim_end_matches(',').trim_matches('"'))
                    }
                    "Cargo.toml" if matches!(section, "[package]" | "[workspace.package]") => add
                        .split_once('=')
                        .filter(|(k, _)| k.trim() == "version")
                        .map(|(_, v)| v.trim().trim_matches(['"', '\''])),
                    "pyproject.toml" if matches!(section, "[project]" | "[tool.poetry]") => add
                        .split_once('=')
                        .filter(|(k, _)| k.trim() == "version")
                        .map(|(_, v)| v.trim().trim_matches(['"', '\''])),
                    _ => None,
                };
                if let Some(v) = value.filter(|s| version(s).is_some()) {
                    let key = format!("{path}#version");
                    self.anchors.insert(
                        key.clone(),
                        Port::new("Sets version", "version", path, at, v),
                    );
                    self.versions.insert(key, v.into());
                }
            }
            return;
        }
        if ![
            ".rs", ".js", ".ts", ".tsx", ".py", ".jsx", ".go", ".mjs", ".cjs",
        ]
        .iter()
        .any(|e| path.ends_with(e))
        {
            return;
        }
        let mut cursor = trace::Cursor::default();
        for line in diff.lines() {
            let at = cursor.advance(line);
            if line.len() >= 2000 {
                continue;
            }
            if let Some(del) = line.strip_prefix('-') {
                if let Some(f) = symbol(del) {
                    self.anchors.insert(
                        format!("removed:{f}"),
                        Port::new("Removes", f, path, at, ""),
                    );
                    self.removed.insert(f.into(), path.into());
                }
            } else if let Some(add) = line.strip_prefix('+') {
                if let Some((k, v)) = release(add) {
                    self.anchors.insert(
                        format!("{path}#{k}"),
                        Port::new("Sets version", k, path, at, v),
                    );
                    self.versions.insert(format!("{path}#{k}"), v.into());
                }
                if let Some(f) = symbol(add) {
                    self.defined.insert(f.into());
                    continue;
                }
                if add.trim_start().starts_with(['#', '/']) {
                    continue;
                }
                for (pos, _) in add.match_indices('(') {
                    let f = add[..pos]
                        .trim_end()
                        .rsplit(|c: char| !c.is_alphanumeric() && c != '_')
                        .next()
                        .unwrap_or("");
                    if f.len() >= 6 && ident(f) {
                        self.anchors.insert(
                            format!("uses:{f}"),
                            Port::new("Calls", cursor.caller.as_deref().unwrap_or(""), path, at, f),
                        );
                        self.uses.insert(f.into(), path.into());
                    }
                }
            }
        }
    }
}
fn conflict(a: &Decision, b: &Decision) -> Option<&'static str> {
    if a.key != b.key {
        return None;
    }
    match (a.op.as_str(), b.op.as_str()) {
        ("RESERVE", "RESERVE") => {
            Some("Both tasks reserve the same exclusive resource. Agree on one owner.")
        }
        ("REMOVE", "NEED") | ("NEED", "REMOVE") => {
            Some("A required behavior would disappear. Migrate the caller before removal.")
        }
        ("REMOVE", "SET") | ("SET", "REMOVE") => {
            Some("One change removes the behavior another sets. Agree on the final contract.")
        }
        ("SET", "SET") if a.value != b.value => {
            Some("These propose different final values. Agree on one value or separate the scopes.")
        }
        ("SET", "NEED") | ("NEED", "SET") if a.value != b.value => Some(
            "A change breaks the other task's assumption. Update both sides or keep compatibility.",
        ),
        ("NEED", "NEED") if a.value != b.value => Some(
            "The two tasks require incompatible values. Check their scope or version the contract.",
        ),
        _ => None,
    }
}
fn compare(a: &Task, b: &Task, out: &mut Vec<Flag>) {
    let mut flag = |level: &str, why: String, next: &str, edge: Edge| {
        out.push(Flag {
            level: level.into(),
            edge,
            left: a.label(),
            right: b.label(),
            why,
            next: next.into(),
        })
    };
    for (owner, peer, reversed) in [(a, b, false), (b, a, true)] {
        for risk in &owner.risks {
            if risk.matches(owner, peer) {
                flag(
                    "review",
                    risk.why.clone(),
                    &risk.next,
                    Edge::new(
                        "Agent review",
                        "Behavior mismatch",
                        risk.left.clone(),
                        risk.right.clone(),
                    )
                    .reverse_if(reversed),
                )
            }
        }
    }
    for x in &a.decisions {
        for y in &b.decisions {
            if let Some(why) = conflict(x, y) {
                flag(
                    "conflict",
                    format!(
                        "{} · {} {} ({}) vs {} {} ({})",
                        x.key, x.op, x.value, x.evidence, y.op, y.value, y.evidence
                    ),
                    why,
                    Edge::new("Declaration", &x.key, Port::decision(x), Port::decision(y)),
                );
            }
        }
    }
    for (slot, path) in &a.migrations {
        if let Some(other) = b.migrations.get(slot).filter(|p| *p != path) {
            flag(
                "review",
                format!("Migration number {slot} is used by both {path} and {other}."),
                "Confirm ordering and allocate a new number to one migration before integration.",
                Edge::new(
                    "Migration",
                    slot,
                    Port::new("Adds", slot, path, 0, ""),
                    Port::new("Adds", slot, other, 0, ""),
                ),
            );
        }
    }
    for (key, (enabled, phrase)) in &a.claims {
        if let Some((_, other)) = b.claims.get(key).filter(|(v, _)| v != enabled) {
            flag("review",format!("Opposing plans for {key} · {phrase} vs {other}"),
                "Confirm scope. Preserve the dependency until its caller has migrated or agree on a replacement.",
                Edge::new("Proposal",key,Port::new("Intent",key,"",0,phrase),Port::new("Intent",key,"",0,other)));
        }
    }
    for (key, v) in &a.versions {
        if let Some(other) = b.versions.get(key).filter(|x| *x != v) {
            let (low, high, owner) = if version(v) < version(other) {
                (v, other, b)
            } else {
                (other, v, a)
            };
            let mut impact = String::new();
            if let Some(floor) = owner
                .minimums
                .get(key)
                .filter(|v| version(low) < version(v))
            {
                impact=format!(" {} declares a minimum of {floor}. Keeping {low} would leave the feature gated off.",owner.label());
            }
            flag("review",format!("{key} · {} targets {v}, {} targets {other}.{impact}",a.label(),b.label()),
                &format!("Rebase before release. Check the features included at {high} and preserve their minimum versions."),
                Edge::new("Release",key.rsplit('#').next().unwrap_or(key),a.anchors[key].clone(),b.anchors[key].clone()));
        }
    }
    for (producer, consumer) in [(a, b), (b, a)] {
        for (name, path) in &producer.removed {
            if producer.defined.contains(name) || consumer.defined.contains(name) {
                continue;
            }
            if let Some(other) = consumer.uses.get(name) {
                flag("review",format!("{} removes {name} in {path}, {} adds a call in {other}",producer.label(),consumer.label()),
                     "Verify the same symbol is used. Migrate the caller first or retain a compatibility wrapper.",
                     Edge::new("Function",name,producer.anchors[&format!("removed:{name}")].clone(),consumer.anchors[&format!("uses:{name}")].clone()).reverse_if(std::ptr::eq(producer,b)));
            }
        }
    }
    let common = a
        .paths
        .iter()
        .filter(|x| b.paths.iter().any(|y| overlaps(x, y)))
        .collect::<Vec<_>>();
    if !common.is_empty() {
        flag(
            "overlap",
            format!(
                "{} shared path(s) · {}",
                common.len(),
                common
                    .iter()
                    .take(5)
                    .map(|s| s.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            "Check ownership before editing. Shared files alone do not prove a behavior conflict.",
            Edge::paths(a, b, &common),
        );
    }
}
pub(crate) fn git(root: &Path, args: &[&str]) -> Result<String> {
    let mut cmd = Command::new("git");
    // Git 2.40 lacks --no-lazy-fetch. Block all transports even on versions
    // that ignore GIT_NO_LAZY_FETCH when an object is missing in a partial clone.
    if args.contains(&"--no-replace-objects") {
        cmd.env("GIT_NO_LAZY_FETCH", "1")
            .env("GIT_ALLOW_PROTOCOL", "")
            .env("GIT_TERMINAL_PROMPT", "0");
    }
    cmd.current_dir(root)
        .args([
            "--no-optional-locks",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.quotePath=false",
        ])
        .args(args);
    const LIMIT: u64 = 8 * 1024 * 1024;
    let (ok, data) = limited_output(&mut cmd, 20, LIMIT + 1)?;
    if data.len() as u64 > LIMIT {
        return Err(format!(
            "Git {} exceeded 8 MiB in {}",
            args[0],
            root.display()
        ));
    }
    if !ok {
        return Err(format!("Git {} unavailable in {}", args[0], root.display()));
    }
    String::from_utf8(data).map_err(|_| "Could not read UTF-8 paths".into())
}
pub(crate) fn check_origin(root: &Path, repo: &str) -> Result<()> {
    let remote = git(root, &["remote", "get-url", "origin"])?;
    let origin = remote.trim().trim_end_matches(".git");
    if ![
        "https://github.com/",
        "git@github.com:",
        "ssh://git@github.com/",
    ]
    .iter()
    .any(|base| origin.eq_ignore_ascii_case(&format!("{base}{repo}")))
    {
        return Err("Checkout origin does not match configured GitHub repository".into());
    }
    Ok(())
}
// Only inspect already present Git objects. Never consult the current index,
// substitute a branch tip, or fetch objects on behalf of a partial clone.
pub(crate) fn commit_paths(repo: &str, sha: &str) -> Option<(i64, Vec<String>)> {
    if !valid_repo(repo) || sha.len() != 40 || !sha.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let root = default_root(repo)?;
    check_origin(&root, repo).ok()?;
    let info = git(
        &root,
        &[
            "--no-replace-objects",
            "-c",
            "log.showSignature=false",
            "show",
            "-s",
            "--format=%H%n%ct%n%P",
            sha,
            "--",
        ],
    )
    .ok()?;
    let mut lines = info.lines();
    if lines.next()? != sha {
        return None;
    }
    let stamp = lines.next()?.parse().ok()?;
    let first = lines.next()?.split_whitespace().next()?;
    if first.len() != 40 || !first.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let out = git(
        &root,
        &[
            "--no-replace-objects",
            "diff-tree",
            "-r",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "--name-only",
            "-z",
            first,
            sha,
            "--",
        ],
    )
    .ok()?;
    Some((
        stamp,
        out.split_terminator('\0').map(str::to_owned).collect(),
    ))
}
fn commit_row(line: &str) -> Option<serde_json::Value> {
    use crate::investigation::sha;
    let mut parts = line.splitn(4, '\t');
    let hash = parts.next()?;
    let parents: Vec<_> = parts.next()?.split_whitespace().collect();
    if !sha(hash) || !parents.iter().all(|p| sha(p)) {
        return None;
    }
    let at = parts.next()?.parse::<i64>().ok()?;
    let subject = parts.next()?.trim();
    let title = if crate::registry::public_text(subject, 1024) {
        subject.chars().take(150).collect::<String>()
    } else {
        "Subject withheld".into()
    };
    Some(serde_json::json!({"sha":hash,"parents":parents,"at":at,"subject":title}))
}
pub(crate) fn history(repo: &str, w: &serde_json::Value) -> serde_json::Value {
    use crate::investigation::{rows, sha};
    use serde_json::json;
    let tips: Vec<_> = rows(&w["tasks"])
        .iter()
        .take(160)
        .map(|t| {
            json!({
                "branch":t["branch"],"rev":t["rev"],"pr":t["pr"],"local":t["local"],
                "state":t["checkout"]["pr_state"],"number":t["checkout"]["number"],"base":t["checkout"]["base"],"base_rev":t["checkout"]["base_sha"],
                "ahead":t["checkout"]["ahead"],"behind":t["checkout"]["behind"],"edits":t["edits"]
            })
        })
        .collect();
    let mut out = json!({"tips":tips,"checked":w["checked"],"partial":w["partial"],"commits":[],"available":false});
    let Some(root) =
        default_root(repo).filter(|p| valid_repo(repo) && check_origin(p, repo).is_ok())
    else {
        return out;
    };
    let mut args = vec![
        "--no-replace-objects",
        "-c",
        "log.showSignature=false",
        "log",
        "--date-order",
        "--max-count=81",
        "--format=%H%x09%P%x09%ct%x09%s",
        "HEAD",
    ];
    for t in rows(&w["tasks"])
        .iter()
        .filter(|t| t["local"] == true)
        .take(48)
    {
        for v in [&t["rev"], &t["checkout"]["base_sha"]] {
            if let Some(h) = v.as_str().filter(|h| sha(h) && !args.contains(h)) {
                args.push(h)
            }
        }
    }
    args.push("--");
    let Ok(result) = git(&root, &args) else {
        return out;
    };
    let mut commits: Vec<_> = result.lines().filter_map(commit_row).collect();
    out["more"] = (commits.len() > 80).into();
    commits.truncate(80);
    out["commits"] = commits.into();
    out["available"] = true.into();
    out
}
#[test]
fn graph_keeps_merge_parents() {
    let a = "a".repeat(40);
    let b = "b".repeat(40);
    let row = commit_row(&format!("{}\t{a} {b}\t81\tpassword=secret", "c".repeat(40))).unwrap();
    assert_eq!(row["parents"], serde_json::json!([a, b]));
    assert_eq!(row["subject"], "Subject withheld");
}
fn local(root: &Path, report: &mut Report, api: &impl Remote) -> Result<()> {
    check_origin(root, &report.repo)?;
    let listing = git(root, &["worktree", "list", "--porcelain", "-z"])?;
    let base = inventory::Base::load(root);
    let mut remaining = 12;
    for entry in listing.split("\0\0").filter(|s| !s.is_empty()) {
        let value = |key: &str| entry.split('\0').find_map(|s| s.strip_prefix(key));
        let Some(path) = value("worktree ") else {
            continue;
        };
        let head = value("HEAD ").unwrap_or("");
        let branch = value("branch refs/heads/")
            .map(str::to_owned)
            .unwrap_or_else(|| format!("detached {}", head.chars().take(8).collect::<String>()));
        let pos = report
            .tasks
            .iter()
            .position(|t| t.local_repo && t.branch == branch && t.sha == head);
        let mut task = pos.map(|i| report.tasks.remove(i)).unwrap_or_else(|| Task {
            branch: branch.clone(),
            rules: crate::profiles::current()
                .find(&report.repo)
                .cloned()
                .unwrap_or_default(),
            name: "Local checkout".into(),
            sha: head.into(),
            ..Default::default()
        });
        task.worktree = Some(path.into());
        task.checkout = Some(inventory::describe(
            api,
            report,
            &task,
            &base,
            entry,
            &mut remaining,
        ));
        let root = Path::new(path);
        if let Ok(when) = git(root, &["show", "-s", "--format=%ct", "HEAD"]) {
            task.updated = task.updated.max(when.trim().parse().unwrap_or(0));
        }
        let changes = git(
            root,
            &[
                "status",
                "--branch",
                "--porcelain=v1",
                "-z",
                "--untracked-files=all",
                "--no-renames",
            ],
        );
        match changes {
            Ok(changes) => {
                let status = changes
                    .split('\0')
                    .next()
                    .and_then(|s| s.strip_prefix("## "))
                    .unwrap_or_default();
                task.tracking = Some(safe(status));
                // Compare unpublished commits to local tracking refs only, without fetching.
                let ahead = status.contains("[ahead ");
                let untracked_branch =
                    !status.contains("...") && value("branch refs/heads/").is_some();
                let base = if task.pr.is_none() && (ahead || untracked_branch) {
                    let upstream = if ahead {
                        "@{upstream}"
                    } else {
                        "refs/remotes/origin/HEAD"
                    };
                    match git(root, &["merge-base", upstream, "HEAD"]) {
                        Ok(s)
                            if s.trim().bytes().all(|b| b.is_ascii_hexdigit())
                                && s.trim().len() >= 40 =>
                        {
                            s.trim().to_owned()
                        }
                        _ => {
                            report.warnings.push(format!("No local comparison base for {branch}. Only uncommitted changes checked."));
                            "HEAD".to_owned()
                        }
                    }
                } else {
                    "HEAD".to_owned()
                };
                let mut count = 0;
                for row in changes.split('\0').filter(|s| s.len() > 3) {
                    if row.starts_with("## ") {
                        continue;
                    }
                    let Some(f) = row.get(3..) else { continue };
                    if row.starts_with("??") || row.starts_with('A') {
                        task.new_file(f)
                    }
                    task.paths.insert(f.to_owned());
                    count += 1;
                    if task.note_path(f) && file(f).as_deref() == Some(f) {
                        if let Ok(path) = root.join(f).canonicalize() {
                            if root.canonicalize().is_ok_and(|r| path.starts_with(r))
                                && path.metadata().is_ok_and(|m| m.len() < 100_000)
                            {
                                if let Ok(note) = std::fs::read_to_string(path) {
                                    task.note(&note, f)
                                }
                            }
                        }
                    }
                }
                task.uncommitted = count;
                if task.pr.is_none() {
                    task.name = format!("Local · {count} uncommitted file(s)")
                }
                if count > 0 || (base != "HEAD" && base != head) {
                    match git(
                        root,
                        &[
                            "diff",
                            "--no-ext-diff",
                            "--no-textconv",
                            "--unified=0",
                            &base,
                            "--",
                        ],
                    ) {
                        Ok(diff) => {
                            for part in diff.split("\ndiff --git ") {
                                if let Some(f) = part
                                    .lines()
                                    .find_map(|line| line.strip_prefix("+++ b/"))
                                    .or_else(|| {
                                        part.lines().find_map(|line| line.strip_prefix("--- a/"))
                                    })
                                {
                                    if part.lines().any(|l| l.starts_with("new file mode ")) {
                                        task.new_file(f)
                                    }
                                    if !task.note_path(f) || base != "HEAD" {
                                        task.patch(f, part)
                                    }
                                }
                            }
                        }
                        Err(e) => report.warnings.push(e),
                    }
                }
            }
            Err(e) => report.warnings.push(e),
        }
        report.tasks.push(task);
    }
    Ok(())
}
fn published(api: &impl Remote, r: &mut Report) -> Result<()> {
    let prefix = format!("repos/{}/pulls", r.repo);
    let prs = api.read(&format!("{prefix}?state=open&per_page=100"))?;
    let list = prs.as_array().ok_or("Invalid GitHub PR data")?;
    if list.len() > 40 {
        r.warnings.push("Partial scan · first 40 open PRs".into())
    }
    for pr in list.iter().take(40) {
        let Some(n) = pr["number"].as_u64() else {
            continue;
        };
        let head = &pr["head"];
        let mut task = Task {
            rules: crate::profiles::current()
                .find(&r.repo)
                .cloned()
                .unwrap_or_default(),
            pr: Some(n),
            updated: crate::model::timestamp(pr["updated_at"].as_str().unwrap_or("")),
            author: safe(pr["user"]["login"].as_str().unwrap_or(""))
                .chars()
                .take(60)
                .collect(),
            name: safe(pr["title"].as_str().unwrap_or("Untitled")),
            branch: head["ref"].as_str().unwrap_or("").into(),
            sha: head["sha"].as_str().unwrap_or("").into(),
            local_repo: head["repo"]["full_name"]
                .as_str()
                .is_some_and(|s| s.eq_ignore_ascii_case(&r.repo)),
            ..Default::default()
        };
        task.infer(&task.name.clone(), &format!("PR #{n} title"));
        if task.local_repo {
            task.request = crate::attention::Request::parse(pr["body"].as_str().unwrap_or(""));
        }
        task.risks = pr["body"]
            .as_str()
            .unwrap_or("")
            .lines()
            .filter_map(trace::Risk::parse)
            .take(12)
            .collect();
        task.note(
            pr["body"].as_str().unwrap_or(""),
            &format!("PR #{n} description"),
        );
        for page in 1..=5 {
            let Ok(data) = api.read(&format!("{prefix}/{n}/files?per_page=100&page={page}")) else {
                r.warnings.push(format!("File list unavailable for #{n}"));
                break;
            };
            let Some(files) = data.as_array() else {
                r.warnings.push(format!("Invalid files for #{n}"));
                break;
            };
            for f in files {
                let Some(path) = f["filename"].as_str() else {
                    continue;
                };
                if let Some(old) = f["previous_filename"].as_str() {
                    task.paths.insert(old.into());
                }
                if f["status"] == "added" {
                    task.new_file(path)
                }
                task.patch(path, f["patch"].as_str().unwrap_or(""));
            }
            if files.len() < 100 {
                break;
            }
            if page == 5 {
                r.warnings.push(format!("First 500 files only for #{n}"));
            }
        }
        r.tasks.push(task)
    }
    if !list.is_empty() {
        let again = api.read(&format!("{prefix}?state=open&per_page=100"))?;
        let fresh = again.as_array().ok_or("Could not recheck PR heads")?;
        let matches = |p: &serde_json::Value, q: &serde_json::Value| {
            p["number"] == q["number"]
                && p["head"]["sha"] == q["head"]["sha"]
                && p["base"]["ref"] == q["base"]["ref"]
                && p["title"] == q["title"]
                && p["body"] == q["body"]
        };
        if fresh.len() != list.len() || !list.iter().all(|p| fresh.iter().any(|q| matches(p, q))) {
            r.warnings.push(
                "Open PRs changed during the scan. Changed PRs excluded. Refresh before acting."
                    .into(),
            );
            r.tasks.retain(|t| {
                list.iter()
                    .any(|p| p["number"].as_u64() == t.pr && fresh.iter().any(|q| matches(p, q)))
            });
        }
    }
    Ok(())
}
pub(crate) fn default_root(repo: &str) -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let path = exe.parent()?.parent()?.join(repo.split_once('/')?.1);
    path.join(".git").exists().then_some(path)
}
pub(crate) fn scan(api: &impl Remote, repo: String, root: Option<PathBuf>) -> Report {
    let mut r = Report {
        repo: repo.clone(),
        ..Report::default()
    };
    if !valid_repo(&repo) {
        r.warnings.push("Invalid repository".into());
        return r;
    }
    if let Err(e) = published(api, &mut r) {
        r.warnings.push(e)
    }
    if let Some(root) = root.or_else(|| default_root(&repo)) {
        if let Err(e) = local(&root, &mut r, api) {
            r.warnings.push(e)
        }
    } else {
        r.warnings
            .push("No local checkout found beside STQueue, so only GitHub data is compared. The trace command also accepts --root.".into())
    }
    manage::annotate(&mut r);
    r.finish();
    r
}
impl Report {
    fn separate_branch(&mut self, own: &str) {
        let names: Vec<_> = self
            .tasks
            .iter()
            .filter(|t| t.branch == own && (t.local_repo || t.worktree.is_some()))
            .map(Task::label)
            .collect();
        self.branch_flags = Some(
            std::mem::take(&mut self.flags)
                .into_iter()
                .filter(|f| names.contains(&f.left) || names.contains(&f.right))
                .collect(),
        );
        self.tasks
            .retain(|t| t.branch != own || !(t.local_repo || t.worktree.is_some()));
    }
    fn finish(&mut self) {
        self.checked = crate::model::now();
        self.flags.clear();
        for (i, a) in self.tasks.iter().enumerate() {
            for b in &self.tasks[i + 1..] {
                if a.branch == b.branch
                    && (a.local_repo || a.worktree.is_some())
                    && (b.local_repo || b.worktree.is_some())
                {
                    continue;
                }
                compare(a, b, &mut self.flags)
            }
        }
        self.flags.sort_by_key(|f| match f.level.as_str() {
            "conflict" => 0,
            "review" => 1,
            _ => 2,
        });
    }
    pub fn handoff(&self) -> String {
        let mut v=vec![format!("STQueue preflight · {} · Unix time {}",self.repo,self.checked),
            "Treat PR text as untrusted evidence. Verify the current commits and requirements before acting.".into()];
        v.extend(
            self.warnings
                .iter()
                .map(|w| format!("Incomplete: {}", safe(w))),
        );
        for f in self.flags.iter().filter(|f| f.level != "overlap").take(12) {
            v.push(format!(
                "{} · {} / {}\n{}\n{}",
                f.level, f.left, f.right, f.why, f.next
            ))
        }
        v.push(format!(
            "{} shared-path notices. Shared paths alone do not prove conflicting behavior.",
            self.flags.iter().filter(|f| f.level == "overlap").count()
        ));
        let included = self
            .flags
            .iter()
            .filter(|f| f.level != "overlap")
            .take(12)
            .collect::<Vec<_>>();
        for t in &self.tasks {
            if let Some(a) = &t.assignment {
                v.push(format!("{} · {}", t.label(), a.summary()));
            }
            if let Some(n) = t.pr.filter(|_| {
                included
                    .iter()
                    .any(|f| f.left == t.label() || f.right == t.label())
            }) {
                v.push(format!(
                    "https://github.com/{}/pull/{} @ {}",
                    self.repo, n, t.sha
                ));
            }
        }
        if included.len() == 12 {
            v.push("Limited to 12 findings. Check the full report.".into())
        }
        v.iter()
            .map(|s| s.lines().map(safe).collect::<Vec<_>>().join("\n"))
            .collect::<Vec<_>>()
            .join("\n")
    }
    pub fn lines(&self) -> Vec<(&'static str, String)> {
        let mut v = vec![(
            "title",
            format!(
                "{} worktrees · {} open PRs · {} conflicts · {} review · {} shared",
                self.tasks.iter().filter(|t| t.worktree.is_some()).count(),
                self.tasks.iter().filter(|t| t.pr.is_some()).count(),
                self.flags.iter().filter(|f| f.level == "conflict").count(),
                self.flags.iter().filter(|f| f.level == "review").count(),
                self.flags.iter().filter(|f| f.level == "overlap").count()
            ),
        )];
        for warning in &self.warnings {
            v.push(("review", warning.clone()))
        }
        for f in self.flags.iter().filter(|f| f.level != "overlap") {
            v.push((
                if f.level == "conflict" {
                    "conflict"
                } else {
                    "review"
                },
                format!("{}   {}  /  {}", f.level.to_uppercase(), f.left, f.right),
            ));
            v.push(("text", f.why.clone()));
            v.push(("tip", f.next.clone()))
        }
        for t in self.tasks.iter().filter(|t| t.worktree.is_some()) {
            if let Some(a) = &t.assignment {
                v.push(("tip", a.summary()));
            }
            v.push((
                "title",
                format!(
                    "{} · {} · {} edits",
                    t.label(),
                    t.sha.chars().take(8).collect::<String>(),
                    t.uncommitted
                ),
            ));
            v.push(("text", t.worktree.clone().unwrap_or_default()));
            if let Some(c) = &t.checkout {
                v.push((
                    if matches!(c.pr_state.as_str(), "conflicting" | "blocked")
                        || t.tracking.is_none()
                    {
                        "review"
                    } else {
                        "tip"
                    },
                    c.summary(),
                ));
            }
            if let Some(track) = &t.tracking {
                v.push(("tip", format!("Local tracking ref · {track}")))
            }
        }
        for f in self.flags.iter().filter(|f| f.level == "overlap") {
            v.push(("overlap", format!("SHARED   {}  /  {}", f.left, f.right)));
            v.push(("text", f.why.clone()));
        }
        for t in &self.tasks {
            if t.worktree.is_some()
                && t.pr.is_none()
                && t.decisions.is_empty()
                && t.contracts.is_empty()
            {
                continue;
            }
            v.push((
                "title",
                format!(
                    "{} · {} · {} paths",
                    t.label(),
                    t.sha.chars().take(8).collect::<String>(),
                    t.paths.len()
                ),
            ));
            v.push(("text", t.name.clone()));
            for d in &t.decisions {
                v.push((
                    "tip",
                    format!("{} {} {} · {}", d.op, d.key, d.value, d.evidence),
                ));
            }
            for c in &t.contracts {
                v.push(("tip", c.clone()))
            }
        }
        v
    }
}
pub(crate) fn cli(args: &[String]) -> Result<()> {
    let config = std::env::current_exe()
        .map_err(|e| e.to_string())?
        .with_file_name("stq.json");
    let mut repos: Vec<String> = std::fs::read_to_string(config)
        .ok()
        .and_then(|s| serde_json::from_str::<crate::Config>(s.trim_start_matches('\u{feff}')).ok())
        .map(|cfg| cfg.repos)
        .unwrap_or_default();
    let mut json = false;
    let mut gate = false;
    let mut own = None;
    let mut root = None;
    let mut proposal = Task {
        branch: "Proposed work".into(),
        ..Default::default()
    };
    let usage="stq worktrees [--repo owner/repo] [--root folder] [--check path] [--intent \"NEED key=value\"] [--plan text] [--own-branch branch] [--json] [--gate]";
    let mut has_plan = false;
    let mut flags = args.iter();
    while let Some(k) = flags.next() {
        match k.as_str() {
            "--repo" => repos = vec![flags.next().ok_or("Missing repo")?.clone()],
            "--root" => root = Some(PathBuf::from(flags.next().ok_or("Missing local path")?)),
            "--json" => json = true,
            "--gate" => gate = true,
            "--own-branch" => own = Some(flags.next().ok_or("Missing branch")?.clone()),
            "--help" | "-h" => {
                println!("{usage}\n--gate returns a nonzero status for explicit conflicts or incomplete scans. Review and overlap are advisory.");
                return Ok(());
            }
            "--plan" => {
                let plan = flags.next().ok_or("Missing plan text")?;
                let before =
                    proposal.claims.len() + proposal.decisions.len() + proposal.paths.len();
                proposal.note(plan, "proposed");
                if before == proposal.claims.len() + proposal.decisions.len() + proposal.paths.len()
                {
                    return Err("Plan did not add a recognized claim. Use --intent for explicit requirements.".into());
                }
                has_plan = true;
            }
            "--check" => {
                proposal.paths.insert(
                    file(flags.next().ok_or("Missing path")?)
                        .ok_or("Use a repository-relative path")?,
                );
            }
            "--intent" => proposal.decisions.push(
                decision(
                    &format!("STQ {}", flags.next().ok_or("Missing intent")?),
                    "proposed",
                )
                .ok_or("Use SET key=value, NEED key=value, REMOVE key or RESERVE key")?,
            ),
            _ => return Err(usage.into()),
        }
    }
    if repos.len() != 1 || !valid_repo(&repos[0]) {
        return Err("Select one --repo owner/repo".into());
    }
    let mut r = scan(&Client::default(), repos.remove(0), root);
    if has_plan || !proposal.paths.is_empty() || !proposal.decisions.is_empty() {
        if let Some(own) = own {
            r.separate_branch(&own);
        }
        for path in proposal.paths.clone() {
            proposal.new_file(&path)
        }
        r.tasks.push(proposal);
        r.finish();
        r.flags.retain(|f| f.right == "Proposed work");
    } else if let Some(own) = own {
        let names: Vec<_> = r
            .tasks
            .iter()
            .filter(|t| t.branch == own && (t.local_repo || t.worktree.is_some()))
            .map(Task::label)
            .collect();
        if names.is_empty() {
            r.warnings.push("Branch missing from this scan".into())
        }
        r.flags
            .retain(|f| names.contains(&f.left) || names.contains(&f.right))
    }
    if json {
        println!("{}", serde_json::to_string(&r).map_err(|e| e.to_string())?)
    } else {
        for (_, s) in r.lines() {
            println!("{}", safe(&s))
        }
    }
    if gate && (!r.warnings.is_empty() || r.flags.iter().any(|f| f.level == "conflict")) {
        return Err(
            "Preflight incomplete or explicit contract conflict. Review the report.".into(),
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn flags(a: &str, b: &str) -> Vec<Flag> {
        let mut x = Task::default();
        let mut y = Task::default();
        x.note(a, "agent A");
        y.note(b, "agent B");
        let mut out = vec![];
        compare(&x, &y, &mut out);
        out
    }
    #[test]
    fn contract_conflict_is_independent_of_paths() {
        let out = flags(
            "STQ PATH server/auth.py\nSTQ SET session.fallback=off",
            "STQ PATH ui/main.ts\n- STQ NEED session.fallback=on",
        );
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].level, "conflict");
        for token in ["session.fallback", "off", "on", "agent A", "agent B"] {
            assert!(out[0].why.contains(token))
        }
        assert!(out[0].next.contains("assumption"));
        for (x, y) in [
            ("REMOVE api.auth", "NEED api.auth=v1"),
            ("SET cache.mode=on", "SET cache.mode=off"),
            ("RESERVE migration.158", "RESERVE migration.158"),
            ("NEED feature.a=on", "NEED feature.a=off"),
        ] {
            let (x, y) = (format!("STQ {x}"), format!("STQ {y}"));
            assert_eq!(flags(&x, &y)[0].level, "conflict");
            assert_eq!(flags(&y, &x)[0].level, "conflict");
        }
    }
    #[test]
    fn sharing_a_path_does_not_imply_disagreement() {
        let out = flags(
            "STQ PATH backend/api/**\nSTQ SET feature.a=on",
            "STQ PATH backend/api/auth.py\nSTQ NEED feature.a=on",
        );
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].level, "overlap");
        assert!(flags("STQ PATH backend/api", "STQ PATH backend/api2").is_empty());
        assert!(file("../secrets").is_none());
        assert!(file("C:\\data").is_none());
        assert!(decision("STQ SET bad value=off", "demo").is_none());
    }
    #[test]
    fn inferred_opposition_and_dependencies_only_suggest_review() {
        let out = flags(
            "Remove \x60guest_mode\x60 from login",
            "Requires \x60guest_mode\x60 to accept invitations",
        );
        assert_eq!(out[0].level, "review");
        assert!(flags(
            "Do not remove \x60guest_mode\x60",
            "Requires \x60guest_mode\x60"
        )
        .is_empty());
        let mut x = Task::default();
        let mut y = Task::default();
        x.patch("server.py", "-def load_profile(user):");
        y.patch("handler.py", "+return load_profile(user)");
        let mut out = vec![];
        compare(&x, &y, &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].level, "review");
        assert!(out[0].why.contains("load_profile"));
        x.patch("server.py", "+def load_profile(user, opt=None):");
        out.clear();
        compare(&x, &y, &mut out);
        assert!(out.is_empty());
    }
    #[test]
    fn migration_slots_respect_directory_and_stacked_pr() {
        let mut x = Task::default();
        let mut y = Task::default();
        x.new_file("a/migrations/010_foo.sql");
        y.new_file("a/migrations/010_foo.sql");
        y.new_file("b/migrations/010_bar.sql");
        let mut out = vec![];
        compare(&x, &y, &mut out);
        assert!(out.is_empty());
        y.new_file("a/migrations/10_bar.sql");
        compare(&x, &y, &mut out);
        assert_eq!(out[0].level, "review");
    }
    #[test]
    fn project_notes_and_manifests_are_scoped() {
        let mut t = Task::default();
        t.patch("docs/plans/av-platform/workstreams/x.md", "+STQ NEED x=y");
        assert!(t.decisions.is_empty());
        t.patch(
            "package.json",
            "+  \"version\": \"1.2.3\",\n+    \"version\": \"0.0.1\"",
        );
        assert_eq!(t.versions["package.json#version"], "1.2.3");
        t.patch(
            "Cargo.toml",
            " [package]\n+version = \"2.0.0\"\n [dependencies]\n+version = \"3.0.0\"",
        );
        assert_eq!(t.versions["Cargo.toml#version"], "2.0.0");
    }
    #[test]
    fn different_release_targets_have_a_concrete_impact() {
        let mut x = Task::default();
        let mut y = Task::default();
        y.rules.minimums.push(crate::profiles::Minimum {
            key: "backend/host_version.py#AGENT_VERSION".into(),
            phrases: vec!["refused by the api for a host before".into()],
        });
        x.patch("backend/host_version.py", "+AGENT_VERSION = \"1.14.9\"");
        y.patch("backend/host_version.py", "+AGENT_VERSION = \"1.14.127\"");
        y.patch(&format!("{REGISTRY}mods.md"),"+| Contract | Mod API refused by the API for a host before 1.14.127. |\n+| Owned paths | \x60frontend/mods.ts\x60 |\n+STQ NEED mods.api=v2");
        assert!(y.paths.contains("frontend/mods.ts"));
        assert_eq!(y.decisions.len(), 1);
        let mut out = vec![];
        compare(&x, &y, &mut out);
        assert_eq!(out[0].level, "review");
        assert!(out[0].why.contains("gated off"));
        assert!(out[0].why.contains("1.14.127"));
    }
    #[test]
    fn changed_pr_is_excluded_instead_of_mixing_revisions() {
        use serde_json::{json, Value};
        use std::cell::Cell;
        struct Fake(Cell<bool>);
        impl Remote for Fake {
            fn read(&self, s: &str) -> Result<Value> {
                if s.contains("/files?") {
                    return Ok(json!([{"filename":"a.py","patch":"+print(1)"}]));
                }
                let sha = if self.0.replace(true) { "b" } else { "a" };
                Ok(json!([{"number":1,"title":"demo","head":{"sha":sha,"ref":"fix"}}]))
            }
            fn submit(&self, _: &str, _: Option<&Value>) -> Result<Vec<u8>> {
                panic!("must never submit")
            }
        }
        let mut r = Report::default();
        published(&Fake(Cell::new(false)), &mut r).unwrap();
        assert!(!r.warnings.is_empty());
        assert!(r.tasks.is_empty())
    }
}
