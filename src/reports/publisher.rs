use super::*;
use compose::{Batch, Item};

pub(super) trait Api: Remote {
    fn locate(&self, status: &Value, f: &Value) -> Value;
    fn edit(&self, repo: &str, comment: u64, body: &str) -> std::result::Result<Value, String>;
}
impl Api for Client {
    fn locate(&self, s: &Value, f: &Value) -> Value {
        crate::locator::report(self, s, f)
    }
    fn edit(&self, repo: &str, id: u64, body: &str) -> std::result::Result<Value, String> {
        self.edit_report(repo, id, body)
    }
}
fn read(api: &impl Remote, path: &str) -> Result<Value> {
    api.read(path).map_err(|_| CHECK)
}
fn identity(api: &impl Api, p: &Policy, b: &Batch) -> Result<u64> {
    let pr = read(api, &format!("repos/{}/pulls/{}", p.repo, b.pr))?;
    let base = &pr["base"]["repo"];
    if n(&pr, "id") == 0
        || pr["number"] != b.pr
        || pr["state"] != "open"
        || pr["merged"] != false
        || pr["head"]["sha"] != b.head
        || pr["head"]["repo"]["id"] != p.repo_id
        || base["id"] != p.repo_id
        || base["full_name"] != p.repo
        || base["private"] != true
    {
        return Err("PR closed, head changed, forked or no longer private.");
    }
    Ok(n(&pr, "id"))
}
fn current_runs(api: &impl Api, p: &Policy, b: &Batch) -> Result<Vec<Value>> {
    if !valid_repo(&p.repo) || !sha(&b.head) || b.pr == 0 || p.sender == 0 || p.repo_id == 0 {
        return Err(CHECK);
    }
    let result = read(
        api,
        &format!(
            "repos/{}/actions/runs?head_sha={}&event=pull_request&per_page=100",
            p.repo, b.head
        ),
    )?;
    let list = rows(&result["workflow_runs"]);
    if result["total_count"] != list.len() as u64 {
        return Err(CHECK);
    }
    Ok(list
        .iter()
        .filter(|r| {
            r["event"] == "pull_request"
                && r["head_sha"] == b.head
                && r["repository"]["id"] == p.repo_id
                && r["repository"]["private"] == true
                && r["head_repository"]["id"] == p.repo_id
                && rows(&r["pull_requests"])
                    .iter()
                    .any(|pr| pr["number"] == b.pr)
        })
        .cloned()
        .collect())
}
fn latest(runs: &[Value], workflow: u64) -> Result<&Value> {
    if workflow == 0 {
        return Err(CHECK);
    }
    runs.iter()
        .filter(|r| r["workflow_id"] == workflow)
        .max_by_key(|r| (n(r, "id"), n(r, "run_attempt")))
        .ok_or(SKIP)
}
fn check_job(api: &impl Api, p: &Policy, b: &Batch, j: &Item) -> Result<()> {
    let job = read(api, &format!("repos/{}/actions/jobs/{}", p.repo, j.id))?;
    if job["id"] != j.id
        || job["run_id"] != j.run
        || job["run_attempt"] != j.attempt
        || job["head_sha"] != b.head
        || job["status"] != "completed"
        || !matches!(
            txt(&job, "conclusion"),
            "failure" | "timed_out" | "startup_failure"
        )
        || crate::model::timestamp(txt(&job, "completed_at")) != j.end
        || j.end <= p.since
    {
        return Err(SKIP);
    }
    Ok(())
}
pub(super) fn verify(api: &impl Api, p: &Policy, b: &Batch) -> Result<(u64, Vec<u64>)> {
    for job in &b.jobs {
        check_job(api, p, b, job)?;
    }
    let runs = current_runs(api, p, b)?;
    let mut flows = vec![];
    for j in &b.jobs {
        let r = runs.iter().find(|r| r["id"] == j.run).ok_or(SKIP)?;
        let flow = n(r, "workflow_id");
        if latest(&runs, flow)?["id"] != j.run
            || r["run_attempt"] != j.attempt
            || r["status"] != "completed"
            || !matches!(
                txt(r, "conclusion"),
                "failure" | "timed_out" | "startup_failure"
            )
        {
            return Err(SKIP);
        }
        if !flows.contains(&flow) {
            flows.push(flow)
        }
    }
    if flows.is_empty() || read(api, "user")?["id"] != p.sender {
        return Err(CHECK);
    }
    let id = identity(api, p, b)?;
    for j in &b.jobs {
        if !runs.iter().any(|r| {
            r["id"] == j.run
                && rows(&r["pull_requests"])
                    .iter()
                    .any(|pr| pr["id"] == id && pr["number"] == b.pr)
        }) {
            return Err(SKIP);
        }
    }
    Ok((id, flows))
}

#[derive(Serialize, Deserialize, Clone, Default)]
struct Receipt {
    comment: u64,
    body: String,
    head: String,
    pending: Option<Draft>,
    sent: Option<Draft>,
}
#[derive(Serialize, Deserialize, Clone)]
struct Draft {
    pr_id: u64,
    repo_id: u64,
    sender: u64,
    batch: Batch,
    flows: Vec<u64>,
    body: String,
    passed: bool,
}
fn receipt(db: &Connection, repo: &str, pr: u64) -> Result<Receipt> {
    let value: Option<String> = db
        .query_row(
            "SELECT value FROM receipts WHERE repo=? AND pr=?",
            params![repo, pr],
            |r| r.get(0),
        )
        .optional()
        .map_err(|_| DB)?;
    match value {
        None => Ok(Receipt::default()),
        Some(v) => serde_json::from_str(&v).map_err(|_| DB),
    }
}
fn save(db: &Connection, p: &Policy, pr: u64, r: &Receipt) -> Result<()> {
    db.execute(
        "INSERT OR REPLACE INTO receipts(repo,pr,value) VALUES(?,?,?)",
        params![p.repo, pr, serde_json::to_string(r).map_err(|_| DB)?],
    )
    .map_err(|_| DB)?;
    Ok(())
}
fn marker(p: &Policy, pr: u64) -> String {
    format!("<!-- stqueue:ci:v1:{}:{pr}:{} -->", p.repo_id, p.sender)
}
// Recover an interrupted write by reading it back. Never blindly repeat an
// uncertain POST and never overwrite a human edit or a lookalike comment.
fn existing(api: &impl Api, p: &Policy, pr: u64, r: &Receipt) -> Result<Option<Value>> {
    let tag = marker(p, pr);
    if r.comment > 0 {
        let c = read(
            api,
            &format!("repos/{}/issues/comments/{}", p.repo, r.comment),
        )?;
        if c["id"] != r.comment
            || c["user"]["id"] != p.sender
            || !txt(&c, "body").starts_with(&tag)
            || c["issue_url"] != format!("https://api.github.com/repos/{}/issues/{pr}", p.repo)
        {
            return Err(CHANGED);
        }
        return Ok(Some(c));
    }
    let mut found = None;
    for page in 1..=5 {
        let raw = read(
            api,
            &format!(
                "repos/{}/issues/{pr}/comments?per_page=100&page={page}",
                p.repo
            ),
        )?;
        let comments = raw.as_array().ok_or(CHECK)?;
        for c in comments
            .iter()
            .filter(|c| c["user"]["id"] == p.sender && txt(c, "body").starts_with(&tag))
        {
            if found.is_some() || n(c, "id") == 0 {
                return Err(CHANGED);
            }
            found = Some(c.clone());
        }
        if comments.len() < 100 {
            return Ok(found);
        }
    }
    Err(CHANGED)
}
fn accept(db: &Connection, p: &Policy, r: &mut Receipt, id: u64) -> Result<()> {
    let sent = r.pending.take().ok_or(DB)?;
    let pr = sent.batch.pr;
    r.comment = id;
    r.head = sent.batch.head.clone();
    r.body = sent.body.clone();
    r.sent = Some(sent);
    save(db, p, pr, r)
}
fn recovered(api: &impl Api, p: &Policy, sent: &Draft) -> Result<(u64, Vec<u64>)> {
    let b = &sent.batch;
    let runs = current_runs(api, p, b)?;
    for flow in &sent.flows {
        let r = latest(&runs, *flow)?;
        if r["status"] != "completed"
            || r["conclusion"] != "success"
            || !rows(&r["pull_requests"])
                .iter()
                .any(|pr| pr["id"] == sent.pr_id && pr["number"] == b.pr)
        {
            return Err(SKIP);
        }
    }
    if read(api, "user")?["id"] != p.sender {
        return Err(CHECK);
    }
    Ok((identity(api, p, b)?, sent.flows.clone()))
}
fn deliver(
    db: &Connection,
    api: &impl Api,
    p: &Policy,
    s: &Value,
    b: &Batch,
    passed: bool,
) -> Result<&'static str> {
    let mut r = receipt(db, &p.repo, b.pr)?;
    let old = existing(api, p, b.pr, &r)?;
    if let Some(d) = &r.pending {
        if let Some(c) = old.as_ref().filter(|c| c["body"] == d.body) {
            accept(db, p, &mut r, n(c, "id"))?;
            return Ok("Confirmed previous report");
        }
        return Err(UNCONFIRMED);
    }
    if old.as_ref().is_some_and(|c| c["body"] != r.body) || old.is_none() && r.comment > 0 {
        return Err(CHANGED);
    }
    let body = if passed {
        let jobs: Vec<_> = b
            .jobs
            .iter()
            .map(|j| {
                format!(
                    "[job {}](https://github.com/{}/actions/runs/{}/job/{})",
                    j.id, p.repo, j.run, j.id
                )
            })
            .collect();
        format!("### STQueue · Previously reported workflows passed\n\nGitHub reports successful checks on [\x60{}\x60](https://github.com/{}/commit/{}) for the workflows that contained these earlier failures: {}. Other checks may still be pending.",&b.head[..9],p.repo,b.head,jobs.join(", "))
    } else {
        compose::render(api, s, p, b)?
    };
    let body = format!("{}\n{body}", marker(p, b.pr));
    let (pr_id, flows) = if passed {
        recovered(api, p, r.sent.as_ref().ok_or(SKIP)?)?
    } else {
        verify(api, p, b)?
    };
    if r.sent
        .as_ref()
        .is_some_and(|d| d.sender != p.sender || d.pr_id != pr_id || d.repo_id != p.repo_id)
    {
        return Err(CHANGED);
    }
    // Locating a failure may take several seconds. Read again before
    // editing so that a manual change during diagnosis stops delivery.
    if r.comment != 0 && existing(api, p, b.pr, &r)?.is_none_or(|c| c["body"] != r.body) {
        return Err(CHANGED);
    }
    if !policies(db)?.contains(p) || !compose::fresh(s, now()) {
        return Err(SKIP);
    }
    r.pending = Some(Draft {
        batch: b.clone(),
        pr_id,
        repo_id: p.repo_id,
        sender: p.sender,
        flows,
        body: body.clone(),
        passed,
    });
    save(db, p, b.pr, &r)?;
    let c = if r.comment == 0 {
        let bytes = api
            .submit(
                &format!("repos/{}/issues/{}/comments", p.repo, b.pr),
                Some(&json!({"body":body})),
            )
            .map_err(|_| UNCONFIRMED)?;
        serde_json::from_slice::<Value>(&bytes).map_err(|_| UNCONFIRMED)?
    } else {
        api.edit(&p.repo, r.comment, &body)
            .map_err(|_| UNCONFIRMED)?
    };
    if n(&c, "id") == 0
        || (r.comment > 0 && c["id"] != r.comment)
        || c["user"]["id"] != p.sender
        || c["body"] != body
    {
        return Err(UNCONFIRMED);
    }
    let new = r.comment == 0;
    accept(db, p, &mut r, n(&c, "id"))?;
    Ok(if passed {
        "Reported workflows passed"
    } else if new {
        "Posted CI report"
    } else {
        "Updated CI report"
    })
}

fn history(db: &Connection, p: &Policy) -> Result<Vec<Receipt>> {
    let mut q = db
        .prepare("SELECT value FROM receipts WHERE repo=? ORDER BY rowid DESC LIMIT 100")
        .map_err(|_| DB)?;
    let values = q
        .query_map([&p.repo], |r| r.get::<_, String>(0))
        .map_err(|_| DB)?;
    values
        .map(|v| serde_json::from_str(&v.map_err(|_| DB)?).map_err(|_| DB))
        .collect()
}
fn has_retry(s: &Value, p: &Policy, d: &Draft) -> bool {
    rows(&s["jobs"]).iter().any(|j| {
        j["repo"] == p.repo
            && j["sha"] == d.batch.head
            && j["pr"] == d.batch.pr
            && j["status"] == "success"
            && d.batch
                .jobs
                .iter()
                .any(|prev| j["run_id"] == prev.run && n(j, "attempt") > prev.attempt)
    })
}
pub(super) fn tick(
    db: &Connection,
    api: &impl Api,
    s: &Value,
    settings: &[Policy],
    retry: &mut BTreeMap<(String, u64), i64>,
) -> Result<()> {
    let t = now();
    if !compose::fresh(s, t) {
        return Ok(());
    }
    retry.retain(|_, after| *after > t);
    for p in settings
        .iter()
        .filter(|p| rows(&s["repos"]).contains(&json!(p.repo)))
    {
        let mut batches: BTreeMap<_, _> = compose::groups(s, p, t)
            .into_iter()
            .map(|(pr, b)| (pr, (b, false)))
            .collect();
        for r in history(db, p)? {
            if let Some(d) = r.pending {
                batches.insert(d.batch.pr, (d.batch, d.passed));
            } else if let Some(d) = r.sent {
                if !d.passed
                    && d.batch
                        .jobs
                        .iter()
                        .any(|j| j.end > p.since && t - j.end < 86400)
                    && has_retry(s, p, &d)
                {
                    batches.entry(d.batch.pr).or_insert((d.batch, true));
                }
            }
        }
        for (pr, (b, passed)) in batches {
            let key = (p.repo.clone(), pr);
            if retry.contains_key(&key) || b.jobs.iter().any(|j| t - j.end < 45) {
                continue;
            }
            let r = receipt(db, &p.repo, pr)?;
            if r.pending.is_none()
                && r.sent
                    .as_ref()
                    .is_some_and(|d| d.batch == b && d.passed == passed)
            {
                continue;
            }
            let outcome = deliver(db, api, p, s, &b, passed);
            let note = match outcome {
                Ok(note) => note,
                Err(e) => e,
            };
            event(db, &p.repo, pr, note)?;
            let pause = match outcome {
                Err(UNCONFIRMED | CHANGED) => 1800,
                Err(SKIP) => 180,
                Err(_) => 600,
                Ok(_) => 60,
            };
            retry.insert(key, now() + pause);
            // One PR per cycle bounds load. Check the newest snapshot on the next cycle.
            return Ok(());
        }
    }
    Ok(())
}
