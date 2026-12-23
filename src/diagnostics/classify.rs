//! Recognise evidence locally. Never retain log lines, assertion payloads, or test parameters.
use serde::{Deserialize, Serialize};
#[derive(Default, Clone, Debug, Serialize, Deserialize)]
pub struct Finding {
    pub category: String,
    pub title: String,
    pub confidence: String,
    pub evidence: String,
    pub next: String,
    pub source: String,
    pub signature: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed_tests: Option<usize>,
    // Fingerprint of a single failed test's directory, file, class and name. Never the path itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test_key: Option<String>,
    // Fixed vocabulary only. Never save assertion values or arbitrary log text.
    #[serde(default)]
    pub signals: Vec<String>,
}
fn finding(
    category: &str,
    title: &str,
    confidence: &str,
    evidence: &str,
    next: &str,
    source: &str,
) -> Finding {
    Finding {
        category: category.into(),
        title: title.into(),
        confidence: confidence.into(),
        evidence: evidence.into(),
        next: next.into(),
        source: source.into(),
        signature: title.into(),
        failed_tests: None,
        test_key: None,
        signals: vec![],
    }
}
pub(crate) fn strip_ansi(line: &str) -> String {
    let mut out = String::new();
    let mut chars = line.chars().take(4096).peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' && chars.next_if_eq(&'[').is_some() {
            for c in chars.by_ref() {
                if ('@'..='~').contains(&c) {
                    break;
                }
            }
        } else if !c.is_control() || c == '\t' {
            out.push(c)
        }
    }
    out
}
// FNV-1a, so a saved key stays comparable across releases.
fn test_key(node: &str) -> String {
    let id = node.split('[').next().unwrap_or_default();
    let hash = id.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        let b = if b == b'\\' { b'/' } else { b };
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("{hash:016x}")
}
fn test_name(node: &str) -> Option<String> {
    let mut segments = node.split('[').next()?.rsplit("::");
    let name = segments.next()?;
    if !name.starts_with("test_")
        || name.len() > 125
        || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return None;
    }
    let file = segments.last()?.rsplit(['\\', '/']).next()?;
    if file.starts_with("test_")
        && file.ends_with(".py")
        && file.len() < 100
        && file
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.".contains(&b))
    {
        Some(format!("{file}::{name}"))
    } else {
        Some(name.into())
    }
}
// Names only. Rust and unittest print no parameters or assertion text on these lines.
fn other_test(line: &str) -> Option<(&'static str, Option<String>)> {
    let valid = |name: &str| {
        (name.len() <= 200
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.:".contains(&b)))
        .then(|| name.to_owned())
    };
    if let Some(node) = line
        .strip_prefix("test ")
        .and_then(|s| s.strip_suffix(" ... FAILED"))
    {
        let name = node.split(" - ").next().unwrap_or("");
        return Some(("cargo", valid(name).filter(|n| !n.contains('.'))));
    }
    let (name, class) = line
        .strip_prefix("FAIL: ")
        .or_else(|| line.strip_prefix("ERROR: "))?
        .strip_suffix(')')?
        .split_once(" (")?;
    if !name.starts_with("test") {
        return None;
    }
    // Python 3.11 and later repeat the method name inside the brackets.
    let class = class.strip_suffix(&format!(".{name}")).unwrap_or(class);
    Some(("unittest", valid(&format!("{class}.{name}"))))
}
pub fn analyze(status: &str, bytes: &[u8], source: &str) -> Finding {
    let mut names = Vec::new();
    let mut key = None;
    let mut others = Vec::new();
    let mut signals = Vec::new();
    let (
        mut cases,
        mut quota,
        mut budget,
        mut privilege,
        mut disk,
        mut docker,
        mut policy,
        mut runner,
        mut auth,
        mut build,
        mut timed,
        mut tests,
    ) = (
        0,
        false,
        false,
        false,
        false,
        false,
        false,
        false,
        false,
        false,
        status == "timed_out",
        false,
    );
    for raw in bytes.split(|c| *c == b'\n') {
        let clean = strip_ansi(&String::from_utf8_lossy(&raw[..raw.len().min(8192)]));
        let msg = clean.trim();
        let msg = msg
            .split_once("Z ")
            .filter(|(stamp, _)| {
                stamp.len() <= 30 && stamp.contains('T') && stamp.starts_with("20")
            })
            .map_or(msg, |(_, s)| s)
            .trim();
        if let Some(rest) = msg.strip_prefix("FAILED ") {
            let node = rest.split_whitespace().next().unwrap_or_default();
            if let Some(name) = test_name(node) {
                cases += 1;
                key = Some(test_key(node));
                if names.len() < 4 && !names.contains(&name) {
                    names.push(name)
                }
            }
        }
        others.extend(other_test(msg));
        let line = msg.to_ascii_lowercase();
        if line.starts_with("##[command]")
            || line.starts_with("##[group]")
            || line.starts_with("run ")
        {
            continue;
        }
        let error = source == "annotation"
            || line.starts_with("##[error]")
            || line.starts_with("error")
            || line.starts_with("fatal:")
            || line.starts_with("failed ")
            || line.starts_with("e ")
            || line.starts_with("oserror:")
            || line.starts_with("permissionerror:")
            || line.starts_with("cannot ")
            || line.starts_with("the ");
        if error {
            for (pattern, fact) in [
                ("fixture source mismatch", "fixture source mismatch"),
                ("af_unix path too long", "Unix socket path too long"),
                (
                    "dependentobjectsstillexisterror",
                    "dependent database objects prevent schema change",
                ),
                ("asyncpg.", "PostgreSQL client exception"),
                ("pg_wal/", "PostgreSQL write-ahead log"),
                ("assert 422 == 403", "HTTP 422 received instead of 403"),
                ("assertionerror:", "assertion failed"),
                ("timed out", "operation timed out"),
                ("permission denied", "permission denied"),
                ("modulenotfounderror", "Python module missing"),
                ("connection refused", "connection refused"),
                (
                    "did not become ready within",
                    "process readiness deadline exceeded",
                ),
                ("assert false", "boolean assertion evaluated to false"),
                ("0 != 1", "expected and actual counts differ"),
                ("field required", "required field missing"),
                ("integrityerror:", "database integrity constraint"),
                ("filenotfounderror:", "missing file"),
                ("permissionerror:", "access to a resource was denied"),
                ("error: address already in use", "port already in use"),
                (
                    "certificate verify failed",
                    "certificate verification failed",
                ),
                ("out of memory", "out of memory"),
            ] {
                if line.contains(pattern) && !signals.iter().any(|s| s == fact) {
                    signals.push(fact.to_string());
                }
            }
            quota |= line.contains("artifact storage quota has been hit")
                || line.contains("artifact storage quota exceeded");
            budget |= line.contains("actions budget is preventing")
                || line.contains("spending limit has been exceeded");
            privilege |= line.contains("[winerror 1314]")
                || line.contains("a required privilege is not held by the client");
            disk |= line.contains("no space left on device")
                || line.contains("enospc:")
                || line.contains("there is not enough space on the disk");
            docker |= line.contains("cannot connect to the docker daemon")
                || line.contains("docker daemon is not running");
            policy |= line.contains("running scripts is disabled on this system");
            runner |= line.contains("lost communication with the runner")
                || line.contains("runner has lost communication");
            auth |= line.contains("resource not accessible by integration");
            build |=
                line.starts_with("error[e") || line.contains("error ts") && line.contains(": ");
            timed |= line.contains("exceeded the maximum execution time");
            tests |= line.contains("assertionerror:") || line.contains("assertion failed");
        }
    }
    let make = |category, title, confidence, evidence: &str, next| {
        let mut item = finding(category, title, confidence, evidence, next, source);
        item.signals = signals.clone();
        item
    };
    if quota {
        return make("GitHub","Artifact storage quota","High","GitHub refused artifact creation because its storage quota was reached.","Check Actions storage usage and artifact retention. Confirm space is available before retrying the upload.");
    }
    if budget {
        return make(
            "GitHub",
            "Actions budget",
            "High",
            "GitHub blocked the job under an Actions spending limit.",
            "Check the account budget and workflow routing before retrying.",
        );
    }
    if privilege {
        return make("Runner","Windows privilege missing","High","Windows reported a missing client privilege (WinError 1314).","Identify the failed operation and verify the runner service account rights. For symlinks, check Create symbolic links.");
    }
    if disk {
        return make(
            "Runner",
            "Disk space exhausted",
            "High",
            "A write reported insufficient space.",
            "Check free space and inodes on the job volume, including WSL and Docker storage.",
        );
    }
    if docker {
        return make(
            "Runner",
            "Docker unavailable",
            "High",
            "The job could not reach the Docker daemon.",
            "Check Docker service status, the job account and its socket access on this runner.",
        );
    }
    if policy {
        return make(
            "Runner",
            "PowerShell policy",
            "High",
            "PowerShell blocked script execution.",
            "Verify the effective script policy for the runner service account.",
        );
    }
    if runner {
        return make(
            "Runner",
            "Runner disconnected",
            "High",
            "GitHub lost communication with the runner.",
            "Check the runner service, reboot history and network at the failure time.",
        );
    }
    if auth {
        return make(
            "Workflow",
            "Integration access denied",
            "High",
            "GitHub denied access to the workflow integration.",
            "Check the event, token permissions and target repository.",
        );
    }
    if timed {
        return make(
            "Timeout",
            "Execution limit reached",
            "High",
            "The job exceeded its time limit. The bottleneck is unknown.",
            "Compare step durations with successful attempts and check host load at the time.",
        );
    }
    if cases > 0 {
        let mut f=make("Tests","Pytest failure","Medium",&format!("{cases} failed pytest case{}. {}{}.",if cases==1{""}else{"s"},names.iter().take(3).cloned().collect::<Vec<_>>().join(" · "),if names.len()>3{" · more in GitHub"}else{""}),
        "Inspect the failing tests at this commit. Compare the same SHA on another runner before attributing the failure to code or the host.");
        f.failed_tests = Some(cases);
        f.test_key = key.filter(|_| cases == 1);
        f.signature = format!("pytest:{}", names[0]);
        return f;
    }
    if let Some((kind, _)) = others.first() {
        let kind = *kind;
        let (title, what) = if kind == "cargo" {
            ("Rust test failure", "Rust test")
        } else {
            ("Python test failure", "Python test")
        };
        let count = others.iter().filter(|o| o.0 == kind).count();
        let mut names: Vec<_> = others
            .into_iter()
            .filter(|o| o.0 == kind)
            .filter_map(|o| o.1)
            .collect();
        names.dedup();
        let mut f = make(
            "Tests",
            title,
            "Medium",
            format!(
                "{count} failed {what}{}. {}{}",
                if count == 1 { "" } else { "s" },
                names.iter().take(3).cloned().collect::<Vec<_>>().join(" · "),
                if names.len() > 3 { " · more in GitHub" } else { "" }
            )
            .trim_end(),
            "Run the named test at this commit. Compare the same SHA on another runner before attributing the failure to code or the host.",
        );
        if let Some(name) = names.first() {
            f.signature = format!("{kind}:{name}");
        }
        return f;
    }
    if build {
        return make(
            "Build",
            "Compiler error",
            "Medium",
            "A compiler emitted a diagnostic.",
            "Check the first compiler error and compare the toolchain with a passing run.",
        );
    }
    if tests {
        return make("Tests","Assertion failed","Medium","The job reported an assertion failure.","Review the assertion and its inputs on this commit. Check for environment differences.");
    }
    let reason = match source {
        "metadata" => "No usable job log or failure annotation was available.",
        "partial log" => "The log exceeded the scan limit. No known signal in the scanned portion.",
        _ => "No recognized failure signal. An exit code alone cannot establish a cause.",
    };
    make(
        "Unknown",
        "Inconclusive",
        "Low",
        reason,
        "Open the failed step on GitHub and inspect the earliest error.",
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    fn scan(s: &str) -> Finding {
        analyze("failure", s.as_bytes(), "job log")
    }
    #[test]
    fn exit_code_is_not_a_cause() {
        assert_eq!(
            scan("##[error]Process completed with exit code 1.").category,
            "Unknown"
        );
        assert_eq!(
            scan("Run echo 'no space left on device'").category,
            "Unknown"
        );
        assert_eq!(analyze("timed_out", &[], "metadata").category, "Timeout");
    }
    #[test]
    fn specific_signals_override_generic_tests() {
        for (signal, cat) in [
            (
                "##[error]Failed to CreateArtifact: Artifact storage quota has been hit.",
                "GitHub",
            ),
            (
                "E    OSError: [WinError 1314] A required privilege is not held by the client",
                "Runner",
            ),
            ("##[error]Cannot connect to the Docker daemon", "Runner"),
            ("error: no space left on device", "Runner"),
            (
                "##[error]Resource not accessible by integration",
                "Workflow",
            ),
        ] {
            assert_eq!(
                scan(&format!("{signal}\nFAILED a::test_sample - assert false")).category,
                cat
            );
        }
    }
    #[test]
    fn signal_facts_never_preserve_payloads() {
        let f=scan("E   OSError: AF_UNIX path too long private_socket\nE    AssertionError: private_text\nFAILED test_x.py::test_item[private_param]");
        assert_eq!(
            f.signals,
            vec!["Unix socket path too long", "assertion failed"]
        );
        assert!(!serde_json::to_string(&f).unwrap().contains("private"));
    }
    #[test]
    fn names_rust_and_unittest_failures() {
        let f = scan(
            "2026-12-22T04:12:05.0000000Z test worktrees::tests::single_use ... FAILED\n\
             test worktrees::tests::other ... ok\n\
             thread 'worktrees::tests::single_use' panicked at src/a.rs:1:1:\n\
             assertion failed: private_value\nerror: test failed, to rerun pass `--lib`",
        );
        assert_eq!(f.signature, "cargo:worktrees::tests::single_use");
        assert_eq!(f.title, "Rust test failure");
        assert!(!serde_json::to_string(&f).unwrap().contains("private"));
        for line in [
            "FAIL: test_sum (test_math.Sums)",
            "ERROR: test_sum (test_math.Sums.test_sum)",
        ] {
            assert_eq!(scan(line).signature, "unittest:test_math.Sums.test_sum");
        }
        // A documentation test has no plain name. A broken runner still comes first.
        let doc = scan("test src/lib.rs - parse (line 5) ... FAILED");
        assert_eq!(doc.signature, "Rust test failure");
        assert_eq!(
            scan("test a::b ... FAILED\nerror: no space left on device").category,
            "Runner"
        );
        assert_eq!(
            scan("ERROR: could not connect (retrying)").category,
            "Unknown"
        );
    }
    #[test]
    fn retains_only_test_identifiers() {
        let f=scan("2026-12-12T19:57:39.5765299Z \x1b[31mFAILED\x1b[0m a\\test_x.py::test_a[private_param] - private_assertion\nFAILED a/test_x.py::test_a[other] - error");
        assert_eq!(f.signature, "pytest:test_x.py::test_a");
        assert_eq!(f.evidence, "2 failed pytest cases. test_x.py::test_a.");
        assert!(!serde_json::to_string(&f).unwrap().contains("private"));
    }
}
