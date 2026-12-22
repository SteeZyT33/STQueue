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
        let code = check(&command, reuse, &self.repo, &self.store, &mut out);
        (code, String::from_utf8(out).unwrap())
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
