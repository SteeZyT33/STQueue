use super::*;
use crate::model::{Job, Label};
fn board() -> Board {
    let mut b = Board {
        updated: 1000,
        poll: 60,
        ..Default::default()
    };
    for (idx, repo) in ["team/a", "team/b"].iter().enumerate() {
        b.repos.push(repo.to_string());
        b.artifacts.inventories.push(crate::artifacts::Inventory {
            repo: repo.to_string(),
            rid: 10 + idx as u64,
            ..Default::default()
        });
        for i in 1..=2 {
            let k = (idx * 2 + i) as u8;
            b.runners.push(Runner {
                repo: repo.to_string(),
                name: name("LINUX", k),
                id: k as u64,
                os: "Linux".into(),
                status: "online".into(),
                labels: vec![
                    Label {
                        name: "linux".into(),
                    },
                    Label {
                        name: "custom".into(),
                    },
                ],
                ..Default::default()
            });
        }
    }
    b
}
fn queue(b: &mut Board, repo: &str, label: &str, at: i64) {
    let mut j = Job {
        repo: repo.into(),
        created: at,
        ..Default::default()
    };
    j.data.status = "queued".into();
    j.data.labels = vec![label.into()];
    b.jobs.push(j)
}
fn step(e: &mut Engine, b: &mut Board, t: i64, load: &str) -> Option<Decision> {
    b.updated = t;
    let f = Frame::read(b, &json!({"capacity":{"headroom":load}}), "Ubuntu", t);
    e.update(f, t, false)
}
fn begin(b: &mut Board, mode: Mode) -> Engine {
    let mut e = Engine::default();
    assert!(step(&mut e, b, 1000, "ready").is_none());
    let (repo, id) = if mode == Mode::After {
        ("team/a", 1)
    } else {
        ("", 0)
    };
    e.preview(mode, repo, id, 1000).unwrap();
    let (_, r) = e.pending.take().unwrap();
    e.arm(&r, "scope", 1000).unwrap();
    e
}
#[test]
fn consent_required_and_bound_to_identity() {
    let mut b = board();
    let mut e = Engine::default();
    for t in [1000, 1060, 1120] {
        assert!(step(&mut e, &mut b, t, "hold").is_none())
    }
    assert!(e.preview(Mode::After, "team/a", 1, 1120).is_err());
    assert!(e.preview(Mode::Drain, "team/b", 1, 1120).is_err());
    assert!(e.preview(Mode::Drain, "team/b", 0, 1120).is_ok());
    let (_, r) = e.pending.take().unwrap();
    assert_eq!(r.targets.len(), 2);
    b.runners[2].id = 9;
    step(&mut e, &mut b, 1130, "ready");
    assert!(e.arm(&r, "scope", 1130).is_err());
    assert!(e.rules.is_empty());
}
#[test]
fn after_job_needs_two_distinct_fresh_idle_observations() {
    let mut b = board();
    b.runners[0].busy = true;
    let mut e = begin(&mut b, Mode::After);
    assert!(step(&mut e, &mut b, 1012, "ready").is_none());
    b.runners[0].busy = false;
    assert!(step(&mut e, &mut b, 1024, "ready").is_none());
    assert!(step(&mut e, &mut b, 1024, "ready").is_none());
    b.error = true;
    assert!(step(&mut e, &mut b, 1036, "ready").is_none());
    b.error = false;
    assert!(step(&mut e, &mut b, 1048, "ready").is_none());
    b.runners[0].busy = true;
    assert!(step(&mut e, &mut b, 1060, "ready").is_none());
    b.runners[0].busy = false;
    assert!(step(&mut e, &mut b, 1072, "ready").is_none());
    let d = step(&mut e, &mut b, 1084, "ready").unwrap();
    assert_eq!(d.plan.op, "stop");
    assert_eq!(d.plan.id, 1);
    e.finish(&d, true, 1085);
    assert!(e.rules.is_empty());
    assert_eq!(e.parked.len(), 1);
    b.runners[0].status = "offline".into();
    step(&mut e, &mut b, 1100, "ready");
    assert!(e.preview(Mode::Resume, "team/b", 0, 1100).is_err());
    let v = e.preview(Mode::Resume, "team/a", 0, 1100).unwrap();
    assert_eq!(v["review"]["targets"].as_array().unwrap().len(), 1);
    let (_, r) = e.pending.take().unwrap();
    e.arm(&r, "resume", 1100).unwrap();
    assert!(step(&mut e, &mut b, 1120, "ready").is_none());
    assert!(step(&mut e, &mut b, 1140, "hold").is_none());
    let next = step(&mut e, &mut b, 1160, "ready").unwrap();
    assert_eq!(next.plan.op, "start");
    e.finish(&next, true, 1160);
    assert!(e.rules.is_empty() && e.parked.is_empty());
}
#[test]
fn one_change_at_a_time_with_active_job_and_offline_excluded() {
    let mut b = board();
    b.runners[2].status = "offline".into();
    let mut j = Job {
        repo: "team/a".into(),
        ..Default::default()
    };
    j.data.status = "in_progress".into();
    j.data.runner_name = Some(b.runners[0].name.clone());
    b.jobs.push(j);
    let mut e = begin(&mut b, Mode::Drain);
    assert_eq!(e.rules.len(), 3);
    step(&mut e, &mut b, 1012, "check");
    let d = step(&mut e, &mut b, 1024, "hold").unwrap();
    assert_eq!(d.plan.id, 2);
    e.finish(&d, true, 1025);
    assert!(step(&mut e, &mut b, 1030, "ready").is_none());
    assert_eq!(step(&mut e, &mut b, 1042, "ready").unwrap().plan.id, 4);
}
#[test]
fn recovery_is_bounded_and_does_not_wake_existing_offline_or_parked_slots() {
    let mut b = board();
    b.runners[2].status = "offline".into();
    let mut e = begin(&mut b, Mode::Recover);
    assert_eq!(e.rules.len(), 3);
    b.runners[1].status = "offline".into();
    assert!(step(&mut e, &mut b, 1060, "ready").is_none());
    assert!(step(&mut e, &mut b, 1120, "ready").is_none());
    assert!(step(&mut e, &mut b, 1180, "watch").is_none());
    let d = step(&mut e, &mut b, 1240, "ready").unwrap();
    assert_eq!(d.plan.op, "start");
    assert_eq!(d.plan.id, 2);
    e.finish(&d, false, 1241);
    assert!(step(&mut e, &mut b, 1360, "ready").is_none());
    assert!(e.rules.iter().any(|w| w.paused));
}
#[test]
fn balance_parks_only_idle_surplus_and_wakes_on_matching_demand() {
    let mut b = board();
    b.runners[2].labels.clear();
    let mut e = begin(&mut b, Mode::Balance);
    for t in (1060..1660).step_by(60) {
        assert!(step(&mut e, &mut b, t, "ready").is_none())
    }
    let d = step(&mut e, &mut b, 1660, "ready").unwrap();
    assert_eq!(d.plan.op, "stop");
    assert_eq!(d.plan.id, 1);
    e.finish(&d, true, 1661);
    b.runners[0].status = "offline".into();
    queue(&mut b, "team/a", "ubuntu-latest", 1600);
    queue(&mut b, "team/b", "linux", 1600);
    assert!(step(&mut e, &mut b, 1720, "ready").is_none());
    assert!(step(&mut e, &mut b, 1780, "ready").is_none());
    assert_eq!(e.frame.lanes["team/a"].unmatched, 1);
    queue(&mut b, "team/a", "cUStoM", 1660);
    assert!(step(&mut e, &mut b, 1840, "ready").is_none());
    b.runners[1].busy = true;
    assert!(step(&mut e, &mut b, 1900, "hold").is_none());
    let start = step(&mut e, &mut b, 1960, "ready").unwrap();
    assert_eq!(start.plan.id, 1);
    assert_eq!(start.plan.op, "start");
}
#[test]
fn pressure_requires_continuous_evidence() {
    let mut b = board();
    let mut e = begin(&mut b, Mode::Balance);
    for t in 1001..=1040 {
        if t % 12 == 0 {
            b.updated = t
        }
        let f = Frame::read(&b, &json!({"capacity":{"headroom":"hold"}}), "Ubuntu", t);
        let d = e.update(f, t, false);
        if t == 1032 {
            assert_eq!(d.unwrap().plan.op, "stop");
            return;
        }
        assert!(d.is_none())
    }
    panic!("no pressure action")
}
#[test]
fn fairness_and_exact_label_matching() {
    let mut b = board();
    let mut e = begin(&mut b, Mode::Balance);
    for i in [0, 2] {
        b.runners[i].status = "offline".into();
        e.parked.push(e.frame.nodes[i].plan.clone());
    }
    b.runners[1].busy = true;
    b.runners[3].labels = vec![Label {
        name: "other".into(),
    }];
    queue(&mut b, "team/a", "linux", 500);
    queue(&mut b, "team/b", "custom", 800);
    step(&mut e, &mut b, 1060, "ready");
    let pick = step(&mut e, &mut b, 1120, "ready").unwrap();
    assert_eq!(pick.plan.repo, "team/b");
    b.runners[3].busy = true;
    assert_eq!(
        step(&mut e, &mut b, 1180, "ready").unwrap().plan.repo,
        "team/a"
    );
    e.last_start.insert("team/a".into(), 1190);
    assert_eq!(
        step(&mut e, &mut b, 1240, "ready").unwrap().plan.repo,
        "team/b"
    );
}
#[test]
fn rejects_unconfirmed_pending_and_changed_targets() {
    let mut b = board();
    let mut e = begin(&mut b, Mode::Drain);
    assert!(e.preview(Mode::Drain, "team/a", 0, 1000).is_err());
    b.runners[0].id = 99;
    step(&mut e, &mut b, 1012, "ready");
    assert!(e.rules[0].paused);
    assert!(step(&mut e, &mut b, 1001 + WINDOW, "ready").is_none());
    let m = Manager::default();
    for raw in [
        r#"{"action":"schedule","repo":"team/a","mode":"remove"}"#,
        r#"{"action":"schedule","repo":"","mode":"recover","until":1234}"#,
        r#"{"action":"authorize","confirm":"foo","token":"bad"}"#,
    ] {
        assert!(m.handle(raw.as_bytes())["error"].is_string());
    }
}
#[test]
fn provisioning_observes_busy_and_maintenance_scope() {
    let mut b = board();
    let mut e = Engine::default();
    assert!(e.provisioning_ready("LINUX", 1000).is_err());
    step(&mut e, &mut b, 1000, "ready");
    assert!(e.provisioning_ready("LINUX", 1000).is_ok());
    assert!(e.provisioning_ready("LINUX", 1151).is_err());
    b.runners[0].busy = true;
    step(&mut e, &mut b, 1030, "ready");
    assert!(e.provisioning_ready("LINUX", 1030).is_err());
    assert!(e.provisioning_ready("WIN", 1030).is_ok());
    let armed = begin(&mut board(), Mode::Drain);
    assert!(armed.provisioning_ready("LINUX", 1000).is_err());
}
