//! Local Git state and exact-head PR status. No checkout, fetch or branch mutation.
use super::*;
use serde_json::Value;

pub(super) struct Base {
    path: PathBuf,
    pub(super) name: String,
    pub(super) sha: String,
}
impl Base {
    pub(super) fn load(root: &Path) -> Self {
        let name = git(
            root,
            &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"],
        )
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| s.starts_with("origin/"))
        .unwrap_or_else(|| {
            let refs = git(
                root,
                &[
                    "for-each-ref",
                    "--format=%(refname:short)",
                    "refs/remotes/origin",
                ],
            )
            .unwrap_or_default();
            let mut names = refs
                .lines()
                .filter(|s| matches!(*s, "origin/main" | "origin/trunk" | "origin/master"));
            match (names.next(), names.next()) {
                (Some(n), None) => n.into(),
                _ => String::new(),
            }
        });
        let sha = git(
            root,
            &["rev-parse", "--verify", &format!("refs/remotes/{name}")],
        )
        .unwrap_or_default()
        .trim()
        .to_owned();
        Self {
            path: root.into(),
            name,
            sha,
        }
    }
}

#[derive(Default, Debug, Serialize, Deserialize)]
pub(super) struct Checkout {
    base: String,
    base_sha: String,
    behind: Option<u64>,
    ahead: Option<u64>,
    locked: bool,
    prunable: bool,
    detached: bool,
    pub(super) pr_state: String,
    number: Option<u64>,
}
impl Checkout {
    pub(super) fn counts(&self) -> String {
        match (self.behind, self.ahead) {
            (Some(0), Some(0)) => "In sync".into(),
            (Some(b), Some(a)) => format!("↓{b}  ↑{a}"),
            _ => "—".into(),
        }
    }
    pub(super) fn summary(&self) -> String {
        let counts = match (self.behind, self.ahead) {
            (Some(b), Some(a)) => format!("{b} behind · {a} branch-only"),
            _ => "comparison unavailable".into(),
        };
        let pr = self.number.map(|n| format!("#{n} ")).unwrap_or_default();
        format!(
            "{} · {counts} · {pr}{}{}{}",
            self.base,
            self.pr_state,
            if self.locked { " · locked" } else { "" },
            if self.prunable { " · prunable" } else { "" }
        )
    }
}
fn counts(text: &str) -> Option<(u64, u64)> {
    let mut fields = text.split_whitespace();
    let pair = (fields.next()?.parse().ok()?, fields.next()?.parse().ok()?);
    fields.next().is_none().then_some(pair)
}
fn exact(pr: &Value, t: &Task, repo: &str) -> bool {
    pr["head"]["ref"] == t.branch
        && pr["head"]["sha"] == t.sha
        && pr["head"]["repo"]["full_name"]
            .as_str()
            .is_some_and(|s| s.eq_ignore_ascii_case(repo))
}
fn state(pr: &Value) -> &'static str {
    if pr["merged_at"].is_string() {
        "merged"
    } else if pr["state"] == "closed" {
        "closed"
    } else if pr["mergeable_state"] == "dirty"
        || (pr["mergeable"] == false && pr["mergeable_state"].is_null())
    {
        "conflicting"
    } else if pr["draft"] == true {
        "draft"
    } else if pr["mergeable_state"] == "blocked" {
        "blocked"
    } else if pr["mergeable"] == true {
        "open"
    } else {
        "checking"
    }
}
pub(super) fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"_.-".contains(&b) {
            out.push(b as char)
        } else {
            out.push_str(&format!("%{b:02X}"))
        }
    }
    out
}
pub(super) fn describe(
    api: &impl Remote,
    report: &Report,
    t: &Task,
    base: &Base,
    entry: &str,
    budget: &mut usize,
) -> Checkout {
    let has = |key: &str| entry.split('\0').any(|s| s.split(' ').next() == Some(key));
    let mut c = Checkout {
        base: base.name.clone(),
        base_sha: base.sha.clone(),
        locked: has("locked"),
        prunable: has("prunable"),
        detached: has("detached"),
        pr_state: "unknown".into(),
        number: t.pr,
        ..Default::default()
    };
    if !base.sha.is_empty()
        && [40, 64].contains(&t.sha.len())
        && t.sha.bytes().all(|b| b.is_ascii_hexdigit())
    {
        let range = format!("{}...{}", base.sha, t.sha);
        if let Some((behind, ahead)) =
            git(&base.path, &["rev-list", "--left-right", "--count", &range])
                .ok()
                .and_then(|s| counts(&s))
        {
            c.behind = Some(behind);
            c.ahead = Some(ahead);
        }
    }
    if c.detached || c.prunable {
        return c;
    }
    if base.name.strip_prefix("origin/") == Some(t.branch.as_str()) && t.pr.is_none() {
        c.pr_state = "base".into();
        return c;
    }
    let repo = &report.repo;
    if *budget == 0 {
        return c;
    }
    if let Some(n) = t.pr {
        *budget -= 1;
        if let Ok(data) = api.read(&format!("repos/{repo}/pulls/{n}")) {
            if exact(&data, t, repo) && data["number"] == n {
                c.pr_state = state(&data).into()
            } else {
                c.pr_state = "head changed".into()
            }
        }
    } else if let Some(peer) = report
        .tasks
        .iter()
        .find(|p| p.local_repo && p.branch == t.branch && p.pr.is_some())
    {
        c.number = peer.pr;
        c.pr_state = "head differs".into();
    } else if let Some((owner, _)) = repo.split_once('/') {
        *budget -= 1;
        let path = format!(
            "repos/{repo}/pulls?state=closed&head={}%3A{}&per_page=20",
            encode(owner),
            encode(&t.branch)
        );
        if let Ok(data) = api.read(&path) {
            if let Some(list) = data.as_array() {
                if let Some(p) = list.iter().find(|p| exact(p, t, repo)) {
                    c.number = p["number"].as_u64();
                    c.pr_state = state(p).into();
                } else if list.len() < 20 && report.warnings.is_empty() {
                    c.pr_state = "no matching PR".into()
                }
            }
        }
    }
    c
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn avoid_calling_a_reused_branch_merged() {
        let mut t = Task {
            branch: "fix/foo".into(),
            sha: "a".repeat(40),
            ..Task::default()
        };
        let pr = json!({"state":"closed","merged_at":"yesterday","head":{"ref":t.branch,"sha":t.sha,"repo":{"full_name":"Team/Repo"}}});
        assert!(exact(&pr, &t, "team/repo"));
        assert!(!exact(&pr, &t, "another/repo"));
        assert_eq!(state(&pr), "merged");
        t.sha = "b".repeat(40);
        assert!(!exact(&pr, &t, "team/repo"));
        assert_eq!(encode("fix/foo#1"), "fix%2Ffoo%231");
    }
    #[test]
    fn git_divergence_is_distinct_from_mergeability() {
        assert_eq!(counts("62\t0\n"), Some((62, 0)));
        assert_eq!(counts("unknown"), None);
        assert_eq!(state(&json!({"mergeable":false})), "conflicting");
        assert_eq!(
            state(&json!({"mergeable":true,"mergeable_state":"blocked"})),
            "blocked"
        );
        assert_eq!(
            state(&json!({"mergeable":false,"mergeable_state":"dirty"})),
            "conflicting"
        );
        assert_eq!(state(&json!({"mergeable":null})), "checking");
        assert_eq!(state(&json!({"mergeable":true,"draft":true})), "draft");
    }
    #[test]
    fn planned_and_existing_conflicts_stay_separate() {
        let mut me = Task {
            branch: "mybranch".into(),
            worktree: Some("test".into()),
            ..Task::default()
        };
        let mut peer = Task {
            branch: "another".into(),
            ..Task::default()
        };
        me.note("STQ SET token.format=v2", "me");
        peer.note("STQ NEED token.format=v1\nSTQ NEED auth.mode=on", "other");
        let mut r = Report {
            tasks: vec![me, peer],
            ..Report::default()
        };
        r.finish();
        r.separate_branch("mybranch");
        let mut plan = Task {
            branch: "Proposed work".into(),
            ..Task::default()
        };
        plan.note("STQ SET auth.mode=off", "plan");
        r.tasks.push(plan);
        r.finish();
        assert_eq!(r.flags.len(), 1);
        assert!(r.flags[0].why.contains("auth.mode"));
        assert!(r.branch_flags.unwrap()[0].why.contains("token.format"));
    }
}
