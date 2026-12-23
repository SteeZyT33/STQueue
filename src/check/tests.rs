use super::*;

struct Fixture {
    root: PathBuf,
    repo: PathBuf,
    store: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let root = env::temp_dir().join(format!("stq-check-{}", getrandom::u64().unwrap()));
        let f = Self {
            repo: root.join("repo"),
            store: root.join("checks"),
            root,
        };
        fs::create_dir_all(&f.repo).unwrap();
        f.git(&["init", "-q"]);
        // More output than the tail that is read back.
        fs::write(
            f.repo.join("big.txt"),
            "a long line of output\n".repeat(100_000),
        )
        .unwrap();
        f.commit();
        f
    }
    fn git(&self, args: &[&str]) {
        let done = Command::new("git")
            .current_dir(&self.repo)
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
            ])
            .args([
                "-c",
                "commit.gpgSign=false",
                "-c",
                "core.hooksPath=disabled",
            ])
            .args(["-c", "core.autocrlf=false"])
            .args(args)
            .output()
            .unwrap();
        assert!(done.status.success(), "{args:?}");
    }
    fn commit(&self) {
        self.git(&["add", "."]);
        self.git(&["commit", "-qm", "change", "--allow-empty"]);
    }
    fn run(&self, reuse: bool, command: &[&str]) -> (Result<i32, String>, String) {
        let command: Vec<_> = command.iter().map(|s| s.to_string()).collect();
        let mut out = vec![];
        let code = check(&command, reuse, None, &self.repo, &self.store, &mut out);
        (code, String::from_utf8(out).unwrap())
    }
    fn run_report(&self, command: &[&str], report: &str) -> String {
        let command: Vec<_> = command.iter().map(|s| s.to_string()).collect();
        let mut out = vec![];
        let report = Some(Path::new(report));
        check(&command, false, report, &self.repo, &self.store, &mut out).unwrap();
        String::from_utf8(out).unwrap()
    }
    fn receipts(&self) -> Vec<(PathBuf, Receipt)> {
        fs::read_dir(&self.store)
            .into_iter()
            .flatten()
            .map(|f| f.unwrap().path())
            .filter(|p| p.extension().unwrap() == "json")
            .map(|p| {
                let r = serde_json::from_slice(&fs::read(&p).unwrap()).unwrap();
                (p, r)
            })
            .collect()
    }
    fn change(&self, edit: impl Fn(&mut Receipt)) {
        for (path, mut r) in self.receipts() {
            edit(&mut r);
            fs::write(path, serde_json::to_vec(&r).unwrap()).unwrap();
        }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}
const PASS: &[&str] = &["git", "--version"];
const FAIL: &[&str] = &["git", "rev-parse", "--verify", "missing"];

#[test]
fn passes_through_the_exit_code_and_keeps_the_log() {
    let f = Fixture::new();
    let (code, out) = f.run(false, PASS);
    assert_eq!(code, Ok(0));
    assert!(out.starts_with("PASSED · ") && !out.contains("git version"));
    let r = f.receipts().remove(0).1;
    assert!(r.clean && r.commit.is_some_and(|c| c.len() == 40));
    assert!(fs::read_to_string(r.log)
        .unwrap()
        .starts_with("git version"));

    let (code, out) = f.run(false, FAIL);
    assert_eq!(code, Ok(128));
    assert!(out.contains("FAILED · ") && out.contains("  fatal: Needed a single revision"));
    assert_eq!(f.receipts().len(), 2);
}
#[test]
fn reuse_is_opt_in_and_needs_an_identical_recent_pass() {
    let f = Fixture::new();
    let reused = |command: &[&str]| {
        let before = f.receipts().len();
        let (code, out) = f.run(true, command);
        assert!(code.is_ok());
        let skipped = out.starts_with("PASSED earlier");
        assert_eq!(f.receipts().len() == before, skipped);
        skipped
    };
    assert!(!reused(PASS));
    assert!(reused(PASS));
    assert_eq!(f.run(false, PASS).0, Ok(0));
    assert_eq!(f.receipts().len(), 2, "runs by default");
    assert!(!reused(&["git", "--version", "--build-options"]));

    fs::write(f.repo.join("new.txt"), "untracked").unwrap();
    assert!(!reused(PASS), "untracked file");
    assert!(!reused(PASS), "a pass with local changes never counts");
    f.commit();
    assert!(!reused(PASS), "new commit");
    assert!(reused(PASS));

    f.change(|r| r.finished -= REUSE_FOR);
    assert!(!reused(PASS), "expired");
    f.change(|r| r.program.size += 1);
    assert!(!reused(PASS), "program changed");
    assert!(reused(PASS));
    f.change(|r| r.exit_code = Some(1));
    assert!(!reused(PASS), "latest run failed");
}
#[test]
fn an_earlier_pass_never_hides_a_later_failure() {
    let f = Fixture::new();
    let skipped = || f.run(true, PASS).1.starts_with("PASSED earlier");
    f.run(false, PASS).0.unwrap();
    f.run(false, PASS).0.unwrap();
    assert!(skipped());
    let newest = f.receipts().iter().map(|(_, r)| r.finished).max().unwrap();
    // The later run failed and left a file behind that was since removed.
    f.change(|r| {
        if r.finished == newest {
            r.exit_code = Some(1);
            r.clean = false;
        }
    });
    assert!(!skipped());
    // Two runs finished at the same moment and one of them failed.
    let mut fail = true;
    for (path, mut r) in f.receipts() {
        r.finished = newest;
        r.clean = true;
        r.exit_code = Some(i32::from(std::mem::take(&mut fail)));
        fs::write(path, serde_json::to_vec(&r).unwrap()).unwrap();
    }
    assert!(!skipped());
}
#[test]
fn failures_always_run_again() {
    let f = Fixture::new();
    for runs in 1..=2 {
        assert_eq!(f.run(true, FAIL).0, Ok(128));
        assert_eq!(f.receipts().len(), runs);
    }
}
#[test]
fn a_missing_program_runs_nothing() {
    let f = Fixture::new();
    let (code, _) = f.run(false, &["stq-no-such-program"]);
    assert!(code.unwrap_err().contains("Nothing was run"));
    assert!(f.receipts().is_empty());
}
#[test]
fn a_very_large_log_stays_complete_on_disk_and_short_on_screen() {
    let f = Fixture::new();
    let (code, out) = f.run(false, &["git", "show", "HEAD:big.txt"]);
    assert_eq!(code, Ok(0));
    assert!(out.len() < 1000);
    let log = f.receipts().remove(0).1.log;
    assert_eq!(fs::metadata(&log).unwrap().len(), 2_200_000);
    assert!(tail(&log).unwrap().len() < 50_000);
}
#[test]
fn names_failed_tests_from_common_runners() {
    let lines: Vec<_> = "test locator::tests::one ... FAILED
test locator::tests::two ... ok
FAILED tests/test_api.py::test_get[a b] - assert 1 == 2
FAIL: test_sum (test_math.Sums)
ERROR: could not connect
test result: FAILED. 1 passed; 1 failed"
        .lines()
        .map(str::to_owned)
        .collect();
    assert_eq!(
        failed_tests(&lines),
        [
            "locator::tests::one",
            "tests/test_api.py::test_get[a b]",
            "test_sum (test_math.Sums)"
        ]
    );
}

#[test]
fn reads_only_a_junit_report_written_by_this_run() {
    let f = Fixture::new();
    let report = r#"<?xml version="1.0"?><testsuites><testsuite>
        <testcase classname="walls" name="loads"/>
        <testcase classname="walls" name="height"><failure message="expected 3&#10;got 4">stack</failure></testcase>
        <testcase name="setup"><error>password=hunter22</error></testcase>
        </testsuite></testsuites>"#;
    fs::write(f.repo.join("saved.xml"), report).unwrap();
    f.commit();
    fs::remove_file(f.repo.join("saved.xml")).unwrap();
    // Writes the report, then fails because the second path does not exist.
    let command = ["git", "checkout-index", "-f", "saved.xml", "missing"];
    let out = f.run_report(&command, "saved.xml");
    assert!(
        out.contains("Failed test: walls::height\n  expected 3\n"),
        "{out}"
    );
    assert!(out.contains("Failed test: setup\n  password=[hidden]\n"));
    assert!(!out.contains("loads"));

    let out = f.run_report(&["git", "rev-parse", "--verify", "missing"], "saved.xml");
    assert!(out.contains("JUnit report not used: this run did not write it."));
    let bad = f.root.join("bad.xml");
    fs::write(&bad, "<testsuite>").unwrap();
    assert!(evidence::junit(&bad).is_err());
}
#[test]
fn excerpt_shows_the_first_error_and_the_end() {
    let mut lines: Vec<_> = (0..60).map(|n| format!("line {n}")).collect();
    lines[20] = "thread 'a' panicked at src/a.rs:4:5:".into();
    let text = evidence::excerpt(&lines);
    assert_eq!(text.len(), 21);
    assert!(text[0].contains("panicked") && text[10] == "..." && text[20] == "line 59");
    assert_eq!(evidence::excerpt(&lines[21..]).len(), 20);
}
#[test]
fn masks_likely_secrets_and_keeps_ordinary_text() {
    let key = format!("ghp_{}", "a1".repeat(18));
    for (line, expected) in [
        (format!("using {key}"), "using [hidden]".to_string()),
        (
            "DB_PASSWORD=abc run".into(),
            "DB_PASSWORD=[hidden] run".into(),
        ),
        (
            r#"{"api_key": "abc"}"#.into(),
            r#"{"api_key": [hidden]"#.into(),
        ),
        (
            "Authorization: Bearer abc.def".into(),
            "Authorization: Bearer [hidden]".into(),
        ),
        (
            "at https://me:pw@host.test/x".into(),
            "at https://[hidden]@host.test/x".into(),
        ),
    ] {
        assert_eq!(evidence::redact(&line), expected);
    }
    for line in [
        "test token::tests::parse ... FAILED",
        "assertion `left == right` failed",
        "  left: 3",
        "see https://docs.test/a",
    ] {
        assert_eq!(evidence::redact(line), line);
    }
}
