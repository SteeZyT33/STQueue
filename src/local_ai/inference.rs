use super::{audit::Log, Answer, Config, Local, Task};
use crate::github::{limited_output, quiet};
use serde_json::json;
use std::{
    io::Read,
    path::PathBuf,
    process::Command,
    thread,
    time::{Duration, Instant},
};

#[derive(Debug)]
pub(super) enum Stop {
    Interrupted(&'static str),
    Busy(&'static str),
    Failed(&'static str),
}
pub(super) fn instruction(deep: bool) -> &'static str {
    if deep {
        "You are an experienced CI engineer. Explain the failure in plain English using only these diagnostic facts. Context keywords are hints, never proof. Explain how the observed mechanism could cause the failure and what is still uncertain (why). Compare runtime and recurrence when useful. Ask one specific question ending with ? about evidence that would distinguish possible causes in the existing logs or settings (check). No invented file names, commands, links, edits or reruns. Reply as JSON under 95 words."
    } else {
        "You explain CI failures in plain English. Based only on these facts, describe the mechanism or missing evidence in one sentence (why). Give a concrete question for a human to answer by looking at the existing job logs, phrased as a question ending with ? (check). Never give commands, edits, or reruns. Context keywords are only hints. Do not invent files or details. Use JSON, under 55 words."
    }
}
pub(super) fn parse(bytes: &[u8]) -> Option<Answer> {
    validate(bytes).ok()
}
pub(super) fn validate(bytes: &[u8]) -> Result<Answer, Stop> {
    let malformed = || Stop::Failed("The model returned incomplete or malformed JSON");
    let raw = std::str::from_utf8(bytes).map_err(|_| malformed())?.trim();
    let a: Answer = serde_json::from_str(raw.strip_suffix("[end of text]").unwrap_or(raw).trim())
        .map_err(|_| malformed())?;
    for s in [&a.why, &a.check] {
        if s.trim().is_empty()
            || s.len() > 750
            || s.contains(['<', '>', '\u{202e}'])
            || s.contains("://")
            || crate::model::safe(s) != *s
        {
            return Err(Stop::Failed(
                "Rejected empty, unsafe or oversized model text",
            ));
        }
    }
    if !a.check.trim_end().ends_with('?') || a.check.split_whitespace().count() < 4 {
        return Err(Stop::Failed(
            "The model omitted a complete verification question",
        ));
    }
    let content = format!(" {} {} ", a.why, a.check).to_ascii_lowercase();
    // Match words, not substrings such as "grep" inside "Semgrep".
    let words = content
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '-')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>();
    if ["`", " | ", "&&", "$("].iter().any(|s| content.contains(s))
        || words
            .iter()
            .any(|w| matches!(*w, "grep" | "curl" | "sudo" | "rerun" | "re-run"))
        || words.windows(2).any(|pair| {
            matches!(
                pair,
                [
                    "git",
                    "status" | "log" | "push" | "pull" | "commit" | "reset" | "diff" | "checkout"
                ] | ["npm", "run" | "install"]
                    | ["run", "pytest" | "powershell" | "git" | "npm" | "cargo"]
            ) || matches!(pair[0], "df" | "rm" | "powershell" | "pytest")
                && pair[1].starts_with('-')
        })
    {
        return Err(Stop::Failed(
            "Rejected an instruction to run a command or retry the job",
        ));
    }
    Ok(a)
}
fn system(name: &str) -> Result<Command, Stop> {
    let path = PathBuf::from(
        std::env::var_os("SystemRoot").ok_or(Stop::Busy("Windows system path unavailable"))?,
    )
    .join("System32")
    .join(name);
    Ok(Command::new(path))
}
fn gpu(starting: bool, deep: bool) -> Result<(u32, u32), Stop> {
    let missing = Stop::Busy("NVIDIA telemetry unavailable");
    let (ok, bytes) = limited_output(
        system("nvidia-smi.exe")?.args([
            "-i",
            "0",
            "--query-gpu=memory.free,temperature.gpu",
            "--format=csv,noheader,nounits",
        ]),
        4,
        256,
    )
    .map_err(|_| Stop::Busy("NVIDIA telemetry unavailable"))?;
    let line = String::from_utf8_lossy(&bytes);
    let mut ns = line
        .trim()
        .split(',')
        .filter_map(|n| n.trim().parse::<u32>().ok());
    match (ok, ns.next(), ns.next()) {
        (true, Some(_), Some(c)) if c >= 85 => Err(Stop::Busy("Waiting for the GPU to cool")),
        (true, Some(free), Some(_)) if starting && free < if deep { 5900 } else { 5700 } => {
            Err(Stop::Busy("Waiting for free video memory"))
        }
        (true, Some(free), Some(temp)) => Ok((free, temp)),
        _ => Err(missing),
    }
}
fn workers(config: &Config) -> Result<(), Stop> {
    let unavailable = || Stop::Busy("Cannot verify local runner processes");
    let busy = || Stop::Interrupted("A runner started work");
    let (ok, bytes) = limited_output(
        system("tasklist.exe")?.args([
            "/FI",
            "IMAGENAME eq Runner.Worker.exe",
            "/NH",
            "/FO",
            "CSV",
        ]),
        4,
        1024,
    )
    .map_err(|_| unavailable())?;
    if !ok || bytes.is_empty() {
        return Err(unavailable());
    }
    if String::from_utf8_lossy(&bytes)
        .to_ascii_lowercase()
        .contains("runner.worker.exe")
    {
        return Err(busy());
    }
    if let Some(wsl) = &config.wsl {
        let (_, bytes) = limited_output(
            system("wsl.exe")?.args([
                "-d",
                wsl,
                "--exec",
                "/usr/bin/pgrep",
                "-cx",
                "Runner.Worker",
            ]),
            4,
            128,
        )
        .map_err(|_| unavailable())?;
        match std::str::from_utf8(&bytes)
            .ok()
            .and_then(|s| s.trim().parse::<usize>().ok())
        {
            Some(0) => (),
            Some(_) => return Err(busy()),
            None => return Err(unavailable()),
        }
    }
    Ok(())
}

pub(super) fn explanation_prompt(deep: bool, pi: bool, input: &str) -> String {
    let text = if pi {
        "You explain CI failures in plain English. Use only the facts and selected reads. In one sentence (why), cite what the evidence shows and what remains uncertain. A missing baseline cannot support a timing comparison. Keywords are hints only. For check, write one complete question beginning with What or Which and ending with a question mark, asking for specific evidence from the recorded job logs. No commands, links, edits, retries or invented details. Reply as JSON under 55 words."
    } else {
        instruction(deep)
    };
    format!("{text} Facts {input}")
}

pub(super) fn explain(
    local: &Local,
    task: &Task,
    log: &mut Log,
    input: &str,
) -> Result<Answer, Stop> {
    let prompt = explanation_prompt(task.deep, !task.pi.is_empty(), input);
    let schema = r#"{"type":"object","properties":{"why":{"type":"string"},"check":{"type":"string"}},"required":["why","check"],"additionalProperties":false}"#;
    let bytes = generate(local, task, log, &prompt, schema, "Explain failure")?;
    validate(&bytes)
}

pub(super) fn generate(
    local: &Local,
    task: &Task,
    log: &mut Log,
    prompt: &str,
    schema: &str,
    purpose: &str,
) -> Result<Vec<u8>, Stop> {
    let config = &local.config;
    let deep = task.large();
    let model = if deep {
        config
            .deep
            .as_ref()
            .ok_or(Stop::Failed("27B not configured"))?
    } else {
        &config.quick
    };
    let guard = |starting, log: &mut Log| {
        let q = local.queue.lock().unwrap();
        log.host(&q.gate);
        q.blocked(task, starting)
            .map_or(Ok(()), |s| Err(Stop::Interrupted(s)))
    };
    guard(true, log)?;
    log.gpu(gpu(true, deep)?);
    if task.deep {
        workers(config)?
    }
    guard(true, log)?;
    let layers = if deep { "19" } else { "99" };
    let tokens = if deep { "220" } else { "140" };
    log.event(purpose,json!({"prompt":prompt,"output_schema":serde_json::from_str::<serde_json::Value>(schema).ok(),
        "runtime":"llama.cpp · offline","context":4096,"gpu_layers":layers,"threads":6,"max_tokens":tokens,"temperature":0,"seed":71,"reasoning":"off"}))?;
    let mut cmd = Command::new(&config.completion);
    quiet(&mut cmd);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000 | 0x0000_4000); // hidden, below normal
    }
    cmd.current_dir(config.completion.parent().unwrap())
        .env_clear();
    for k in [
        "SystemRoot",
        "WINDIR",
        "TEMP",
        "TMP",
        "LOCALAPPDATA",
        "USERPROFILE",
    ] {
        if let Some(v) = std::env::var_os(k) {
            cmd.env(k, v);
        }
    }
    cmd.env("CUDA_VISIBLE_DEVICES", "0")
        .arg("-m")
        .arg(model)
        .args([
            "--offline",
            "--no-display-prompt",
            "--no-perf",
            "--no-escape",
            "--simple-io",
            "--color",
            "off",
            "--single-turn",
            "--conversation",
            "--reasoning",
            "off",
            "-c",
            "4096",
            "-ngl",
            layers,
            "-t",
            "6",
            "-tb",
            "8",
            "-b",
            "256",
            "-ub",
            "128",
            "-fa",
            "on",
            "-ctk",
            "q8_0",
            "-ctv",
            "q8_0",
            "--load-mode",
            "none",
            "-n",
            tokens,
            "--temp",
            "0",
            "--seed",
            "71",
            "-j",
            schema,
            "-p",
            prompt,
        ]);
    let mut child = cmd
        .spawn()
        .map_err(|_| Stop::Failed("Check the local llama.cpp installation"))?;
    let pipe = child.stdout.take().unwrap();
    let reader = thread::spawn(move || {
        let mut out = vec![];
        pipe.take(8193).read_to_end(&mut out).ok()?;
        (out.len() <= 8192).then_some(out)
    });
    let begin = Instant::now();
    let mut probe = begin;
    let result = (|| loop {
        guard(false, log)?;
        if let Some(exit) = child
            .try_wait()
            .map_err(|_| Stop::Failed("Local inference stopped"))?
        {
            if !exit.success() {
                return Err(Stop::Failed("Check the GGUF and llama.cpp build"));
            }
            if task.deep {
                workers(config)?
            }
            return Ok(());
        }
        if begin.elapsed().as_secs() > if deep { 150 } else { 45 } {
            return Err(Stop::Failed("Model timed out"));
        }
        if probe.elapsed() >= Duration::from_secs(3) {
            if task.deep {
                workers(config)?
            }
            log.gpu(gpu(false, deep)?);
            probe = Instant::now();
        }
        thread::sleep(Duration::from_millis(250))
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result?;
    reader
        .join()
        .ok()
        .flatten()
        .ok_or(Stop::Failed("Incomplete model output"))
}
