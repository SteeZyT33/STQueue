use super::*;
use std::{fs, process::Command};

#[test]
fn scope_requires_exact_test_and_verified_merge() {
    let head = "a".repeat(40);
    let base = "b".repeat(40);
    let m = "c".repeat(40);
    let log=format!("2026-01-01T00:00:00Z HEAD is now at ccccccc Merge {head} into {base}\n{m}\n##[group]Run source ../secrets.sh\nFAILED elsewhere/test_ok.py::test_case[private-value] - output\nFAILED test_other.py::test_ignored\nFAILED test_ok.py::bad;command\n____ test_case[private-value] ____\nFile \"temp/file.py\", line 5, in start");
    let e = parse(&log, &head, "test_ok.py", "test_case");
    assert_eq!(e.merge, Some((m, base)));
    assert_eq!(e.failed, BTreeSet::from(["test_case".into()]));
    assert_eq!(e.frames.len(), 1);
    assert!(e.scripts.is_empty());
    assert!(parse(&log, &"f".repeat(40), "test_ok.py", "test_case")
        .merge
        .is_none());
    assert!(!supported(
        &json!({"diagnosis":{"signature":"pytest:../test.py::test_bad"}})
    ));
}
#[test]
fn evidence_belongs_to_the_named_test() {
    let log = "File \"start.py\", line 1, in boot
=================================== FAILURES ===================================
____________________________________ test_a ____________________________________
File \"a.py\", line 2, in check
_ _ _ _ _ _ _ _ _ _
File \"helper.py\", line 3, in check
_________________________ TestSocket.test_b[case one] __________________________
folder = PosixPath('/tmp/long')
File \"b.py\", line 4, in bind
E   OSError: AF_UNIX path too long
=========================== short test summary info ============================
FAILED tests/test_one.py::test_a - assert 1 == 2
FAILED tests/test_two.py::TestSocket::test_b[case one] - OSError: AF_UNIX path too long";
    let files = |e: &Evidence| e.frames.iter().map(|f| f.0.clone()).collect::<Vec<_>>();
    let a = parse(log, "", "test_one.py", "test_a");
    assert_eq!(files(&a), ["a.py", "helper.py"]);
    assert!(!a.socket_error && a.folders.is_empty());
    let b = parse(log, "", "test_two.py", "test_b");
    assert_eq!(files(&b), ["b.py"]);
    assert!(b.socket_error && b.folders.len() == 1);
    // A lone failure keeps evidence printed outside its section.
    let lone = log.lines().filter(|l| !l.contains("test_two.py"));
    let a = parse(
        &lone.collect::<Vec<_>>().join("\n"),
        "",
        "test_one.py",
        "test_a",
    );
    assert_eq!(files(&a), ["start.py", "a.py", "helper.py"]);
    // Section titles cannot separate the same test name in two files.
    let twin = log.replace("test_two.py::TestSocket::test_b", "test_two.py::test_a");
    assert!(files(&parse(&twin, "", "test_one.py", "test_a")).is_empty());
}
#[test]
fn unique_file_and_symbol_or_no_guess() {
    let paths = BTreeSet::from(["tests/test_api.py", "apps/test_api.py", "src/service.py"]);
    assert_eq!(resolve(&paths, "test_api.py"), None);
    let root = BTreeSet::from(["test_api.py", "tests/test_api.py"]);
    assert_eq!(resolve(&root, "test_api.py"), None);
    assert_eq!(
        resolve(&root, "/work/tests/test_api.py"),
        Some("tests/test_api.py")
    );
    assert_eq!(
        resolve(&paths, "/checkout/tests/test_api.py"),
        Some("tests/test_api.py")
    );
    assert_eq!(
        resolve(&paths, "backend/service.py"),
        Some("src/service.py")
    );
    assert!(function(&["def fake():", "    pass", "def fake():"], "fake").is_none());
    let src = [
        "@pytest.fixture",
        "def port():",
        "    return 5",
        "def send():",
        "    pass",
        "def end():",
        "    pass",
        "def test_it(port):",
        "    send()",
    ];
    let facts = test_sites("test_a.py", &src, "test_it").unwrap();
    assert_eq!(
        facts.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
        ["test_it", "port", "send"]
    );
}
#[test]
fn ignores_missing_or_cross_branch_passes() {
    let f = json!({"repo":"a/b","pr":2,"branch":"topic","job":"check","workflow":"Test","end":4});
    let mut pass = f.clone();
    pass["end"] = 1.into();
    pass["sha"] = "c".repeat(40).into();
    pass["status"] = "success".into();
    let mut unrelated = pass.clone();
    unrelated["branch"] = "another".into();
    assert_eq!(prior(&json!({"jobs":[unrelated]}), &f), None);
    assert_eq!(
        prior(&json!({"jobs":[pass]}), &f),
        Some("c".repeat(40).as_str())
    );
}
#[test]
fn traces_recorded_objects_and_ranks_specific_evidence_over_old_code() {
    let root = std::env::temp_dir().join(format!("stq-trace-{}", getrandom::u64().unwrap()));
    fs::create_dir(&root).unwrap();
    let git = |args: &[&str]| {
        let result = Command::new("git")
            .current_dir(&root)
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "commit.gpgSign=false",
                "-c",
                "core.hooksPath=disabled",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(result.status.success(), "{args:?}");
        String::from_utf8(result.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-q"]);
    fs::write(
        root.join("test_app.py"),
        "def test_echo():\n    s.bind(str(folder / 'name.sock'))\n",
    )
    .unwrap();
    fs::write(
        root.join("transport.py"),
        "def start():\n    s.bind(address)\n    raise OSError\n",
    )
    .unwrap();
    git(&["add", "."]);
    git(&["commit", "-qm", "old"]);
    let old = git(&["rev-parse", "HEAD"]);
    fs::write(
        root.join("temp.sh"),
        "TMPDIR=\"/dev/shm/jobs-$RUNNER_NAME\"\n",
    )
    .unwrap();
    git(&["add", "temp.sh"]);
    git(&["commit", "-qm", "use shared memory"]);
    let change = git(&["rev-parse", "HEAD"]);
    git(&["commit", "--allow-empty", "-qm", "unrelated"]);
    let head = git(&["rev-parse", "HEAD"]);
    let tree = git(&["rev-parse", "HEAD^{tree}"]);
    let merge = git(&[
        "commit-tree",
        &tree,
        "-p",
        &change,
        "-p",
        &head,
        "-m",
        "integration",
    ]);
    fs::write(root.join("temp.sh"), "other content\n").unwrap();
    let log=format!("HEAD is now at {} Merge {head} into {change}\n{merge}\n##[group]Run source temp.sh && pytest\nfolder = PosixPath('/dev/shm/jobs-{}')\nFile \"/private/transport.py\", line 3, in start\nFAILED fake/test_app.py::test_echo[hidden] - AF_UNIX path too long",&merge[..8],"x".repeat(100));
    let mut e = parse(&log, &head, "test_app.py", "test_echo");
    let f = json!({"id":7,"repo":"a/b","sha":head,"diagnosis":{"signature":"pytest:test_app.py::test_echo"}});
    let repo = Checkout {
        dir: &root,
        deadline: Instant::now() + Duration::from_secs(20),
    };
    let report = analyze(&repo, &Value::Null, &f, &e).unwrap();
    assert_eq!(report["revision"], merge);
    assert_eq!(report["shared"], true);
    assert_eq!(report["candidates"][0]["sha"], change);
    assert_eq!(report["candidates"][1]["sha"], old);
    assert_eq!(report["trace"][2]["role"], "socket bind site");
    assert!(!report.to_string().contains("hidden"));
    assert!(!report.to_string().contains("/private"));
    e.merge = Some((merge, old));
    assert!(analyze(&repo, &Value::Null, &f, &e).is_err());
    fs::remove_dir_all(root).unwrap();
}
