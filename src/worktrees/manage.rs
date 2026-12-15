//! Only accept configured repositories, server-derived destinations and pinned Git states.
use super::*;
use crate::model::now;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct Assignment {
    pub(super) agent: String,
    pub(super) intent: String,
    pub(super) paths: BTreeSet<String>,
    pub(super) at: i64,
}
impl Assignment {
    pub(super) fn summary(&self) -> String {
        format!(
            "{} · {} · {} · checked in {}",
            self.agent,
            self.intent,
            self.paths.iter().cloned().collect::<Vec<_>>().join(", "),
            self.at
        )
    }
}
fn db_error(_: rusqlite::Error) -> String {
    "Local assignment store unavailable".into()
}
fn setup(db: &Connection) -> Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS owners(repo TEXT COLLATE NOCASE,branch TEXT,path TEXT,entry TEXT NOT NULL,PRIMARY KEY(repo,branch,path))").map_err(db_error)
}
fn find(db: &Connection, repo: &str, branch: &str, path: &str) -> Result<Option<Assignment>> {
    let record: Option<String> = db
        .query_row(
            "SELECT entry FROM owners WHERE repo=? AND branch=? AND path=?",
            params![repo, branch, path],
            |r| r.get(0),
        )
        .optional()
        .map_err(db_error)?;
    record
        .map(|s| serde_json::from_str(&s).map_err(|_| "Unreadable assignment".into()))
        .transpose()
}
fn save(
    db: &Connection,
    repo: &str,
    branch: &str,
    path: &str,
    entry: Option<&Assignment>,
) -> Result<()> {
    if let Some(a) = entry {
        db.execute(
            "INSERT OR REPLACE INTO owners VALUES(?,?,?,?)",
            params![repo, branch, path, json!(a).to_string()],
        )
        .map_err(db_error)?;
    } else {
        db.execute(
            "DELETE FROM owners WHERE repo=? AND branch=? AND path=?",
            params![repo, branch, path],
        )
        .map_err(db_error)?;
    }
    Ok(())
}
pub(super) fn annotate(r: &mut Report) {
    let mut load = || -> Result<()> {
        let db = trace::open().map_err(db_error)?;
        setup(&db)?;
        for t in &mut r.tasks {
            let Some(path) = t.worktree.as_deref() else {
                continue;
            };
            if let Some(a) = find(&db, &r.repo, &t.branch, path)? {
                t.paths.extend(a.paths.iter().cloned());
                t.updated = t.updated.max(a.at);
                t.note(&a.intent, "Local assignment");
                t.assignment = Some(a);
            }
        }
        Ok(())
    };
    if let Err(e) = load() {
        r.warnings.push(e)
    }
}
#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
struct Request {
    repo: String,
    action: String,
    branch: String,
    sha: String,
    #[serde(default)]
    previous: Option<i64>,
    #[serde(default)]
    agent: String,
    #[serde(default)]
    intent: String,
    #[serde(default)]
    paths: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Confirm {
    ticket: String,
    confirm: String,
}
#[derive(PartialEq, Eq, Debug)]
struct Plan {
    path: String,
    old: Option<Assignment>,
    next: Option<Assignment>,
    message: String,
}
struct Pending {
    request: Request,
    plan: Plan,
    started: Instant,
    word: String,
}
#[derive(Default, Clone)]
pub(super) struct Manager(Arc<Mutex<BTreeMap<String, Pending>>>);
fn require(ok: bool, msg: &str) -> Result<()> {
    ok.then_some(()).ok_or_else(|| msg.to_owned())
}
fn slug(s: &str) -> bool {
    let device = s.to_ascii_uppercase();
    !matches!(device.as_str(), "CON" | "AUX" | "PRN" | "NUL")
        && !((device.starts_with("COM") || device.starts_with("LPT"))
            && device.len() == 4
            && device.as_bytes()[3].is_ascii_digit())
        && s.len() <= 64
        && s.starts_with(|c: char| c.is_ascii_alphanumeric())
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
}
fn assignment(r: &Request, at: i64) -> Result<Assignment> {
    for (val, max) in [(&r.agent, 60), (&r.intent, 260)] {
        require(
            !val.trim().is_empty()
                && val.chars().count() <= max
                && safe(val) == *val
                && !val.contains(":\\")
                && !val.contains(":/"),
            "Use a short agent and task without URLs or local paths.",
        )?;
    }
    let mut paths = BTreeSet::new();
    for raw in r.paths.lines().map(str::trim).filter(|s| !s.is_empty()) {
        let p = file(raw).ok_or("Use repository-relative files or directories, one per line.")?;
        require(
            p == raw.trim_end_matches('/')
                && !p.to_lowercase().split('/').any(|x| x == ".git")
                && paths.len() < 16,
            "Use up to 16 relative paths with forward slashes.",
        )?;
        paths.insert(p);
    }
    Ok(Assignment {
        agent: r.agent.trim().into(),
        intent: r.intent.trim().into(),
        paths,
        at,
    })
}
fn path_ok(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        path.symlink_metadata()
            .is_ok_and(|m| m.is_dir() && m.file_attributes() & 0x400 == 0)
    }
    #[cfg(not(windows))]
    {
        path.symlink_metadata()
            .is_ok_and(|m| m.is_dir() && !m.is_symlink())
    }
}
fn managed_root() -> Result<PathBuf> {
    let home = std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .ok_or("Missing Windows profile")?;
    let root = home.join(".codex").join("worktrees");
    require(
        root.is_absolute() && path_ok(&home) && path_ok(&home.join(".codex")) && path_ok(&root),
        "Check your local Codex worktrees folder. Junctions are unsupported.",
    )?;
    Ok(root)
}
fn verify_clean(path: &Path, sha: &str) -> Result<()> {
    require(
        git(path, &["rev-parse", "HEAD"])?.trim() == sha,
        "Checkout revision changed.",
    )?;
    let meta = PathBuf::from(git(path, &["rev-parse", "--absolute-git-dir"])?.trim());
    require(
        meta.is_dir()
            && ![
                "MERGE_HEAD",
                "CHERRY_PICK_HEAD",
                "REVERT_HEAD",
                "rebase-merge",
                "rebase-apply",
                "BISECT_START",
                "sequencer",
                "index.lock",
            ]
            .iter()
            .any(|p| meta.join(p).exists()),
        "Git operation in progress.",
    )?;
    require(
        !path.join(".gitmodules").exists()
            && git(path, &["ls-files", "-v", "-z"])?
                .split('\0')
                .all(|s| s.is_empty() || s.starts_with("H ")),
        "Check submodules or hidden index flags manually.",
    )?;
    require(
        git(
            path,
            &[
                "status",
                "--porcelain=v1",
                "--ignored=matching",
                "--untracked-files=all",
                "--ignore-submodules=none",
            ],
        )?
        .is_empty(),
        "Preserve local edits, untracked or ignored files before cleanup.",
    )
}
fn verify_merged(api: &impl Remote, r: &Request) -> Result<u64> {
    let (owner, _) = r.repo.split_once('/').ok_or("Invalid repository")?;
    let data = api.read(&format!(
        "repos/{}/pulls?head={}%3A{}&state=all&per_page=100",
        r.repo,
        inventory::encode(owner),
        inventory::encode(&r.branch)
    ))?;
    let list = data.as_array().ok_or("PR history unavailable")?;
    require(
        list.len() < 100 && !list.iter().any(|p| p["state"] != "closed"),
        "Open PR or incomplete PR history. Preserve this checkout.",
    )?;
    list.iter()
        .find(|p| {
            p["merged_at"].is_string()
                && p["head"]["ref"] == r.branch
                && p["head"]["sha"] == r.sha
                && p["head"]["repo"]["full_name"]
                    .as_str()
                    .is_some_and(|s| s.eq_ignore_ascii_case(&r.repo))
        })
        .and_then(|p| p["number"].as_u64())
        .ok_or_else(|| "No merged PR at this exact branch and commit.".into())
}
fn prepare(r: &Request, root: &Path, db: &Connection, api: &impl Remote, at: i64) -> Result<Plan> {
    check_origin(root, &r.repo)?;
    require(
        !r.branch.is_empty()
            && r.branch.len() <= 200
            && safe(&r.branch) == r.branch
            && r.sha.len() == 40
            && r.sha.bytes().all(|b| b.is_ascii_hexdigit()),
        "Invalid branch or revision.",
    )?;
    let base = inventory::Base::load(root);
    let repo = r.repo.split_once('/').ok_or("Unknown repository")?.1;
    if r.action == "create" {
        let (prefix, name) = r
            .branch
            .split_once('/')
            .ok_or("Use codex/name or claude/name")?;
        require(
            matches!(prefix, "codex" | "claude") && slug(name),
            "Choose codex/name or claude/name using letters, digits, - or _.",
        )?;
        require(base.sha == r.sha, "Base changed. Rescan first.")?;
        let remote = base
            .name
            .strip_prefix("origin/")
            .ok_or("Missing origin base")?;
        let data = api.read(&format!(
            "repos/{}/git/ref/heads/{}",
            r.repo,
            inventory::encode(remote)
        ))?;
        require(
            data["object"]["sha"] == r.sha,
            "Cached base is stale. Fetch origin on this PC and rescan before creating.",
        )?;
        let refs = git(
            root,
            &[
                "for-each-ref",
                "--format=%(refname)",
                "refs/heads",
                "refs/remotes/origin",
            ],
        )?;
        require(
            !refs.lines().any(|s| {
                s.to_lowercase()
                    .ends_with(&format!("/{}", r.branch.to_lowercase()))
            }),
            "Branch already exists locally or on the cached remote.",
        )?;
        let parent = managed_root()?.join(name);
        require(
            matches!(parent.try_exists(), Ok(false)),
            "Destination already exists or cannot be checked.",
        )?;
        let path = parent
            .join(repo)
            .to_str()
            .ok_or("Invalid checkout path")?
            .replace('\\', "/");
        let message = format!(
            "Create {} at {} {} in {}. No push or upstream.",
            r.branch,
            base.name,
            &r.sha[..8],
            path
        );
        return Ok(Plan {
            path,
            old: None,
            next: None,
            message,
        });
    }
    let listing = git(root, &["worktree", "list", "--porcelain", "-z"])?;
    let entries: Vec<_> = listing
        .split("\0\0")
        .filter(|s| {
            s.split('\0')
                .any(|v| v.strip_prefix("branch refs/heads/") == Some(&r.branch))
        })
        .collect();
    require(
        entries.len() == 1,
        "No unique registered checkout for this branch.",
    )?;
    let entry = entries[0];
    let path = entry
        .split('\0')
        .next()
        .and_then(|s| s.strip_prefix("worktree "))
        .ok_or("Checkout unavailable")?;
    let here = Path::new(path);
    require(
        entry
            .split('\0')
            .any(|s| s.strip_prefix("HEAD ") == Some(&r.sha))
            && path_ok(here),
        "Checkout changed or unavailable. Rescan first.",
    )?;
    let old = find(db, &r.repo, &r.branch, path)?;
    require(
        old.as_ref().map(|a| a.at) == r.previous,
        "Assignment changed. Rescan before editing it.",
    )?;
    let mut next = None;
    let message = match r.action.as_str() {
        "assign" | "handoff" => {
            require(
                old.is_some() == (r.action == "handoff"),
                "Owner changed. Refresh the dashboard first.",
            )?;
            let a = assignment(r, at)?;
            let text = format!(
                "{} → {} · {} · {} planned paths",
                old.as_ref().map_or("Unassigned", |a| &a.agent),
                a.agent,
                a.intent,
                a.paths.len()
            );
            next = Some(a);
            text
        }
        "renew" => {
            let mut a = old.clone().ok_or("No assignment to renew.")?;
            a.at = at;
            next = Some(a);
            "Record a check-in now.".into()
        }
        "release" => format!(
            "Release {}’s assignment. Files stay in place.",
            old.as_ref().ok_or("Already released.")?.agent
        ),
        "remove" => {
            require(
                old.is_none(),
                "Release this assignment after confirming the agent is finished.",
            )?;
            let parent = here.parent().ok_or("Invalid folder")?;
            require(
                !listing.starts_with(entry)
                    && base.name != format!("origin/{}", r.branch)
                    && here.join(".git").is_file()
                    && here.file_name() == Some(repo.as_ref())
                    && parent.parent() == Some(managed_root()?.as_path())
                    && path_ok(parent)
                    && !entry
                        .split('\0')
                        .any(|v| v.starts_with("locked") || v.starts_with("prunable")),
                "Cleanup is limited to unlocked, linked Codex checkouts outside the main folder.",
            )?;
            let n = verify_merged(api, r)?;
            verify_clean(here, &r.sha)?;
            format!("Remove clean checkout {path} at {} (merged #{n}). Branches stay intact. Confirm no editor or agent is using it.",&r.sha[..8])
        }
        _ => return Err("Unknown worktree action.".into()),
    };
    Ok(Plan {
        path: path.into(),
        old,
        next,
        message,
    })
}

impl Manager {
    pub(super) fn post(&self, raw: &[u8], api: &impl Remote, repos: &[String]) -> Result<Value> {
        let mut db = trace::open().map_err(db_error)?;
        self.handle(raw, api, repos, &mut db, default_root)
    }
    fn handle(
        &self,
        raw: &[u8],
        api: &impl Remote,
        repos: &[String],
        db: &mut Connection,
        lookup: impl Fn(&str) -> Option<PathBuf>,
    ) -> Result<Value> {
        let mut pending = self
            .0
            .try_lock()
            .map_err(|_| "Another worktree request is in progress.")?;
        pending.retain(|_, p| p.started.elapsed() < Duration::from_secs(120));
        setup(db)?;
        if let Ok(c) = serde_json::from_slice::<Confirm>(raw) {
            let p = pending
                .remove(&c.ticket)
                .ok_or("Review expired. Start again.")?;
            require(c.confirm == p.word, "The confirmation did not match.")?;
            let r = p.request;
            require(repos.contains(&r.repo), "Repository no longer configured.")?;
            let root = lookup(&r.repo).ok_or("Checkout unavailable")?;
            let at = p.plan.next.as_ref().map_or(0, |a| a.at);
            let plan = prepare(&r, &root, db, api, at)?;
            require(
                plan == p.plan,
                "Checkout or owner changed during review. Start again.",
            )?;
            match r.action.as_str() {
                "create" => {
                    git(
                        &root,
                        &[
                            "worktree",
                            "add",
                            "--no-track",
                            "-b",
                            &r.branch,
                            "--",
                            &plan.path,
                            &r.sha,
                        ],
                    )?;
                }
                "remove" => {
                    if git(&root, &["worktree", "remove", "--", &plan.path]).is_err() {
                        // Windows sometimes holds the last directory open even though
                        // Git has unregistered the worktree. Do not retry or force it.
                        let registered = git(&root, &["worktree", "list", "--porcelain", "-z"])?;
                        if registered
                            .split('\0')
                            .any(|v| v.strip_prefix("worktree ") == Some(&plan.path))
                        {
                            return Err(
                                "Git declined removal. Inspect the worktree and rescan.".into()
                            );
                        }
                        return Ok(json!({"done":true,"action":r.action,"branch":r.branch,
                            "warning":format!("Git unregistered the checkout but reported a cleanup error. Inspect {}.",plan.path)}));
                    }
                }
                _ => {
                    let tx = db
                        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                        .map_err(db_error)?;
                    require(
                        find(&tx, &r.repo, &r.branch, &plan.path)? == plan.old,
                        "Owner just changed.",
                    )?;
                    save(&tx, &r.repo, &r.branch, &plan.path, plan.next.as_ref())?;
                    tx.commit().map_err(db_error)?;
                }
            }
            return Ok(json!({"done":true,"action":r.action,"branch":r.branch,"path":plan.path}));
        }
        let r: Request = serde_json::from_slice(raw).map_err(|_| "Invalid worktree request.")?;
        require(
            valid_repo(&r.repo) && repos.contains(&r.repo),
            "Unknown repository.",
        )?;
        let root = lookup(&r.repo).ok_or("Checkout unavailable")?;
        let plan = prepare(&r, &root, db, api, now())?;
        require(
            pending.len() < 32,
            "Too many pending reviews. Wait two minutes.",
        )?;
        let mut key = [0u8; 16];
        getrandom::fill(&mut key).map_err(|_| "Unable to start review.")?;
        let ticket = key.iter().map(|v| format!("{v:02x}")).collect::<String>();
        let word = format!("{} {}", r.action, r.branch);
        let response = json!({"ticket":ticket,"message":plan.message,"word":word});
        pending.insert(
            ticket,
            Pending {
                request: r,
                plan,
                started: Instant::now(),
                word,
            },
        );
        Ok(response)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct History(Value);
    impl Remote for History {
        fn read(&self, _: &str) -> Result<Value> {
            Ok(self.0.clone())
        }
        fn submit(&self, _: &str, _: Option<&Value>) -> Result<Vec<u8>> {
            panic!("no remote writes")
        }
    }
    fn request() -> Request {
        Request {
            repo: "company/repo".into(),
            action: "assign".into(),
            branch: "codex/a".into(),
            sha: "a".repeat(40),
            previous: None,
            agent: "Owner".into(),
            intent: "Add a status column".into(),
            paths: "app/src\nREADME.md".into(),
        }
    }
    #[test]
    fn no_destination_escape_or_arbitrary_flags() {
        for name in [
            "",
            ".",
            "..",
            "../outside",
            "-b",
            "con",
            "NUL",
            "a/b",
            "C:\\repo",
            "repo:extra",
            "lpt2",
            "X.y",
        ] {
            assert!(!slug(name))
        }
        assert!(slug("agent_A-5"));
        assert!(slug("community-stats"));
        for path in [
            "C:\\private",
            "/etc/key",
            "../test",
            ".GIT/HEAD",
            "foo/../bar",
            "a/b//c",
        ] {
            let mut r = request();
            r.paths = path.into();
            assert!(assignment(&r, 1).is_err());
        }
        assert!(serde_json::from_value::<Request>(json!({"action":"remove","branch":"a","path":"arbitrary","sha":"b","repo":"company/repo"})).is_err());
    }
    #[test]
    fn scoped_assignment_roundtrip_and_release() {
        let db = Connection::open_in_memory().unwrap();
        setup(&db).unwrap();
        let r = request();
        let a = assignment(&r, 123).unwrap();
        save(&db, &r.repo, &r.branch, "first", Some(&a)).unwrap();
        assert_eq!(
            find(&db, &r.repo, &r.branch, "first").unwrap(),
            Some(a.clone())
        );
        assert!(find(&db, &r.repo, &r.branch, "other").unwrap().is_none());
        assert!(find(&db, "other/repo", &r.branch, "first")
            .unwrap()
            .is_none());
        let mut report = Report {
            tasks: vec![
                Task {
                    branch: r.branch.clone(),
                    paths: a.paths.clone(),
                    ..Default::default()
                },
                Task {
                    branch: "claude/other".into(),
                    paths: BTreeSet::from(["app/src/a.rs".into()]),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        report.finish();
        assert_eq!(report.flags[0].level, "overlap");
        save(&db, &r.repo, &r.branch, "first", None).unwrap();
        assert!(find(&db, &r.repo, &r.branch, "first").unwrap().is_none())
    }
    #[test]
    fn cleanup_requires_exact_merged_head_and_no_open_pr() {
        let r = request();
        let p = json!({"state":"closed","merged_at":"yesterday","number":1,"head":{"ref":r.branch,"repo":{"full_name":r.repo},"sha":r.sha}});
        assert_eq!(verify_merged(&History(json!([p])), &r), Ok(1));
        assert!(verify_merged(&History(json!([p,{"state":"open"}])), &r).is_err());
        for (key, val) in [
            ("ref", json!("other")),
            ("repo", json!({"full_name":"other/repo"})),
            ("sha", json!("other")),
        ] {
            let mut changed = p.clone();
            changed["head"][key] = val;
            assert!(verify_merged(&History(json!([changed])), &r).is_err())
        }
    }
    #[test]
    fn assignment_lifecycle_against_an_isolated_git_repository() {
        let mut bytes = [0u8; 12];
        getrandom::fill(&mut bytes).unwrap();
        let base = std::env::temp_dir().canonicalize().unwrap();
        let root = base.join(format!(
            "stq-test-{:x}",
            u64::from_le_bytes(bytes[..8].try_into().unwrap())
        ));
        std::fs::create_dir(&root).unwrap();
        git(&root, &["init", "-b", "main"]).unwrap();
        git(
            &root,
            &[
                "remote",
                "add",
                "origin",
                "https://github.com/company/repo.git",
            ],
        )
        .unwrap();
        git(
            &root,
            &[
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "--allow-empty",
                "-m",
                "initial",
            ],
        )
        .unwrap();
        let sha = git(&root, &["rev-parse", "HEAD"])
            .unwrap()
            .trim()
            .to_owned();
        let path = git(&root, &["worktree", "list", "--porcelain"])
            .unwrap()
            .lines()
            .next()
            .unwrap()
            .strip_prefix("worktree ")
            .unwrap()
            .to_owned();
        let api = History(Value::Null);
        let repos = ["company/repo".to_string()];
        let mut db = Connection::open_in_memory().unwrap();
        let manager = Manager::default();
        let run = |db: &mut Connection, v: Value| {
            manager.handle(v.to_string().as_bytes(), &api, &repos, db, |_| {
                Some(root.clone())
            })
        };
        for (action, agent) in [
            ("assign", "Codex"),
            ("renew", "Codex"),
            ("handoff", "Claude"),
            ("release", "Claude"),
        ] {
            setup(&db).unwrap();
            let previous = find(&db, &repos[0], "main", &path).unwrap().map(|a| a.at);
            let request = json!({"repo":repos[0],"branch":"main","sha":sha,"previous":previous,"action":action,"agent":agent,"intent":"Fixture task","paths":"src"});
            let preview = run(&mut db, request).unwrap();
            let confirm = json!({"ticket":preview["ticket"],"confirm":preview["word"]});
            assert_eq!(run(&mut db, confirm.clone()).unwrap()["done"], true);
            assert!(run(&mut db, confirm).is_err());
            let updated = find(&db, &repos[0], "main", &path).unwrap();
            if action == "release" {
                assert!(updated.is_none())
            } else {
                assert_eq!(updated.unwrap().agent, agent)
            }
        }
        let req = json!({"repo":repos[0],"sha":sha,"branch":"main","action":"remove"});
        assert!(run(&mut db, req).is_err());
        assert!(verify_clean(&root, &sha).is_ok());
        std::fs::write(root.join(".git/info/exclude"), "cache.dat\n").unwrap();
        std::fs::write(root.join("cache.dat"), "fixture").unwrap();
        assert!(verify_clean(&root, &sha).is_err());
        assert_eq!(root.canonicalize().unwrap(), root);
        assert_eq!(root.parent(), Some(base.as_path()));
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn confirmation_is_single_use() {
        let mgr = Manager::default();
        let r = request();
        let plan = Plan {
            old: None,
            next: None,
            path: "p".into(),
            message: "preview".into(),
        };
        mgr.0.lock().unwrap().insert(
            "test".into(),
            Pending {
                request: r,
                plan,
                started: Instant::now(),
                word: "actual".into(),
            },
        );
        let api = History(Value::Null);
        assert!(mgr
            .post(br#"{"ticket":"test","confirm":"wrong"}"#, &api, &[])
            .unwrap_err()
            .contains("match"));
        assert!(mgr
            .post(br#"{"ticket":"test","confirm":"actual"}"#, &api, &[])
            .unwrap_err()
            .contains("expired"));
    }
}
