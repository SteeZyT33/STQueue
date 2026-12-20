//! Opt-in stats-magic-v1 cache and archive format. No discovery by filename.
use super::{Item, WEEK};
use crate::github::output;
use std::process::Command;
pub(crate) const BRANCH: &str = "main";
pub(super) fn package(name: &str) -> bool {
    matches!(name, "sm-host-windows-amd64" | "sm-host-linux-amd64")
}
pub(super) fn family(i: &Item) -> String {
    match i.source.as_str() {
        "archive" => "Main build archive".into(),
        "local" => crate::fleet::cache_display(&i.repo, i.rid, &i.runner)
            .unwrap_or_else(|| i.runner.clone()),
        _ if package(&i.name) => if i.verified {
            "Host · verified PR"
        } else if i.branch == BRANCH {
            "Host · main"
        } else {
            "Host · other refs"
        }
        .into(),
        _ if i.name.starts_with("sm2-install-") => "SM2 · installer".into(),
        _ => match i.name.as_str() {
            "sm2-linux-amd64" => "SM2 · Linux".into(),
            "host-plugins" | "house-rules-plugin" | "map-vote-plugin" => "Build plugins".into(),
            n if n.starts_with("stqueue-storage-check-") => "Storage probes".into(),
            _ => i.name.clone(),
        },
    }
}
const CACHE: &str = include_str!("local.py");
pub(super) const WORKFLOW: &str = ".github/workflows/sm-host-release.yml";

pub(super) fn local(
    repo: &str,
    rid: u64,
    guest: Option<&str>,
    target: Option<&Item>,
) -> Result<Vec<Item>, String> {
    let mut cmd = match guest {
        Some(distro) => {
            let (ok, raw) = output(
                Command::new("wsl.exe").env("WSL_UTF8", "1").args([
                    "--list",
                    "--running",
                    "--quiet",
                ]),
                6,
            )?;
            if !ok
                || !String::from_utf8_lossy(&raw)
                    .replace('\0', "")
                    .lines()
                    .any(|s| s.trim().eq_ignore_ascii_case(distro))
            {
                return Err("WSL offline. Linux packages unavailable".into());
            }
            let mut cmd = Command::new("wsl.exe");
            cmd.args([
                "--distribution",
                distro,
                "--user",
                "smci",
                "--cd",
                "~",
                "--exec",
                "/usr/bin/python3",
            ]);
            cmd
        }
        None => Command::new("python"),
    };
    cmd.args(["-I", "-X", "utf8", "-c", CACHE, &rid.to_string()]);
    if let Some(i) = target {
        cmd.args([&i.runner, &i.name, &i.stamp]);
    }
    let (ok, out) = output(&mut cmd, 30)?;
    if !ok {
        return Err("Cache check failed. Check Python, runner access or file changes".into());
    }
    if target.is_some() {
        return if out.trim_ascii() == b"true" {
            Ok(vec![])
        } else {
            Err("Package moved or expired".into())
        };
    }
    let mut list: Vec<Item> = serde_json::from_slice(&out).map_err(|_| "Invalid cache response")?;
    for i in &mut list {
        i.repo = repo.into();
        i.rid = rid;
        i.source = "local".into();
        i.expires = i.created + WEEK;
        i.id = 0;
    }
    Ok(list)
}
