use super::*;
const REPO: &str = "team/repo";
fn scope() -> Vec<String> {
    vec![REPO.into()]
}
fn fixture() -> Connection {
    let db = init(Connection::open_in_memory().unwrap()).unwrap();
    for name in ["cloud", "dev"] {
        db.execute("INSERT INTO reporters(id,repo,node,provider,location,secret) VALUES(?,?,'node','vendor',?,?)",
            params![name,REPO,if name=="dev"{"local"}else{"cloud"},format!("{name}-fixture")]).unwrap();
    }
    db
}
fn packet(id: &str, op: &str, rev: i64) -> Message {
    let report = if op == "report" {
        Some(serde_json::from_value(json!({"state":"blocked","objective":"Review rollout",
        "pr":23,"branch":"feat/api","request":"Approve contract?","scope":["backend/service"],
        "access":{"read":"machine","network":"restricted","markers":["Environment file"]},"touches":["test","edit"]})).unwrap())
    } else {
        None
    };
    Message {
        schema: 1,
        agent: id.into(),
        op: op.into(),
        revision: Some(rev),
        report,
    }
}
#[test]
fn collector_clock_and_reporting_lifecycle() {
    let db = fixture();
    let snapshot = |t| view::rows(&db, &scope(), t).unwrap();
    let send = |op, n, t| apply(&db, &scope(), "cloud-fixture", packet("cloud", op, n), t);
    assert_eq!(snapshot(10)[0]["health"], "pending");
    assert_eq!(send("report", 0, 100).unwrap()["revision"], 1);
    assert_eq!(send("report", 0, 101), Err(409));
    assert_eq!(snapshot(190)[0]["health"], "stale");
    assert!(send("heartbeat", 1, 199).is_ok());
    assert_eq!(snapshot(200)[0]["health"], "fresh");
    assert_eq!(snapshot(499)[0]["health"], "offline");
    assert_eq!(send("heartbeat", 1, 500), Err(409));
    assert!(send("report", 1, 501).is_ok());
    assert_eq!(send("finish", 1, 502), Err(409));
    assert_eq!(send("finish", 2, 502).unwrap()["revision"], 3);
    let final_row = &snapshot(510)[0];
    assert_eq!(final_row["health"], "finished");
    assert_eq!(final_row["request"], "");
    assert_eq!(final_row["events"].as_array().unwrap().len(), 3);
    assert_eq!(send("heartbeat", 3, 511), Err(409));
    assert!(!final_row.to_string().contains("cloud-fixture"));
}
#[test]
fn revocation_and_repo_boundary() {
    let db = fixture();
    assert_eq!(
        apply(
            &db,
            &scope(),
            "cloud-fixture",
            packet("dev", "report", 0),
            100
        ),
        Err(403)
    );
    assert_eq!(
        apply(&db, &[], "dev-fixture", packet("dev", "report", 0), 100),
        Err(403)
    );
    assert!(view::rows(&db, &[], 100).unwrap().is_empty());
    db.execute("DELETE FROM reporters WHERE id='dev'", [])
        .unwrap();
    assert_eq!(
        apply(
            &db,
            &scope(),
            "dev-fixture",
            packet("dev", "report", 0),
            100
        ),
        Err(403)
    );
}
#[test]
fn reporter_fields_are_bounded() {
    for v in [
        json!({"state":"working","objective":"C:\\secret.txt"}),
        json!({"state":"working","objective":"job","scope":["../x"]}),
        json!({"state":"working","objective":"job","request":"decision"}),
        json!({"state":"working","objective":"job","touches":["secret material"]}),
        json!({"state":"testing","objective":"job","progress":101}),
        json!({"state":"idle","objective":"job","access":{"markers":["other"]}}),
        json!({"objective":"job","state":"working","shell":"something"}),
        json!({"state":"testing","objective":"job","scope":["abc","abc"]}),
    ] {
        assert!(!serde_json::from_value::<Report>(v).is_ok_and(|r| r.valid()));
    }
}
#[test]
fn inbox_keeps_only_fresh_reporter_requests() {
    let db = fixture();
    apply(
        &db,
        &scope(),
        "cloud-fixture",
        packet("cloud", "report", 0),
        100,
    )
    .unwrap();
    let inbox = |t| {
        crate::attention::Inbox::default().update(
            &json!({"registry":{"agents":view::rows(&db,&scope(),t).unwrap()}}),
            t,
            &[],
        )
    };
    let i = inbox(101);
    assert_eq!(i["items"][0]["agent_key"], "profile-cloud");
    assert_eq!(i["items"][0]["source"], "Agent access");
    assert_eq!(i["items"].as_array().unwrap().len(), 1);
    assert_eq!(inbox(220)["items"], json!([]));
}

#[test]
fn issue_and_reject_duplicate_enrollment() {
    let mut db = init(Connection::open_in_memory().unwrap()).unwrap();
    let dir = std::env::temp_dir().join(format!("stq-enroll-{}-{}", std::process::id(), now()));
    fs::create_dir(&dir).unwrap();
    let opts = [
        "--repo",
        REPO,
        "--node",
        "second",
        "--location",
        "remote",
        "--provider",
        "Claude",
    ]
    .map(str::to_string);
    let path = enroll(&mut db, &dir, "other", &opts, &scope()).unwrap();
    let profile: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert!(enroll(&mut db, &dir, "OTHER", &opts, &scope()).is_err());
    assert!(enroll(&mut db, &dir, "untrusted", &opts, &[]).is_err());
    fs::remove_file(&path).unwrap();
    fs::remove_dir(&dir).unwrap();
    let key = profile["token"].as_str().unwrap();
    assert_eq!(key.len(), 43);
    assert!(apply(&db, &scope(), key, packet("other", "report", 0), 100).is_ok());
    assert!(!json!(view::rows(&db, &scope(), 110).unwrap())
        .to_string()
        .contains(key));
}

#[test]
fn drift_is_atomic_for_reports_and_survives_a_reversal() {
    let db = fixture();
    let send = |n, t, allowed| {
        let mut packet = packet("cloud", "report", n);
        let r = packet.report.as_mut().unwrap();
        r.access.read = "workspace".into();
        r.access.markers.clear();
        r.access.network = if allowed { "allowed" } else { "restricted" }.into();
        r.request.clear();
        r.state = "working".into();
        apply(&db, &scope(), "cloud-fixture", packet, t)
    };
    send(0, 101, false).unwrap();
    assert_eq!(send(0, 102, true), Err(409));
    apply(
        &db,
        &scope(),
        "cloud-fixture",
        packet("cloud", "heartbeat", 1),
        103,
    )
    .unwrap();
    assert_eq!(
        view::rows(&db, &scope(), 103).unwrap()[0]["drift"]["count"],
        0
    );
    send(1, 104, true).unwrap();
    send(2, 104, false).unwrap();
    let a = &view::rows(&db, &scope(), 105).unwrap()[0];
    assert_eq!(a["drift"]["pending"], 1);
    assert_eq!(a["drift"]["events"][1]["changes"][0]["field"], "Network");
    assert_eq!(a["drift"]["count"], 2);
    let inbox =
        crate::attention::Inbox::default().update(&json!({"registry":{"agents":[a]}}), 105, &[]);
    assert!(inbox.to_string().contains("Access expanded"));
    assert!(inbox.to_string().contains("Restricted → Allowed"));
    assert!(!a.to_string().contains("cloud-fixture"));
    db.execute("DELETE FROM reporters WHERE id='cloud'", [])
        .unwrap();
    assert_eq!(
        db.query_row("SELECT count(*) FROM permission_history", [], |r| r
            .get::<_, usize>(0))
            .unwrap(),
        0
    );
}

#[test]
fn upgrade_seeds_only_a_current_report_once() {
    let db = fixture();
    apply(
        &db,
        &scope(),
        "dev-fixture",
        packet("dev", "report", 0),
        100,
    )
    .unwrap();
    db.execute("DELETE FROM permission_history", []).unwrap();
    drift::seed(&db).unwrap();
    let agents = view::rows(&db, &scope(), 101).unwrap();
    assert!(agents[0]["drift"].is_null());
    let d = &agents[1]["drift"];
    assert_eq!(d["reference"]["File reads"], "System-wide");
    assert_eq!(d["pending"], 0);
    drift::seed(&db).unwrap();
    assert_eq!(view::rows(&db, &scope(), 102).unwrap()[1]["drift"], *d);
}
