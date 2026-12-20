use crate::{host::Host, model::Board};
use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize, PartialEq)]
pub struct Check {
    pub name: String,
    pub state: String,
    pub detail: String,
}

pub fn load_check(capacity: &serde_json::Value) -> Option<Check> {
    let advice = capacity["advice"].as_str()?;
    let reason = capacity["reason"].as_str()?;
    match advice {
        "hold" | "watch" => Some(Check {
            name: "Host load".into(),
            state: if advice == "hold" { "warn" } else { "check" }.into(),
            detail: format!("{reason}. Defer additional work until capacity recovers."),
        }),
        _ => None,
    }
}
pub fn checks(host: &Host, board: &Board, t: i64) -> Vec<Check> {
    let mut out = vec![];
    let mut add = |name: &str, state: &str, detail: String| {
        out.push(Check {
            name: name.to_owned(),
            state: state.into(),
            detail,
        })
    };
    if board.stale(t) {
        add(
            "GitHub sync",
            "check",
            "Snapshot incomplete or stale. Check connectivity, permissions and gh auth.".into(),
        )
    } else if let Some(note) = board.notices.first() {
        add("GitHub sync", "check", note.clone())
    } else {
        add(
            "GitHub sync",
            "pass",
            format!(
                "Reporting from {} configured {}",
                board.repos.len(),
                if board.repos.len() == 1 {
                    "repository"
                } else {
                    "repositories"
                }
            ),
        )
    }
    let offline: Vec<_> = board
        .runners
        .iter()
        .filter(|r| !r.online())
        .map(|r| r.display_name())
        .collect();
    if board.runners.is_empty() {
        add(
            "Runner fleet",
            "check",
            "Waiting for repository runner registrations".into(),
        )
    } else if offline.is_empty() {
        add(
            "Runner fleet",
            if board.stale(t) { "check" } else { "pass" },
            format!(
                "{} online registrations in the last snapshot",
                board.runners.len()
            ),
        )
    } else {
        add(
            "Runner fleet",
            "warn",
            format!("Offline in last snapshot · {}", offline.join(", ")),
        )
    }
    let blocked = board
        .queued()
        .into_iter()
        .filter(|j| {
            board.local(j)
                && !j.data.labels.is_empty()
                && !board.runners.iter().any(|r| {
                    r.repo == j.repo
                        && r.online()
                        && j.data
                            .labels
                            .iter()
                            .all(|s| r.labels.iter().any(|l| l.name.eq_ignore_ascii_case(s)))
                })
        })
        .count();
    if blocked > 0 {
        add("Runner routing","warn",format!("{blocked} self-hosted jobs without an online label match. Check registrations and labels."))
    }
    if host.sampled == 0 || t - host.sampled > 150 {
        add("WSL probe", "check", "Waiting for a fresh host scan".into())
    } else if host.wsl != "disabled" {
        if !host.wsl.ends_with(" running") || host.wsl.ends_with("not running") {
            add(
                "WSL",
                "warn",
                format!("{} · Check the distribution and keep-alive task.", host.wsl),
            )
        } else {
            add("WSL", "pass", host.wsl.clone());
            match host.clock_delta_ms {
                Some(delta) => {
                    let err = host.clock_uncertainty_ms;
                    let (state, reason) = if delta.abs() > err + 2000 {
                        ("warn", "Check host and guest clock sync.")
                    } else if err > 1000 {
                        ("check", "Probe too slow to estimate drift.")
                    } else {
                        ("pass", "Windows vs guest")
                    };
                    add(
                        "WSL clock",
                        state,
                        format!("{delta:+} ms ± {err} ms · {reason}"),
                    )
                }
                None => add(
                    "WSL clock",
                    "check",
                    "Could not sample the guest clock".into(),
                ),
            }
            if host.timesync == "active" {
                add("Guest time sync","check","systemd-timesyncd active. Check for backwards clock steps if timing tests fail.".into())
            }
            match host.docker.as_str() {
                "active" => add("Docker", "pass", "WSL docker.service active".into()),
                "inactive" | "failed" => add(
                    "Docker",
                    "warn",
                    format!("WSL docker.service {}. Check its journal.", host.docker),
                ),
                _ => add(
                    "Docker",
                    "check",
                    "Docker unit unavailable or starting".into(),
                ),
            }
        }
    }
    if let Some((used, total)) = host.ram {
        let free = total.saturating_sub(used);
        add(
            "Memory",
            if free < 3 * 1024 * 1024 * 1024 {
                "warn"
            } else {
                "pass"
            },
            format!("{} GiB available on the host", crate::host::gib(free)),
        )
    } else {
        add("Memory", "check", "Host memory counter unavailable".into())
    }
    if let Some(free) = host.disk {
        add(
            "Disk space",
            if free < 20 * 1024 * 1024 * 1024 {
                "warn"
            } else {
                "pass"
            },
            format!("{} GiB free on the collector drive", crate::host::gib(free)),
        )
    } else {
        add("Disk space", "check", "Free space unavailable".into())
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn doctor_distinguishes_occupied_from_resource_pressure() {
        let high = serde_json::json!({"advice":"hold","reason":"CPU use is high"});
        let busy = serde_json::json!({"advice":"busy","reason":"No unclaimed runner slots"});
        assert_eq!(load_check(&high).unwrap().state, "warn");
        assert!(load_check(&busy).is_none());
        let mut b = crate::tests::board();
        b.notices.push("Limited sample".into());
        assert_eq!(checks(&Host::default(), &b, b.updated)[0].state, "check");
    }
    #[test]
    fn slow_probe_does_not_blame_clock() {
        let mut h = Host::default();
        let mut b = crate::tests::board();
        let t = b.updated;
        h.sampled = t;
        h.wsl = "Ubuntu running".into();
        h.clock_delta_ms = Some(3200);
        h.clock_uncertainty_ms = 2000;
        assert!(checks(&h, &b, t)
            .iter()
            .any(|c| c.name == "WSL clock" && c.state == "check"));
        h.clock_uncertainty_ms = 50;
        h.docker = "failed".into();
        h.disk = Some(100);
        for r in &mut b.runners {
            r.status = "offline".into()
        }
        let result = checks(&h, &b, t);
        for name in [
            "WSL clock",
            "Docker",
            "Disk space",
            "Runner fleet",
            "Runner routing",
        ] {
            assert!(
                result.iter().any(|c| c.name == name && c.state == "warn"),
                "{name}"
            );
        }
    }
}
