use super::*;
use crate::locator;
use publisher::Api;

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub(super) struct Item {
    pub id: u64,
    pub run: u64,
    pub attempt: u64,
    pub end: i64,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Batch {
    pub pr: u64,
    pub head: String,
    pub jobs: Vec<Item>,
}
fn specific(f: &Value) -> bool {
    let d = &f["diagnosis"];
    locator::supported(f)
        || (d["confidence"] == "High"
            && matches!(
                txt(d, "title"),
                "Disk space exhausted"
                    | "Runner disconnected"
                    | "Artifact storage quota"
                    | "Actions budget"
                    | "Execution limit reached"
                    | "Docker unavailable"
                    | "Windows privilege missing"
                    | "PowerShell policy"
                    | "Integration access denied"
            ))
}
pub(super) fn fresh(s: &Value, t: i64) -> bool {
    s["attention"]["stale"] == false
        && s["current"]["time"]
            .as_i64()
            .is_some_and(|at| (0..=90).contains(&(t - at)))
}
pub(super) fn groups(s: &Value, p: &Policy, t: i64) -> BTreeMap<u64, Batch> {
    let mut all = BTreeMap::new();
    if !fresh(s, t) || !rows(&s["repos"]).contains(&json!(p.repo)) {
        return all;
    }
    let cases = rows(&s["attention"]["investigations"]["cases"]);
    let mut disputed = std::collections::BTreeSet::new();
    for f in rows(&s["diagnostics"]["failures"]) {
        let (pr, head, id, run, attempt) = (
            n(f, "pr"),
            txt(f, "sha"),
            n(f, "id"),
            n(f, "run_id"),
            n(f, "attempt"),
        );
        let end = f["end"].as_i64().unwrap_or_default();
        if f["repo"] != p.repo
            || f["private"] != true
            || f["event"] != "pull_request"
            || pr == 0
            || !sha(head)
            || id == 0
            || run == 0
            || attempt == 0
            || f["superseded"] != false
            || end <= p.since
            || !(0..86400).contains(&(t - end))
            || !specific(f)
            || !matches!(
                txt(f, "status"),
                "failure" | "timed_out" | "startup_failure"
            )
            || !cases.iter().any(|c| {
                c["repo"] == p.repo
                    && c["pr"] == pr
                    && c["sha"] == head
                    && c["fresh"] == true
                    && c["run_id"] == run
                    && c["attempt"] == attempt
                    && rows(&c["job_ids"]).iter().any(|j| *j == id)
            })
        {
            continue;
        }
        let b = all.entry(pr).or_insert_with(|| Batch {
            pr,
            head: head.into(),
            jobs: vec![],
        });
        if b.head != head {
            disputed.insert(pr);
            continue;
        }
        b.jobs.push(Item {
            id,
            run,
            attempt,
            end,
        });
    }
    for k in disputed {
        all.remove(&k);
    }
    for b in all.values_mut() {
        b.jobs.sort_by_key(|j| j.id);
        b.jobs.dedup_by_key(|j| j.id);
        b.jobs.truncate(6);
    }
    all
}
fn runner(f: &Value) -> &'static str {
    if f["self_hosted"] == true {
        "Self-hosted"
    } else if f["self_hosted"] == false && txt(f, "runner").starts_with("GitHub Actions ") {
        "GitHub-hosted"
    } else {
        "Actions"
    }
}
// Only fixed-vocabulary observations, bounded identifiers, and links to the
// verified repository. Never copy log text, model prose or agent identity.
fn finding(api: &impl Api, s: &Value, f: &Value, repo: &str) -> Result<(String, String)> {
    let d = &f["diagnosis"];
    let title = txt(d, "title");
    if locator::supported(f) {
        let name = txt(d, "signature").strip_prefix("pytest:").ok_or(SKIP)?;
        if !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.:".contains(&b))
        {
            return Err(SKIP);
        }
        let mut detail = format!("Failed test · `{name}`");
        let peers = rows(&s["attention"]["investigations"]["cases"])
            .iter()
            .find(|c| {
                c["repo"] == repo
                    && c["run_id"] == f["run_id"]
                    && c["attempt"] == f["attempt"]
                    && c["jobs"] == 1
            })
            .map(|c| {
                rows(&c["same_test"])
                    .iter()
                    .filter_map(|p| p["pr"].as_u64())
                    .filter(|pr| *pr > 0 && *pr != n(f, "pr"))
                    .collect::<std::collections::BTreeSet<_>>()
                    .len()
            })
            .unwrap_or_default();
        if peers > 0 {
            detail.push_str(&format!(
                "\n\nThe same named test also failed on {peers} other open {} in this repository.",
                if peers == 1 { "PR" } else { "PRs" }
            ));
        }
        let report = api.locate(s, f);
        let top = &report["candidates"][0];
        let site = &top["site"];
        let (rev, commit, path, number) = (
            txt(&report, "revision"),
            txt(top, "sha"),
            txt(site, "path"),
            n(site, "line"),
        );
        let verified = report["job_id"] == f["id"]
            && report["run_id"] == f["run_id"]
            && report["attempt"] == f["attempt"]
            && report["head"] == f["sha"]
            && report["repo"] == repo
            && report["partial"] == false
            && sha(rev)
            && sha(commit)
            && crate::registry::gate::valid_path(path)
            && number > 0;
        let socket = rows(&d["signals"])
            .iter()
            .any(|x| x == "Unix socket path too long");
        if socket {
            detail.push_str("\n\nA Unix socket path was too long.");
            if verified && site["symbol"] == "TMPDIR" && n(&report, "socket_bytes_estimate") > 107 {
                detail.push_str(&format!(" The longest estimated path was {} bytes. The CI temporary directory is a likely contributor.",n(&report,"socket_bytes_estimate")));
            }
            detail.push_str(" Try the same test with a shorter temporary directory.");
        }
        if verified {
            detail.push_str(&format!("\n\nInvestigate [\x60{path}:{number}\x60](https://github.com/{repo}/blob/{rev}/{path}#L{number}) · last changed in [\x60{}\x60](https://github.com/{repo}/commit/{commit}).",&commit[..9]));
            if report["shared"] == true {
                detail.push_str(" All traced lines were already in the PR base.");
            } else if top["in_base"] == true {
                detail.push_str(" This line was already in the PR base.");
            } else {
                detail.push_str(" Check this change before attributing the failure.");
            }
        } else if !socket {
            detail.push_str("\n\nReproduce the named test at this revision. STQ could not verify a responsible commit.");
        }
        return Ok(("Pytest failure".into(), detail));
    }
    let check=match title{
        "Disk space exhausted" if runner(f)=="GitHub-hosted"=>"Check disk use and the first failed write on the GitHub-hosted runner. Freeing space on the local machine will not affect that job.",
        "Disk space exhausted"=>"Check the failing volume, temporary files and available inodes before retrying.",
        "Runner disconnected"=>"Check the runner service, connection and host uptime at the time of the failure.",
        "Windows privilege missing"=>"Check which operation failed and the runner service account's permissions.",
        "PowerShell policy"=>"Check the effective script execution policy for the runner service account.",
        "Docker unavailable"=>"Check the Docker service and whether the runner account can reach it.",
        "Artifact storage quota"=>"Review Actions artifact retention and storage usage before retrying.",
        "Actions budget"=>"Review the Actions spending limit and job routing.",
        "Execution limit reached"=>"Compare the slowest step with the last passing run before increasing the timeout.",
        "Integration access denied"=>"Check the workflow trigger and the permissions required by the failing integration.",
        _=>return Err(SKIP)
    };
    Ok((title.into(), check.into()))
}
pub(super) fn render(api: &impl Api, s: &Value, p: &Policy, b: &Batch) -> Result<String> {
    let mut out = format!(
        "### STQueue · CI findings\n\nChecked [\x60{}\x60](https://github.com/{}/commit/{})",
        &b.head[..9],
        p.repo,
        b.head
    );
    for j in &b.jobs {
        let f = rows(&s["diagnostics"]["failures"])
            .iter()
            .find(|f| f["repo"] == p.repo && f["id"] == j.id && f["sha"] == b.head)
            .ok_or(SKIP)?;
        let (title, details) = finding(api, s, f, &p.repo)?;
        out.push_str(&format!("\n\n**{title}** · {} · [job {}](https://github.com/{}/actions/runs/{}/job/{}) · attempt {}\n\n{details}",runner(f),j.id,p.repo,j.run,j.id,j.attempt));
    }
    Ok(out)
}
