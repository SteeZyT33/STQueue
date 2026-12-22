//! A projection of existing snapshots. No GitHub requests, writes or command dispatch.
use crate::model::safe;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::hash::{DefaultHasher, Hash, Hasher};

#[derive(Default, Debug, Serialize, Deserialize)]
pub(crate) struct Request {
    pub(crate) question: String,
    pub(crate) suggestion: String,
    pub(crate) dependency: Option<u64>,
}
impl Request {
    // Only read standalone declarations in same-repository PR descriptions.
    pub(crate) fn parse(body: &str) -> Option<Self> {
        let mut r = Self::default();
        let mut fence = None;
        for line in body.lines() {
            let s = line.trim();
            if s.starts_with("~~~") || s.starts_with("\x60\x60\x60") {
                if fence == Some(&s[..3]) {
                    fence = None
                } else if fence.is_none() {
                    fence = Some(&s[..3])
                }
                continue;
            }
            if fence.is_some() || line.starts_with("    ") || line.starts_with('\t') {
                continue;
            }
            let clip = |v: &str| safe(v.trim()).chars().take(240).collect::<String>();
            if let Some(q) = s.strip_prefix("STQ DECISION ") {
                r.question = clip(q)
            }
            if let Some(a) = s.strip_prefix("STQ RECOMMEND ") {
                r.suggestion = clip(a)
            }
            if let Some(n) = s.strip_prefix("STQ BLOCKED-BY #") {
                r.dependency = n.parse().ok().filter(|n| *n > 0)
            }
        }
        (!r.question.is_empty() || r.dependency.is_some()).then_some(r)
    }
}
fn list(v: &Value) -> impl Iterator<Item = &Value> {
    v.as_array().into_iter().flatten()
}
fn txt<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}
fn num(v: &Value, k: &str) -> u64 {
    v[k].as_u64().unwrap_or(0)
}
fn flag_number(s: &str) -> Option<u64> {
    s.split_whitespace().next()?.strip_prefix('#')?.parse().ok()
}
fn card(kind: &str, source: &str, title: &str, proof: &str, next: &str) -> Value {
    json!({"kind":kind,"source":source,"title":safe(title),"evidence":safe(proof),"next":safe(next)})
}
fn bind(mut item: Value, repo: &str, task: &Value) -> Value {
    item["repo"] = repo.into();
    for key in ["pr", "branch", "name", "owner", "author"] {
        item[key] = task[key].clone()
    }
    item["sha"] = task["rev"].clone();
    if let Some(pr) = task["pr"].as_u64() {
        item["pr_url"] = format!("https://github.com/{repo}/pull/{pr}").into()
    }
    item
}
fn ident(v: &Value) -> String {
    // Browser snoozes are scoped to this exact action, independent of time and diagnosis refresh.
    let mut h = DefaultHasher::new();
    if v["agent_key"].is_string() {
        v["agent_key"].hash(&mut h);
        v["evidence"].hash(&mut h);
        v["agent_revision"].hash(&mut h);
    }
    for key in [
        "kind", "source", "repo", "pr", "sha", "peer", "peer_sha", "run_id", "attempt", "event",
        "runner",
    ] {
        v[key].hash(&mut h);
    }
    if v["run_id"].is_null() {
        v["title"].hash(&mut h);
        if v["source"] == "PR description" || v["source"] == "Conflict trace" {
            v["evidence"].hash(&mut h)
        }
    }
    for run in list(&v["runs"]) {
        run["run_id"].hash(&mut h);
        run["attempt"].hash(&mut h);
    }
    format!("{:016x}", h.finish())
}
#[derive(Default)]
pub(crate) struct Inbox {
    first: BTreeMap<String, i64>,
}
impl Inbox {
    pub(crate) fn update(&mut self, s: &Value, t: i64, ongoing: &[Value]) -> Value {
        let mut items = vec![];
        let mut notes = vec![];
        let mut requests = 0;
        let agents = &s["registry"]["agents"];
        // Reserve the limited alert sample for paused actions before policy reviews.
        for a in list(agents).filter(|a| a["pause"]["state"] == "waiting") {
            requests += 1;
            if requests <= 12 {
                let p = &a["pause"];
                let mut item = card(
                    "decision",
                    "Agent access",
                    &format!("Action paused · {}", txt(a, "id")),
                    &format!("{} · {}", txt(p, "action"), txt(p, "target")),
                    "Review on an approval-paired phone. This request will expire automatically.",
                );
                item["intent"] = "approval".into();
                item["agent_key"] = a["key"].clone();
                item["repo"] = a["repo"].clone();
                items.push(item);
            }
        }
        for a in list(agents) {
            let drift = crate::registry::drift::pending(a);
            let active = matches!(txt(a, "health"), "fresh" | "observed");
            if !active && !drift {
                continue;
            }
            let risk = &a["access"];
            let ask = if active { txt(a, "request") } else { "" };
            let high = risk["risk"] == "high" || risk["risk"] == "review";
            if !drift && !high && ask.is_empty() {
                continue;
            }
            requests += 1;
            if requests > 12 {
                continue;
            }
            let mut reasons = list(&risk["reasons"])
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(" · ");
            let mut item = if drift {
                let d = &a["drift"];
                reasons = txt(d, "summary").to_owned();
                if !active {
                    reasons.push_str(" · Historical change. Current access unconfirmed.")
                }
                let heading = match txt(d, "alert") {
                    "expanded" => "Access expanded",
                    "exposure" => "New sensitive indicator",
                    _ => "Review permission change",
                };
                card("decision","Agent access",&format!("{heading} · {}",txt(a,"id")),&reasons,
                    "Check the timeline and verify the runtime. Set a new reference on the PC after review.")
            } else if high {
                card("decision","Agent access",&format!("Review access · {}",txt(a,"id")),&reasons,
                    "Review the policy and activity. Limit access to the required workspace and remove unneeded credentials.")
            } else {
                card(
                    "decision",
                    "Agent request",
                    &format!("{} needs input", txt(a, "id")),
                    ask,
                    "Verify the request with the agent owner before responding.",
                )
            };
            item["intent"] = if ask.is_empty() { "review" } else { "input" }.into();
            if (drift || high) && !ask.is_empty() {
                item["evidence"] = format!("{reasons} · Agent request · {ask}").into()
            }
            item["agent_key"] = a["key"].clone();
            item["repo"] = a["repo"].clone();
            item["branch"] = a["branch"].clone();
            item["pr"] = a["pr"].clone();
            if let Some(pr) = a["pr"].as_u64() {
                item["pr_url"] = format!("https://github.com/{}/pull/{pr}", txt(a, "repo")).into()
            }
            item["agent_revision"] = a["revision"].clone();
            item["name"] = a["objective"].clone();
            items.push(item);
        }
        if !txt(&s["registry"], "warning").is_empty() {
            notes.push("Agent alerts may be incomplete. Check the Agents page.".into());
        }
        if requests > 12 || s["registry"]["truncated"] == true {
            notes.push(
                "Agent alerts are sampled. Open Agents on the PC for the full registry.".into(),
            )
        }
        let stale = s["current"]["stale"] == true || s["error"] == true || num(s, "github_at") == 0;
        if stale {
            notes.push(
                "GitHub data is incomplete or stale. Confirm status before acting.".to_string(),
            )
        }
        let active: Vec<_> = ongoing.iter().collect();
        let mut checked = None;
        for repo in list(&s["repos"]).filter_map(Value::as_str) {
            let Some(r) = list(&s["worktrees"]).find(|r| r["repo"] == repo) else {
                notes.push(format!("{repo} · Waiting for the PR scan."));
                continue;
            };
            let at = num(r, "checked") as i64;
            checked = Some(checked.map_or(at, |old: i64| old.min(at)));
            if t - at > 600 {
                notes.push(format!("{repo} · PR scan is out of date."))
            } else if r["partial"] == true {
                notes.push(format!(
                    "{repo} · PR scan is incomplete. The Conflicts page lists what is missing."
                ))
            }
            let tasks: BTreeMap<_, _> = list(&r["tasks"])
                .filter_map(|u| Some((u["pr"].as_u64()?, u)))
                .collect();
            recoveries(s, t, repo, &tasks, &active, &mut items);
            for (&pr, &task) in &tasks {
                let add = |v| bind(v, repo, task);
                let req = &task["request"];
                if !txt(req, "question").is_empty() {
                    let suggestion = txt(req, "suggestion");
                    let evidence = if suggestion.is_empty() {
                        "The PR author requested a decision.".into()
                    } else {
                        format!("Author’s recommendation · {suggestion}")
                    };
                    items.push(add(card("decision","PR description",txt(req,"question"),&evidence,
                        "Review the proposal and reply on the PR. The author can remove the request once resolved.")));
                }
                if let Some(peer) = req["dependency"]
                    .as_u64()
                    .filter(|n| *n != pr && tasks.contains_key(n))
                {
                    let mut v = add(card(
                        "blocked",
                        "PR description",
                        &format!("Waiting for #{peer}"),
                        txt(tasks[&peer], "name"),
                        "Check the dependency with its owner before integrating this change.",
                    ));
                    v["peer"] = peer.into();
                    v["peer_sha"] = tasks[&peer]["rev"].clone();
                    items.push(v);
                }
                let state = txt(&task["checkout"], "pr_state");
                if state == "conflicting" {
                    items.push(add(card("blocked","GitHub","Merge conflict with base","GitHub reports that this revision cannot merge cleanly.",
                        "Review the conflicting changes with the branch owner, then update the branch and rerun CI.")));
                } else if state == "blocked"
                    && !active.iter().any(|j| j["repo"] == repo && j["pr"] == pr)
                    && !items.iter().any(|i| i["repo"] == repo && i["pr"] == pr)
                {
                    items.push(add(card(
                        "blocked",
                        "GitHub",
                        "Merge requirements pending",
                        "GitHub reports a blocked merge. The specific requirement is unknown.",
                        "Open the PR and check required reviews, status checks and branch rules.",
                    )));
                }
            }
            for f in list(&r["flags"]).filter(|f| f["level"] == "conflict") {
                let (Some(a), Some(b)) =
                    (flag_number(txt(f, "left")), flag_number(txt(f, "right")))
                else {
                    continue;
                };
                let (Some(&left), Some(&right)) = (tasks.get(&a), tasks.get(&b)) else {
                    continue;
                };
                let mut v = bind(
                    card(
                        "blocked",
                        "Conflict trace",
                        &format!("Conflicting changes with #{b}"),
                        txt(f, "why"),
                        txt(f, "next"),
                    ),
                    repo,
                    left,
                );
                v["peer"] = b.into();
                v["peer_sha"] = right["rev"].clone();
                items.push(v);
            }
            for l in
                list(&s["agent_activity"]).filter(|l| l["repo"] == repo && l["available"] == true)
            {
                let latest = &l["events"][0];
                let Some(&task) = tasks.get(&num(l, "pr")) else {
                    continue;
                };
                if latest["kind"] == "approval"
                    && l["branch"] == task["branch"]
                    && (0..3600).contains(&(t - num(latest, "at") as i64))
                {
                    let mut v=bind(card("decision","Codex","Approval reported",
                        "The linked agent last reported an approval request. Its current status is unconfirmed.",
                        "Open the linked Codex conversation on the PC to review the exact request."),repo,task);
                    v["intent"] = "reported".into();
                    v["event"] = latest["at"].clone();
                    items.push(v);
                }
            }
        }
        if !stale {
            for r in list(&s["runners"]).filter(|r| r["online"] == false) {
                let name = r["display"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| txt(r, "name"));
                let mut v = card(
                    "recovery",
                    "Runner",
                    "Runner offline",
                    &format!("GitHub reports {name} offline · {}", txt(r, "os")),
                    "Check the host and runner service before restarting any jobs.",
                );
                v["repo"] = r["repo"].clone();
                v["runner"] = r["name"].clone();
                v["runner_display"] = name.into();
                items.push(v);
            }
        }
        if let Some(free) = s["current"]["disk_free_gib"].as_u64().filter(|n| *n < 20) {
            items.push(card("recovery","Host","Low disk space",&format!("{free} GiB free on the runner host · threshold 20 GiB"),
                "Check storage in Health. Review local packages and retention before starting more builds."));
        }
        let mut seen = BTreeSet::new();
        for v in &mut items {
            let id = ident(v);
            let since = *self.first.entry(id.clone()).or_insert(t);
            v["since"] = v["event"].as_i64().unwrap_or(since).into();
            seen.insert(id.clone());
            v["id"] = id.into();
        }
        self.first.retain(|k, _| seen.contains(k));
        items.sort_by_key(|v| {
            (
                match txt(v, "kind") {
                    "decision" => 0,
                    "blocked" => 1,
                    _ => 2,
                },
                num(v, "since"),
            )
        });
        json!({"schema":1,"time":t,"github_at":s["github_at"],"checked":checked,"notes":notes,"stale":stale,
            "repos":s["repos"],"items":items,"busy":s["current"]["busy"],"waiting":s["current"]["waiting"],
            "linked_agents":list(&s["agent_activity"]).filter(|a|a["available"]==true).count()})
    }
}

// Prefer a newer attempt, active replacement or successful workflow over archived failures.
// PRs must match the current open head. On the default branch, only consider the latest observed push.
fn recoveries(
    s: &Value,
    t: i64,
    repo: &str,
    tasks: &BTreeMap<u64, &Value>,
    active: &[&Value],
    out: &mut Vec<Value>,
) {
    let records: Vec<_> = list(&s["diagnostics"]["failures"])
        .chain(list(&s["jobs"]))
        .chain(active.iter().copied())
        .filter(|j| j["repo"] == repo)
        .collect();
    let runs: Vec<_> = list(&s["runs"]).filter(|r| r["repo"] == repo).collect();
    let rank = |j: &Value| (num(j, "run_id"), num(j, "attempt"));
    let default = list(&s["artifacts"]["inventories"])
        .find(|p| p["repo"] == repo)
        .map(|p| txt(p, "default_branch"))
        .unwrap_or_default();
    let main = |v: &Value| !default.is_empty() && v["event"] == "push" && v["branch"] == default;
    let head = records
        .iter()
        .filter(|j| main(j))
        .map(|j| (num(j, "run_id"), txt(j, "sha")))
        .chain(
            runs.iter()
                .filter(|r| main(r))
                .map(|r| (num(r, "id"), txt(r, "sha"))),
        )
        .max();
    let mut seen = BTreeSet::new();
    let mut groups = BTreeMap::<(u64, u64), Vec<&Value>>::new();
    for &j in &records {
        if !matches!(
            txt(j, "status"),
            "failure" | "timed_out" | "action_required" | "startup_failure" | "cancelled_by_error"
        ) || !(0..86400).contains(&(t - num(j, "end") as i64))
            || txt(j, "sha").is_empty()
            || num(j, "run_id") == 0
            || num(j, "id") == 0
            || !seen.insert(num(j, "id"))
            || j["superseded"] == true
        {
            continue;
        }
        if let Some(pr) = j["pr"].as_u64() {
            let replaced = |k: &Value, id: &str| {
                k["pr"] == pr
                    && k["event"] == "pull_request"
                    && !txt(k, "sha").is_empty()
                    && k["sha"] != j["sha"]
                    && num(k, id) > num(j, "run_id")
            };
            if tasks.get(&pr).is_none_or(|u| u["rev"] != j["sha"])
                || records.iter().any(|k| replaced(k, "run_id"))
                || runs.iter().any(|k| replaced(k, "id"))
            {
                continue;
            }
        } else if !main(j) || head.map(|p| p.1) != Some(txt(j, "sha")) {
            continue;
        }
        let group = rank(j);
        let newer = records.iter().any(|k| {
            k["pr"] == j["pr"]
                && k["sha"] == j["sha"]
                && k["workflow"] == j["workflow"]
                && k["job"] == j["job"]
                && rank(k) > rank(j)
        });
        if newer
            || runs.iter().any(|r| {
                r["sha"] == j["sha"]
                    && r["workflow"] == j["workflow"]
                    && r["pr"] == j["pr"]
                    && (num(r, "id"), num(r, "attempt")) >= group
                    && r["result"] == "success"
            })
        {
            continue;
        }
        groups.entry(group).or_default().push(j);
    }
    let mut limits: BTreeMap<(&str, u64, &str), Vec<Value>> = BTreeMap::new();
    for ((run, attempt), mut jobs) in groups {
        jobs.sort_by_key(|j| (j["status"] != "action_required", num(j, "id")));
        let j = jobs[0];
        let request = j["status"] == "action_required";
        let d = &j["diagnosis"];
        let next = if request {
            "Open the run on GitHub and review the requested action."
        } else if txt(d, "next").is_empty() {
            "Inspect the first failing step on GitHub before retrying."
        } else {
            txt(d, "next")
        };
        let title = if request {
            "Action requested by GitHub".into()
        } else if jobs.len() > 1 {
            format!("{} jobs failed in {}", jobs.len(), txt(j, "workflow"))
        } else {
            format!(
                "{} {}",
                txt(j, "job"),
                if j["status"] == "timed_out" {
                    "timed out"
                } else {
                    "failed"
                }
            )
        };
        let task = tasks.get(&num(j, "pr")).copied().unwrap_or(&Value::Null);
        let mut v = bind(
            card(
                if request { "decision" } else { "recovery" },
                "GitHub Actions",
                &title,
                txt(d, "evidence"),
                next,
            ),
            repo,
            task,
        );
        if request {
            v["intent"] = "action".into();
        }
        for k in ["branch", "sha", "workflow", "attempt", "run_id"] {
            v[k] = j[k].clone()
        }
        v["event"] = jobs.iter().map(|j| num(j, "end")).min().into();
        v["url"] =
            format!("https://github.com/{repo}/actions/runs/{run}/attempts/{attempt}").into();
        v["jobs"]=Value::Array(jobs.iter().map(|job|json!({"name":job["job"],"runner":job["runner"],"runner_display":job["runner_display"],"self_hosted":job["self_hosted"],"step":job["step"],
            "status":job["status"],"id":job["id"],"run_id":job["run_id"],"attempt":job["attempt"],"diagnosis":job["diagnosis"]["title"],"confidence":job["diagnosis"]["confidence"],
            "url":format!("https://github.com/{repo}/actions/runs/{run}/job/{}",num(job,"id"))})).collect());
        // Collapse only high-confidence, identical provider limits on the same revision.
        let cause = txt(d, "title");
        if !request
            && matches!(cause, "Actions budget" | "Artifact storage quota")
            && jobs
                .iter()
                .all(|k| k["diagnosis"]["title"] == cause && k["diagnosis"]["confidence"] == "High")
        {
            limits
                .entry((cause, num(j, "pr"), txt(j, "sha")))
                .or_default()
                .push(v);
        } else {
            out.push(v)
        }
    }
    for ((cause, _, _), mut runs) in limits {
        if runs.len() == 1 {
            out.append(&mut runs);
            continue;
        }
        let count: usize = runs.iter().map(|r| list(&r["jobs"]).count()).sum();
        let mut incident = runs[0].clone();
        for key in ["url", "workflow", "jobs", "run_id", "attempt"] {
            incident.as_object_mut().unwrap().remove(key);
        }
        incident["event"] = runs.iter().map(|r| num(r, "event")).min().into();
        incident["title"] = format!("{cause} · {} runs affected", runs.len()).into();
        incident["evidence"]=format!("GitHub reported the same limit for {count} jobs on this revision. Check the current limit before retrying.").into();
        incident["runs"] = Value::Array(
            runs.into_iter()
                .map(|mut r| {
                    r.as_object_mut().unwrap().retain(|key, _| {
                        matches!(
                            key.as_str(),
                            "run_id" | "attempt" | "url" | "workflow" | "jobs"
                        )
                    });
                    r
                })
                .collect(),
        );
        out.push(incident);
    }
}
pub(crate) fn cli(args: &[String]) -> Result<(), String> {
    if !(args.is_empty() || args == ["--json"]) {
        return Err("Usage: stq attention [--json]".into());
    }
    let raw = crate::dashboard::get("/api/attention")?;
    let s: Value = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
    if !s["items"].is_array() {
        return Err("Waiting for a compatible STQueue collector".into());
    }
    if !args.is_empty() {
        println!("{raw}");
        return Ok(());
    }
    println!("Inbox · {} open", list(&s["items"]).count());
    for note in list(&s["notes"]) {
        println!("  {}", safe(note.as_str().unwrap_or("")))
    }
    for v in list(&s["items"]) {
        let reference = v["pr"]
            .as_u64()
            .map(|n| format!("#{n}"))
            .unwrap_or_else(|| {
                v["runner_display"]
                    .as_str()
                    .unwrap_or_else(|| txt(v, "runner"))
                    .to_owned()
            });
        println!(
            "{}",
            safe(&format!(
                "\n{}  {} {}  {}",
                txt(v, "kind").to_uppercase(),
                txt(v, "repo"),
                reference,
                txt(v, "title")
            ))
        );
        for r in std::iter::once(v).chain(list(&v["runs"])) {
            if let Some(agent) = r["investigation"]["owner"]["agent"].as_str() {
                println!(
                    "  Investigating · {} · run {} attempt {}",
                    safe(agent),
                    num(r, "run_id"),
                    num(r, "attempt")
                );
            }
        }
        println!("  {}", safe(txt(v, "next")));
        for r in list(&v["runs"]) {
            println!("  {}  {}", safe(txt(r, "workflow")), safe(txt(r, "url")));
        }
        if let Some(url) = v["url"].as_str().or_else(|| v["pr_url"].as_str()) {
            println!("  {}", safe(url))
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    const T: i64 = 200000;
    fn board() -> Value {
        json!({"repos":["team/app"],"github_at":T,"worktrees":[{"repo":"team/app","checked":T,"tasks":[
          {"pr":42,"rev":"abc","branch":"topic","name":"Feature"},
          {"pr":33,"rev":"def","branch":"base","name":"Dependency"}]}]})
    }
    fn job() -> Value {
        json!({"id":80,"run_id":50,"attempt":1,"pr":42,"repo":"team/app","sha":"abc","event":"pull_request","job":"test","workflow":"CI","branch":"topic","status":"failure","end":T-50})
    }
    fn items(v: &Value) -> Vec<Value> {
        Inbox::default().update(v, T, &[])["items"]
            .as_array()
            .unwrap()
            .clone()
    }
    #[test]
    fn distinguish_paused_actions_from_policy_reviews() {
        let mut s = board();
        s["registry"]["agents"] = json!([{"id":"worker", "key":"worker", "health":"fresh",
            "access":{"risk":"high"}, "pause":{"state":"waiting"}}]);
        let alerts = items(&s);
        assert_eq!(alerts.len(), 2);
        assert_eq!(alerts[0]["intent"], "approval");
        assert_eq!(alerts[1]["intent"], "review");
        assert_ne!(alerts[0]["id"], alerts[1]["id"]);
    }
    #[test]
    fn approvals_take_priority_when_sampling_reviews() {
        let mut s = board();
        let mut agents: Vec<_> = (0..12).map(|i| json!({"id":i.to_string(),"key":i.to_string(),"health":"fresh","access":{"risk":"high"}})).collect();
        agents.push(json!({"id":"held","key":"held","pause":{"state":"waiting"}}));
        s["registry"]["agents"] = agents.into();
        let alerts = items(&s);
        assert_eq!(alerts.len(), 12);
        assert_eq!(alerts[0]["intent"], "approval");
    }
    #[test]
    fn group_only_matching_high_confidence_limits() {
        let mut s = board();
        let mut a = job();
        a["diagnosis"] = json!({"title":"Actions budget","confidence":"High"});
        let mut b = a.clone();
        b["run_id"] = 55.into();
        b["id"] = 82.into();
        b["workflow"] = "other".into();
        s["jobs"] = json!([a, b]);
        let alerts = items(&s);
        assert_eq!(alerts.len(), 1);
        assert_eq!(alerts[0]["runs"][1]["run_id"], 55);
        assert_eq!(alerts[0]["runs"][0]["jobs"][0]["id"], 80);
        s["jobs"][1]["diagnosis"]["confidence"] = "Low".into();
        assert_eq!(items(&s).len(), 2);
        s["jobs"][1]["superseded"] = true.into();
        assert_eq!(items(&s).len(), 1);
    }
    #[test]
    fn combines_one_attempt_and_uses_verified_urls() {
        let mut s = board();
        let mut b = job();
        b["id"] = 81.into();
        b["job"] = "deploy".into();
        b["url"] = "https://example.org".into();
        s["jobs"] = json!([job(), b]);
        s["diagnostics"] = json!({"failures":[job()]});
        let rows = items(&s);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["jobs"].as_array().unwrap().len(), 2);
        assert_eq!(
            rows[0]["jobs"][1]["url"],
            "https://github.com/team/app/actions/runs/50/job/81"
        );
        assert_eq!(rows[0]["pr_url"], "https://github.com/team/app/pull/42");
        assert_eq!(rows[0]["since"], T - 50);
    }
    #[test]
    fn rejects_superseded_closed_expired_and_different_repo() {
        let mut s = board();
        s["jobs"] = json!([job()]);
        for (key, val) in [
            ("pr", json!(43)),
            ("repo", json!("other/app")),
            ("sha", json!("old")),
            ("end", json!(T - 86400)),
            ("status", json!("cancelled")),
        ] {
            let mut v = s.clone();
            v["jobs"][0][key] = val;
            assert!(items(&v).is_empty(), "{key}");
        }
        s["runs"] =
            json!([{"id":51,"pr":42,"repo":"team/app","sha":"next","event":"pull_request"}]);
        assert!(items(&s).is_empty());
        s["runs"] = json!([{"id":50,"attempt":2,"pr":42,"repo":"team/app","sha":"abc","workflow":"CI","result":"success"}]);
        assert!(items(&s).is_empty());
    }
    #[test]
    fn newer_attempt_owns_the_item() {
        let mut s = board();
        s["jobs"] = json!([job()]);
        let first = items(&s)[0]["id"].clone();
        let mut retry = job();
        retry["attempt"] = 2.into();
        retry["id"] = 90.into();
        retry["status"] = "queued".into();
        let mut inbox = Inbox::default();
        assert_eq!(inbox.update(&s, T, &[retry.clone()])["items"], json!([]));
        retry["status"] = "failure".into();
        s["jobs"] = json!([job(), retry]);
        assert_eq!(items(&s).len(), 1);
        assert_ne!(first, items(&s)[0]["id"]);
        s["jobs"][1]["status"] = "success".into();
        assert!(items(&s).is_empty());
    }
    #[test]
    fn default_branch_requires_latest_observed_push() {
        let mut s = board();
        let mut j = job();
        j["event"] = "push".into();
        s["artifacts"] = json!({"inventories":[{"repo":"team/app","default_branch":"trunk"}]});
        j["branch"] = "trunk".into();
        j["pr"] = Value::Null;
        s["jobs"] = json!([j]);
        assert_eq!(items(&s).len(), 1);
        s["runs"] =
            json!([{"repo":"team/app","branch":"trunk","event":"push","sha":"newer","id":55}]);
        assert_eq!(items(&s).len(), 0);
    }
    #[test]
    fn explicit_requests_ignore_examples_and_clear_closed_dependencies() {
        assert!(Request::parse(
            "~~~text\nSTQ DECISION example\n~~~\n> STQ BLOCKED-BY #33\nSTQ RECOMMEND answer"
        )
        .is_none());
        let mut s = board();
        s["worktrees"][0]["tasks"][0]["request"] = json!(Request::parse(
            "STQ DECISION Which version?\nSTQ RECOMMEND v3\nSTQ BLOCKED-BY #33"
        ));
        let both = items(&s);
        assert_eq!(both.len(), 2);
        assert_eq!(both[0]["kind"], "decision");
        assert_eq!(both[1]["peer"], 33);
        assert!(txt(&both[0], "evidence").contains("v3"));
        s["worktrees"][0]["tasks"].as_array_mut().unwrap().pop();
        assert_eq!(items(&s).len(), 1);
        s["worktrees"][0]["tasks"][0]["rev"] = "newer".into();
        assert_ne!(both[0]["id"], items(&s)[0]["id"]);
    }
    #[test]
    fn approval_requires_a_fresh_linked_event_not_just_silence() {
        let mut s = board();
        s["agent_activity"] = json!([{"repo":"team/app","pr":42,"branch":"topic","available":true,"events":[{"at":T-60,"kind":"approval"}]}]);
        assert_eq!(items(&s)[0]["kind"], "decision");
        assert_eq!(
            Inbox::default().update(&s, T + 3600, &[])["items"],
            json!([])
        );
        s["agent_activity"][0]["events"][0]["kind"] = "failed".into();
        assert!(items(&s).is_empty());
    }
    #[test]
    fn idle_or_busy_does_not_imply_decision() {
        let mut s = board();
        s["current"] = json!({"cpu_pct":99,"waiting":30});
        s["worktrees"][0]["flags"] =
            json!([{"level":"overlap","left":"#42 topic","right":"#33 base"}]);
        assert!(items(&s).is_empty());
        s["worktrees"][0]["flags"][0]["level"] = "conflict".into();
        assert_eq!(items(&s)[0]["peer"], 33);
    }
    #[test]
    fn missing_coverage_is_not_an_all_clear() {
        let mut s = board();
        s["worktrees"] = json!([]);
        s["runners"] = json!([{"name":"runnerA","online":false,"repo":"team/app"}]);
        let mut inbox = Inbox::default();
        let a = inbox.update(&s, T, &[]);
        assert_eq!(a["items"][0]["since"], T);
        assert!(!list(&a["notes"]).collect::<Vec<_>>().is_empty());
        s["runners"][0]["display"] = "STQ-BUILD01-LINUX-01".into();
        let after = inbox.update(&s, T + 60, &[]);
        let item = &after["items"][0];
        assert_eq!(item["since"], T);
        assert_eq!(item["id"], a["items"][0]["id"]);
        assert_eq!(item["runner"], "runnerA");
        assert_eq!(item["runner_display"], "STQ-BUILD01-LINUX-01");
        assert!(txt(item, "evidence").contains("STQ-BUILD01-LINUX-01"));
        s["current"] = json!({"stale":true});
        assert!(items(&s).is_empty());
        s["current"]["disk_free_gib"] = 10.into();
        assert_eq!(items(&s)[0]["source"], "Host");
    }
}
