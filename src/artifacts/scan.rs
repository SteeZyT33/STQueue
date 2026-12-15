use super::{
    adapter::{local, package, WORKFLOW},
    Item, Store,
};
use crate::{
    github::Client,
    model::{now, timestamp},
};
use serde_json::Value;
use std::collections::HashMap;

fn string(v: &Value) -> String {
    v.as_str().unwrap_or_default().into()
}
fn num(v: &Value) -> u64 {
    v.as_u64().unwrap_or_default()
}
fn repo_matches(v: &Value, repo: &str, rid: u64) -> bool {
    rid != 0 && num(&v["id"]) == rid && string(&v["full_name"]).eq_ignore_ascii_case(repo)
}
fn item(a: &Value, repo: &str, rid: u64) -> Item {
    let run = &a["workflow_run"];
    Item {
        repo: repo.into(),
        rid,
        source: "github".into(),
        id: num(&a["id"]),
        name: string(&a["name"]),
        created: timestamp(&string(&a["created_at"])),
        expires: timestamp(&string(&a["expires_at"])),
        run: num(&run["id"]),
        bytes: num(&a["size_in_bytes"]),
        branch: string(&run["head_branch"]),
        stamp: string(&a["digest"]),
        sha: string(&run["head_sha"]),
        ..Default::default()
    }
}
fn candidate(i: &Item, a: &Value) -> bool {
    package(&i.name)
        && a["expired"] == false
        && num(&a["workflow_run"]["repository_id"]) == i.rid
        && i.id > 0
        && i.run > 0
        && i.bytes > 0
        && i.created > 0
        && i.expires > now()
        && i.sha.len() == 40
        && i.sha.bytes().all(|c| c.is_ascii_hexdigit())
}
fn pr_run(i: &Item, r: &Value) -> bool {
    num(&r["id"]) == i.run
        && r["head_sha"] == i.sha
        && r["event"] == "pull_request"
        && r["path"] == WORKFLOW
        && r["status"] == "completed"
        && repo_matches(&r["repository"], &i.repo, i.rid)
}
pub(super) fn github(
    api: &Client,
    store: &Store,
    repo: &str,
    rid: u64,
    managed: bool,
) -> Result<(Vec<Item>, Option<String>), String> {
    let mut seen = HashMap::new();
    let mut pending: HashMap<u64, Vec<u64>> = HashMap::new();
    for page in 1..=200 {
        store.progress(format!("Scanning GitHub • {repo} • {} files", seen.len()));
        let data: Value = api.get(&format!(
            "repos/{repo}/actions/artifacts?per_page=100&page={page}"
        ))?;
        let rows = data["artifacts"].as_array().ok_or("No artifact list")?;
        for a in rows.iter().filter(|a| a["expired"] == false) {
            let i = item(a, repo, rid);
            if managed && candidate(&i, a) {
                pending.entry(i.run).or_default().push(i.id)
            }
            seen.insert(i.id, i);
        }
        if rows.len() < 100 || page * 100 >= num(&data["total_count"]) {
            break;
        }
        if page == 200 {
            return Err("More than 20,000 artifacts. Inventory too large".into());
        }
    }
    let mut list: Vec<_> = seen.into_values().collect();
    let warning = verify_runs(api, store, repo, &mut list, pending).err();
    Ok((list, warning))
}
fn verify_runs(
    api: &Client,
    store: &Store,
    repo: &str,
    list: &mut [Item],
    mut pending: HashMap<u64, Vec<u64>>,
) -> Result<(), String> {
    if pending.is_empty() {
        return Ok(());
    }
    // Filtered searches cap results at 1,000. Include the boundary second again
    // to avoid losing runs created together. Older unverified runs stay protected.
    let mut until = String::new();
    let mut oldest = now() + 1;
    let mut oldest_iso = String::new();
    let mut index: HashMap<_, _> = list.iter_mut().map(|i| (i.id, i)).collect();
    for window in 0..8 {
        for page in 1..=10 {
            store.progress(format!(
                "Verifying PR runs • {repo} • page {}",
                window * 10 + page
            ));
            let workflow = WORKFLOW
                .strip_prefix(".github/workflows/")
                .ok_or("Invalid workflow")?;
            let data:Value=api.get(&format!("repos/{repo}/actions/workflows/{workflow}/runs?event=pull_request&per_page=100&page={page}{until}"))?;
            let runs = data["workflow_runs"].as_array().ok_or("No workflow list")?;
            for r in runs {
                let created = string(&r["created_at"]);
                let t = timestamp(&created);
                if t > 0
                    && t < oldest
                    && created
                        .bytes()
                        .all(|b| b.is_ascii_digit() || b"-TZ:".contains(&b))
                {
                    oldest = t;
                    oldest_iso = created;
                }
                if let Some(ids) = pending.remove(&num(&r["id"])) {
                    for id in ids {
                        if let Some(i) = index.get_mut(&id) {
                            if pr_run(i, r) {
                                i.verified = true;
                                i.pr = num(&r["pull_requests"][0]["number"])
                            }
                        }
                    }
                }
            }
            if runs.len() < 100
                || pending.is_empty()
                || pending.keys().all(|id| *id > num(&runs[99]["id"]))
            {
                return Ok(());
            }
        }
        let next = format!("&created=%3C%3D{oldest_iso}");
        if oldest_iso.is_empty() || until == next {
            break;
        }
        until = next;
    }
    Err("PR verification limit reached. Unverified packages are protected".into())
}
pub(super) fn repository(api: &Client, repo: &str) -> Result<(u64, String), String> {
    let data: Value = api.get(&format!("repos/{repo}"))?;
    let rid = num(&data["id"]);
    if !repo_matches(&data, repo, rid) {
        return Err("Check repository name or rename".into());
    }
    Ok((rid, string(&data["default_branch"])))
}
pub(super) fn unchanged(expected: &Item, a: &Value, r: &Value) -> bool {
    let mut current = item(a, &expected.repo, expected.rid);
    current.verified = candidate(&current, a) && pr_run(&current, r);
    current.pr = num(&r["pull_requests"][0]["number"]);
    current == *expected && current.eligible(7)
}

trait Remote {
    fn read(&self, endpoint: &str) -> Result<Value, String>;
    fn delete(&self, repo: &str, id: u64) -> Result<(), String>;
}
impl Remote for Client {
    fn read(&self, endpoint: &str) -> Result<Value, String> {
        self.get(endpoint)
    }
    fn delete(&self, repo: &str, id: u64) -> Result<(), String> {
        self.delete_artifact(repo, id)
    }
}
pub(super) fn remove(api: &Client, i: &Item, wsl: &str) -> Result<(), String> {
    if !i.eligible(7) || !crate::profiles::enabled(&i.repo, i.rid) {
        return Err("Protected package".into());
    }
    if i.source == "local" {
        if repository(api, &i.repo)? != (i.rid, super::adapter::BRANCH.to_owned()) {
            return Err("Repository changed".into());
        }
        let guest = if i.runner.starts_with("runner-win") {
            None
        } else {
            if wsl.is_empty() {
                return Err("No WSL distribution".into());
            }
            Some(wsl)
        };
        return local(&i.repo, i.rid, guest, Some(i)).map(|_| ());
    }
    delete_verified(api, i)
}
fn delete_verified(api: &impl Remote, i: &Item) -> Result<(), String> {
    let repo = &i.repo;
    let run = api.read(&format!("repos/{repo}/actions/runs/{}", i.run))?;
    let fresh = api.read(&format!("repos/{repo}/actions/artifacts/{}", i.id))?;
    if !unchanged(i, &fresh, &run) {
        return Err("GitHub package or run changed".into());
    }
    api.delete(repo, i.id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    struct Fixture {
        artifact: Value,
        run: Value,
        deletes: std::cell::Cell<u32>,
    }
    impl Remote for Fixture {
        fn read(&self, path: &str) -> Result<Value, String> {
            match path {
                "repos/test/repo/actions/runs/34" => Ok(self.run.clone()),
                "repos/test/repo/actions/artifacts/112" => Ok(self.artifact.clone()),
                _ => panic!("unexpected lookup"),
            }
        }
        fn delete(&self, repo: &str, id: u64) -> Result<(), String> {
            assert_eq!((repo, id), ("test/repo", 112));
            self.deletes.set(self.deletes.get() + 1);
            Ok(())
        }
    }
    #[test]
    fn eligibility_needs_a_matching_complete_pr_and_unchanged_artifact() {
        let sha = "1".repeat(40);
        let a = json!({"name":"sm-host-linux-amd64","id":112,"expired":false,"size_in_bytes":500,
            "created_at":"2021-12-01T00:00:00Z","expires_at":"2099-12-01T00:00:00Z",
            "workflow_run":{"id":34,"repository_id":1,"head_sha":sha}});
        let r = json!({"event":"pull_request","path":WORKFLOW,"id":34,"status":"completed",
            "head_sha":sha,"repository":{"id":1,"full_name":"test/repo"}});
        let mut i = item(&a, "test/repo", 1);
        i.verified = true;
        assert!(unchanged(&i, &a, &r));
        let mut fake = Fixture {
            artifact: a.clone(),
            run: r.clone(),
            deletes: 0.into(),
        };
        delete_verified(&fake, &i).unwrap();
        fake.run["event"] = json!("push");
        assert!(delete_verified(&fake, &i).is_err());
        fake.run = r.clone();
        fake.artifact["id"] = json!(113);
        assert!(delete_verified(&fake, &i).is_err());
        assert_eq!(fake.deletes.get(), 1);
        for key in ["event", "path", "id", "head_sha", "status", "repository"] {
            let mut change = r.clone();
            change[key] = json!("push");
            assert!(!unchanged(&i, &a, &change));
        }
        for key in [
            "name",
            "size_in_bytes",
            "workflow_run",
            "id",
            "expired",
            "created_at",
            "digest",
        ] {
            let mut change = a.clone();
            change[key] = json!("other");
            assert!(!unchanged(&i, &change, &r));
        }
    }
}
