//! Pi handles tool dispatch. Rust owns the prompts, permissions and evidence.
use super::{
    audit::Log,
    inference::{self, Stop},
    *,
};
use std::{
    io::{BufRead, BufReader, Read, Write},
    process::{Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(super) enum Tool {
    Timing,
    Recurrence,
    Signals,
}

pub(super) fn available(c: &Config, path: &Path) -> bool {
    c.pi.as_ref().is_some_and(|p| {
        p.is_absolute()
            && !p.to_string_lossy().starts_with(r"\\")
            && p.file_name()
                .is_some_and(|n| n.eq_ignore_ascii_case("node.exe"))
            && p.is_file()
    }) && path
        .join("node_modules/@earendil-works/pi-agent-core/package.json")
        .is_file()
        && crate::registry::preflight::local_review_allowed()
}
pub(super) fn valid(tools: &[Tool]) -> bool {
    (1..=3).contains(&tools.len())
        && tools
            .iter()
            .enumerate()
            .all(|(i, t)| !tools[..i].contains(t))
}
fn evidence(tool: Tool, facts: &Value) -> Value {
    let h = &facts["history"];
    match tool {
        Tool::Timing => {
            json!({"duration_seconds":h["duration_seconds"],"median_seconds":h["median_seconds"],"baseline_samples":h["median_samples"]})
        }
        Tool::Recurrence => {
            json!({"other_matching_failures_in_repo":h["other_matching_failures"],"attempt":h["attempt"],"superseded":h["superseded"]})
        }
        Tool::Signals => json!({"classifier_signals":facts["observations"]}),
    }
}
fn base(facts: &Value) -> Value {
    let mut v = facts.clone();
    if let Some(obj) = v.as_object_mut() {
        obj.remove("observations");
        obj.remove("history");
    }
    v
}
fn invalid() -> Stop {
    Stop::Failed("Pi returned an unexpected step")
}
fn selection(bytes: &[u8], approved: &[Tool]) -> Result<Vec<Tool>, Stop> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Choice {
        tool: String,
    }
    let raw = std::str::from_utf8(bytes).map_err(|_| invalid())?.trim();
    let choice: Choice = serde_json::from_str(raw.strip_suffix("[end of text]").unwrap_or(raw))
        .map_err(|_| invalid())?;
    if choice.tool == "all" && approved.len() > 1 {
        return Ok(approved.to_vec());
    }
    let tool = serde_json::from_value(json!(choice.tool)).map_err(|_| invalid())?;
    if !approved.contains(&tool) {
        return Err(invalid());
    }
    Ok(vec![tool])
}
fn plan(local: &Local, task: &Task, log: &mut Log, input: &Value) -> Result<Vec<Tool>, Stop> {
    let mut choices = task.pi.iter().map(|t| json!(t)).collect::<Vec<_>>();
    if choices.len() > 1 {
        choices.push(json!("all"))
    }
    let prompt=format!("Choose the most useful approved read to explain the CI failure. timing compares runtime with a median, recurrence counts matching failures in this repository, signals reads diagnostic markers. Select all if several reads would help. Return a JSON object with field tool. Allowed values {}. Facts {input}",json!(choices));
    let schema = json!({"type":"object","properties":{"tool":{"type":"string","enum":choices}},"required":["tool"],"additionalProperties":false});
    let bytes = inference::generate(
        local,
        task,
        log,
        &prompt,
        &schema.to_string(),
        "Choose evidence",
    )?;
    let tools = selection(&bytes, &task.pi)?;
    log.event("9B selected reads", json!(tools))?;
    Ok(tools)
}

pub(super) fn run(local: &Local, task: &Task, log: &mut Log) -> Result<Answer, Stop> {
    let path = local.runtime();
    if !valid(&task.pi) || !available(&local.config, &path) {
        return Err(Stop::Failed("Check Pi installation and preflight policy"));
    }
    let guard = || {
        local
            .queue
            .lock()
            .unwrap()
            .blocked(task, false)
            .map_or(Ok(()), |s| Err(Stop::Interrupted(s)))
    };
    guard()?;
    log.event("Pi preflight passed",json!({"one_review":task.pi,"policy":"diagnostics","workspace":"none","network":"restricted","secrets":"none","write":"none","shell":false}))?;
    let mut cmd = Command::new(local.config.pi.as_ref().unwrap());
    crate::github::quiet(&mut cmd);
    cmd.current_dir(&path)
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    if let Some(root) = std::env::var_os("SystemRoot") {
        cmd.env("SystemRoot", root);
    }
    let mut child = cmd
        .arg("--permission")
        .arg(format!("--allow-fs-read={}", path.display()))
        .args([
            "--no-addons",
            "--input-type=module",
            "--eval",
            include_str!("../../integrations/pi/review.mjs"),
        ])
        .spawn()
        .map_err(|_| Stop::Failed("Could not start the local Pi runtime"))?;
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let (tx, rx) = mpsc::sync_channel(8);
    let reader = std::thread::spawn(move || {
        for line in BufReader::new(stdout.take(8192)).lines().take(8) {
            let Ok(line) = line else { break };
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let mut send = |v: Value| writeln!(&mut stdin, "{v}").map_err(|_| invalid());
    let receive = || -> Result<Value, Stop> {
        let start = Instant::now();
        loop {
            guard()?;
            match rx.recv_timeout(Duration::from_millis(200)) {
                Ok(line) => return serde_json::from_str(&line).map_err(|_| invalid()),
                Err(mpsc::RecvTimeoutError::Timeout) if start.elapsed().as_secs() < 15 => (),
                _ => {
                    return Err(Stop::Failed(
                        "Pi did not complete a step. Check the runtime and dependencies.",
                    ))
                }
            }
        }
    };
    let result = (|| {
        let facts: Value = serde_json::from_str(&task.input).map_err(|_| invalid())?;
        let mut input = base(&facts);
        send(json!({"approved":task.pi}))?;
        if receive()? != "plan" {
            return Err(invalid());
        }
        let selected = plan(local, task, log, &input)?;
        send(json!(selected))?;
        for tool in &selected {
            if receive()? != json!({"read":tool}) {
                return Err(invalid());
            }
            let data = evidence(*tool, &facts);
            let name = json!(tool);
            log.event(&format!("Read · {}", name.as_str().unwrap()), data.clone())?;
            input["selected_reads"][name.as_str().unwrap()] = data.clone();
            send(data)?;
        }
        if receive()? != json!({"explain":selected}) {
            return Err(invalid());
        }
        let a = inference::explain(local, task, log, &input.to_string())?;
        send(json!(&a))?;
        if receive()? != "done" {
            return Err(invalid());
        }
        Ok(a)
    })();
    drop(stdin);
    let _ = child.kill();
    let _ = child.wait();
    let _ = reader.join();
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn strict_scope_and_plans() {
        let tools = [Tool::Timing, Tool::Signals];
        assert!(!valid(&[]));
        assert!(!valid(&[Tool::Timing, Tool::Timing]));
        assert!(valid(&tools));
        assert_eq!(
            selection(br#"{"tool":"all"} [end of text]"#, &tools).unwrap(),
            tools
        );
        for raw in [
            r#"{"tool":"recurrence"}"#,
            r#"{"tool":"shell"}"#,
            r#"{"tool":"signals","path":"/"}"#,
        ] {
            assert!(selection(raw.as_bytes(), &tools).is_err())
        }
        let facts = json!({"history":{"other_matching_failures":7,"duration_seconds":12},"observations":["abc"],"finding":"failure"});
        assert_eq!(base(&facts), json!({"finding":"failure"}));
        assert_eq!(
            evidence(Tool::Signals, &facts),
            json!({"classifier_signals":["abc"]})
        );
        assert!(evidence(Tool::Timing, &facts)
            .get("other_matching_failures")
            .is_none());
        assert!(crate::registry::preflight::local_review_allowed());
    }
}
