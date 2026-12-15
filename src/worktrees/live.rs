//! Opt-in local Codex activity. The wire format contains only fixed labels,
//! times, status counts, and the linked branch and PR. Never forward a tool body.
use super::*;
use crate::model::{now, timestamp};
use serde_json::{json, Value};
use std::{
    fs::File,
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    thread,
    time::Duration,
};
const WINDOW: u64 = 4 * 1024 * 1024;
const MAX_EVENT: usize = 768 * 1024;

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Link {
    repo: String,
    branch: String,
    pr: u64,
    thread: String,
    day: String,
    #[serde(default)]
    approval_seen: i64,
}
fn valid_thread(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, c)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                c == b'-'
            } else {
                c.is_ascii_hexdigit()
            }
        })
}
fn valid_day(s: &str) -> bool {
    s.len() == 10
        && s.bytes().enumerate().all(|(i, c)| {
            if matches!(i, 4 | 7) {
                c == b'-'
            } else {
                c.is_ascii_digit()
            }
        })
}
fn ordinary(p: &Path) -> bool {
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
}
fn session(link: &Link) -> Option<PathBuf> {
    if !valid_thread(&link.thread) || !valid_day(&link.day) {
        return None;
    }
    let mut dir = PathBuf::from(std::env::var_os("USERPROFILE")?);
    for part in [".codex", "sessions"]
        .into_iter()
        .chain(link.day.split('-'))
    {
        dir.push(part);
        if !ordinary(&dir) {
            return None;
        }
    }
    let suffix = format!("-{}.jsonl", link.thread);
    let prefix = format!("rollout-{}T", link.day);
    let mut files = dir.read_dir().ok()?.flatten().filter(|f| {
        let name = f.file_name();
        let n = name.to_string_lossy();
        n.starts_with(&prefix) && n.ends_with(&suffix) && ordinary(&f.path()) && f.path().is_file()
    });
    let file = files.next()?.path();
    files.next().is_none().then_some(file)
}
fn checkout(link: &Link) -> Option<PathBuf> {
    let root = default_root(&link.repo)?;
    check_origin(&root, &link.repo).ok()?;
    let list = git(&root, &["worktree", "list", "--porcelain", "-z"]).ok()?;
    let branch = format!("branch refs/heads/{}", link.branch);
    let mut entries = list
        .split("\0\0")
        .filter(|e| e.split('\0').any(|s| s == branch));
    let path = PathBuf::from(
        entries
            .next()?
            .split('\0')
            .next()?
            .strip_prefix("worktree ")?,
    );
    (entries.next().is_none()
        && path.is_absolute()
        && ordinary(&path)
        && path.join(".git").is_file())
    .then_some(path)
}
#[derive(Debug, Clone, Serialize, PartialEq)]
struct Event {
    at: i64,
    label: &'static str,
    kind: &'static str,
}
fn classify(cmd: &str) -> &'static str {
    let s = cmd.to_ascii_lowercase();
    for (parts, label) in [
        (&["git push"][..], "Push branch"),
        (
            &["git merge ", "git rebase ", "git cherry-pick "],
            "Integrate changes",
        ),
        (&["git commit "], "Commit changes"),
        (
            &["check_repin", "capture_setup_frames", "repin_", "rehash"],
            "Check host fixtures",
        ),
        (
            &[
                "pytest",
                "cargo test",
                "node --test",
                "npm test",
                "unittest",
            ],
            "Run tests",
        ),
        (
            &["cargo build", "cargo check", "npm run build", "tsc --"],
            "Build or typecheck",
        ),
        (&["clippy", "eslint", "ruff check"], "Check code quality"),
        (
            &["agent_preflight", "review_handoffs"],
            "Check agent handoffs",
        ),
        (&["gh run ", "gh pr checks"], "Check CI"),
        (&["git fetch", "git pull"], "Fetch branch updates"),
        (&["gh pr ", "gh api "], "Check GitHub"),
        (
            &["git status", "git rev-parse", "git worktree list"],
            "Check checkout",
        ),
        (&["git diff", "git log", "git show"], "Inspect changes"),
        (
            &["set-content", "apply_patch", "write_text", "writealltext"],
            "Edit files",
        ),
        (&["get-content", "select-string", "rg "], "Inspect files"),
    ] {
        if parts.iter().any(|p| s.contains(p)) {
            return label;
        }
    }
    "Local command"
}
fn normalize(s: &str) -> String {
    s.trim_start_matches("file:///")
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_ascii_lowercase()
}
fn event(line: &[u8], root: &Path) -> Option<Event> {
    // Only project explicit lifecycle events. Ignore response items and reasoning.
    if !std::str::from_utf8(line).ok()?.contains("\"event_msg\"") {
        return None;
    }
    let v: Value = serde_json::from_slice(line).ok()?;
    if v["type"] != "event_msg" {
        return None;
    }
    let at = timestamp(v["timestamp"].as_str()?);
    if at <= 0 {
        return None;
    }
    let p = &v["payload"];
    let typ = p["type"].as_str()?;
    let (label, kind) = match typ {
        "task_started" => ("Task started", "start"),
        "task_complete" => ("Turn completed", "done"),
        "turn_aborted" | "task_aborted" => ("Turn stopped", "stopped"),
        "item_started" | "item_completed" | "exec_command_begin" | "exec_command_end"
        | "patch_apply_end" => {
            let item = if typ.starts_with("item_") {
                &p["item"]
            } else {
                p
            };
            let started = matches!(typ, "item_started" | "exec_command_begin");
            let outcome = if started {
                "running"
            } else if item["exit_code"].as_i64().is_some_and(|c| c != 0)
                || item["status"] == "failed"
                || item["success"] == false
            {
                "failed"
            } else {
                "finished"
            };
            match item["type"].as_str()? {
                "CommandExecution" | "exec_command_begin" | "exec_command_end" => {
                    if normalize(item["cwd"].as_str()?) != normalize(root.to_str()?) {
                        return None;
                    }
                    let label = item["command"]
                        .as_array()?
                        .iter()
                        .rev()
                        .filter_map(Value::as_str)
                        .map(classify)
                        .find(|s| *s != "Local command")
                        .unwrap_or("Local command");
                    (label, outcome)
                }
                "FileChange" | "PatchApply" | "patch_apply_end" => ("Edit files", outcome),
                "AgentMessage" if item["phase"] == "commentary" && !started => {
                    ("Progress update", "update")
                }
                _ => return None,
            }
        }
        _ => return None,
    };
    Some(Event { at, label, kind })
}

#[derive(Default)]
struct Tail {
    audit: crate::registry::access::Audit,
    offset: u64,
    skip: bool,
    events: Vec<Event>,
}
impl Tail {
    fn read(&mut self, file: &Path, root: &Path) -> std::io::Result<()> {
        if !ordinary(file) {
            return Err(std::io::Error::other("invalid source"));
        }
        let mut f = File::open(file)?;
        let end = f.metadata()?.len();
        if self.offset > end {
            *self = Self::default()
        }
        let live_root = (self.offset > 0 && end - self.offset <= WINDOW).then_some(root);
        if end - self.offset > WINDOW {
            self.offset = end - WINDOW;
            self.skip = true
        }
        if end == self.offset {
            return Ok(());
        }
        f.seek(SeekFrom::Start(self.offset))?;
        let mut lines = BufReader::new(f.take(end - self.offset));
        let mut bytes = Vec::new();
        loop {
            bytes.clear();
            let count = lines.read_until(b'\n', &mut bytes)?;
            if count == 0 || !bytes.ends_with(b"\n") {
                break;
            }
            self.offset += count as u64;
            if std::mem::take(&mut self.skip) || count > MAX_EVENT {
                continue;
            }
            self.audit.inspect_turn(&bytes, live_root);
            if let Some(e) = event(&bytes, root) {
                if self.events.first() != Some(&e) {
                    self.audit.record(e.at, e.kind, e.label, &bytes, root);
                    self.events.insert(0, e);
                    self.events.truncate(8)
                }
            }
        }
        Ok(())
    }
}
fn changes(text: &str, branch: &str) -> Option<Value> {
    let (mut files, mut staged, mut conflicts) = (0, 0, 0);
    let mut b = None;
    let mut sha = None;
    for row in text.split('\0').filter(|s| !s.is_empty()) {
        if let Some(v) = row.strip_prefix("# branch.head ") {
            b = Some(v);
            continue;
        }
        if let Some(v) = row.strip_prefix("# branch.oid ") {
            sha = v
                .get(..8)
                .filter(|s| s.bytes().all(|c| c.is_ascii_hexdigit()));
            continue;
        }
        if row.starts_with('#') {
            continue;
        }
        if row.starts_with("u ") {
            conflicts += 1
        }
        if row.starts_with("1 ") && row.as_bytes().get(2).is_some_and(|b| *b != b'.') {
            staged += 1
        }
        files += 1;
    }
    if b != Some(branch) {
        return None;
    }
    Some(json!({"sha":sha?,"files":files,"staged":staged,"conflicts":conflicts}))
}
fn summary(l: &Link, events: &[Event], ok: bool, git: Option<Value>, t: i64) -> Value {
    let mut rows = events.to_vec();
    if l.approval_seen > 0
        && l.approval_seen <= t
        && rows
            .first()
            .is_some_and(|e| e.at < l.approval_seen && !matches!(e.kind, "done" | "stopped"))
    {
        rows.insert(
            0,
            Event {
                at: l.approval_seen,
                label: "Approval requested",
                kind: "approval",
            },
        )
    }
    json!({"repo":l.repo,"branch":l.branch,"pr":l.pr,"sampled":t,"available":ok,"events":rows,"git":git})
}
#[derive(Default)]
struct Reader {
    file: Option<PathBuf>,
    root: Option<PathBuf>,
    tail: Tail,
    git: Option<Value>,
    last: i64,
}
impl Reader {
    fn poll(&mut self, l: &Link, t: i64) -> Value {
        if t - self.last >= 8 || self.last == 0 {
            self.last = t;
            if self.root.is_none() {
                self.root = checkout(l)
            }
            self.git = self
                .root
                .as_ref()
                .filter(|p| ordinary(p) && p.join(".git").is_file())
                .and_then(|p| {
                    let status = git(
                        p,
                        &[
                            "status",
                            "--porcelain=v2",
                            "--branch",
                            "--no-renames",
                            "--untracked-files=normal",
                            "-z",
                        ],
                    )
                    .ok()?;
                    changes(&status, &l.branch)
                });
            if self.git.is_none() {
                self.root = None;
            }
            if self.file.is_none() {
                self.file = session(l)
            }
        }
        let ok = match (&self.file, &self.root) {
            (Some(f), Some(p)) => self.tail.read(f, p).is_ok(),
            _ => false,
        };
        let mut view = summary(l, &self.tail.events, ok, self.git.clone(), t);
        view["audit"] = self.tail.audit.projection(self.root.as_deref(), t);
        view
    }
}
#[derive(Default, Clone)]
pub(crate) struct Feed(Arc<Mutex<Vec<Value>>>, Arc<Mutex<Vec<Link>>>);
impl Feed {
    pub(crate) fn start(scope: crate::repositories::Scope) -> Self {
        let feed = Self::default();
        let Some(path) = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|p| p.join(".local/agent-links.json")))
        else {
            return feed;
        };
        let cache = feed.clone();
        thread::spawn(move || {
            let mut readers = BTreeMap::<String, Reader>::new();
            let mut history = crate::registry::drift::Linked::default();
            loop {
                let repos = scope.get();
                let links = std::fs::read(&path)
                    .ok()
                    .filter(|v| v.len() < 16384)
                    .and_then(|v| serde_json::from_slice::<Vec<Link>>(&v).ok())
                    .unwrap_or_default();
                let mut output = Vec::new();
                let mut verified = Vec::new();
                let mut seen = BTreeSet::new();
                for link in links.into_iter().take(8) {
                    if !repos.contains(&link.repo)
                        || !valid_repo(&link.repo)
                        || !valid_thread(&link.thread)
                        || !valid_day(&link.day)
                        || link.pr == 0
                        || link.branch.is_empty()
                    {
                        continue;
                    }
                    let key = format!(
                        "{}:{}:{}:{}:{}",
                        link.repo, link.pr, link.branch, link.day, link.thread
                    );
                    if seen.insert(key.clone()) {
                        let reader = readers.entry(key.clone()).or_default();
                        let t = now();
                        let mut view = reader.poll(&link, t);
                        history.attach(&key, &mut view, &mut reader.tail.audit, t);
                        output.push(view);
                        verified.push(link);
                    }
                }
                readers.retain(|k, _| seen.contains(k));
                *cache.0.lock().unwrap() = output;
                *cache.1.lock().unwrap() = verified;
                thread::sleep(Duration::from_secs(2));
            }
        });
        feed
    }
    pub(crate) fn snapshot(&self) -> Vec<Value> {
        let mut rows = self.with_audit();
        for row in &mut rows {
            if let Some(map) = row.as_object_mut() {
                map.remove("audit");
            }
        }
        rows
    }
    pub(crate) fn with_audit(&self) -> Vec<Value> {
        self.0.lock().unwrap().clone()
    }
    // Only decorate a copy for the loopback inbox, never the paired feed.
    pub(crate) fn desktop_links(&self, inbox: &mut Value) {
        let links = self.1.lock().unwrap();
        for v in inbox["items"].as_array_mut().into_iter().flatten() {
            let mut found = links
                .iter()
                .filter(|l| v["repo"] == l.repo && v["pr"] == l.pr && v["branch"] == l.branch);
            if let (Some(link), None) = (found.next(), found.next()) {
                v["thread"] = format!("codex://threads/{}", link.thread).into();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample() -> Link {
        Link {
            repo: "team/repo".into(),
            branch: "feature".into(),
            pr: 12,
            thread: "12345678-1234-1234-1234-123456789abc".into(),
            day: "2026-12-13".into(),
            approval_seen: 100,
        }
    }
    fn command(cwd: &str, exit_code: i32) -> Vec<u8> {
        serde_json::to_vec(&json!({"timestamp":"2026-12-13T01:49:09.100Z","type":"event_msg","payload":{"type":"item_completed","item":{"type":"CommandExecution","cwd":cwd,"status":"completed","command":["pwsh","-Command","pytest --SENSITIVE"],"aggregated_output":"NEVER_FORWARD","exit_code":exit_code}}})).unwrap()
    }
    #[test]
    fn thread_links_require_a_unique_matching_local_branch() {
        let feed = Feed::default();
        feed.1.lock().unwrap().push(sample());
        let phone = json!({"items":[{"repo":"team/repo","pr":12,"branch":"feature"},{"repo":"team/repo","pr":12,"branch":"older"}]});
        let mut pc = phone.clone();
        feed.desktop_links(&mut pc);
        assert!(pc["items"][0]["thread"].is_string());
        assert!(pc["items"][1]["thread"].is_null());
        assert!(!phone.to_string().contains("thread"));
        feed.1.lock().unwrap().push(sample());
        let mut ambiguous = phone.clone();
        feed.desktop_links(&mut ambiguous);
        assert_eq!(ambiguous, phone);
    }
    #[test]
    fn emit_fixed_labels_without_args_paths_or_output() {
        let p = Path::new("C:/work");
        let a = event(&command("file:///C:/work", 1), p).unwrap();
        assert_eq!((a.label, a.kind), ("Run tests", "failed"));
        assert!(event(&command("file:///C:/other", 0), p).is_none());
        let display = summary(&sample(), &[a], true, None, 200).to_string();
        for s in ["SENSITIVE", "NEVER_FORWARD", "C:/", "12345678", "pytest"] {
            assert!(!display.contains(s))
        }
        let private=br#"{"timestamp":"2026-12-13T01:49:09Z","type":"response_item","payload":{"type":"task_started"}}"#;
        assert!(event(private, p).is_none());
        assert!(!valid_thread("../../012345678901234567890123456789"));
        assert!(!valid_day("../x-12-13"));
    }
    #[test]
    fn partial_commands_are_read_once_after_append() {
        use std::io::Write;
        let mut key = [0u8; 8];
        getrandom::fill(&mut key).unwrap();
        let path =
            std::env::temp_dir().join(format!("stq-activity-{}.jsonl", u64::from_le_bytes(key)));
        let mut file = std::fs::OpenOptions::new()
            .create_new(true)
            .append(true)
            .open(&path)
            .unwrap();
        let row = command("file:///C:/work", 0);
        let mut t = Tail::default();
        file.write_all(&row[..30]).unwrap();
        t.read(&path, Path::new("C:/work")).unwrap();
        assert!(t.events.is_empty());
        file.write_all(&row[30..]).unwrap();
        file.write_all(b"\n").unwrap();
        for _ in 0..2 {
            t.read(&path, Path::new("C:/work")).unwrap()
        }
        drop(file);
        std::fs::remove_file(path).unwrap();
        assert_eq!(t.events.len(), 1);
        assert_eq!(t.events[0].kind, "finished");
    }
    #[test]
    fn approval_expires_on_new_activity() {
        let mut events = vec![Event {
            at: 88,
            label: "Check GitHub",
            kind: "finished",
        }];
        assert_eq!(
            summary(&sample(), &events, true, None, 103)["events"][0]["kind"],
            "approval"
        );
        events[0].at = 111;
        assert_eq!(
            summary(&sample(), &events, true, None, 114)["events"][0]["kind"],
            "finished"
        )
    }
    #[test]
    fn no_filenames_in_working_tree_stats() {
        let status="# branch.oid 123456789abc\0# branch.head feature\x001 M. hidden.rs\0u UU private.rs\0? personal.env\0";
        assert_eq!(
            changes(status, "feature").unwrap(),
            json!({"sha":"12345678","files":3,"conflicts":1,"staged":1})
        );
        assert!(changes(status, "other").is_none())
    }
}
