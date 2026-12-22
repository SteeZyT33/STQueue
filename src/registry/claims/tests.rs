use super::*;

const R: &str = "team/app";
const T: i64 = 10000;
fn db() -> Connection {
    let db = super::super::init(Connection::open_in_memory().unwrap()).unwrap();
    enroll(&db);
    db
}
fn enroll(db: &Connection) {
    for id in ["dev1", "dev2"] {
        db.execute("INSERT INTO reporters(id,repo,node,provider,location,secret) VALUES(?,?,'pc','Claude','remote','key')", params![id,R]).unwrap();
        configure(db, id, true).unwrap();
    }
}
fn request(action: &str, agent: &str, session: &str, attempt: u64) -> Request {
    serde_json::from_value(
        json!({"schema":1,"repo":R,"agent":agent,"session":session.repeat(64),
        "investigation":action,"run":22,"attempt":attempt}),
    )
    .unwrap()
}
fn send(db: &Connection, hub: &Hub, m: Request, t: i64) -> Value {
    hub.request(db, &[R.into()], "key", m, t).unwrap()
}
fn publish(hub: &Hub, t: i64, attempt: u64, stale: bool) -> Value {
    let mut inbox = json!({"stale":stale,"items":[{"kind":"recovery","source":"GitHub Actions","repo":R,
        "pr":4,"sha":"deadbeef","runs":[{"run_id":22,"attempt":attempt,"jobs":[{"id":77}]}]},
        {"kind":"decision","source":"GitHub Actions","repo":R,"run_id":23,"attempt":1}]});
    let status = json!({"worktrees":[{"repo":R,"checked":t}],"diagnostics":{"failures":[
        {"repo":R,"id":77,"diagnosis":{"category":"Tests","signature":"pytest:test_one.py::test_two",
          "evidence":"omit-me","title":"Pytest failure"},"sha":"deadbeef","pr":4,"branch":"topic","job":"lint","workflow":"CI","end":80},
        {"repo":R,"id":75,"pr":2,"runner":"one","diagnosis":{"signature":"pytest:test_one.py::test_two"}},
        {"repo":"other/repo","id":76,"pr":6,"diagnosis":{"signature":"pytest:test_one.py::test_two"}},
        {"repo":R,"id":79,"superseded":true,"diagnosis":{"signature":"pytest:test_one.py::test_two"}}
    ]},"jobs":[{"repo":R,"run_id":19,"pr":4,"sha":"deadbeef","branch":"topic","job":"lint","workflow":"CI","status":"success","end":70},
    {"repo":R,"run_id":20,"pr":4,"branch":"elsewhere","job":"lint","workflow":"CI","status":"success","end":78}]});
    hub.publish(&mut inbox, &status, t);
    inbox
}
#[test]
fn grouped_owner_renew_release_and_brief() {
    let db = db();
    let h = Hub::default();
    publish(&h, T, 1, false);
    let call = |op, who, time| send(&db, &h, request(op, "dev1", who, 1), time);
    let first = send(&db, &h, request("claim", "dev1", "a", 0), T);
    assert_eq!(first["state"], "mine");
    assert!(!first.to_string().contains("omit-me"));
    let j = &first["brief"]["jobs"][0];
    assert_eq!(j["test"], "test_one.py::test_two");
    assert_eq!(j["related_jobs"], 1);
    assert_eq!(j["previous_green"]["run_id"], 19);
    assert_eq!(j["previous_green"]["same_commit"], true);
    assert_eq!(call("renew", "a", T + 1)["expires"], T + 1 + LEASE);
    h.refresh(Some(&db), T + 1);
    let display = publish(&h, T + 1, 1, false);
    assert_eq!(
        display["items"][0]["runs"][0]["investigation"]["owner"]["agent"],
        "dev1"
    );
    let list = call("list", "b", T + 1);
    assert_eq!(list["cases"].as_array().unwrap().len(), 1);
    assert!(!list.to_string().contains("test_one"));
    let rival = call("claim", "b", T + 2);
    assert_eq!(rival["state"], "owned");
    assert!(rival.get("brief").is_none());
    assert_eq!(call("release", "b", T + 2)["state"], "not_owner");
    assert_eq!(call("release", "a", T + 3)["state"], "released");
    assert_eq!(call("claim", "b", T + 4)["state"], "mine");
}
#[test]
fn another_pr_with_the_same_test_signals_an_owner_but_stays_independent() {
    let db = db();
    let h = Hub::default();
    let mut inbox = json!({"stale":false,"items":[]});
    let mut failures = vec![];
    for (repo, run, test) in [
        (R, 22, "a"),
        (R, 23, "a"),
        (R, 24, "b"),
        ("other/app", 25, "a"),
    ] {
        inbox["items"].as_array_mut().unwrap().push(
            json!({"repo":repo,"kind":"recovery","source":"GitHub Actions",
            "pr":run,"run_id":run,"attempt":1,"jobs":[{"id":run}]}),
        );
        failures.push(json!({"repo":repo,"id":run,"diagnosis":{"category":"Tests","signature":format!("pytest:test_mod.py::test_{test}")}}));
    }
    let status = json!({"worktrees":[{"repo":R,"checked":T},{"repo":"other/app","checked":T}],
        "diagnostics":{"failures":failures}});
    h.publish(&mut inbox, &status, T);
    send(&db, &h, request("claim", "dev1", "a", 1), T);
    let mut next = request("claim", "dev2", "b", 1);
    next.run = 23;
    let reply = send(&db, &h, next, T);
    assert_eq!(reply["state"], "mine");
    let related = json!([{"agent":"dev1","attempt":1,"pr":22,"run_id":22}]);
    assert_eq!(reply["brief"]["same_test"], related);
    assert_eq!(
        send(&db, &h, request("list", "dev2", "b", 0), T)["cases"][1]["same_test"],
        related
    );
    h.refresh(Some(&db), T);
    h.publish(&mut inbox, &status, T);
    assert_eq!(inbox["items"][1]["investigation"]["same_test"], related);
}
#[test]
fn every_failed_job_is_listed_while_clues_stay_bounded() {
    let db = db();
    let h = Hub::default();
    let jobs: Vec<_> = (1..=9).map(|id| json!({"id":id})).collect();
    let mut inbox = json!({"stale":false,"items":[{"repo":R,"kind":"recovery",
        "source":"GitHub Actions","run_id":22,"attempt":1,"jobs":jobs}]});
    h.publish(&mut inbox, &json!({}), T);
    let list = send(&db, &h, request("list", "dev1", "a", 0), T);
    assert_eq!(
        list["cases"][0]["job_ids"],
        json!([1, 2, 3, 4, 5, 6, 7, 8, 9])
    );
    let claim = send(&db, &h, request("claim", "dev1", "a", 1), T);
    assert_eq!(claim["brief"]["jobs"].as_array().unwrap().len(), 8);
}
#[test]
fn expires_stale_and_retry() {
    let db = db();
    let h = Hub::default();
    let state =
        |op, attempt, time| send(&db, &h, request(op, "dev1", "a", attempt), time)["state"].clone();
    publish(&h, T, 1, true);
    assert_eq!(state("claim", 1, T), "stale");
    publish(&h, T, 1, false);
    assert_eq!(state("claim", 1, T + 16), "stale");
    publish(&h, T + 20, 1, false);
    assert_eq!(state("claim", 1, T + 20), "mine");
    let t = T + 20 + LEASE;
    publish(&h, t, 1, false);
    assert_eq!(state("renew", 1, t), "expired");
    assert_eq!(
        send(&db, &h, request("claim", "dev2", "a", 1), t)["state"],
        "mine"
    );
    publish(&h, t + 1, 2, false);
    assert_eq!(state("claim", 1, t + 1), "not_current");
    assert_eq!(state("claim", 2, t + 1), "mine");
    h.publish(&mut json!({"items":[],"stale":false}), &Value::Null, t + 2);
    assert_eq!(state("renew", 2, t + 2), "not_current");
}
#[test]
fn briefs_name_rust_and_unittest_failures() {
    for (signature, test) in [
        ("cargo:locator::tests::one", json!("locator::tests::one")),
        ("unittest:test_a.Sums.test_b", json!("test_a.Sums.test_b")),
        ("Rust test failure", Value::Null),
    ] {
        let status = json!({"diagnostics":{"failures":[
            {"repo":R,"id":7,"diagnosis":{"category":"Tests","signature":signature}}]}});
        assert_eq!(locate(&status, R, &json!({"id":7}))["test"], test);
    }
}
#[test]
fn hosted_storage_is_distinct_from_local_disk_pressure() {
    let status = json!({"diagnostics":{"failures":[
        {"repo":R,"id":1,"self_hosted":false,"runner":"GitHub Actions 123",
            "diagnosis":{"category":"Runner","title":"Disk space exhausted","signature":"disk"}},
        {"repo":R,"id":2,"self_hosted":true,"runner":"pc","diagnosis":{"signature":"disk"}},
        {"repo":R,"id":3,"self_hosted":false,"runner":"GitHub Actions 456","diagnosis":{"signature":"disk"}}
    ]}});
    let lead = locate(&status, R, &json!({"id":1}));
    assert_eq!(lead["hosting"], "github-hosted");
    assert_eq!(lead["related_jobs"], 1);
    assert!(text(&lead, "check").contains("Cleaning this PC"));
}
#[test]
fn repo_opt_in_and_revocation() {
    let db = db();
    let h = Hub::default();
    publish(&h, T, 1, false);
    let call = |repo: &str, token: &str| {
        let mut m = request("claim", "dev1", "a", 1);
        m.repo = repo.into();
        h.request(&db, &[repo.into()], token, m, T)
    };
    assert_eq!(call("team/other", "key"), Err(403));
    assert_eq!(call(R, "wrong"), Err(403));
    assert_eq!(call(R, "key").unwrap()["state"], "mine");
    configure(&db, "dev1", false).unwrap();
    assert_eq!(call(R, "key"), Err(403));
    configure(&db, "dev1", true).unwrap();
    assert_eq!(
        send(&db, &h, request("claim", "dev2", "b", 1), T)["state"],
        "mine"
    );
    db.execute("DELETE FROM reporters WHERE id='dev2'", [])
        .unwrap();
    assert_eq!(call(R, "key").unwrap()["state"], "mine");
}
#[test]
fn independent_connections_racing_for_one_attempt() {
    let path = std::env::temp_dir().join(format!(
        "stq-claim-{}-{}.sqlite3",
        std::process::id(),
        getrandom::u64().unwrap()
    ));
    let open = || super::super::init(Connection::open(&path).unwrap()).unwrap();
    let db = open();
    enroll(&db);
    let other = open();
    let h = Hub::default();
    publish(&h, T, 1, false);
    let gate = Arc::new(std::sync::Barrier::new(2));
    let workers = [(db, "dev1"), (other, "dev2")].map(|(db, name)| {
        let (gate, h) = (gate.clone(), h.clone());
        std::thread::spawn(move || {
            gate.wait();
            send(&db, &h, request("claim", name, "a", 1), T)
        })
    });
    let results = workers.map(|w| w.join().unwrap());
    assert_eq!(results.iter().filter(|v| v["state"] == "mine").count(), 1);
    assert_eq!(results.iter().filter(|v| v["state"] == "owned").count(), 1);
    let db = open();
    assert!(send(&db, &h, request("list", "dev1", "b", 1), T + 1)["cases"][0]["owner"].is_object());
    drop(db);
    std::fs::remove_file(path).unwrap();
}
