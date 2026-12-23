use crate::{
    model::*,
    ui::{Ui, BOARD, TABS},
};
use ratatui::{buffer::Buffer, layout::Rect};
use serde_json::json;

const REPO: &str = "team/widget";

#[test]
fn job_assignment_wins_when_github_busy_flag_lags() {
    let mut b = board();
    b.runners[1].busy = false;
    let status = crate::metrics::Metrics::default().tick(&crate::host::Host::default(), &b, now());
    assert_eq!(status["current"]["busy"], 1);
    assert_eq!(status["capacity"]["linux"]["busy"], 1);
    assert_eq!(status["runners"][1]["busy"], true);
}
#[test]
fn job_labels_are_scoped_and_never_transfer_to_a_reused_name() {
    let mut a = runner("worker", true);
    a.id = 41;
    let mut b = a.clone();
    b.id = 42;
    b.repo = "another/example".into();
    let mut all = vec![b.clone(), a];
    assert_eq!(Runner::for_job(&all, REPO, "worker", None).unwrap().id, 41);
    assert!(Runner::for_job(&all, REPO, "worker", Some(42)).is_none());
    assert!(Runner::for_job(&all, REPO, "hosted", None).is_none());
    b.repo = REPO.into();
    all.push(b);
    assert!(Runner::for_job(&all, REPO, "worker", None).is_none());
    assert_eq!(
        Runner::for_job(&all, REPO, "worker", Some(41)).unwrap().id,
        41
    );
    let mut job = json!({"repo":REPO,"runner":"worker","runner_id":99});
    Runner::label_job(&all, &mut job);
    assert_eq!(job["runner"], "worker");
    assert!(job.get("runner_display").is_none());
}

fn job(status: &str) -> Job {
    let run: Run = serde_json::from_value(json!({
        "id": 42, "workflow_id": 7, "run_attempt": 1, "event":"pull_request",
        "head_branch":"feat/metrics", "name":"Build", "display_title":"Metrics for builds",
        "head_sha":"0123456789abcdef0123456789abcdef01234567",
        "pull_requests":[{"number":52,"base":{"ref":"main"}}]
    }))
    .unwrap();
    let data: ApiJob = serde_json::from_value(json!({
        "id":11,"name":"backend", "status":status, "runner_name":"box",
        "labels":["stq-linux"], "created_at":"2026-12-12T00:00:00Z",
        "started_at":"2026-12-12T00:00:05Z",
        "steps":[{"name":"Checkout","status":"completed"},
                 {"name":"Integration tests","status":"in_progress"}]
    }))
    .unwrap();
    Job::new(REPO, &run, data)
}
fn finished(seconds: i64, result: &str) -> Job {
    let mut j = job("completed");
    j.data.id = 100 + seconds as u64;
    j.data.conclusion = Some(result.into());
    j.end = j.start + seconds;
    j
}
fn runner(name: &str, busy: bool) -> Runner {
    Runner {
        id: 0,
        name: name.into(),
        repo: REPO.into(),
        os: "Linux".into(),
        status: "online".into(),
        busy,
        labels: vec![Label {
            name: "stq-linux".into(),
        }],
    }
}
pub(crate) fn board() -> Board {
    let mut waiting = job("queued");
    waiting.data.id = 12;
    let mut external = job("in_progress");
    external.data.id = 13;
    external.data.runner_name = Some("hosted".into());
    external.data.labels = vec!["ubuntu-latest".into()];
    Board {
        repos: vec![REPO.into()],
        runners: vec![runner("idle", false), runner("box", true)],
        jobs: vec![
            job("in_progress"),
            waiting,
            external,
            finished(120, "success"),
            finished(80, "failure"),
        ],
        updated: now(),
        poll: 30,
        ..Board::default()
    }
}
/// Three repositories with one shared test failure, a full disk and an offline runner.
pub(crate) fn problem_board() -> Board {
    let mut b = board();
    b.repos = vec![REPO.into(), "team/gadget".into(), "team/tools".into()];
    for (repo, name, os) in [
        ("team/gadget", "gadget-1", "Linux"),
        ("team/gadget", "gadget-win", "Windows"),
        ("team/tools", "tools-1", "Linux"),
    ] {
        let mut r = runner(name, false);
        r.repo = repo.into();
        r.os = os.into();
        b.runners.push(r);
    }
    b.runners[4].status = "offline".into();
    let t = now();
    for (i, j) in b.jobs.iter_mut().filter(|j| !j.finished()).enumerate() {
        j.created = t - 200;
        if j.running() {
            j.start = t - 150;
            j.expected = Some((if i == 0 { 240 } else { 100 }, 5));
        }
    }
    let failure = |id: &str, pr: u64, run: u64, test: &str, diagnosis: &str| {
        json!({"id":id,"kind":"recovery","source":"GitHub Actions","repo":REPO,"pr":pr,
            "branch":format!("topic-{pr}"),"sha":"0123456789abcdef0123456789abcdef01234567",
            "pr_url":format!("https://github.com/{REPO}/pull/{pr}"),"run_id":run,"attempt":1,
            "url":format!("https://github.com/{REPO}/actions/runs/{run}/attempts/1"),
            "title":"unit tests failed","evidence":"1 failed pytest case.","since":t-1200,
            "next":"Inspect the failing test at this commit.",
            "jobs":[{"id":run*10,"name":"unit tests","runner":"box","self_hosted":true,"step":"Run unit tests",
                "diagnosis":diagnosis,"confidence":"High","lead":{"test":test,"signals":["assertion failed"]},
                "url":format!("https://github.com/{REPO}/actions/runs/{run}/job/{}",run*10)}]})
    };
    b.attention = Some(Attention {
        items: vec![
            json!({"id":"r","kind":"recovery","source":"Runner","repo":"team/tools","runner":"tools-1",
                "title":"Runner offline","evidence":"GitHub reports tools-1 offline","since":t-60,
                "next":"Check the host and runner service before restarting any jobs."}),
            failure("d", 45, 92, "", "Disk space exhausted"),
            failure(
                "a",
                43,
                90,
                "test_store.py::test_keeps_owner",
                "Pytest failure",
            ),
            failure(
                "b",
                47,
                91,
                "test_store.py::test_keeps_owner",
                "Pytest failure",
            ),
        ],
        notes: vec![],
    });
    b.day = Some(
        [
            (REPO, "passed"),
            (REPO, "failed"),
            ("team/gadget", "recovered"),
            ("team/tools", "other"),
        ]
        .iter()
        .enumerate()
        .map(|(i, (repo, outcome))| DayRun {
            repo: (*repo).into(),
            workflow: "CI".into(),
            branch: if *outcome == "failed" {
                "topic"
            } else {
                "main"
            }
            .into(),
            pr: (*outcome == "failed").then_some(43),
            end: t - 500 + i as i64,
            outcome: (*outcome).into(),
        })
        .collect(),
    );
    b
}
fn screen(ui: &mut Ui, w: u16, h: u16) -> String {
    let mut buf = Buffer::empty(Rect::new(0, 0, w, h));
    ui.render(&mut buf);
    (0..h)
        .map(|y| (0..w).map(|x| buf[(x, y)].symbol()).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn runner_share_uses_spare_row_even_in_compact_view() {
    let mut b = board();
    let mut s = crate::usage::Scope::default();
    s.week.local_pct = Some(99.85);
    s.week.compute_usd = Some(0.006);
    s.artifact_month_usd = Some(0.5);
    b.usage.scopes.push(s);
    b.usage.target_pct = 99;
    let mut ui = Ui::default();
    ui.receive(b);
    let tiny = screen(&mut ui, 64, 17);
    assert!(tiny
        .lines()
        .nth(4)
        .unwrap()
        .contains("99.85% / 99% goal   GH est $0.006"));
    ui.change(3);
    assert!(screen(&mut ui, 142, 34).contains("$0.50/mo"));
}

#[test]
fn queue_ignores_premature_start_until_assignment() {
    let queued = job("queued");
    assert!(queued.data.started_at.is_some());
    assert_eq!(queued.elapsed(queued.created + 650), 0);
    assert_eq!(queued.wait(queued.created + 650), 650);
    let active = job("in_progress");
    assert_eq!(active.wait(active.created + 650), 5);
    assert_eq!(active.elapsed(active.created + 650), 645);
    assert_eq!(finished(45, "success").elapsed(now()), 45);
}

#[test]
fn diagnostic_tab_renders_evidence_and_keeps_the_selected_job() {
    let mut b = board();
    let case = |id: u64| crate::diagnostics::Failure {
        info: json!({"repo":REPO,"id":id,"pr":52,"job":"tests","step":"Run checks","runner":"box","branch":"branch","end":now()}),
        ..Default::default()
    };
    let mut first = case(9);
    first.diagnosis.title = "Pytest failure".into();
    first.diagnosis.evidence = "test_example".into();
    b.diagnostics.failures.push(first);
    let mut ui = Ui::default();
    ui.receive(b.clone());
    ui.change(5);
    let rendered = screen(&mut ui, 130, 32);
    for expected in [
        "Pytest failure",
        "test_example",
        "Run checks",
        "copy for agent",
    ] {
        assert!(rendered.contains(expected), "{expected}")
    }
    b.diagnostics.failures.insert(0, case(10));
    ui.receive(b);
    assert_eq!(ui.sel, 1);
    assert!(screen(&mut ui, 64, 17).contains("test_example"));
}
#[test]
fn pr_ref_and_links_use_the_job_repository() {
    let mut j = job("in_progress");
    assert_eq!(
        j.url(),
        "https://github.com/team/widget/actions/runs/42/job/11"
    );
    assert_eq!(
        j.pr_url().as_deref(),
        Some("https://github.com/team/widget/pull/52")
    );
    assert_eq!(j.base(), Some("main"));
    assert_eq!(j.branch(), "feat/metrics");
    assert_eq!(j.short_sha(), "01234567");
    j.run.pull_requests.clear();
    j.run.event = "push".into();
    assert!(j.pr_url().is_none() && j.base().is_none());
    assert_eq!(j.branch(), "feat/metrics");
}
#[test]
fn estimates_separate_workflow_repo_and_runner_labels_and_exclude_failures() {
    let mut other_wf = finished(999, "success");
    other_wf.run.workflow_id = 8;
    let mut other_repo = finished(888, "success");
    other_repo.repo = "team/another".into();
    let mut other_pool = finished(777, "success");
    other_pool.data.labels = vec!["ubuntu-latest".into()];
    let mut jobs = vec![
        job("in_progress"),
        finished(100, "success"),
        finished(140, "success"),
        finished(4, "failure"),
        other_wf,
        other_repo,
        other_pool,
    ];
    add_estimates(&mut jobs);
    let j = &jobs[0];
    assert_eq!(j.expected, Some((120, 2)));
    assert_eq!(
        j.progress(j.start + 60),
        (50, "~50%".into(), "~01:00".into())
    );
    assert_eq!(
        j.progress(j.start + 130),
        (99, "late".into(), "+00:10".into())
    );
}
#[test]
fn no_estimate_uses_actual_steps_and_identifies_failures() {
    let j = job("in_progress");
    assert_eq!(j.progress(j.start + 400), (50, "1/2".into(), "-".into()));
    assert_eq!(j.step(), "Integration tests");
    let mut bad = finished(20, "failure");
    bad.data.steps[1].conclusion = Some("failure".into());
    assert_eq!(bad.step(), "Integration tests");
}
#[test]
fn name_collision_does_not_misassign_runner_across_repos() {
    let mut b = board();
    let mut other = runner("box", true);
    other.repo = "team/another".into();
    assert!(b.assignment(&other).is_none());
    assert!(b.previous(&other).is_none());
    let mut assigned = job("in_progress");
    assigned.repo = other.repo.clone();
    assigned.data.id = 200;
    b.jobs.push(assigned);
    assert_eq!(b.assignment(&other).unwrap().data.id, 200);
    assert_eq!(b.assignment(&b.runners[1]).unwrap().data.id, 11);
    assert!(b.local(&b.jobs[0]));
    assert!(!b.local(&b.jobs[2]));
}
#[test]
fn queue_and_history_have_stable_time_order() {
    let mut b = board();
    let mut oldest = job("waiting");
    oldest.data.id = 99;
    oldest.created -= 3600;
    b.jobs.push(oldest);
    assert_eq!(
        b.queued().iter().map(|j| j.data.id).collect::<Vec<_>>(),
        vec![99, 12]
    );
    assert_eq!(
        b.history().iter().map(|j| j.data.id).collect::<Vec<_>>(),
        vec![220, 180]
    );
}
#[test]
fn history_and_queue_keep_local_dates_clear_of_durations_and_links() {
    let mut b = board();
    let mut prior = finished(80, "failure");
    prior.data.id = 777;
    prior.start -= 86400;
    prior.end -= 86400;
    let yesterday = short_datetime(prior.end);
    let today = short_datetime(b.jobs[4].end);
    let created = short_datetime(b.jobs[1].created);
    assert_ne!(&yesterday[..5], &today[..5]);
    assert_eq!(today.len(), 11);
    assert_eq!(&today[5..6], " ");
    assert_eq!(&today[6..], &clock(b.jobs[4].end)[..5]);
    assert_eq!(short_datetime(0), "--/-- --:--");
    assert_eq!(short_datetime(i64::MAX), "--/-- --:--");
    b.jobs.push(prior);
    let mut ui = Ui::default();
    ui.receive(b);
    for width in [64, 83, 106, 112, 164, 240] {
        ui.change(2);
        ui.fail_only = true;
        let history = screen(&mut ui, width, 25);
        for (row, stamp) in history.lines().skip(6).take(2).zip([&today, &yesterday]) {
            assert!(
                row.contains("failure") && row.contains(&format!("01:20 {stamp}  ↗")),
                "{row}"
            );
        }
        ui.change(1);
        let queue = screen(&mut ui, width, 25);
        assert!(
            queue
                .lines()
                .nth(6)
                .unwrap()
                .contains(&format!(" {created}  ↗")),
            "{queue}"
        );
    }
}

#[test]
fn wide_layout_keeps_selection_on_refresh_and_shows_branch_context() {
    let mut ui = Ui::default();
    ui.receive(board());
    assert_eq!(ui.sel, 1);
    let mut updated = board();
    updated.runners.reverse();
    ui.receive(updated);
    assert_eq!(ui.sel, 0);
    let view = screen(&mut ui, 142, 34);
    for field in [
        "#52",
        "BRANCH",
        "feat/metrics → main",
        "0123456789abcdef0123456789abcdef01234567",
        "Metrics for builds",
        "Integration tests",
        "Job 11",
        "Run 42",
    ] {
        assert!(view.contains(field), "missing {field}\n{view}");
    }
    ui.click(26, 2);
    assert_eq!(ui.tab, 1);
    assert!(screen(&mut ui, 142, 34).contains("Waiting for assignment"));
    ui.change(2);
    ui.fail_only = true;
    let history = screen(&mut ui, 142, 34);
    assert!(history.contains("Failed step"));
    assert!(!history.contains("Job 220"));
}
#[test]
fn render_all_tabs_at_terminal_breakpoints() {
    let mut ui = Ui::default();
    ui.receive(board());
    for (w, h) in [
        (35, 12),
        (64, 17),
        (78, 23),
        (80, 25),
        (83, 28),
        (105, 29),
        (106, 29),
        (142, 34),
    ] {
        for tab in 0..TABS.len() {
            ui.change(tab);
            ui.shift(isize::MAX);
            let s = screen(&mut ui, w, h);
            assert!(s.contains("STQ"));
            ui.help = true;
            screen(&mut ui, w, h);
        }
    }
}
#[test]
fn long_refs_keep_the_distinguishing_suffix_and_sha() {
    let mut b = board();
    b.jobs[0].run.head_branch = Some(format!("{}feature-1234", "long/".repeat(30)));
    let mut ui = Ui::default();
    ui.receive(b);
    let view = screen(&mut ui, 80, 25);
    assert!(view.contains("feature-1234 → main   01234567"), "{view}");
}

#[test]
fn stale_and_offline_runner_notices_lead_to_health() {
    let mut b = board();
    b.runners[0].status = "offline".into();
    let mut ui = Ui::default();
    ui.receive(b.clone());
    assert!(screen(&mut ui, 142, 34).contains("runner(s) offline"));
    ui.click(4, 3);
    assert_eq!(ui.tab, 3);
    b.updated = now() - 120;
    ui.receive(b);
    assert!(screen(&mut ui, 142, 34).contains("STALE DATA"));
}

#[test]
fn metrics_match_queue_by_pool_and_freeze_on_errors() {
    let mut b = board();
    let mut m = crate::metrics::Metrics::default();
    let mut h = crate::host::Host::default();
    h.cpu = Some(20);
    h.ram = Some((10 << 30, 32 << 30));
    h.disk = Some(250 << 30);
    h.io.busy = Some(10);
    let start = b.updated;
    let v = m.tick(&h, &b, start);
    assert_eq!(v["capacity"]["linux"]["unclaimed"], 0);
    assert_eq!(v["capacity"]["linux"]["idle"], 1);
    assert_eq!(v["capacity"]["linux"]["waiting"], 1);
    b.jobs.retain(|j| j.data.status != "queued");
    for i in 1..=20 {
        m.tick(&h, &b, start + i);
    }
    let v = m.tick(&h, &b, start + 21);
    assert_eq!(v["capacity"]["advice"], "ready");
    h.io.busy = Some(98);
    let v = m.tick(&h, &b, start + 22);
    assert_eq!(v["capacity"]["advice"], "hold");
    h.io.busy = None;
    assert_eq!(m.tick(&h, &b, start + 23)["capacity"]["advice"], "check");
    b.error = true;
    let v = m.tick(&h, &b, start + 24);
    assert_eq!(v["current"]["stale"], true);
    assert_eq!(v["capacity"]["linux"]["unclaimed"], 0);
    assert_eq!(v["capacity"]["advice"], "check");
    let audit: serde_json::Value = serde_json::from_slice(&m.audit()).unwrap();
    assert_eq!(audit["minutes"][0]["disk_peak_pct"], 10);
}
#[test]
fn completed_workflows_have_attempt_links_and_do_not_duplicate() {
    let mut b = board();
    let mut r = b.jobs[0].run.clone();
    r.run_started_at = "2026-12-12T12:00:00Z".into();
    r.updated_at = "2026-12-12T12:03:20Z".into();
    r.conclusion = Some("success".into());
    let run = Finish::from_run(REPO, &r);
    assert_eq!(run.duration_s, Some(200));
    assert_eq!(
        run.url,
        "https://github.com/team/widget/actions/runs/42/attempts/1"
    );
    b.runs = vec![run.clone(), run];
    let h = crate::host::Host::default();
    let mut m = crate::metrics::Metrics::default();
    let v = m.tick(&h, &b, b.updated);
    assert_eq!(v["runs"].as_array().unwrap().len(), 1);
    b.runs[1].attempt = 2;
    b.updated += 1;
    let v = m.tick(&h, &b, b.updated);
    assert_eq!(v["runs"].as_array().unwrap().len(), 2);
    let mut ui = Ui::default();
    ui.receive(b);
    let screen = screen(&mut ui, 142, 34);
    assert!(screen.contains("COMPLETED RUNS"));
    assert!(screen.contains("03:20"));
    assert!(screen.contains(&short_datetime(timestamp("2026-12-12T12:03:20Z"))));
}

#[test]
fn wide_runner_rows_favor_job_text_over_a_long_progress_bar() {
    let mut b = board();
    b.jobs[0].data.name = "npm audit (web-app production dependencies)".into();
    b.jobs[0].run.pull_requests.clear();
    b.jobs[0].run.head_branch = Some("main".into());
    b.jobs[0].run.event = "push".into();
    let mut ui = Ui::default();
    ui.receive(b);
    for width in [180, 186, 250] {
        let view = screen(&mut ui, width, 30);
        let row = view.lines().find(|s| s.contains("npm audit")).unwrap();
        assert!(row.contains("npm audit (web-app production dependencies)"));
        assert!(row.contains("push") && row.matches("main").count() == 1);
        assert_eq!(row.chars().filter(|c| matches!(c, '▰' | '▱')).count(), 22);
    }
}

#[test]
fn rejects_invalid_repositories_and_strips_terminal_controls() {
    assert!(valid_repo("team/a-1.0_b"));
    for bad in [
        "foo",
        "foo/..",
        "../other",
        "a/b/c",
        "/repo",
        "a/b?token",
        "foo/$(cmd)",
        "team/repo\n",
    ] {
        assert!(!valid_repo(bad));
    }
    assert_eq!(safe("a\u{1b}\r\u{202e}b"), "a   b");
}
#[test]
fn artifact_tab_shows_local_and_remote_totals() {
    let mut ui = Ui::default();
    let mut b = board();
    for (source, name) in [("local", "runner-win"), ("github", "sm-host-linux-amd64")] {
        b.artifacts.groups.push(crate::artifacts::Group {
            repo: REPO.into(),
            source: source.into(),
            name: name.into(),
            count: 1,
            bytes: 1 << 20,
            ready: 1,
            reclaim: 1 << 20,
        })
    }
    ui.receive(b);
    ui.change(7);
    let page = screen(&mut ui, 142, 34);
    for part in [
        "8 Artifacts",
        "runner-win",
        "sm-host-linux-amd64",
        "Eligible 2.0 MiB",
        "PC 1.0 MiB",
    ] {
        assert!(page.contains(part), "{part}")
    }
}

#[test]
fn double_click_and_keyboard_open_stable_attempts_and_back_preserves_context() {
    use crossterm::event::KeyCode;
    let mut ui = Ui::default();
    let mut b = board();
    let mut other = finished(9, "success");
    other.run.run_attempt = 2;
    other.data.name = "UNRELATED".into();
    b.jobs.push(other);
    ui.receive(b);
    for (tab, row) in [(0, 8), (1, 6), (2, 6), (3, 7), (4, 6)] {
        ui.change(tab);
        screen(&mut ui, 142, 34);
        ui.click(3, row);
        let selected = ui.sel;
        assert!(!screen(&mut ui, 142, 34).contains("RUN DETAILS"));
        ui.click(3, row);
        let text = screen(&mut ui, 142, 34);
        for key in [
            "RUN DETAILS",
            "42",
            "Attempt 1",
            "Metrics for builds",
            "Integration tests",
            "feat/metrics",
            "#52",
            "box",
            "00:05",
        ] {
            assert!(text.contains(key), "tab {tab}  missing {key}\n{text}");
        }
        assert!(!text.contains("UNRELATED"));
        assert!(ui.detail_key(KeyCode::End));
        assert!(screen(&mut ui, 64, 17).contains("Esc back"));
        assert!(ui.detail_key(KeyCode::Esc));
        assert_eq!((ui.tab, ui.sel), (tab, selected));
        assert!(!ui.detail_key(KeyCode::Esc));
        ui.inspect_selected();
        assert!(screen(&mut ui, 142, 34).contains("RUN DETAILS"));
        ui.click(139, 0);
        assert!(!screen(&mut ui, 142, 34).contains("RUN DETAILS"));
    }
}

#[test]
fn log_run_is_pinned_across_updates_and_never_uses_an_artifact_or_job_id() {
    let mut ui = Ui::default();
    let mut b = board();
    let mut run = Finish::from_run(REPO, &b.jobs[0].run);
    run.workflow = "From completed log".into();
    run.id = 989;
    run.attempt = 3;
    b.runs.push(run);
    ui.receive(b.clone());
    assert!(screen(&mut ui, 142, 34).contains("From completed log"));
    ui.click(5, 24);
    b.runs[0].id = 111;
    ui.receive(b.clone());
    ui.click(5, 24);
    assert!(!screen(&mut ui, 142, 34).contains("RUN DETAILS"));
    ui.click(5, 24);
    ui.receive(board());
    let text = screen(&mut ui, 142, 34);
    for expected in [
        "RUN DETAILS",
        "111",
        "Attempt 3",
        "From completed log",
        "No jobs available",
    ] {
        assert!(text.contains(expected), "missing {expected}\n{text}")
    }
    assert!(!text.contains("Integration tests"));
}

#[test]
fn run_detail_lookup_is_scoped_to_the_attempt_and_repo() {
    use crate::inspect::Key;
    let key = Key::parse("/api/run/team/widget/42/1").unwrap();
    assert_eq!(key.path(), "/api/run/team/widget/42/1");
    assert_eq!(
        key.url(),
        "https://github.com/team/widget/actions/runs/42/attempts/1"
    );
    let mut b = board();
    let mut wrong_repo = b.jobs[0].clone();
    wrong_repo.repo = "team/another".into();
    b.jobs.push(wrong_repo);
    let d = key.snapshot(&b).unwrap();
    assert_eq!(d.jobs.len(), 5);
    assert_eq!(d.jobs[0]["steps"][1]["name"], "Integration tests");
    assert!(Key::new(REPO, 42, 2).unwrap().snapshot(&b).is_none());
    for bad in [
        "/api/run/team/widget/42/1?url=x",
        "/api/run/team/../42/1",
        "/api/run/team/widget/0/1",
        "/api/run/bad//42/1",
        "/api/run/team/widget/42/1/2",
    ] {
        assert!(Key::parse(bad).is_none())
    }
}

#[test]
fn failure_detail_keeps_diagnosis_in_history() {
    let mut ui = Ui::default();
    let mut b = board();
    let mut case = crate::diagnostics::Failure {
        info: crate::metrics::job_info(&b.jobs[4], now()),
        ..Default::default()
    };
    case.diagnosis.title = "Local diagnosis".into();
    case.diagnosis.next = "Check failed step".into();
    b.diagnostics.failures.push(case);
    b.jobs.clear();
    ui.receive(b);
    ui.change(5);
    screen(&mut ui, 142, 34);
    ui.click(4, 6);
    ui.click(4, 6);
    let text = screen(&mut ui, 142, 34);
    assert!(text.contains("Local diagnosis") && text.contains("Check failed step"))
}

#[test]
fn failures_are_prominent_but_skips_delays_and_cancellations_are_not_errors() {
    use ratatui::style::Color;
    for status in [
        "error",
        "failed",
        "failure",
        "cancelled_by_error",
        "timed_out",
        "startup_failure",
        "action_required",
    ] {
        assert!(failed_status(status))
    }
    for status in [
        "waiting",
        "queued",
        "neutral",
        "late",
        "cancelled",
        "skipped",
        "success",
    ] {
        assert!(!failed_status(status))
    }
    let mut b = board();
    let mut failure = finished(100, "timed_out");
    failure.data.steps[1].status = "completed".into();
    failure.data.steps[1].conclusion = Some("timed_out".into());
    assert_eq!(failure.step(), "Integration tests");
    let mut r = Finish::from_run(REPO, &failure.run);
    r.result = "timed_out".into();
    b.runs.push(r);
    b.jobs = vec![failure, finished(60, "cancelled")];
    let mut ui = Ui::default();
    ui.receive(b);
    let rect = Rect::new(0, 0, 142, 34);
    let red = Color::Rgb(255, 107, 94);
    let mut buf = Buffer::empty(rect);
    ui.render(&mut buf);
    assert_eq!(buf[(30, 24)].fg, red);
    ui.change(2);
    buf.reset();
    ui.render(&mut buf);
    assert_eq!(buf[(0, 6)].fg, red);
    assert_eq!(buf[(1, 6)].symbol(), "×");
    assert_ne!(buf[(1, 7)].fg, red);
    ui.inspect_selected();
    buf.reset();
    ui.render(&mut buf);
    assert_eq!(buf[(1, 1)].fg, red);
    assert_eq!(buf[(1, 6)].fg, red);
    assert_eq!(buf[(1, 7)].fg, red);
    assert_ne!(buf[(1, 8)].fg, red);
    assert_eq!(buf[(1, 9)].fg, red);
}

#[test]
fn commands_are_filtered_pinned_and_can_be_dismissed() {
    use crossterm::event::{KeyCode as K, KeyEvent, KeyModifiers as M};
    let mut ui = Ui {
        configured: vec![REPO.into()],
        ..Default::default()
    };
    let mut b = board();
    for j in &mut b.jobs {
        j.run.status = "in_progress".into();
    }
    ui.receive(b.clone());
    ui.change(1);
    let _ = screen(&mut ui, 142, 34);
    assert!(ui.command_key(KeyEvent::new(K::Char('k'), M::CONTROL)));
    let open = screen(&mut ui, 142, 34);
    assert!(
        open.contains("Worktrees") && open.contains("Cancel entire run"),
        "{open}"
    );
    assert!(!open.contains("Retry failed"));
    for c in "worktre".chars() {
        ui.command_key(KeyEvent::from(K::Char(c)));
    }
    let filtered = screen(&mut ui, 64, 17);
    assert!(filtered.contains("Worktrees") && !filtered.contains("Cancel entire run"));
    ui.command_key(KeyEvent::new(K::Char('u'), M::CONTROL));
    for j in &mut b.jobs {
        j.run.id = 99;
        j.run.status = "completed".into();
        j.run.conclusion = Some("failure".into());
        j.data.status = "completed".into();
        j.data.conclusion = Some("failure".into());
    }
    ui.receive(b);
    assert!(screen(&mut ui, 142, 34).contains("Run 42"));
    ui.command_key(KeyEvent::from(K::Esc));
    assert!(ui.palette.is_none());
    ui.change(2);
    ui.command_key(KeyEvent::from(K::F(2)));
    let text = screen(&mut ui, 142, 34);
    assert!(
        text.contains("Retry failed jobs")
            && text.contains("Retry selected job")
            && !text.contains("Cancel entire"),
        "{text}"
    );
}

#[test]
fn worktree_shortcut_and_flag_show_intent_without_network() {
    use crossterm::event::{KeyCode as K, KeyEvent};
    let mut ui = Ui {
        configured: vec![REPO.into()],
        ..Default::default()
    };
    ui.receive(board());
    ui.watch.seed(REPO);
    let board = screen(&mut ui, 162, 34);
    assert!(board.contains("F3 1 conflict"));
    assert!(ui.command_key(KeyEvent::from(K::F(3))));
    let panel = screen(&mut ui, 142, 34);
    for s in [
        "WORKTREES",
        "#20 api",
        "#21 app",
        "login.method",
        "passkey",
        "password",
        "assumption",
        "X copy",
    ] {
        assert!(panel.contains(s), "{s}\n{panel}");
    }
    assert!(screen(&mut ui, 64, 17).contains("CONFLICT"));
    ui.command_key(KeyEvent::from(K::Char('2')));
    let prs = screen(&mut ui, 142, 34);
    assert!(
        prs.contains("PULL REQUEST") && prs.contains("passkey") && !prs.contains("password"),
        "{prs}"
    );
    ui.command_key(KeyEvent::from(K::Down));
    let second = screen(&mut ui, 142, 34);
    assert!(second.contains("password") && !second.contains("passkey"));
    ui.command_key(KeyEvent::from(K::Enter));
    assert!(screen(&mut ui, 64, 17).contains("Enter back"));
    ui.command_key(KeyEvent::from(K::Esc));
    ui.command_key(KeyEvent::from(K::Char('4')));
    assert!(screen(&mut ui, 64, 17).contains("No shared paths"));
    ui.command_key(KeyEvent::from(K::Char('1')));
    assert!(screen(&mut ui, 64, 17).contains("No local worktrees"));
    ui.command_key(KeyEvent::from(K::F(3)));
    assert!(ui.palette.is_none());
}

// Optional screenshot fixture from the desktop collector, never from GitHub.
// Standard tests use a synthetic inventory and perform no network or file I/O.
#[test]
fn local_checkout_rows_keep_paths_in_selected_details() {
    use crossterm::event::{KeyCode as K, KeyEvent};
    let demo = std::env::var("STQ_RENDER_LOCAL").ok();
    let mut b = board();
    let mut ui = Ui {
        configured: vec![REPO.into()],
        ..Default::default()
    };
    let report = if let Some(repo) = demo.as_ref() {
        assert!(valid_repo(repo));
        let r: crate::worktrees::Report = serde_json::from_str(
            &crate::dashboard::get(&format!("/api/worktrees/{repo}")).unwrap(),
        )
        .unwrap();
        ui.configured = vec![repo.clone()];
        b.repos = vec![repo.clone()];
        r
    } else {
        let mut r = crate::worktrees::Report::default();
        r.repo = REPO.into();
        let mut value = json!(r);
        for i in 0..4 {
            let mut task = json!({"branch":format!("feature/{i}"),"name":format!("Work {i}"),"sha":"0123456","pr":null,"worktree":format!("C:/checkout-{i}"),"tracking":"origin/main",
            "checkout":{"base":"origin/main","base_sha":"987","behind":1,"ahead":3,"locked":false,"prunable":false,"detached":false,"number":null,"pr_state":"open"},
            "uncommitted":0,"paths":[],"decisions":[],"contracts":[],"migrations":{},"versions":{},"host_floor":null});
            if i == 3 {
                task["uncommitted"] = 2.into();
            }
            value["tasks"].as_array_mut().unwrap().push(task)
        }
        serde_json::from_value(value).unwrap()
    };
    ui.receive(b);
    ui.watch.seed_render(report);
    ui.command_key(KeyEvent::from(K::F(3)));
    ui.command_key(KeyEvent::from(K::Char('1')));
    let mut buf = Buffer::empty(Rect::new(0, 0, 144, 30));
    ui.render(&mut buf);
    if demo.is_some() {
        let mut rows = Vec::new();
        for y in 0..30 {
            let mut line = vec![];
            for x in 0..144 {
                let cell = &buf[(x, y)];
                let color = |c| {
                    if let ratatui::style::Color::Rgb(r, g, b) = c {
                        format!("#{r:02x}{g:02x}{b:02x}")
                    } else {
                        String::new()
                    }
                };
                line.push(json!([
                    cell.symbol(),
                    color(cell.fg),
                    color(cell.bg),
                    cell.modifier.contains(ratatui::style::Modifier::BOLD)
                ]));
            }
            rows.push(line)
        }
        std::fs::write(".local/worktree-buffer.json", json!(rows).to_string()).unwrap();
    } else {
        for width in [64, 86, 100, 124, 162] {
            let output = screen(&mut ui, width, 30);
            assert!(
                output.contains("feature/3")
                    && output.contains("2 edits")
                    && output.contains("C:/checkout-0")
                    && !output.contains("C:/checkout-1"),
                "{output}"
            );
            if width >= 118 {
                assert!(output.contains("↓1  ↑3"))
            }
        }
        ui.command_key(KeyEvent::from(K::Down));
        let output = screen(&mut ui, 144, 30);
        assert!(output.contains("C:/checkout-1") && !output.contains("C:/checkout-0"));
    }
}

#[test]
fn board_leads_with_ranked_problems_and_their_evidence() {
    let mut ui = Ui::default();
    ui.receive(problem_board());
    ui.change(BOARD);
    let view = screen(&mut ui, 161, 38);
    for part in [
        "Main is green in widget and gadget. 3 problems need you.",
        "Start here: test_keeps_owner fails on #43 and #47.",
        "No main result in the last 24 hours for tools.",
        "The same test failed on 2 PRs.",
        "team/widget #43 and #47",
        "No space left on device",
        "Runner offline",
        "2 running, 1 waiting",
        "1 passed, 1 failed",
        "1 offline",
    ] {
        assert!(view.contains(part), "{part}\n{view}");
    }
    for repo in ["widget", "gadget", "tools"] {
        assert!(view.matches(repo).count() > 1, "{repo}\n{view}");
    }
    assert!(ui.headline.is_none());
    ui.large = true;
    screen(&mut ui, 161, 38);
    assert!(ui.headline.is_some());
}
#[test]
fn board_selection_stays_on_the_problem_when_ranking_changes() {
    let mut ui = Ui::default();
    let mut b = problem_board();
    ui.receive(b.clone());
    ui.change(BOARD);
    screen(&mut ui, 161, 38);
    ui.shift(1);
    assert!(screen(&mut ui, 161, 38).contains("A self-hosted runner ran out of disk space."));
    // Only the disk problem and the offline runner remain.
    b.attention.as_mut().unwrap().items.truncate(2);
    ui.receive(b.clone());
    let view = screen(&mut ui, 161, 38);
    assert!(view.contains("A self-hosted runner ran out of disk space."));
    assert_eq!(ui.sel, 0);
    // Rows open by mouse, and I opens the exact attempt.
    ui.click(5, 10);
    assert!(screen(&mut ui, 161, 38).contains("Check the host and runner service"));
    ui.shift(-1);
    b.runs.push(Finish::from_run(REPO, &b.jobs[0].run));
    ui.receive(b);
    ui.rotate();
    assert_eq!(ui.repo, 1);
    assert!(!screen(&mut ui, 161, 38).contains("Runner offline"));
}
#[test]
fn board_never_gives_an_all_clear_without_evidence() {
    let mut ui = Ui::default();
    let mut b = problem_board();
    b.runners.retain(|r| r.online());
    b.attention = None;
    ui.receive(b.clone());
    ui.change(BOARD);
    let view = screen(&mut ui, 161, 38);
    assert!(view.contains("older version") && !view.contains("Go build"));
    b.attention = Some(Attention::default());
    ui.receive(b.clone());
    let view = screen(&mut ui, 161, 38);
    assert!(
        view.contains("No alarms.") && !view.contains("Go build"),
        "{view}"
    );
    b.day.as_mut().unwrap()[3].outcome = "passed".into();
    ui.receive(b.clone());
    assert!(screen(&mut ui, 161, 38).contains("Go build."));
    b.error = true;
    ui.receive(b);
    assert!(screen(&mut ui, 161, 38).contains("This data is out of date."));
}
