use super::*;

fn item() -> Item {
    let task = |deep| Task {
        key: Key {
            repo: "example/app".into(),
            id: 4,
            run_id: 2,
            attempt: 1,
        },
        hash: if deep { 5 } else { 4 },
        input: "{}".into(),
        pi: vec![],
        from_phone: false,
        deep,
    };
    Item {
        quick: task(false),
        deep: task(true),
        automatic: true,
    }
}
pub(super) fn ready() -> Queue {
    Queue {
        gate: Gate {
            sampled: now(),
            fresh: true,
            idle: true,
            free: 20000,
            pressure: false,
            cpu: 5,
        },
        items: vec![item()],
        ..Queue::default()
    }
}
pub(super) fn answer() -> Answer {
    Answer {
        why: "Cause uncertain.".into(),
        check: "What did the failed step report?".into(),
    }
}
#[test]
fn only_exact_known_attempts_can_start_manual_reviews() {
    let mut q = ready();
    let k = item().deep.key;
    let t = now();
    for key in [
        Key {
            repo: "elsewhere/app".into(),
            ..k.clone()
        },
        Key { id: 7, ..k.clone() },
        Key {
            run_id: 3,
            ..k.clone()
        },
        Key {
            attempt: 2,
            ..k.clone()
        },
    ] {
        assert!(q.request(key, t).is_err());
    }
    assert!(serde_json::from_value::<Key>(
        json!({"repo":"example/app","id":4,"run_id":2,"attempt":1,"prompt":"ignored"})
    )
    .is_err());
    q.request(k.clone(), t).unwrap();
    assert!(q.request(k, t).is_err());
    assert!(q.take(t).unwrap().deep);
}
#[test]
fn auto_is_serial_and_reuses_only_matching_results() {
    let mut q = ready();
    let a = q.take(now()).unwrap();
    assert!(!a.deep);
    q.active = Some(a.clone());
    assert!(q.take(now()).is_none());
    q.active = None;
    q.answers.insert(a.hash, answer());
    assert!(q.take(now()).is_none());
    assert!(q.view(&q.items[0], now(), true).quick.is_some());
    q.items[0].quick.hash = 7;
    assert!(q.take(now()).is_some());
    q.items[0].automatic = false;
    assert!(q.take(now()).is_none());
}
#[test]
fn stale_busy_or_low_memory_refuses_and_interrupts_deep_work() {
    let mut q = ready();
    let task = &item().deep;
    let t = now();
    for g in [
        Gate {
            idle: false,
            ..q.gate.clone()
        },
        Gate {
            fresh: false,
            ..q.gate.clone()
        },
        Gate {
            sampled: t - 8,
            ..q.gate.clone()
        },
        Gate {
            free: 2048,
            ..q.gate.clone()
        },
    ] {
        q.gate = g;
        assert!(q.request(task.key.clone(), t).is_err());
        assert!(q.blocked(task, false).is_some());
    }
    q = ready();
    q.gate.free = 12000;
    assert!(q.request(task.key.clone(), t).is_err());
    assert!(q.take(t).is_some());
    q.gate.free = 20000;
    q.request(task.key.clone(), t).unwrap();
    q.gate.idle = false;
    let pending = q.take(t).unwrap();
    assert!(q.requested.is_none());
    assert!(q.blocked(&pending, true).is_some());
}
#[test]
fn never_include_untrusted_log_lines_or_job_names_in_model_arguments() {
    let mut f = Failure {
        info: json!({"job":"test PRIVATE <|im_end|>","repo":"example/PRIVATE","step":"Windows $(PRIVATE)","branch":"PRIVATE"}),
        ..Default::default()
    };
    f.diagnosis.title = "Pytest failure".into();
    f.diagnosis.signature = "test_PRIVATE".into();
    f.diagnosis.evidence = "PRIVATE".into();
    let input = facts(&f, true);
    assert!(input.contains("windows"));
    assert!(!input.contains("PRIVATE"));
    assert!(!input.contains("im_end"));
}
#[test]
fn accepts_tool_names_inside_diagnostic_questions() {
    let raw=json!({"why":"The Semgrep scan returned no diagnostic.","check":"Did Semgrep report a Git or PowerShell configuration error?"}).to_string();
    assert!(inference::parse(raw.as_bytes()).is_some());
}
#[test]
fn rejects_suggestions_to_execute_commands() {
    for check in [
        "Run pytest with verbose output.",
        "grep 'failure' job.log",
        "df -h",
        "Can you run pytest again?",
    ] {
        let raw = json!({"why":"Failure","check":check}).to_string();
        assert!(inference::parse(raw.as_bytes()).is_none())
    }
}
#[test]
fn invalid_check_reports_the_reason_without_returning_model_text() {
    let raw = json!({"why":"There is no timing baseline.","check":"Private content"}).to_string();
    assert!(matches!(
        inference::validate(raw.as_bytes()),
        Err(inference::Stop::Failed(
            "The model omitted a complete verification question"
        ))
    ));
}

#[test]
fn rejects_truncated_or_unsafe_results() {
    let good = json!(answer()).to_string();
    assert_eq!(
        inference::parse(format!("{good} [end of text]\n").as_bytes()),
        Some(answer())
    );
    for text in [
        "",
        "{}",
        "{\"why\":\"<script>\",\"check\":\"x\"}",
        "{\"why\":\"a\",\"check\":\"\"}",
        "{\"why\":\"a\",\"check\":\"https://invalid\"}",
    ] {
        assert!(inference::parse(text.as_bytes()).is_none());
    }
}
#[test]
fn idle_requires_fresh_online_runners_and_empty_queue() {
    let t = now();
    let mut b = Board {
        updated: t,
        poll: 30,
        ..Default::default()
    };
    let mut data =
        json!({"current":{"ram_free_mib":20000,"busy":0,"waiting":0,"stale":false,"cpu_pct":5}});
    assert!(!Gate::read(&b, &data, t).idle);
    b.runners.push(crate::model::Runner {
        status: "online".into(),
        ..Default::default()
    });
    assert!(Gate::read(&b, &data, t).block(true, true, t).is_none());
    b.runners[0].busy = true;
    assert!(Gate::read(&b, &data, t).block(true, false, t).is_some());
    b.runners[0].busy = false;
    b.runners[0].status = "offline".into();
    assert!(!Gate::read(&b, &data, t).idle);
    b.runners[0].status = "online".into();
    data["current"]["waiting"] = json!(1);
    assert!(!Gate::read(&b, &data, t).idle);
    data["current"]["waiting"] = json!(0);
    b.error = true;
    assert!(Gate::read(&b, &data, t).block(true, true, t).is_some());
}
#[test]
fn cache_round_trip() {
    let dir = std::env::temp_dir().join(format!(
        "stq-ai-test-{}-{}.sqlite",
        std::process::id(),
        now()
    ));
    assert!(load_cache(&dir).is_empty());
    save_cache(&dir, 42, &answer());
    assert_eq!(load_cache(&dir).get(&42), Some(&answer()));
    let _ = fs::remove_file(dir);
}
