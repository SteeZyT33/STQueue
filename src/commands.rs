//! Workflow writes are deliberately confined to an interactive desktop/terminal review.
use crate::{
    github::Client,
    model::{failed_status, safe, valid_repo},
};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

pub(crate) type Result<T> = std::result::Result<T, String>;
pub(crate) trait Remote {
    fn read(&self, path: &str) -> Result<Value>;
    fn submit(&self, path: &str, body: Option<&Value>) -> Result<Vec<u8>>;
}
impl Remote for Client {
    fn read(&self, path: &str) -> Result<Value> {
        self.get(path)
    }
    fn submit(&self, path: &str, body: Option<&Value>) -> Result<Vec<u8>> {
        self.workflow_post(path, body)
    }
}
fn check(ok: bool, why: &str) -> Result<()> {
    if ok {
        Ok(())
    } else {
        Err(why.into())
    }
}
fn text<'a>(v: &'a Value, k: &str) -> Result<&'a str> {
    v[k].as_str()
        .filter(|s| !s.is_empty() && safe(s) == *s)
        .ok_or_else(|| format!("Missing or invalid {k}"))
}
fn sha(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|x| x.is_ascii_hexdigit())
}
fn repo_ok(repos: &[String], repo: &str) -> Result<()> {
    check(
        valid_repo(repo) && repos.iter().any(|r| r == repo),
        "Select a configured repository",
    )
}
fn valid_path(s: &str) -> bool {
    s.strip_prefix(".github/workflows/").is_some_and(|p| {
        !p.contains('/')
            && (p.ends_with(".yml") || p.ends_with(".yaml"))
            && p.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
    })
}
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Workflow {
    pub id: u64,
    pub name: String,
    pub path: String,
}
fn flow(v: &Value) -> Option<Workflow> {
    let id = v["id"].as_u64()?;
    let path = text(v, "path").ok()?;
    (v["state"] == "active" && id > 0 && valid_path(path)).then(|| Workflow {
        id,
        name: v["name"].as_str().map(safe).unwrap_or_else(|| path.into()),
        path: path.into(),
    })
}
pub(crate) fn workflows(
    remote: &impl Remote,
    repos: &[String],
    repo: &str,
) -> Result<Vec<Workflow>> {
    repo_ok(repos, repo)?;
    let mut out = vec![];
    for page in 1..=10 {
        let v = remote.read(&format!(
            "repos/{repo}/actions/workflows?per_page=100&page={page}"
        ))?;
        let list = v["workflows"].as_array().ok_or("Invalid workflow list")?;
        out.extend(list.iter().filter_map(flow));
        if list.len() < 100 {
            break;
        }
    }
    out.sort_by_key(|f| f.name.to_lowercase());
    check(!out.is_empty(), "No active workflows available")?;
    Ok(out)
}
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Input {
    pub name: String,
    pub description: String,
    pub choices: Vec<String>,
    pub value: String,
    pub required: bool,
    pub kind: String,
}
fn scalar(v: &Value) -> Result<String> {
    let s = match v {
        Value::Bool(_) | Value::Number(_) => v.to_string(),
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        _ => return Err("Unsupported workflow default".into()),
    };
    check(
        safe(&s) == s && s.len() <= 1024,
        "Unsupported multi-line or long input",
    )?;
    Ok(s)
}
fn inputs(yaml: &[u8]) -> Result<Vec<Input>> {
    check(yaml.len() <= 512 * 1024, "Workflow too large")?;
    let doc: Value =
        serde_yaml_ng::from_slice(yaml).map_err(|_| "Could not parse the workflow YAML")?;
    let on = &doc["on"];
    check(
        on == "workflow_dispatch"
            || on.get("workflow_dispatch").is_some()
            || on
                .as_array()
                .is_some_and(|a| a.iter().any(|e| e == "workflow_dispatch")),
        "This workflow has no manual trigger on the selected branch.",
    )?;
    let fields = &on["workflow_dispatch"]["inputs"];
    let mut out = vec![];
    if fields.is_null() {
        return Ok(out);
    }
    let fields = fields.as_object().ok_or("Invalid workflow inputs")?;
    check(fields.len() <= 25, "Too many workflow inputs")?;
    for (key, spec) in fields {
        check(
            !key.is_empty()
                && key.len() <= 80
                && key
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c)),
            "Unsupported input name",
        )?;
        let kind = spec["type"].as_str().unwrap_or("string");
        let choices = match kind {
            "boolean" => vec!["false".into(), "true".into()],
            "choice" => spec["options"]
                .as_array()
                .filter(|a| !a.is_empty())
                .ok_or("No choices")?
                .iter()
                .map(scalar)
                .collect::<Result<Vec<_>>>()?,
            "string" | "number" | "environment" => vec![],
            _ => return Err("Unknown input type".into()),
        };
        let mut value = scalar(&spec["default"])?;
        if key == "reviewed_sha" {
            value.clear()
        } else if value.is_empty() && !choices.is_empty() {
            value = choices[0].clone()
        }
        out.push(Input {
            name: key.clone(),
            description: safe(spec["description"].as_str().unwrap_or("")),
            choices,
            value,
            required: spec["required"] == true || key == "reviewed_sha",
            kind: kind.into(),
        });
    }
    Ok(out)
}
fn branch_sha(api: &impl Remote, repo: &str, branch: &str) -> Result<String> {
    check(
        !branch.is_empty()
            && branch.len() <= 255
            && !branch.starts_with('-')
            && !branch.contains("..")
            && branch.split('/').all(|x| {
                !x.is_empty() && !x.starts_with('.') && !x.ends_with('.') && !x.ends_with(".lock")
            })
            && branch
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_./".contains(&b)),
        "Enter a branch name, for example main or feature/my-work",
    )?;
    let v = api.read(&format!("repos/{repo}/git/ref/heads/{branch}"))?;
    let s = text(&v["object"], "sha")?;
    check(
        v["ref"] == format!("refs/heads/{branch}") && v["object"]["type"] == "commit" && sha(s),
        "Could not verify this branch",
    )?;
    Ok(s.into())
}
#[derive(Debug, Clone)]
pub(crate) struct Dispatch {
    pub repo: String,
    pub workflow: Workflow,
    pub branch: String,
    pub commit: String,
    pub fields: Vec<Input>,
}
impl Dispatch {
    pub fn load(
        api: &impl Remote,
        repos: &[String],
        repo: String,
        workflow: Workflow,
        branch: String,
    ) -> Result<Self> {
        repo_ok(repos, &repo)?;
        check(
            valid_path(&workflow.path) && workflow.id > 0,
            "Invalid workflow",
        )?;
        let commit = branch_sha(api, &repo, &branch)?;
        let file = api.read(&format!(
            "repos/{repo}/contents/{}?ref={commit}",
            workflow.path
        ))?;
        check(
            file["type"] == "file" && file["path"] == workflow.path && file["encoding"] == "base64",
            "Workflow source unavailable",
        )?;
        let data = STANDARD
            .decode(text_content(&file)?)
            .map_err(|_| "Invalid workflow file")?;
        Ok(Self {
            repo,
            workflow,
            branch,
            commit,
            fields: inputs(&data)?,
        })
    }
    pub fn validate(&self) -> Result<Value> {
        let mut values = json!({});
        for f in &self.fields {
            if f.value.is_empty() && !f.required {
                continue;
            }
            check(
                !f.value.trim().is_empty()
                    && f.value.len() <= 1024
                    && safe(&f.value) == f.value
                    && (f.choices.is_empty() || f.choices.contains(&f.value)),
                &format!("Check required value for {}", f.name),
            )?;
            if f.name == "reviewed_sha" {
                check(sha(&f.value), "Enter a full 40-character SHA you reviewed")?
            }
            if f.kind == "number" {
                check(
                    f.value.parse::<f64>().is_ok_and(f64::is_finite),
                    "Expected a number",
                )?
            }
            values[&f.name] = json!(f.value);
        }
        Ok(json!({"ref":self.branch,"inputs":values}))
    }
}
fn text_content(v: &Value) -> Result<String> {
    Ok(v["content"]
        .as_str()
        .ok_or("No workflow content")?
        .replace(['\r', '\n'], ""))
}
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Target {
    pub repo: String,
    pub run: u64,
    pub attempt: u64,
    pub commit: String,
    pub name: String,
    pub branch: String,
    pub status: String,
    pub job: u64,
    pub job_name: String,
    pub job_status: String,
}
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Action {
    RetryFailed,
    RetryJob,
    RetryAll,
    Cancel,
}
impl Action {
    pub fn title(self) -> &'static str {
        match self {
            Self::RetryJob => "Retry selected job + dependents",
            Self::RetryFailed => "Retry failed jobs",
            Self::RetryAll => "Rerun entire workflow",
            Self::Cancel => "Cancel entire run",
        }
    }
    pub fn eligible(self, t: &Target) -> bool {
        let active = matches!(
            t.status.as_str(),
            "queued" | "waiting" | "pending" | "requested" | "in_progress"
        );
        match self {
            Self::Cancel => active,
            Self::RetryAll => {
                !active
                    && (failed_status(&t.status)
                        || matches!(t.status.as_str(), "success" | "cancelled" | "neutral"))
            }
            Self::RetryFailed => {
                Self::RetryAll.eligible(t)
                    && (failed_status(&t.status) || failed_status(&t.job_status))
            }
            Self::RetryJob => {
                Self::RetryAll.eligible(t)
                    && t.job > 0
                    && (matches!(t.job_status.as_str(), "cancelled" | "success")
                        || failed_status(&t.job_status))
            }
        }
    }
}
#[derive(Debug, Clone)]
pub(crate) enum Request {
    Existing(Action, Target),
    Start(Dispatch),
}
impl Request {
    pub fn word(&self) -> &'static str {
        match self {
            Self::Start(_) => "RUN",
            Self::Existing(Action::Cancel, _) => "CANCEL",
            _ => "RETRY",
        }
    }
    pub fn title(&self) -> &'static str {
        match self {
            Self::Start(_) => "Run workflow",
            Self::Existing(a, _) => a.title(),
        }
    }
    pub fn repo(&self) -> &str {
        match self {
            Self::Start(d) => &d.repo,
            Self::Existing(_, t) => &t.repo,
        }
    }
    fn verify(&self, api: &impl Remote, repos: &[String]) -> Result<()> {
        let repo = self.repo();
        repo_ok(repos, repo)?;
        match self {
            Self::Start(d) => {
                d.validate()?;
                let v = api.read(&format!("repos/{repo}/actions/workflows/{}", d.workflow.id))?;
                check(
                    flow(&v).as_ref() == Some(&d.workflow),
                    "Workflow changed or disabled. Select it again.",
                )?;
                check(
                    branch_sha(api, repo, &d.branch)? == d.commit,
                    "Branch moved. Review the new commit before starting.",
                )?;
            }
            Self::Existing(a, t) => {
                check(
                    t.run > 0 && t.attempt > 0 && sha(&t.commit) && a.eligible(t),
                    "Action unavailable for this selection",
                )?;
                let r = api.read(&format!("repos/{repo}/actions/runs/{}", t.run))?;
                check(
                    r["repository"]["full_name"]
                        .as_str()
                        .is_some_and(|s| s.eq_ignore_ascii_case(repo))
                        && r["id"] == t.run
                        && r["run_attempt"] == t.attempt
                        && r["head_sha"] == t.commit
                        && r["head_branch"].as_str().unwrap_or("(detached)") == t.branch
                        && r["name"] == t.name,
                    "Run, attempt or commit changed. Refresh and reselect.",
                )?;
                let valid = if *a == Action::Cancel {
                    matches!(
                        r["status"].as_str(),
                        Some("queued" | "waiting" | "pending" | "requested" | "in_progress")
                    )
                } else {
                    r["status"] == "completed" && r["conclusion"] == t.status
                };
                check(valid, "Run status changed. Refresh and reselect.")?;
                if *a == Action::RetryJob {
                    let j = api.read(&format!("repos/{repo}/actions/jobs/{}", t.job))?;
                    check(
                        j["id"] == t.job
                            && j["run_id"] == t.run
                            && j["run_attempt"] == t.attempt
                            && j["head_sha"] == t.commit
                            && j["name"] == t.job_name
                            && j["status"] == "completed"
                            && j["conclusion"] == t.job_status,
                        "Job no longer matches this attempt.",
                    )?;
                }
            }
        }
        Ok(())
    }
}
/// Single-use confirmation. Never retry a POST after an uncertain response.
#[derive(Debug)]
pub(crate) struct Review {
    pub request: Request,
    created: Instant,
}
impl Review {
    pub fn prepare(request: Request, api: &impl Remote, repos: &[String]) -> Result<Self> {
        request.verify(api, repos)?;
        Ok(Self {
            request,
            created: Instant::now(),
        })
    }
    pub fn confirm(self, api: &impl Remote, repos: &[String], word: &str) -> Result<String> {
        let r = self.request;
        check(
            word == r.word() && self.created.elapsed() < Duration::from_secs(120),
            "Confirmation expired or did not match. Review again.",
        )?;
        r.verify(api, repos)?;
        let repo = r.repo();
        let (path, body) = match &r {
            Request::Start(d) => (
                format!("workflows/{}/dispatches", d.workflow.id),
                Some(d.validate()?),
            ),
            Request::Existing(action, t) => (
                match action {
                    Action::RetryJob => format!("jobs/{}/rerun", t.job),
                    Action::RetryFailed => format!("runs/{}/rerun-failed-jobs", t.run),
                    Action::RetryAll => format!("runs/{}/rerun", t.run),
                    Action::Cancel => format!("runs/{}/cancel", t.run),
                },
                None,
            ),
        };
        let response = api
            .submit(&format!("repos/{repo}/actions/{path}"), body.as_ref())
            .map_err(|e| format!("{e} Check GitHub before retrying."))?;
        let run = serde_json::from_slice::<Value>(&response)
            .ok()
            .and_then(|v| v["workflow_run_id"].as_u64());
        let id = run.map(|v| format!(" · Run {v}")).unwrap_or_default();
        Ok(format!("GitHub accepted · {}{id}", r.title()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    const SHA: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const REPO: &str = "test/box";
    const YAML: &str = r#"
on:
  workflow_dispatch:
    inputs:
      reviewed_sha: {default: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa}
      platform: {type: choice, options: [linux, windows]}
      dry_run: {type: boolean, default: true}
      workers: {type: number}
"#;
    #[derive(Default)]
    struct Mock {
        writes: RefCell<Vec<(String, Option<Value>)>>,
        moved: Cell<bool>,
        active: Cell<bool>,
    }
    impl Remote for Mock {
        fn read(&self, p: &str) -> Result<Value> {
            let data = if p.ends_with("/runs/88") {
                json!({"id":88,"run_attempt":if self.moved.get(){2}else{1},"head_branch":"main","name":"CI","repository":{"full_name":REPO},"head_sha":SHA,"status":if self.active.get(){"in_progress"}else{"completed"},"conclusion":"failure"})
            } else if p.ends_with("/jobs/22") {
                json!({"id":22,"run_id":88,"run_attempt":1,"head_sha":SHA,"name":"tests","conclusion":"failure","status":"completed"})
            } else if p.ends_with("git/ref/heads/main") {
                json!({"ref":"refs/heads/main","object":{"type":"commit","sha":if self.moved.get(){"b".repeat(40)}else{SHA.to_string()}}})
            } else if p.contains("/contents/.github/workflows/ci.yml?ref=") {
                assert!(p.ends_with(SHA));
                json!({"type":"file","path":".github/workflows/ci.yml","encoding":"base64","content":STANDARD.encode(YAML)})
            } else {
                let flow =
                    json!({"name":"CI","id":7,"state":"active","path":".github/workflows/ci.yml"});
                if p.ends_with("/workflows/7") {
                    flow
                } else {
                    json!({"workflows":[flow]})
                }
            };
            Ok(data)
        }
        fn submit(&self, p: &str, body: Option<&Value>) -> Result<Vec<u8>> {
            self.writes.borrow_mut().push((p.into(), body.cloned()));
            Ok(br#"{"workflow_run_id":99}"#.to_vec())
        }
    }
    fn target() -> Target {
        Target {
            repo: REPO.into(),
            run: 88,
            attempt: 1,
            commit: SHA.into(),
            name: "CI".into(),
            branch: "main".into(),
            status: "failure".into(),
            job: 22,
            job_name: "tests".into(),
            job_status: "failure".into(),
        }
    }
    #[test]
    fn action_scope_and_single_submission() {
        let api = Mock::default();
        let repos = [REPO.into()];
        for (i, (action, path)) in [
            (Action::RetryJob, "jobs/22/rerun"),
            (Action::RetryAll, "runs/88/rerun"),
            (Action::RetryFailed, "runs/88/rerun-failed-jobs"),
            (Action::Cancel, "runs/88/cancel"),
        ]
        .into_iter()
        .enumerate()
        {
            let mut t = target();
            if action == Action::Cancel {
                api.active.set(true);
                t.status = "queued".into();
                assert!(!Action::RetryJob.eligible(&t))
            }
            let r = Review::prepare(Request::Existing(action, t), &api, &repos).unwrap();
            assert_eq!(api.writes.borrow().len(), i);
            let word = r.request.word();
            r.confirm(&api, &repos, word).unwrap();
            assert_eq!(
                api.writes.borrow()[i],
                (format!("repos/{REPO}/actions/{path}"), None)
            );
        }
        assert_eq!(api.writes.borrow().len(), 4);
    }
    #[test]
    fn wrong_scope_changed_attempt_expired_or_incorrect_confirmation_do_not_post() {
        let api = Mock::default();
        let repos = [REPO.into()];
        let req = Request::Existing(Action::RetryJob, target());
        let prepare = || Review::prepare(req.clone(), &api, &repos).unwrap();
        assert!(Review::prepare(req.clone(), &api, &[]).is_err());
        let mut t = target();
        t.job_name = "changed".into();
        assert!(Review::prepare(Request::Existing(Action::RetryJob, t), &api, &repos).is_err());
        assert!(prepare().confirm(&api, &repos, "CANCEL").is_err());
        let mut r = prepare();
        r.created -= Duration::from_secs(121);
        assert!(r.confirm(&api, &repos, "RETRY").is_err());
        let r = prepare();
        api.moved.set(true);
        assert!(r.confirm(&api, &repos, "RETRY").is_err());
        assert!(api.writes.borrow().is_empty())
    }
    #[test]
    fn dispatch_verifies_branch_inputs_and_reviewed_sha() {
        let api = Mock::default();
        let repos = [REPO.into()];
        let w = workflows(&api, &repos, REPO).unwrap().remove(0);
        assert!(branch_sha(&api, REPO, "../other").is_err());
        assert!(inputs(b"on: [push, pull_request]").is_err());
        assert!(inputs(b"on: [push, workflow_dispatch]").unwrap().is_empty());
        let mut d = Dispatch::load(&api, &repos, REPO.into(), w, "main".into()).unwrap();
        assert!(d.validate().is_err());
        let set = |d: &mut Dispatch, k: &str, v: &str| {
            d.fields.iter_mut().find(|f| f.name == k).unwrap().value = v.into()
        };
        set(&mut d, "reviewed_sha", SHA);
        set(&mut d, "platform", "mac");
        assert!(d.validate().is_err());
        set(&mut d, "platform", "windows");
        set(&mut d, "workers", "NaN");
        assert!(d.validate().is_err());
        set(&mut d, "workers", "");
        let req = Request::Start(d);
        let r = Review::prepare(req.clone(), &api, &repos).unwrap();
        api.moved.set(true);
        assert!(r.confirm(&api, &repos, "RUN").is_err());
        assert!(api.writes.borrow().is_empty());
        api.moved.set(false);
        let result = Review::prepare(req, &api, &repos)
            .unwrap()
            .confirm(&api, &repos, "RUN")
            .unwrap();
        assert!(result.contains("99"));
        assert_eq!(
            api.writes.borrow()[0],
            (
                "repos/test/box/actions/workflows/7/dispatches".into(),
                Some(
                    json!({"ref":"main","inputs":{"reviewed_sha":SHA,"dry_run":"true","platform":"windows"}})
                )
            )
        );
    }
    #[test]
    #[ignore = "Opt in with STQ_TEST_REPO. GitHub GET requests only."]
    fn live_command_previews() {
        struct ReadOnly(Client);
        impl Remote for ReadOnly {
            fn read(&self, p: &str) -> Result<Value> {
                self.0.get(p)
            }
            fn submit(&self, _: &str, _: Option<&Value>) -> Result<Vec<u8>> {
                panic!("read-only test")
            }
        }
        let repo = std::env::var("STQ_TEST_REPO").unwrap();
        let repos = [repo.clone()];
        let api = ReadOnly(Client::default());
        let flows = workflows(&api, &repos, &repo).unwrap();
        let load = |file: &str| {
            Dispatch::load(
                &api,
                &repos,
                repo.clone(),
                flows
                    .iter()
                    .find(|f| f.path == format!(".github/workflows/{file}.yml"))
                    .unwrap()
                    .clone(),
                "main".into(),
            )
            .unwrap()
        };
        let d = load("platform");
        let id = d.workflow.id;
        Review::prepare(Request::Start(d), &api, &repos).unwrap();
        if let Ok(file) = std::env::var("STQ_TEST_REVIEW_WORKFLOW") {
            let review = load(&file);
            assert!(review
                .fields
                .iter()
                .any(|f| f.name == "reviewed_sha" && f.required && f.value.is_empty()));
        }
        let runs = api
            .read(&format!(
                "repos/{repo}/actions/workflows/{id}/runs?status=success&per_page=1"
            ))
            .unwrap();
        let run = &runs["workflow_runs"][0];
        let num = run["id"].as_u64().unwrap();
        let attempt = run["run_attempt"].as_u64().unwrap();
        let data = api
            .read(&format!(
                "repos/{repo}/actions/runs/{num}/attempts/{attempt}/jobs"
            ))
            .unwrap();
        let job = data["jobs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|j| j["conclusion"] == "success")
            .unwrap();
        let t = Target {
            repo,
            run: num,
            attempt,
            commit: text(run, "head_sha").unwrap().into(),
            name: text(run, "name").unwrap().into(),
            branch: text(run, "head_branch").unwrap().into(),
            status: "success".into(),
            job: job["id"].as_u64().unwrap(),
            job_name: text(job, "name").unwrap().into(),
            job_status: "success".into(),
        };
        Review::prepare(Request::Existing(Action::RetryJob, t), &api, &repos).unwrap();
        eprintln!("Previewed manual dispatch, required signoff and a job from run {num}, attempt {attempt}. No writes.");
    }
}
