//! Synthetic responses. No authentication, network calls or GitHub writes.
use super::*;
use std::cell::{Cell, RefCell};
const R: &str = "team/service";
const SHA: &str = "0123456789abcdef0123456789abcdef01234567";
struct Fake {
    meta: Value,
    pr: Value,
    runs: Value,
    job: Value,
    actor: u64,
    comments: RefCell<Vec<Value>>,
    writes: RefCell<Vec<String>>,
    lost: Cell<bool>,
}
fn fixture() -> (Connection, Policy, Value, Fake) {
    let clock = now();
    let db = init(Connection::open_in_memory().unwrap()).unwrap();
    let p = Policy {
        repo: R.into(),
        repo_id: 6,
        sender: 55,
        since: clock - 180,
    };
    db.execute("INSERT INTO policies VALUES(?,6,55,?)", params![R, p.since])
        .unwrap();
    let f = json!({"repo":R,"pr":3,"sha":SHA,"id":42,"run_id":100,"attempt":1,"end":clock-60,
        "private":true,"event":"pull_request","superseded":false,"status":"failure",
        "runner":"GitHub Actions 7","self_hosted":false,"job":"@someone","branch":"secret-branch",
        "diagnosis":{"signature":"pytest:test_file.py::test_one","title":"Pytest failure","confidence":"Medium",
            "signals":["Unix socket path too long"],"evidence":"@someone confidential", "next":"run untrusted code"}});
    let s = json!({"current":{"time":clock},"repos":[R],"attention":{"stale":false,
        "investigations":{"cases":[{"repo":R,"pr":3,"sha":SHA,"fresh":true,"run_id":100,"attempt":1,"job_ids":[42]}]}},
        "diagnostics":{"failures":[f]}});
    let meta = json!({"id":6,"private":true,"archived":false,"full_name":R});
    let time = time::OffsetDateTime::from_unix_timestamp(clock - 60)
        .unwrap()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap();
    let api = Fake {
        pr: json!({"id":12,"number":3,"state":"open","merged":false,"head":{"sha":SHA,"repo":meta},"base":{"repo":meta}}),
        runs: json!({"total_count":1,"workflow_runs":[{"id":100,"workflow_id":1,"event":"pull_request","head_sha":SHA,
            "repository":meta,"head_repository":meta,"pull_requests":[{"id":12,"number":3}],"status":"completed","conclusion":"failure","run_attempt":1}]}),
        job: json!({"id":42,"head_sha":SHA,"run_id":100,"run_attempt":1,"status":"completed","conclusion":"failure","completed_at":time}),
        meta,
        actor: 55,
        comments: Default::default(),
        writes: Default::default(),
        lost: Cell::new(false),
    };
    (db, p, s, api)
}
impl Remote for Fake {
    fn read(&self, path: &str) -> std::result::Result<Value, String> {
        Ok(match path {
            "user" => json!({"id":self.actor}),
            "repos/team/service" => self.meta.clone(),
            "repos/team/service/pulls/3" => self.pr.clone(),
            "repos/team/service/actions/jobs/42" | "repos/team/service/actions/jobs/43" => {
                self.job.clone()
            }
            "repos/team/service/issues/comments/90" => self.comments.borrow()[0].clone(),
            "repos/team/service/issues/3/comments?per_page=100&page=1" => {
                json!(self.comments.borrow().as_slice())
            }
            p if p.starts_with("repos/team/service/actions/runs?head_sha=") => self.runs.clone(),
            _ => panic!("unanticipated GET {path}"),
        })
    }
    fn submit(&self, path: &str, body: Option<&Value>) -> std::result::Result<Vec<u8>, String> {
        assert_eq!(path, "repos/team/service/issues/3/comments");
        self.writes.borrow_mut().push("POST".into());
        let response = json!({"id":90,"body":body.unwrap()["body"],"user":{"id":self.actor},
            "issue_url":"https://api.github.com/repos/team/service/issues/3"});
        self.comments.borrow_mut().push(response.clone());
        if self.lost.get() {
            return Err("lost".into());
        }
        Ok(response.to_string().into_bytes())
    }
}
impl publisher::Api for Fake {
    fn locate(&self, _: &Value, f: &Value) -> Value {
        json!({"repo":R,"job_id":f["id"],"run_id":100,"attempt":f["attempt"],"head":SHA,
           "revision":SHA,"shared":true,"partial":false,"socket_bytes_estimate":112,"summary":"untrusted",
           "candidates":[{"sha":SHA,"site":{"path":"scripts/temp.sh","line":9,"symbol":"TMPDIR"}}]})
    }
    fn edit(&self, repo: &str, id: u64, body: &str) -> std::result::Result<Value, String> {
        assert_eq!((repo, id), (R, 90));
        self.writes.borrow_mut().push("PATCH".into());
        self.comments.borrow_mut()[0]["body"] = body.into();
        Ok(self.comments.borrow()[0].clone())
    }
}
fn run(db: &Connection, s: &Value, api: &Fake) {
    publisher::tick(db, api, s, &policies(db).unwrap(), &mut BTreeMap::new()).unwrap()
}
fn retry(api: &mut Fake, s: &mut Value) {
    let j = &mut s["diagnostics"]["failures"][0];
    j["id"] = 43.into();
    j["attempt"] = 2.into();
    let c = &mut s["attention"]["investigations"]["cases"][0];
    c["job_ids"] = json!([43]);
    c["attempt"] = 2.into();
    api.job["id"] = 43.into();
    api.job["run_attempt"] = 2.into();
    api.runs["workflow_runs"][0]["run_attempt"] = 2.into();
}

#[test]
fn preview_sanitizes_and_never_submits() {
    let (db, _, s, api) = fixture();
    let v = change(
        &db,
        &api,
        &s,
        Request::Preview {
            repo: R.into(),
            pr: 3,
        },
    )
    .unwrap();
    let body = txt(&v, "preview");
    for evidence in [
        "test_one",
        "112 bytes",
        "already in the PR base",
        "scripts/temp.sh#L9",
        "job 42",
    ] {
        assert!(body.contains(evidence))
    }
    for forbidden in ["@someone", "secret-branch", "confidential", "untrusted"] {
        assert!(!body.contains(forbidden))
    }
    assert!(api.writes.borrow().is_empty());
    assert!(
        serde_json::from_value::<Request>(json!({"action":"enable","repo":R,"body":"hello"}))
            .is_err()
    );
}
#[test]
fn groups_distinct_causes_and_counts_unique_other_prs() {
    let (_, p, mut s, api) = fixture();
    let mut disk = s["diagnostics"]["failures"][0].clone();
    disk["id"] = 43.into();
    disk["diagnosis"] =
        json!({"title":"Disk space exhausted","confidence":"High","evidence":"@secret"});
    s["diagnostics"]["failures"][0]["self_hosted"] = true.into();
    s["diagnostics"]["failures"]
        .as_array_mut()
        .unwrap()
        .push(disk);
    let cases = s["attention"]["investigations"]["cases"]
        .as_array_mut()
        .unwrap();
    cases[0]["jobs"] = 1.into();
    cases[0]["same_test"] = json!([{"pr":3},{"pr":12},{"pr":12},{"pr":17}]);
    let mut other = cases[0].clone();
    other["job_ids"] = json!([43]);
    other["run_id"] = 101.into();
    cases.push(other);
    s["diagnostics"]["failures"][1]["run_id"] = 101.into();
    let batches = compose::groups(&s, &p, now());
    assert_eq!(batches.len(), 1);
    let body = compose::render(&api, &s, &p, &batches[&3]).unwrap();
    assert!(body.contains("2 other open PRs") && body.contains("Self-hosted"));
    assert!(body.contains("Disk space exhausted") && body.contains("GitHub-hosted"));
    assert!(!body.contains('@'));
}

#[test]
fn no_backfill_stale_snapshots_or_unsupported_causes() {
    let (db, _, mut s, api) = fixture();
    change(&db, &api, &s, Request::Disable { repo: R.into() }).unwrap();
    run(&db, &s, &api);
    change(&db, &api, &s, Request::Enable { repo: R.into() }).unwrap();
    run(&db, &s, &api);
    db.execute("UPDATE policies SET since=0", []).unwrap();
    for (path, value) in [
        ("/attention/stale", json!(true)),
        ("/attention/investigations/cases/0/fresh", json!(false)),
        ("/diagnostics/failures/0/superseded", json!(true)),
        ("/diagnostics/failures/0/private", json!(false)),
        ("/diagnostics/failures/0/event", json!("push")),
        (
            "/diagnostics/failures/0/diagnosis",
            json!({"title":"Inconclusive"}),
        ),
    ] {
        let mut input = s.clone();
        *input.pointer_mut(path).unwrap() = value;
        run(&db, &input, &api);
    }
    s["diagnostics"]["failures"][0]["end"] = now().into();
    run(&db, &s, &api);
    assert!(api.writes.borrow().is_empty());
}
#[test]
fn remote_changes_and_retries_fail_closed() {
    for (path, value) in [
        ("/pr/state", json!("closed")),
        ("/pr/base/repo/private", json!(false)),
        ("/pr/head/sha", json!("new")),
        ("/pr/head/repo/id", json!(7)),
        ("/runs/workflow_runs/0/status", json!("in_progress")),
        ("/runs/workflow_runs/0/run_attempt", json!(2)),
        ("/runs/total_count", json!(101)),
        ("/job/run_attempt", json!(2)),
        ("/job/head_sha", json!("other")),
        ("/job/conclusion", json!("success")),
        ("/runs/workflow_runs/0/pull_requests/0/id", json!(65)),
    ] {
        let (db, _, s, mut api) = fixture();
        let target = if path.starts_with("/pr") {
            &mut api.pr
        } else if path.starts_with("/job") {
            &mut api.job
        } else {
            &mut api.runs
        };
        *target
            .pointer_mut(&path[path[1..].find('/').unwrap() + 1..])
            .unwrap() = value;
        run(&db, &s, &api);
        assert!(api.writes.borrow().is_empty(), "{path}");
    }
    let (db, _, s, mut api) = fixture();
    api.actor = 9;
    run(&db, &s, &api);
    api.actor = 55;
    let mut newer = api.runs["workflow_runs"][0].clone();
    newer["id"] = 999.into();
    api.runs["total_count"] = 2.into();
    api.runs["workflow_runs"]
        .as_array_mut()
        .unwrap()
        .push(newer);
    run(&db, &s, &api);
    assert!(api.writes.borrow().is_empty());
}
#[test]
fn one_comment_survives_restart_retry_and_recovery() {
    let (db, _, mut s, mut api) = fixture();
    run(&db, &s, &api);
    run(&db, &s, &api);
    retry(&mut api, &mut s);
    run(&db, &s, &api);
    run(&db, &s, &api);
    assert_eq!(&*api.writes.borrow(), &["POST", "PATCH"]);
    assert!(txt(&api.comments.borrow()[0], "body").contains("attempt 2"));
    s["attention"]["investigations"]["cases"] = json!([]);
    s["jobs"] = json!([{"repo":R,"pr":3,"sha":SHA,"run_id":100,"attempt":3,"status":"success"}]);
    run(&db, &s, &api);
    assert_eq!(api.writes.borrow().len(), 2);
    api.runs["workflow_runs"][0]["run_attempt"] = 3.into();
    api.runs["workflow_runs"][0]["conclusion"] = "success".into();
    run(&db, &s, &api);
    run(&db, &s, &api);
    assert_eq!(&*api.writes.borrow(), &["POST", "PATCH", "PATCH"]);
    let comments = api.comments.borrow();
    let body = txt(&comments[0], "body");
    assert!(body.contains("workflows passed"));
    assert!(body.contains("https://github.com/team/service/actions/runs/100/job/43"));
}
#[test]
fn uncertain_writes_reconcile_and_manual_edits_are_preserved() {
    let (db, _, mut s, mut api) = fixture();
    api.lost.set(true);
    run(&db, &s, &api);
    run(&db, &s, &api);
    run(&db, &s, &api);
    assert_eq!(&*api.writes.borrow(), &["POST"]);
    retry(&mut api, &mut s);
    api.comments.borrow_mut()[0]["body"] = "edited by human".into();
    run(&db, &s, &api);
    assert_eq!(&*api.writes.borrow(), &["POST"]);
}
