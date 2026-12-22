//! Run one local command, keep its full log and print a short result.
//! Receipts and logs stay on this PC. No collector, configuration or GitHub access.
use crate::{diagnostics::strip_ansi, worktrees::git};
use serde::{Deserialize, Serialize};
use std::{
    env, fs,
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Instant, SystemTime, UNIX_EPOCH},
};

mod evidence;

const USAGE: &str = "Usage: stq check [--reuse] [--junit FILE] -- COMMAND [ARG]...

Runs the command, keeps its full log on this PC and prints a short result.
The exit code is the command's own.

--reuse       Skip the run if the same command passed in this folder in the last 24 hours.
              Needs a clean checkout at the same commit.
--junit FILE  Read failed test names from the JUnit report that the command writes.";
const REUSE_FOR: u64 = 24 * 60 * 60 * 1000;
const TAIL: u64 = 1024 * 1024;

#[derive(Serialize, Deserialize, PartialEq)]
struct Program {
    path: PathBuf,
    size: u64,
    // Nanoseconds since 1970.
    modified: u64,
}
#[derive(Serialize, Deserialize)]
struct Receipt {
    schema: u8,
    command: Vec<String>,
    program: Program,
    folder: PathBuf,
    commit: Option<String>,
    // No tracked or untracked changes before or after the run, at one commit.
    clean: bool,
    // Milliseconds, so runs in the same second keep their order.
    finished: u64,
    seconds: f64,
    exit_code: Option<i32>,
    failed_tests: Vec<String>,
    // Short, with likely secrets masked. The log keeps the original text.
    excerpt: Vec<String>,
    log: PathBuf,
}

fn since_1970(t: SystemTime) -> std::time::Duration {
    t.duration_since(UNIX_EPOCH).unwrap_or_default()
}
fn now() -> u64 {
    since_1970(SystemTime::now()).as_millis() as u64
}
fn runnable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    path.is_file()
}
// Find the file that will run. Windows alone would miss npm.cmd for "npm".
fn program(name: &str, folder: &Path) -> Result<Program, String> {
    let dirs = if Path::new(name).components().count() > 1 {
        vec![folder.to_owned()]
    } else {
        env::split_paths(&env::var_os("PATH").unwrap_or_default()).collect()
    };
    let endings: &[&str] = if cfg!(windows) && Path::new(name).extension().is_none() {
        &[".exe", ".cmd", ".bat"]
    } else {
        &[""]
    };
    let path = dirs
        .iter()
        .flat_map(|dir| {
            endings
                .iter()
                .map(move |end| dir.join(format!("{name}{end}")))
        })
        .find(|path| runnable(path))
        .ok_or_else(|| format!("Cannot find the program {name}. Nothing was run."))?;
    let meta = fs::metadata(&path).map_err(|e| e.to_string())?;
    let modified = meta
        .modified()
        .ok()
        .map_or(0, |t| since_1970(t).as_nanos() as u64);
    Ok(Program {
        path,
        size: meta.len(),
        modified,
    })
}
fn checkout(folder: &Path) -> (Option<String>, bool) {
    let commit = git(folder, &["rev-parse", "--verify", "HEAD"]).ok();
    let clean = commit.is_some()
        && git(
            folder,
            &["status", "--porcelain", "--untracked-files=normal"],
        )
        .is_ok_and(|s| s.is_empty());
    (commit.map(|s| s.trim().to_owned()), clean)
}
// The newest matching run decides, so a pass never hides a later failure.
fn previous(store: &Path, want: &Receipt) -> Option<Receipt> {
    fs::read_dir(store)
        .ok()?
        .flatten()
        .filter(|f| f.path().extension().is_some_and(|e| e == "json"))
        .filter_map(|f| serde_json::from_slice::<Receipt>(&fs::read(f.path()).ok()?).ok())
        .filter(|r| {
            r.schema == want.schema
                && r.commit == want.commit
                && r.folder == want.folder
                && r.command == want.command
                && r.program == want.program
        })
        .max_by_key(|r| (r.finished, r.exit_code != Some(0)))
        .filter(|r| {
            r.clean
                && r.exit_code == Some(0)
                && now()
                    .checked_sub(r.finished)
                    .is_some_and(|age| age < REUSE_FOR)
                && r.log.is_file()
        })
}
fn tail(log: &Path) -> std::io::Result<Vec<String>> {
    let mut file = fs::File::open(log)?;
    let start = file.metadata()?.len().saturating_sub(TAIL);
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = vec![];
    file.take(TAIL).read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes)
        .lines()
        .map(|l| strip_ansi(l).trim_end().to_owned())
        .filter(|l| !l.is_empty())
        .collect())
}
// Cargo, pytest and unittest name each failure on its own line.
fn failed_tests(lines: &[String]) -> Vec<String> {
    let mut names = vec![];
    for line in lines {
        let name = line
            .strip_prefix("test ")
            .and_then(|s| s.strip_suffix(" ... FAILED"))
            .or_else(|| {
                line.strip_prefix("FAILED ")
                    .filter(|s| s.contains("::"))
                    .map(|s| s.split_once(" - ").map_or(s, |(name, _)| name))
            })
            .or_else(|| line.strip_prefix("FAIL: "))
            .or_else(|| line.strip_prefix("ERROR: ").filter(|s| s.ends_with(')')));
        if let Some(name) = name.map(str::to_owned) {
            if names.len() < 10 && !names.contains(&name) {
                names.push(name);
            }
        }
    }
    names
}
fn check(
    command: &[String],
    reuse: bool,
    junit: Option<&Path>,
    folder: &Path,
    store: &Path,
    out: &mut impl Write,
) -> Result<i32, String> {
    let program = program(&command[0], folder)?;
    let (commit, clean) = checkout(folder);
    let revision = commit
        .as_ref()
        .map_or("no commit".into(), |c| format!("commit {:.9}", c));
    fs::create_dir_all(store).map_err(|e| format!("{}: {e}", store.display()))?;
    let id = format!(
        "{}-{:08x}",
        now(),
        getrandom::u32().map_err(|e| e.to_string())?
    );
    let log = store.join(format!("{id}.log"));
    let mut receipt = Receipt {
        schema: 1,
        command: command.to_vec(),
        program,
        folder: folder.to_owned(),
        commit,
        clean,
        finished: 0,
        seconds: 0.0,
        exit_code: None,
        failed_tests: vec![],
        excerpt: vec![],
        log,
    };
    let mut say = |text: String| {
        let _ = writeln!(out, "{text}");
    };
    if reuse {
        if !clean {
            say("Not reused: this needs a Git checkout without local changes.".into());
        } else if let Some(r) = previous(store, &receipt) {
            say(format!(
                "PASSED earlier, not run again · {} min ago · {revision}\nLog: {}",
                now().saturating_sub(r.finished) / 60_000,
                r.log.display()
            ));
            return Ok(0);
        } else {
            say("Not reused: no matching pass in the last 24 hours.".into());
        }
    }
    let output = fs::File::create_new(&receipt.log).map_err(|e| e.to_string())?;
    let errors = output.try_clone().map_err(|e| e.to_string())?;
    let report = junit.map(|file| folder.join(file));
    let before = report.as_deref().and_then(evidence::stamp);
    let started = Instant::now();
    let status = Command::new(&receipt.program.path)
        .args(&command[1..])
        .current_dir(folder)
        .stdin(Stdio::null())
        .stdout(output)
        .stderr(errors)
        .status()
        .map_err(|e| format!("Cannot start {}: {e}", receipt.program.path.display()))?;
    receipt.seconds = started.elapsed().as_secs_f64();
    receipt.finished = now();
    receipt.exit_code = status.code();
    receipt.clean = clean && checkout(folder) == (receipt.commit.clone(), true);
    let changes = if receipt.commit.is_some() && !receipt.clean {
        " with local changes"
    } else {
        ""
    };
    let place = format!("{:.1}s · {revision}{changes}", receipt.seconds);
    if status.success() {
        say(format!("PASSED · {place}"));
    } else {
        let lines = tail(&receipt.log).unwrap_or_default();
        receipt.failed_tests = failed_tests(&lines);
        receipt.excerpt = evidence::excerpt(&lines);
        say(format!("FAILED · {status} · {place}"));
        let mut messages = vec![];
        if let Some(file) = &report {
            let after = evidence::stamp(file);
            let cases = if after.is_none() || after == before {
                Err("this run did not write it".into())
            } else {
                evidence::junit(file)
            };
            match cases {
                Ok(cases) if !cases.is_empty() => {
                    let cases = cases.into_iter().take(10);
                    (receipt.failed_tests, messages) = cases.unzip();
                }
                Ok(_) => say("The JUnit report lists no failed tests.".into()),
                Err(e) => say(format!("JUnit report not used: {e}.")),
            }
        }
        for (i, name) in receipt.failed_tests.iter().enumerate() {
            say(format!("Failed test: {}", evidence::redact(name)));
            if let Some(message) = messages.get(i).filter(|m| !m.is_empty()) {
                let message = evidence::redact(message);
                say(format!(
                    "  {}",
                    message.chars().take(200).collect::<String>()
                ));
            }
        }
        say("From the log:".into());
        for line in &receipt.excerpt {
            say(format!("  {line}"));
        }
    }
    say(format!("Log: {}", receipt.log.display()));
    // The command already ran. Report its result even if the receipt cannot be saved.
    let saved = serde_json::to_vec_pretty(&receipt)
        .map_err(|e| e.to_string())
        .and_then(|raw| {
            fs::write(receipt.log.with_extension("json"), raw).map_err(|e| e.to_string())
        });
    if let Err(e) = saved {
        say(format!("Receipt not saved: {e}"));
    }
    Ok(status.code().unwrap_or(1))
}

pub(crate) fn cli(args: &[String]) -> Result<i32, String> {
    if args == ["--help"] {
        println!("{USAGE}");
        return Ok(0);
    }
    let (mut reuse, mut junit, mut rest) = (false, None, args);
    let command = loop {
        match rest {
            [flag, more @ ..] if flag == "--reuse" => (reuse, rest) = (true, more),
            [flag, file, more @ ..] if flag == "--junit" && file != "--" => {
                (junit, rest) = (Some(Path::new(file)), more)
            }
            [dashes, command @ ..] if dashes == "--" && !command.is_empty() => break command,
            _ => return Err(USAGE.into()),
        }
    };
    let folder = env::current_dir().map_err(|e| e.to_string())?;
    let data = env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA is not set. Nothing was run.")?;
    let store = PathBuf::from(data).join("STQueue").join("checks");
    check(
        command,
        reuse,
        junit,
        &folder,
        &store,
        &mut std::io::stdout(),
    )
}

#[cfg(test)]
mod tests;
