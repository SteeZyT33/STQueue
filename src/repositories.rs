//! Append-only configuration changes from the local console. GitHub operations are reads.
use crate::{commands::Remote, github::Client, model::valid_repo, Config};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[derive(Clone, Default)]
pub(crate) struct Scope(Arc<Mutex<Vec<String>>>);
impl Scope {
    pub(crate) fn new(list: Vec<String>) -> Self {
        Self(Arc::new(Mutex::new(list)))
    }
    pub(crate) fn get(&self) -> Vec<String> {
        self.0.lock().unwrap().clone()
    }
    pub(crate) fn len(&self) -> usize {
        self.0.lock().unwrap().len()
    }
    fn contains(&self, repo: &str) -> bool {
        self.0
            .lock()
            .unwrap()
            .iter()
            .any(|s| s.eq_ignore_ascii_case(repo))
    }
}
type Source = (PathBuf, String);
fn configured(raw: &str) -> Option<Vec<String>> {
    let mut cfg: Config = serde_json::from_str(raw.trim_start_matches('\u{feff}')).ok()?;
    let mut seen = std::collections::HashSet::new();
    if cfg.repos.iter().any(|r| !valid_repo(r)) {
        return None;
    }
    cfg.repos.retain(|r| seen.insert(r.to_ascii_lowercase()));
    Some(cfg.repos)
}
pub(crate) fn expanded(source: Option<&Source>, current: &[String]) -> Option<Vec<String>> {
    let raw = fs::read_to_string(&source?.0).ok()?;
    let next = configured(&raw)?;
    (next.len() > current.len() && next.starts_with(current)).then_some(next)
}
const CHANGED: &str = "Configuration changed on disk. Reload STQueue before adding a repository.";
const DISABLED: &str = "Repository changes require a config file. Start STQueue without --repo.";
fn name(s: &str) -> Result<&str, String> {
    let clean = s.trim();
    let raw = clean.strip_prefix("https://github.com/").unwrap_or(clean);
    let raw = raw.strip_suffix('/').unwrap_or(raw);
    let raw = if clean.starts_with("https://github.com/") {
        raw.strip_suffix(".git").unwrap_or(raw)
    } else {
        raw
    };
    valid_repo(raw)
        .then_some(raw)
        .ok_or_else(|| "Enter owner/repo or an HTTPS GitHub repository URL.".into())
}
fn on_disk(p: &Path, expected: &str) -> bool {
    fs::symlink_metadata(p).is_ok_and(|f| f.is_file())
        && fs::read_to_string(p).is_ok_and(|raw| raw == expected)
}
fn persist(
    source: &mut Source,
    scope: &Scope,
    repo: &str,
    prepare: impl FnOnce(&[String], &[String]) -> Result<(), String>,
) -> Result<(), String> {
    let (path, raw) = source;
    let active = scope.get();
    if configured(raw).as_ref() != Some(&active) || !on_disk(path, raw) {
        return Err(CHANGED.into());
    }
    let mut cfg: Value =
        serde_json::from_str(raw.trim_start_matches('\u{feff}')).map_err(|_| CHANGED)?;
    let mut next = active.clone();
    next.push(repo.to_owned());
    cfg["repos"] = json!(next);
    let content = serde_json::to_string_pretty(&cfg).map_err(|_| CHANGED)? + "\n";
    let tmp = path.with_extension(format!(
        "stq-{}-{}.tmp",
        std::process::id(),
        crate::model::now()
    ));
    let fail = "Could not save repository settings. Check write access to the config folder.";
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&tmp)
        .map_err(|_| fail)?;
    let result = (|| -> Result<(), String> {
        file.write_all(content.as_bytes())
            .and_then(|_| file.sync_all())
            .map_err(|_| fail)?;
        drop(file);
        prepare(&active, &next)?;
        if !on_disk(path, raw) {
            return Err(CHANGED.into());
        }
        fs::rename(&tmp, &*path).map_err(|_| fail)?;
        Ok(())
    })();
    if let Err(msg) = result {
        let _ = fs::remove_file(tmp);
        return Err(msg);
    }
    *raw = content;
    *scope.0.lock().unwrap() = next;
    Ok(())
}
#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
enum Request {
    Discover,
    Check { repo: String },
    Add { repo: String, id: u64 },
}
struct Review {
    repo: String,
    id: u64,
    private: bool,
    at: Instant,
}
#[derive(Default)]
struct Session {
    source: Option<Source>,
    review: Option<Review>,
}
#[derive(Default, Clone)]
pub(crate) struct Manager {
    scope: Scope,
    session: Arc<Mutex<Session>>,
    editable: bool,
}
impl Manager {
    pub(crate) fn new(scope: Scope, source: Option<Source>) -> Self {
        Self {
            scope,
            editable: source.is_some(),
            session: Arc::new(Mutex::new(Session {
                source,
                review: None,
            })),
        }
    }
    pub(crate) fn info(&self) -> Value {
        json!({"repos":self.scope.get(),"editable":self.editable})
    }
    pub(crate) fn handle(&self, raw: &[u8]) -> Value {
        // A denied preview must not put the active CI poller into cooldown.
        self.request(
            raw,
            &Client::default(),
            crate::metrics::Metrics::expand_history,
        )
        .unwrap_or_else(|e| json!({"error":e}))
    }
    fn request(
        &self,
        raw: &[u8],
        api: &impl Remote,
        prepare: impl FnOnce(&[String], &[String]) -> Result<(), String>,
    ) -> Result<Value, String> {
        let req: Request =
            serde_json::from_slice(raw).map_err(|_| "Invalid repository request.")?;
        let mut session = self
            .session
            .try_lock()
            .map_err(|_| "A repository check is running. Try again shortly.")?;
        if !self.editable {
            return Err(DISABLED.into());
        }
        let (input, add) = match req {
            Request::Discover => {
                let list=api.read("user/repos?sort=pushed&direction=desc&per_page=50").map_err(|_|"Could not list repositories. Enter the repository name directly or check gh auth status.")?;
                let repos: Vec<_> = list
                    .as_array()
                    .ok_or("Invalid repository listing.")?
                    .iter()
                    .filter(|v| v["archived"] != true && v["disabled"] != true)
                    .filter_map(|v| {
                        let repo = v["full_name"].as_str()?;
                        (valid_repo(repo) && !self.scope.contains(repo))
                            .then(|| json!({"repo":repo,"private":v["private"].as_bool()}))
                    })
                    .collect();
                return Ok(json!({"available":repos}));
            }
            Request::Check { repo } => (repo, None),
            Request::Add { repo, id } => (repo, Some(id)),
        };
        let requested = name(&input)?;
        if self.scope.contains(requested) {
            return Err("This repository is already monitored.".into());
        }
        if let Some(id) = add {
            if !session.review.as_ref().is_some_and(|r| {
                r.id == id && r.repo == requested && r.at.elapsed() < Duration::from_secs(300)
            }) {
                return Err("Check access again before adding this repository.".into());
            }
        }
        let meta = api
            .read(&format!("repos/{requested}"))
            .map_err(|_| "Repository unavailable. Check the name and this PC’s GitHub sign-in.")?;
        let repo = meta["full_name"]
            .as_str()
            .filter(|s| valid_repo(s))
            .ok_or("Cannot confirm repository name.")?;
        if !repo.eq_ignore_ascii_case(requested) {
            return Err(format!(
                "GitHub redirected to {repo}. Enter that name to review it."
            ));
        }
        if meta["disabled"] == true || meta["archived"] == true {
            return Err("Choose an active GitHub repository.".into());
        }
        let id = meta["id"]
            .as_u64()
            .filter(|i| *i > 0)
            .ok_or("Cannot confirm the repository ID.")?;
        let private = meta["private"]
            .as_bool()
            .ok_or("Cannot confirm repository visibility.")?;
        if add.is_some()
            && !session
                .review
                .as_ref()
                .is_some_and(|r| r.repo == repo && r.id == id && r.private == private)
        {
            return Err(
                "The repository identity or visibility changed. Check access again.".into(),
            );
        }
        let read = |kind: &str| {
            api.read(&format!("repos/{repo}/actions/{kind}?per_page=1"))
                .ok()
                .and_then(|v| v["total_count"].as_u64())
        };
        let runs = read("runs").ok_or(
            "Unable to read Actions runs. Check GitHub Actions access for this repository.",
        )?;
        let runners=read("runners").ok_or("Cannot read the repository runner list. Check GitHub runner permissions for this account.")?;
        if add.is_some() {
            persist(
                session.source.as_mut().ok_or(DISABLED)?,
                &self.scope,
                repo,
                prepare,
            )?;
            session.review = None;
            return Ok(json!({"added":repo,"repos":self.scope.get()}));
        }
        session.review = Some(Review {
            repo: repo.into(),
            id,
            private,
            at: Instant::now(),
        });
        Ok(json!({"repo":repo,"id":id,"private":private,"runners":runners,"runs":runs}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::Result as Reply;
    use rusqlite::Connection;
    struct Fake {
        denied: bool,
        id: u64,
    }
    impl Remote for Fake {
        fn read(&self, path: &str) -> Reply<Value> {
            if path.starts_with("user/repos?") {
                return Ok(
                    json!([{"full_name":"team/old"},{"full_name":"Team/New","private":true,"description":"private description"},{"full_name":"Team/gone","archived":true}]),
                );
            }
            if path.ends_with("runners?per_page=1") && self.denied {
                return Err("private reason".into());
            }
            if path.contains("/actions/") {
                return Ok(json!({"total_count":0}));
            }
            if path.eq_ignore_ascii_case("repos/team/new") {
                return Ok(json!({"full_name":"Team/New","private":true,"id":self.id}));
            }
            panic!("unexpected GitHub URL")
        }
        fn submit(&self, _: &str, _: Option<&Value>) -> Reply<Vec<u8>> {
            panic!("remote write")
        }
    }
    const OLD: &str = r#"{"repos":["Team/Old"],"wsl":"Ubuntu-24.04"}"#;
    const CHECK: &[u8] = br#"{"action":"check","repo":"https://github.com/team/new.git"}"#;
    const ADD: &[u8] = br#"{"action":"add","repo":"Team/New","id":42}"#;
    const API: Fake = Fake {
        denied: false,
        id: 42,
    };
    fn tmp(s: &str) -> PathBuf {
        std::env::temp_dir().join(format!("stq-repo-{}-{s}", std::process::id()))
    }
    fn manager(s: &str) -> Manager {
        let path = tmp(s);
        fs::write(&path, OLD).unwrap();
        Manager::new(
            Scope::new(vec!["Team/Old".into()]),
            Some((path, OLD.into())),
        )
    }
    fn no_copy(_: &[String], _: &[String]) -> Reply<()> {
        Ok(())
    }
    #[test]
    fn reject_non_repo_inputs() {
        for s in [
            "http://github.com/a/b",
            "https://evil.invalid/a/b",
            "https://github.com/user/../../c",
            "--config",
            "a/..",
            "a/b/pulls",
            "a/b#foo",
            "a/b?ref=x",
            "owner/secret\nbad",
            "a/b;cmd",
            "a/",
            "//github.com/a/b",
        ] {
            assert!(name(s).is_err(), "{s}")
        }
        assert_eq!(name(" https://github.com/Team/New/ ").unwrap(), "Team/New");
        assert!(Manager::default().request(CHECK, &API, no_copy).is_err())
    }
    #[test]
    fn review_add_and_reload() {
        let p = tmp("success");
        let manager = manager("success");
        let scope = manager.scope.clone();
        assert!(manager.request(ADD, &API, no_copy).is_err());
        let discovered = manager
            .request(br#"{"action":"discover"}"#, &API, no_copy)
            .unwrap();
        assert_eq!(
            discovered,
            json!({"available":[{"repo":"Team/New","private":true}]})
        );
        let v = manager.request(CHECK, &API, no_copy).unwrap();
        assert_eq!(v["runners"], 0);
        assert_eq!(v["repo"], "Team/New");
        assert_eq!(scope.len(), 1);
        assert_eq!(fs::read_to_string(&p).unwrap(), OLD);
        assert!(manager
            .request(
                ADD,
                &Fake {
                    id: 101,
                    denied: false
                },
                no_copy
            )
            .is_err());
        assert!(manager
            .request(
                ADD,
                &Fake {
                    id: 42,
                    denied: true
                },
                no_copy
            )
            .is_err());
        assert!(manager
            .request(ADD, &API, |_, _| Err("storage unavailable".into()))
            .is_err());
        assert_eq!(fs::read_to_string(&p).unwrap(), OLD);
        let result = manager
            .request(ADD, &API, |a, b| {
                assert_eq!(a.len(), 1);
                assert_eq!(b.len(), 2);
                Ok(())
            })
            .unwrap();
        assert_eq!(result["added"], "Team/New");
        assert_eq!(scope.get(), ["Team/Old", "Team/New"]);
        assert_eq!(
            expanded(Some(&(p.clone(), OLD.into())), &["Team/Old".into()]).unwrap(),
            scope.get()
        );
        let saved: Config = serde_json::from_str(&fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(saved.wsl, "Ubuntu-24.04");
        assert_eq!(saved.repos, scope.get());
        assert!(manager
            .request(CHECK, &API, no_copy)
            .unwrap_err()
            .contains("already"));
        assert!(manager.request(ADD, &API, no_copy).is_err());
        fs::remove_file(p).unwrap();
    }
    #[test]
    fn first_repository() {
        let path = tmp("empty");
        let raw = r#"{"repos":[]}"#;
        fs::write(&path, raw).unwrap();
        let m = Manager::new(Scope::default(), Some((path.clone(), raw.to_owned())));
        m.request(CHECK, &API, no_copy).unwrap();
        assert_eq!(m.request(ADD, &API, no_copy).unwrap()["added"], "Team/New");
        assert_eq!(
            configured(&fs::read_to_string(&path).unwrap()).unwrap(),
            ["Team/New"]
        );
        fs::remove_file(path).unwrap()
    }
    #[test]
    fn external_config_change_wins() {
        let p = tmp("stale");
        let m = manager("stale");
        m.request(CHECK, &API, no_copy).unwrap();
        fs::write(&p, "{}").unwrap();
        assert_eq!(m.request(ADD, &API, no_copy).unwrap_err(), CHANGED);
        assert_eq!(fs::read_to_string(&p).unwrap(), "{}");
        assert_eq!(m.scope.len(), 1);
        fs::remove_file(p).unwrap()
    }
    #[test]
    fn carry_history_once_for_known_repos() {
        let p = tmp("before.sqlite3");
        let q = tmp("after.sqlite3");
        let db = Connection::open(&p).unwrap();
        db.execute_batch(
            "CREATE TABLE attempts(repo,run,attempt,ended,failed,summary,tries,checked);
      CREATE TABLE jobs(repo,job,run,attempt,ended,failed,details,finding,tries,checked);
      INSERT INTO attempts VALUES('Team/Old',1,1,22,1,'{}',0,0),('Other/Repo',2,1,30,0,'{}',0,0);
      INSERT INTO jobs VALUES('Team/Old',3,1,1,22,1,'{}','kept',0,0);",
        )
        .unwrap();
        for _ in 0..2 {
            crate::diagnostics::carry_forward(&p, &q, &["Team/Old".into()]).unwrap();
        }
        let copy = Connection::open(&q).unwrap();
        assert_eq!(
            copy.query_row("SELECT count(*) FROM attempts", [], |r| r.get::<_, i32>(0))
                .unwrap(),
            1
        );
        assert_eq!(
            copy.query_row("SELECT finding FROM jobs", [], |r| r.get::<_, String>(0))
                .unwrap(),
            "kept"
        );
        assert_eq!(
            db.query_row("SELECT count(*) FROM attempts", [], |r| r.get::<_, i32>(0))
                .unwrap(),
            2
        );
        drop(copy);
        drop(db);
        fs::remove_file(p).unwrap();
        fs::remove_file(q).unwrap();
    }
}
