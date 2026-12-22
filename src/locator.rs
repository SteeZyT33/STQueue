//! On-demand, read-only attribution for pytest jobs. Log text and blob contents
//! are transient. Only evidence verified against tracked files leaves this module.
use crate::{
    github::Client,
    investigation::{rows, sha},
    model::valid_repo,
    registry::gate::valid_path,
    worktrees,
};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    time::{Duration, Instant},
};

fn text<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}
fn symbol(s: &str) -> bool {
    !s.is_empty() && s.len() <= 125 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}
fn test_id(f: &Value) -> Option<(&str, &str)> {
    let (file, name) = text(&f["diagnosis"], "signature")
        .strip_prefix("pytest:")?
        .split_once("::")?;
    (valid_path(file)
        && file.ends_with(".py")
        && !file.contains('/')
        && name.starts_with("test_")
        && symbol(name))
    .then_some((file, name))
}
pub(crate) fn supported(f: &Value) -> bool {
    test_id(f).is_some()
}

struct Checkout<'a> {
    dir: &'a Path,
    deadline: Instant,
}
impl Checkout<'_> {
    fn git(&self, args: &[&str]) -> Option<String> {
        if Instant::now() > self.deadline {
            return None;
        }
        let mut cmd = vec![
            "--no-replace-objects",
            "--literal-pathspecs",
            "-c",
            "log.showSignature=false",
        ];
        cmd.extend(args);
        worktrees::git(self.dir, &cmd).ok()
    }
    fn blob(&self, rev: &str, path: &str) -> Option<String> {
        if !valid_path(path) || !sha(rev) {
            return None;
        }
        self.git(&["cat-file", "blob", &format!("{rev}:{path}")])
            .filter(|s| s.len() <= 512 * 1024)
    }
    fn ancestor(&self, old: &str, new: &str) -> Option<bool> {
        if !sha(old) || !sha(new) {
            return None;
        }
        let common = self.git(&["merge-base", old, new])?;
        sha(common.trim()).then(|| common.trim() == old)
    }
    fn blame(&self, rev: &str, path: &str, line: usize) -> Option<String> {
        if !valid_path(path) || !sha(rev) || line == 0 {
            return None;
        }
        let output = self.git(&[
            "blame",
            "--no-textconv",
            "--line-porcelain",
            "-L",
            &format!("{line},{line}"),
            rev,
            "--",
            path,
        ])?;
        let id = output.split_whitespace().next()?;
        sha(id).then(|| id.to_owned())
    }
}

#[derive(Default)]
struct Evidence {
    merge: Option<(String, String)>,
    frames: Vec<(String, usize, String)>,
    scripts: BTreeSet<String>,
    failed: BTreeSet<String>,
    folders: BTreeSet<String>,
    socket_error: bool,
}
fn line(raw: &str) -> &str {
    let raw = raw.trim();
    if raw.as_bytes().get(10) == Some(&b'T') && raw.starts_with(|c: char| c.is_ascii_digit()) {
        raw.split_once(' ').map_or(raw, |(_, s)| s.trim())
    } else {
        raw
    }
}
fn frame(s: &str) -> Option<(String, usize, String)> {
    let (path, rest) = s.strip_prefix("File \"")?.split_once("\", line ")?;
    let (n, name) = rest.split_once(", in ")?;
    let n = n.parse::<usize>().ok()?;
    (n > 0 && path.ends_with(".py") && path.len() < 600 && symbol(name))
        .then(|| (path.replace('\\', "/"), n, name.to_owned()))
}
fn failed(s: &str) -> Option<(&str, &str)> {
    let node = s.strip_prefix("FAILED ")?.split_whitespace().next()?;
    let (path, test) = node.split_once("::")?;
    let test = test.split('[').next()?.rsplit("::").next()?;
    (test.starts_with("test_") && symbol(test)).then_some((path.rsplit(['/', '\\']).next()?, test))
}
// "____ TestApi.test_one[case] ____" starts one failure in pytest output.
fn section(s: &str) -> Option<&str> {
    let title = s.strip_prefix('_')?.strip_suffix('_')?.trim_matches('_');
    let title = title.strip_prefix(' ')?.strip_suffix(' ')?;
    title
        .split('[')
        .next()?
        .rsplit(['.', ' '])
        .next()
        .filter(|t| symbol(t.trim_matches('_')))
}
fn parse(log: &str, head: &str, file: &str, test: &str) -> Evidence {
    let mut e = Evidence::default();
    let mut prefix = None;
    let lines = || log.lines().filter(|l| l.len() <= 8192).map(line);
    // Evidence outside a named section belongs to this test only when no other test failed.
    let alone = !lines().filter_map(failed).any(|f| f != (file, test));
    // Section titles omit the file, so the same test name in two files is ambiguous.
    let unique = !lines()
        .filter_map(failed)
        .any(|(path, name)| name == test && path != file);
    let mut mine = alone;
    for s in lines() {
        if let Some(name) = section(s) {
            mine = unique && name == test;
        } else if s.starts_with("===") {
            mine = alone;
        }
        if let Some(rest) = s.strip_prefix("HEAD is now at ") {
            prefix = rest.split_once(" Merge ").and_then(|(p, r)| {
                let (h, base) = r.split_once(" into ")?;
                (h == head && sha(base) && (7..=40).contains(&p.len())).then_some((p, base))
            });
        }
        if let Some((p, base)) = prefix {
            if sha(s) && s.starts_with(p) && e.merge.is_none() {
                e.merge = Some((s.to_owned(), base.to_owned()))
            }
        }
        if let Some(script) = s
            .strip_prefix("##[group]Run source ")
            .and_then(|t| t.split_whitespace().next())
        {
            let path = script.strip_prefix("./").unwrap_or(script);
            if valid_path(path) && path.ends_with(".sh") && e.scripts.len() < 6 {
                e.scripts.insert(path.to_owned());
            }
        }
        if let Some(f) = frame(s).filter(|_| mine) {
            if e.frames.len() < 40 && !e.frames.contains(&f) {
                e.frames.push(f);
            }
        }
        if let Some((path, test)) = failed(s) {
            if path == file && e.failed.len() < 40 {
                e.failed.insert(test.to_owned());
            }
        }
        if let Some((_, temp)) = s.split_once(" = PosixPath('").filter(|_| mine) {
            if let Some(p) = temp
                .strip_suffix("')")
                .filter(|p| p.starts_with('/') && p.len() < 512)
            {
                if e.folders.len() < 40 {
                    e.folders.insert(p.to_owned());
                }
            }
        }
        e.socket_error |=
            s.contains("AF_UNIX path too long") && failed(s).map_or(mine, |f| f == (file, test));
    }
    e
}

// Resolve absolute traceback paths by their longest unambiguous repository suffix.
// A pytest rootdir can disagree with the checkout, so permit a unique basename.
// A bare filename must be unique even when one match is at the repository root.
fn resolve<'a>(paths: &'a BTreeSet<&'a str>, raw: &str) -> Option<&'a str> {
    let mut suffix = raw.trim_start_matches('/');
    while raw.contains('/') {
        if let Some(p) = paths.get(suffix) {
            return Some(*p);
        }
        let Some((_, tail)) = suffix.split_once('/') else {
            break;
        };
        suffix = tail;
    }
    let mut found = paths
        .iter()
        .copied()
        .filter(|p| p.rsplit('/').next() == Some(suffix));
    let path = found.next()?;
    found.next().is_none().then_some(path)
}
fn definition(line: &str) -> Option<&str> {
    let line = line.trim_start();
    line.strip_prefix("def ")
        .or_else(|| line.strip_prefix("async def "))?
        .split_once('(')
        .map(|(n, _)| n.trim())
        .filter(|n| symbol(n))
}
fn function(src: &[&str], name: &str) -> Option<(usize, usize)> {
    let mut defs = src
        .iter()
        .enumerate()
        .filter(|(_, s)| definition(s) == Some(name));
    let (at, first) = defs.next()?;
    if defs.next().is_some() {
        return None;
    }
    let indent = first.len() - first.trim_start().len();
    let end = (at + 1..src.len())
        .find(|i| {
            let l = src[*i];
            !l.trim().is_empty()
                && !l.trim_start().starts_with('#')
                && l.len() - l.trim_start().len() <= indent
        })
        .unwrap_or(src.len());
    Some((at, end))
}
fn socket_leaf(src: &[&str]) -> Option<usize> {
    let mut sizes = BTreeSet::new();
    for row in src.iter().filter(|l| l.contains(".bind(")) {
        for word in row.split(['\'', '"']) {
            if word.ends_with(".sock") && valid_path(word) && !word.contains('/') {
                sizes.insert(word.len());
            }
        }
    }
    (sizes.len() == 1).then(|| *sizes.first().unwrap())
}
fn tmp_line(script: &str, e: &Evidence) -> Option<usize> {
    script
        .lines()
        .position(|s| {
            let Some(value) = s
                .trim()
                .trim_start_matches("export ")
                .strip_prefix("TMPDIR=")
            else {
                return false;
            };
            let root = value
                .trim_start_matches(['"', '\''])
                .split(['$', '"', '\'', ' '])
                .next()
                .unwrap_or("");
            root.starts_with('/') && root.len() > 2 && e.folders.iter().any(|p| p.starts_with(root))
        })
        .map(|n| n + 1)
}

#[derive(Clone)]
struct Site {
    path: String,
    line: usize,
    name: String,
    kind: &'static str,
    weight: u8,
}
impl Site {
    fn at(path: &str, line: usize, name: &str, kind: &'static str, weight: u8) -> Self {
        Self {
            path: path.into(),
            line,
            name: name.into(),
            kind,
            weight,
        }
    }
}
fn test_sites(path: &str, src: &[&str], name: &str) -> Option<Vec<Site>> {
    let (at, end) = function(src, name)?;
    let mut sites = vec![Site::at(path, at + 1, name, "failed test", 3)];
    let body = src[at + 1..end].join("\n");
    let args: Vec<_> = src[at]
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .collect();
    for (index, l) in src.iter().enumerate() {
        let Some(fun) = definition(l) else { continue };
        if fun == name || !l.starts_with("def ") {
            continue;
        }
        let fixture = index > 0
            && src[index - 1].trim().starts_with("@pytest.fixture")
            && args.contains(&fun);
        let called = body.match_indices(&format!("{fun}(")).any(|(n, _)| {
            n == 0 || !matches!(body.as_bytes()[n-1],b'a'..=b'z'|b'A'..=b'Z'|b'0'..=b'9'|b'_'|b'.')
        });
        if fixture || called {
            sites.push(Site::at(
                path,
                index + 1,
                fun,
                if fixture { "fixture" } else { "possible call" },
                4,
            ));
        }
        if sites.len() >= 5 {
            break;
        }
    }
    Some(sites)
}

fn prior<'a>(status: &'a Value, f: &Value) -> Option<&'a str> {
    rows(&status["jobs"])
        .iter()
        .filter(|j| {
            j["repo"] == f["repo"]
                && j["status"] == "success"
                && j["workflow"] == f["workflow"]
                && j["job"] == f["job"]
                && j["pr"] == f["pr"]
                && j["branch"] == f["branch"]
                && !text(f, "branch").is_empty()
                && j["end"]
                    .as_u64()
                    .is_some_and(|n| n > 0 && n < f["end"].as_u64().unwrap_or(0))
        })
        .max_by_key(|j| j["end"].as_u64())
        .map(|j| text(j, "sha"))
        .filter(|s| sha(s))
}

const NO_REV:&str="The tested revision is missing locally. Fetch its exact Git objects on the collector and try again.";
fn analyze(git: &Checkout, status: &Value, f: &Value, e: &Evidence) -> Result<Value, &'static str> {
    let (file, name) = test_id(f).ok_or("No named pytest failure for this job.")?;
    if !e.failed.contains(name) {
        return Err("The job log could not confirm this test. No attribution available.");
    }
    let head = text(f, "sha");
    if !sha(head) {
        return Err(NO_REV);
    }
    let (rev, base) = if let Some((rev, base)) = &e.merge {
        let parents = git
            .git(&["show", "-s", "--format=%P", rev, "--"])
            .ok_or(NO_REV)?;
        if parents.trim() != format!("{base} {head}") {
            return Err("Checkout parents did not match the recorded PR.");
        }
        (rev.as_str(), Some(base.as_str()))
    } else {
        (head, None)
    };
    let files = git
        .git(&["ls-tree", "-rz", "--name-only", rev])
        .ok_or(NO_REV)?;
    let paths: BTreeSet<_> = files
        .split('\0')
        .filter(|p| p.ends_with(".py") && valid_path(p))
        .collect();
    let path = resolve(&paths, file).ok_or("Missing or ambiguous test file at this revision.")?;
    let src = git
        .blob(rev, path)
        .ok_or("The test file could not be read.")?;
    let lines: Vec<_> = src.lines().collect();
    let mut sites =
        test_sites(path, &lines, name).ok_or("The named test could not be resolved uniquely.")?;
    let mut incomplete = false;
    for (raw, n, fun) in &e.frames {
        if sites.len() >= 11 {
            incomplete = true;
            break;
        }
        let Some(p) = resolve(&paths, raw) else {
            continue;
        };
        let Some(blob) = git.blob(rev, p) else {
            incomplete = true;
            continue;
        };
        let source: Vec<_> = blob.lines().collect();
        if !function(&source, fun).is_some_and(|(start, end)| *n > start && *n <= end) {
            continue;
        }
        sites.push(Site::at(p, *n, fun, "traceback", 7));
        if e.socket_error {
            if let Some((start, end)) = function(&source, fun) {
                if let Some(bind) = (start..end).find(|i| source[*i].contains(".bind(")) {
                    if bind + 1 != *n {
                        sites.push(Site::at(p, bind + 1, fun, "socket bind site", 9));
                    }
                }
            }
        }
    }
    let bytes = if e.socket_error {
        socket_leaf(&lines).and_then(|leaf| e.folders.iter().map(|s| s.len() + 1 + leaf).max())
    } else {
        None
    };
    if e.socket_error {
        for script in &e.scripts {
            if let Some(n) = git.blob(rev, script).and_then(|src| tmp_line(&src, e)) {
                sites.push(Site::at(
                    script,
                    n,
                    "TMPDIR",
                    "temporary root matches failing path",
                    if bytes.is_some_and(|n| n > 107) {
                        14
                    } else {
                        8
                    },
                ));
            }
        }
    }
    let green = prior(status, f).filter(|h| git.ancestor(h, rev) == Some(true));
    let mut trace = Vec::new();
    let mut ranked = BTreeMap::<String, Value>::new();
    for s in &sites {
        let blamed = git.blame(rev, &s.path, s.line);
        trace.push(
            json!({"path":s.path,"line":s.line,"symbol":s.name,"role":s.kind,"commit":blamed}),
        );
        let Some(id) = blamed else {
            incomplete = true;
            continue;
        };
        let entry = ranked.entry(id.clone()).or_insert_with(|| {
            let shared = base.and_then(|b| git.ancestor(&id, b));
            let prior = green.and_then(|g| git.ancestor(&id, g));
            json!({"sha":id,"in_base":shared,"in_green":prior,"score":0,"sites":0})
        });
        entry["sites"] = (entry["sites"].as_u64().unwrap_or(0) + 1).into();
        // Prefer direct, specific evidence. Six old lines in one commit must not
        // outrank one relevant change just because the old commit is larger.
        let score = u64::from(s.weight)
            + if entry["in_green"] == false { 6 } else { 0 }
            + if entry["in_base"] == false { 2 } else { 0 };
        if entry["score"].as_u64().unwrap_or(0) < score {
            entry["score"] = score.into();
            entry["site"] = json!({"path":s.path,"line":s.line,"symbol":s.name,"role":s.kind});
        }
    }
    let mut ranked: Vec<_> = ranked.into_values().collect();
    ranked.sort_by_key(|v| std::cmp::Reverse(v["score"].as_u64()));
    let shared = base.is_some()
        && !ranked.is_empty()
        && !incomplete
        && ranked.iter().all(|v| v["in_base"] == true);
    let likely = ranked
        .first()
        .is_some_and(|v| v["site"]["symbol"] == "TMPDIR")
        && bytes.is_some_and(|n| n > 107);
    let summary = if likely {
        "The temporary directory likely makes the socket path too long"
    } else if e.socket_error {
        "Unix socket path too long"
    } else if green == Some(head) {
        "The same head commit passed earlier. Check base changes, the environment and timing."
    } else {
        "Review the traced lines at this revision"
    };
    Ok(
        json!({"schema":1,"repo":f["repo"],"pr":f["pr"],"run_id":f["run_id"],"attempt":f["attempt"],
        "job_id":f["id"],"head":head,"revision":rev,"base":base,"previous_green":green,
        "test":name,"failed_tests":e.failed,"summary":summary,"shared":shared,"partial":incomplete,
        "socket_bytes_estimate":bytes,"trace":trace,"candidates":ranked,
        "next":if e.socket_error{"Replay the same tests at this revision with a shorter temporary root. Compare the failure set."}
        else{"Review the strongest line changes and reproduce the named test before proposing a fix."}}),
    )
}

pub(crate) fn report(api: &Client, status: &Value, f: &Value) -> Value {
    let run = || -> Result<Value, &'static str> {
        let repo = text(f, "repo");
        let head = text(f, "sha");
        let (file, name) = test_id(f).ok_or("This locator needs a named pytest failure.")?;
        if !valid_repo(repo) || !sha(head) {
            return Err("Missing repository or revision.");
        }
        let dir = worktrees::default_root(repo)
            .ok_or("No local checkout beside STQueue for this repository.")?;
        worktrees::check_origin(&dir, repo)
            .map_err(|_| "Cannot verify the local checkout origin.")?;
        let id = f["id"].as_u64().ok_or("Missing job identifier.")?;
        let (raw, source) = api.evidence(repo, id);
        if source != "job log" {
            return Err("A complete GitHub job log is required. Try again after the next sync.");
        }
        let evidence = parse(&String::from_utf8_lossy(&raw), head, file, name);
        analyze(
            &Checkout {
                dir: &dir,
                deadline: Instant::now() + Duration::from_secs(18),
            },
            status,
            f,
            &evidence,
        )
    };
    run().unwrap_or_else(|e| json!({"error":e}))
}

pub(crate) fn cli(args: &[String]) -> Result<(), String> {
    const USAGE: &str = "Usage: stq locate JOB_ID [--json]";
    if args == ["--help"] {
        println!("{USAGE}");
        return Ok(());
    }
    let id = args
        .first()
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|n| *n > 0)
        .ok_or(USAGE)?;
    if args.len() > 1 && args[1..] != ["--json"] {
        return Err(USAGE.into());
    }
    let raw = crate::dashboard::get(&format!("/api/locate/{id}"))?;
    let v: Value =
        serde_json::from_str(&raw).map_err(|_| "Waiting for a compatible STQueue collector.")?;
    if let Some(error) = v["error"].as_str() {
        return Err(error.into());
    }
    if v["job_id"] != id {
        return Err("Collector returned another job.".into());
    }
    if args.len() == 2 {
        println!("{raw}");
        return Ok(());
    }
    println!(
        "{} · {} · attempt {}\n{}",
        text(&v, "repo"),
        v["run_id"],
        v["attempt"],
        text(&v, "summary")
    );
    for (i, c) in rows(&v["candidates"]).iter().enumerate() {
        let s = &c["site"];
        println!(
            "  {}. {:.9}  {}:{}  {} · {}",
            i + 1,
            text(c, "sha"),
            text(s, "path"),
            s["line"],
            text(s, "role"),
            if c["in_base"] == true {
                "already in base"
            } else {
                "check diff"
            }
        );
    }
    for node in rows(&v["trace"]) {
        println!(
            "  {} · {}:{}  {}",
            text(node, "role"),
            text(node, "path"),
            node["line"],
            text(node, "symbol")
        );
    }
    println!("Line history is a lead. {}", text(&v, "next"));
    Ok(())
}

#[cfg(test)]
mod tests;
