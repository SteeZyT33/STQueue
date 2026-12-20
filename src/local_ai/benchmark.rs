//! Read-only replay. This module is reachable from the benchmark command only.
use super::{decision, facts, inference, pi, Answer, Config, Failure, Key};
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    process::Command,
};

const HELP: &str = "stq benchmark decisions [--days 1..14] [--tokens] [--json]
Replay the last 7 days by default. Start the local collector first.
--tokens counts raw prompt text with the configured quick GGUF and llama-tokenize.exe.
No generation, Pi tools, approvals, workflow changes or AI cache writes.";

#[derive(Default)]
struct Counter {
    tokenizer: Option<(PathBuf, PathBuf)>,
    cache: HashMap<String, usize>,
}

impl Counter {
    fn configured(config: &Config) -> Result<Self, String> {
        let exe = config.completion.with_file_name("llama-tokenize.exe");
        if !exe.is_file() {
            return Err(
                "Install llama-tokenize.exe beside llama-completion.exe or omit --tokens".into(),
            );
        }
        Ok(Self {
            tokenizer: Some((exe, config.quick.clone())),
            ..Self::default()
        })
    }

    fn count(&mut self, prompt: &str) -> Result<Option<usize>, String> {
        let Some((exe, model)) = &self.tokenizer else {
            return Ok(None);
        };
        if let Some(n) = self.cache.get(prompt) {
            return Ok(Some(*n));
        }
        // Keep receipt text off the command line. Send exactly the raw prompt,
        // without a pipe-added newline, model template, special tokens or BOS.
        let mut cmd = Command::new(exe);
        cmd.current_dir(exe.parent().unwrap())
            .env_clear()
            .arg("-m")
            .arg(model)
            .args([
                "--offline",
                "--no-bos",
                "--no-parse-special",
                "--stdin",
                "--ids",
            ]);
        if let Some(root) = std::env::var_os("SystemRoot") {
            cmd.env("SystemRoot", root);
        }
        let (ok, bytes) =
            crate::github::process_output(&mut cmd, 30, 512_000, Some(prompt.as_bytes().to_vec()))?;
        let ids = serde_json::from_slice::<Vec<u32>>(&bytes)
            .ok()
            .filter(|ids| ok && !ids.is_empty())
            .ok_or("Offline tokenizer failed. No token estimates substituted.")?;
        self.cache.insert(prompt.to_owned(), ids.len());
        Ok(Some(ids.len()))
    }
}

#[derive(Default, Clone, Copy, Serialize)]
struct Counts {
    calls: usize,
    raw_input_tokens: Option<usize>,
}

impl Counts {
    fn add(&mut self, tokens: Option<usize>) {
        self.calls += 1;
        if let Some(n) = tokens {
            *self.raw_input_tokens.get_or_insert(0) += n;
        }
    }
}

#[derive(Default, Serialize)]
struct Comparison {
    baseline: Counts,
    avoided: Counts,
    remaining: Counts,
}

impl Comparison {
    fn empty(counter: &Counter) -> Self {
        let zero = Counts {
            calls: 0,
            raw_input_tokens: counter.tokenizer.as_ref().map(|_| 0),
        };
        Self {
            baseline: zero,
            avoided: zero,
            remaining: zero,
        }
    }

    fn record(&mut self, tokens: Option<usize>, avoided: bool) {
        self.baseline.add(tokens);
        if avoided {
            self.avoided.add(tokens);
        } else {
            self.remaining.add(tokens);
        }
    }
}

#[derive(Serialize)]
struct Rule {
    answer: Answer,
    jobs: usize,
    avoided: Counts,
}

#[derive(Default, Serialize)]
struct Projection {
    failed_jobs: usize,
    superseded: usize,
    pending: usize,
    eligible_jobs: usize,
    distinct_runs: usize,
    shared_quick_results: usize,
    rules: BTreeMap<&'static str, Rule>,
    quick: Comparison,
    with_current_cache: Option<Comparison>,
}

struct Cache {
    version: u64,
    ids: HashSet<u64>,
}
impl Cache {
    fn read(db: &Path, config: &Config, end: i64) -> rusqlite::Result<Self> {
        let connection = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let answers = super::recent_answers(&connection, end - 14 * 86400)?;
        Ok(Self {
            version: super::model_versions(config)[0],
            ids: answers.into_keys().collect(),
        })
    }
}

fn project(
    cases: &[Failure],
    counter: &mut Counter,
    current: Option<&Cache>,
) -> Result<Projection, String> {
    let mut report = Projection {
        failed_jobs: cases.len(),
        quick: Comparison::empty(counter),
        with_current_cache: current.map(|_| Comparison::empty(counter)),
        ..Default::default()
    };
    let mut runs = HashSet::new();
    let mut cache = HashSet::new();
    for f in cases {
        if f.info["superseded"] == true {
            report.superseded += 1;
            continue;
        }
        if f.diagnosis.source == "pending" {
            report.pending += 1;
            continue;
        }
        let key = Key::from_failure(f)
            .filter(|k| !k.repo.is_empty())
            .ok_or("Missing job identity in history")?;
        runs.insert((key.repo.clone(), key.run_id));
        report.eligible_jobs += 1;
        let input = facts(f, false);
        let hit =
            decision::quick(&serde_json::from_str(&input).map_err(|_| "Invalid diagnostic facts")?);
        let rule = hit.map(|hit| {
            let r = report.rules.entry(hit.rule).or_insert(Rule {
                answer: hit.answer,
                jobs: 0,
                avoided: Counts::default(),
            });
            r.jobs += 1;
            r
        });
        // The live quick cache shares identical inputs within a single repository.
        let prompt = inference::explanation_prompt(false, false, &input);
        if !cache.insert((key.repo.clone(), prompt.clone())) {
            report.shared_quick_results += 1;
            continue;
        }
        let n = counter.count(&prompt)?;
        report.quick.record(n, rule.is_some());
        if let (Some(cached), Some(warm)) = (current, &mut report.with_current_cache) {
            let id = super::review_hash(cached.version, false, &key, &input);
            if !cached.ids.contains(&id) {
                warm.record(n, rule.is_some());
            }
        }
        if let Some(rule) = rule {
            rule.avoided.add(n);
        }
    }
    report.distinct_runs = runs.len();
    Ok(report)
}

#[derive(Default, Serialize)]
struct Recorded {
    quick: Comparison,
    pi: Comparison,
    pi_reviews: usize,
    excluded: usize,
}

fn receipts(path: &Path, since: i64, end: i64, repos: &[String]) -> rusqlite::Result<Vec<Value>> {
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let mut stmt = db.prepare(
        "SELECT repo,body FROM reviews WHERE created BETWEEN ?1 AND ?2 AND state='complete' ORDER BY id DESC",
    )?;
    let mut rows = stmt.query([since, end])?;
    let mut bodies = Vec::new();
    while let Some(row) = rows.next()? {
        if repos.contains(&row.get(0)?) {
            let text: String = row.get(1)?;
            bodies.push(serde_json::from_str(&text).unwrap_or_default());
        }
    }
    Ok(bodies)
}

fn event<'a>(body: &'a Value, name: &str) -> Option<&'a Value> {
    let mut matching = body["events"]
        .as_array()?
        .iter()
        .filter(|e| e["name"] == name);
    let data = &matching.next()?["data"];
    matching.next().is_none().then_some(data)
}

enum Review<'a> {
    Quick {
        prompt: &'a str,
        matched: bool,
    },
    Pi {
        selector: &'a str,
        explanation: &'a str,
        forced: bool,
    },
}

// Inspect the original decision inputs, never the current finding or model answer.
fn review(body: &Value) -> Option<Review<'_>> {
    let prompt = event(body, "Explain failure")?["prompt"]
        .as_str()
        .filter(|s| !s.is_empty())?;
    match body["mode"].as_str()? {
        "9B" => {
            let input = event(body, "Diagnostic facts")?;
            if prompt != inference::explanation_prompt(false, false, &input.to_string()) {
                return None;
            }
            Some(Review::Quick {
                prompt,
                matched: decision::quick(input).is_some(),
            })
        }
        "Pi · 9B" => {
            let selector = event(body, "Choose evidence")?["prompt"]
                .as_str()
                .filter(|s| !s.is_empty())?;
            let approved: Vec<pi::Tool> = serde_json::from_value(body["approved"].clone()).ok()?;
            let selected: Vec<pi::Tool> =
                serde_json::from_value(event(body, "9B selected reads")?.clone()).ok()?;
            if !pi::valid(&approved)
                || !pi::valid(&selected)
                || !(selected == approved || selected.len() == 1 && approved.contains(&selected[0]))
            {
                return None;
            }
            let forced = decision::forced_read(&approved).is_some();
            Some(Review::Pi {
                selector,
                explanation: prompt,
                forced,
            })
        }
        _ => None,
    }
}

fn recorded(bodies: &[Value], counter: &mut Counter) -> Result<Recorded, String> {
    let mut r = Recorded {
        quick: Comparison::empty(counter),
        pi: Comparison::empty(counter),
        ..Default::default()
    };
    for body in bodies {
        match review(body) {
            Some(Review::Quick { prompt, matched }) => {
                r.quick.record(counter.count(prompt)?, matched)
            }
            Some(Review::Pi {
                selector,
                explanation,
                forced,
            }) => {
                r.pi_reviews += 1;
                r.pi.record(counter.count(selector)?, forced);
                r.pi.record(counter.count(explanation)?, false);
            }
            None => r.excluded += 1,
        }
    }
    Ok(r)
}

#[derive(Serialize)]
struct Report {
    version: &'static str,
    days: i64,
    as_of_unix: i64,
    token_scope: &'static str,
    completed_reviews: Option<Recorded>,
    projected_cold_cache: Projection,
}

fn print_comparison(label: &str, c: &Comparison) {
    let (before, after, saved) = (&c.baseline, &c.remaining, &c.avoided);
    let pct = 100.0 * saved.calls as f64 / before.calls.max(1) as f64;
    println!(
        "{label:<22} {:>4} -> {:>4} calls   {:>4} avoided ({pct:.1}%)",
        before.calls, after.calls, saved.calls
    );
    if let (Some(a), Some(b), Some(n)) = (
        before.raw_input_tokens,
        after.raw_input_tokens,
        saved.raw_input_tokens,
    ) {
        println!("{:>27} -> {b:>4} tokens  {n:>4} avoided", a);
    }
}

impl Report {
    fn show(&self) {
        println!(
            "STQueue {}  /  Decision replay  /  {} days  /  live behavior unchanged",
            self.version, self.days
        );
        if let Some(r) = &self.completed_reviews {
            println!(
                "\nCompleted local reviews ({} Pi, {} excluded)",
                r.pi_reviews, r.excluded
            );
            print_comparison("9B quick", &r.quick);
            print_comparison("Pi incl. explanation", &r.pi);
        } else {
            println!("\nNo local review database");
        }
        let p = &self.projected_cold_cache;
        println!(
            "\nCold-cache projection  /  {} failed jobs, {} superseded, {} pending",
            p.failed_jobs, p.superseded, p.pending
        );
        println!(
            "{} eligible across {} runs, {} repeat inputs shared within repositories",
            p.eligible_jobs, p.distinct_runs, p.shared_quick_results
        );
        print_comparison("9B quick", &p.quick);
        if let Some(warm) = &p.with_current_cache {
            print_comparison("With existing cache", warm);
        }
        for (name, rule) in &p.rules {
            println!(
                "  {name:<22} {:>3} jobs   {:>3} calls avoided",
                rule.jobs, rule.avoided.calls
            );
        }
        println!(
            "\n{}\nThe groups overlap. Do not add them. Rule matches do not establish accuracy.",
            self.token_scope
        );
    }
}

pub(crate) fn cli(args: &[String]) -> Result<(), String> {
    let mut args = args.iter().map(String::as_str);
    match args.next() {
        Some("decisions") => (),
        None | Some("-h" | "--help") => {
            println!("{HELP}");
            return Ok(());
        }
        _ => return Err(HELP.into()),
    }
    let (mut days, mut tokens, mut json) = (7, false, false);
    while let Some(arg) = args.next() {
        match arg {
            "--days" => {
                days = args
                    .next()
                    .and_then(|s| s.parse::<i64>().ok())
                    .filter(|n| (1..=14).contains(n))
                    .ok_or(HELP)?
            }
            "--tokens" => tokens = true,
            "--json" => json = true,
            "--help" | "-h" => {
                println!("{HELP}");
                return Ok(());
            }
            _ => return Err(HELP.into()),
        }
    }
    #[derive(Deserialize)]
    struct Scope {
        repos: Vec<String>,
    }
    let Scope { repos } = serde_json::from_str(&crate::local_status()?)
        .map_err(|_| "Cannot read the active repository scope")?;
    if repos.is_empty() {
        return Err("No repositories in the active collector".into());
    }
    let path = crate::metrics::Metrics::open(&repos)
        .history_path()
        .ok_or("Local history unavailable")?;
    let home = path.parent().ok_or("Missing audit directory")?;
    let end = crate::model::now();
    let since = end - days * 86400;
    let cases = crate::diagnostics::replay_failures(&path, since, end)
        .map_err(|_| "Cannot read local job history")?;
    if cases
        .iter()
        .any(|f| !repos.iter().any(|r| r == f.field("repo")))
    {
        return Err("Audit scope mismatch".into());
    }
    let config = fs::read(home.join("local-ai.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<Config>(&b).ok())
        .filter(Config::valid);
    let mut counter = if tokens {
        Counter::configured(
            config
                .as_ref()
                .ok_or("Check local-ai.json or omit --tokens")?,
        )?
    } else {
        Counter::default()
    };
    let db = home.join("explanations.sqlite");
    let mut cache = None;
    let completed_reviews = if db
        .try_exists()
        .map_err(|_| "Cannot inspect AI review history")?
    {
        let bodies =
            receipts(&db, since, end, &repos).map_err(|_| "Cannot read completed AI reviews")?;
        if let Some(config) = config {
            cache = Some(
                Cache::read(&db, &config, end).map_err(|_| "Cannot check existing quick cache")?,
            );
        }
        Some(recorded(&bodies, &mut counter)?)
    } else {
        None
    };
    let report = Report {
        version: env!("CARGO_PKG_VERSION"),
        days,
        as_of_unix: end,
        token_scope: if tokens {
            "Raw prompt tokens with the current quick GGUF. Excludes chat formatting, schema and generated output."
        } else {
            "Tokens unmeasured. Use --tokens to count raw input."
        },
        completed_reviews,
        projected_cold_cache: project(&cases, &mut counter, cache.as_ref())?,
    };
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&report).map_err(|_| "Cannot serialize benchmark")?
        );
    } else {
        report.show();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn case(id: u64, repo: &str) -> Failure {
        let mut f = Failure {
            info: json!({"id":id, "repo":repo, "attempt":1, "run_id":100,
                         "job":"private_name", "branch":"private_branch", "superseded":false}),
            ..Failure::default()
        };
        f.diagnosis.title = "Disk space exhausted".into();
        f.diagnosis.confidence = "High".into();
        f.diagnosis.source = "job log".into();
        f
    }

    #[test]
    fn replay_hash_preserves_the_previous_live_cache_keys() {
        let f = case(5, "example/app");
        let key = Key::from_failure(&f).unwrap();
        for deep in [false, true] {
            let input = facts(&f, deep);
            let prior =
                super::super::digest((42_u64, deep, &key.repo, deep.then_some(&key), &input));
            assert_eq!(super::super::review_hash(42, deep, &key, &input), prior);
        }
    }

    #[test]
    fn cold_cache_shares_only_identical_scoped_inputs_and_exports_no_job_data() {
        let mut cases = vec![
            case(1, "private/a"),
            case(2, "private/a"),
            case(3, "private/b"),
            case(4, "private/a"),
            case(5, "private/a"),
            case(6, "private/a"),
        ];
        cases[3].diagnosis.title = "Inconclusive".into();
        cases[4].info["superseded"] = true.into();
        cases[5].diagnosis.source = "pending".into();
        let hit = super::super::review_hash(
            42,
            false,
            &Key::from_failure(&cases[0]).unwrap(),
            &facts(&cases[0], false),
        );
        let cache = Cache {
            version: 42,
            ids: HashSet::from([hit]),
        };
        let p = project(&cases, &mut Counter::default(), Some(&cache)).unwrap();
        let warm = p.with_current_cache.as_ref().unwrap();
        assert_eq!((warm.baseline.calls, warm.avoided.calls), (2, 1));
        assert_eq!(
            (
                p.failed_jobs,
                p.eligible_jobs,
                p.distinct_runs,
                p.shared_quick_results
            ),
            (6, 4, 2, 1)
        );
        assert_eq!(
            (
                p.quick.baseline.calls,
                p.quick.avoided.calls,
                p.quick.remaining.calls
            ),
            (3, 2, 1)
        );
        assert_eq!(p.rules["disk_capacity"].jobs, 3);
        assert_eq!(p.quick.avoided.raw_input_tokens, None);
        assert!(!serde_json::to_string(&p).unwrap().contains("private"));
    }

    fn pi(approved: Value, selected: Value) -> Value {
        json!({"mode":"Pi · 9B","approved":approved,"events":[
            {"name":"Choose evidence","data":{"prompt":"choice"}},
            {"name":"9B selected reads","data":selected},
            {"name":"Explain failure","data":{"prompt":"answer"}}
        ]})
    }

    #[test]
    fn receipt_savings_never_include_a_pi_explanation_or_an_ambiguous_selector() {
        let records = [
            pi(json!(["timing"]), json!(["timing"])),
            pi(json!(["timing", "signals"]), json!(["signals"])),
            pi(json!(["timing"]), json!(["signals"])),
            pi(json!([]), json!([])),
            json!({"mode":"27B"}),
        ];
        // Preloaded synthetic counts avoid invoking a binary in unit tests.
        let mut counter = Counter {
            tokenizer: Some(Default::default()),
            cache: HashMap::from([("choice".into(), 10), ("answer".into(), 40)]),
        };
        let r = recorded(&records, &mut counter).unwrap();
        assert_eq!((r.pi_reviews, r.excluded), (2, 3));
        assert_eq!(
            (
                r.pi.baseline.calls,
                r.pi.avoided.calls,
                r.pi.remaining.calls
            ),
            (4, 1, 3)
        );
        assert_eq!(r.pi.baseline.raw_input_tokens, Some(100));
        assert_eq!(r.pi.avoided.raw_input_tokens, Some(10));
        assert_eq!(r.pi.remaining.raw_input_tokens, Some(90));
    }

    #[test]
    fn checks_recorded_quick_facts_against_the_original_prompt() {
        let input = facts(&case(1, "sample/project"), false);
        let mut body = json!({"mode":"9B","events":[
            {"name":"Diagnostic facts","data":serde_json::from_str::<Value>(&input).unwrap()},
            {"name":"Explain failure","data":{"prompt":inference::explanation_prompt(false,false,&input)}}
        ]});
        assert!(matches!(
            review(&body),
            Some(Review::Quick { matched: true, .. })
        ));
        body["events"][0]["data"]["finding"] = "Inconclusive".into();
        assert!(review(&body).is_none());
    }

    #[test]
    fn empty_replay_has_no_avoided_work() {
        let p = project(&[], &mut Counter::default(), None).unwrap();
        assert_eq!(p.quick.avoided.calls, 0);
        assert!(p.rules.is_empty());
        assert_eq!(p.quick.baseline.raw_input_tokens, None);
        let mut offline = Counter {
            tokenizer: Some(Default::default()),
            ..Default::default()
        };
        let empty = project(&[], &mut offline, None).unwrap();
        assert_eq!(empty.quick.avoided.raw_input_tokens, Some(0));
    }
}
