//! Read-only drill-downs. Only collector-known IDs and configured repo slots cross the wire.
use crate::{
    github::Client,
    model::{now, timestamp, valid_repo},
    registry::gate::valid_path,
    worktrees,
};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

#[derive(Debug, PartialEq)]
pub(crate) enum Key {
    Run(u64, u64),
    Locate(u64),
    Graph(usize),
    Review(usize),
    Releases(usize),
}
pub(crate) fn key(path: &str) -> Option<Key> {
    fn num(s: &str) -> Option<u64> {
        let n = s.parse::<u64>().ok()?;
        (s == n.to_string()).then_some(n)
    }
    let mut parts = path.strip_prefix('/')?.split('/');
    let name = parts.next()?;
    let id = num(parts.next()?)?;
    let k = match name {
        "investigate" if id > 0 => Key::Run(id, num(parts.next()?).filter(|n| *n > 0)?),
        "locate" if id > 0 => Key::Locate(id),
        "graph" => Key::Graph(id.try_into().ok()?),
        "review" => Key::Review(id.try_into().ok()?),
        "releases" => Key::Releases(id.try_into().ok()?),
        _ => return None,
    };
    parts.next().is_none().then_some(k)
}
pub(crate) fn sha(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|c| c.is_ascii_hexdigit())
}
pub(crate) fn rows(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}
fn commit(at: i64, source: &str, paths: Vec<String>, partial: bool) -> Value {
    let total = paths.len();
    let files: Vec<_> = paths
        .into_iter()
        .filter(|s| valid_path(s))
        .take(60)
        .collect();
    json!({"at":at,"source":source,"files":files,"partial":partial||files.len()<total})
}
fn online(raw: &Value, hash: &str) -> Option<Value> {
    if !sha(hash) || raw["sha"] != hash {
        return None;
    }
    let list = raw["files"].as_array()?;
    let at = timestamp(raw["commit"]["committer"]["date"].as_str()?);
    Some(commit(
        at,
        "GitHub",
        list.iter()
            .filter_map(|f| f["filename"].as_str().map(str::to_owned))
            .collect(),
        list.len() >= 100,
    ))
}
fn related(a: &Value, r: &Value, base: &str) -> bool {
    if a["repo"] != r["repo"] {
        return false;
    }
    match (
        a["pr"].as_u64().filter(|p| *p > 0),
        r["pr"].as_u64().filter(|p| *p > 0),
    ) {
        (Some(x), Some(y)) => x == y,
        _ => {
            a["branch"] == r["branch"]
                && r["branch"].as_str().is_some_and(|b| {
                    !b.is_empty()
                        && b.chars().count() < 96
                        && !base.is_empty()
                        && b != base
                        && b != "HEAD"
                })
        }
    }
}
fn connections(reg: &Value, r: &Value, c: &Value, base: &str) -> Vec<Value> {
    let end = r["end"].as_i64().unwrap_or(0);
    let within = |v: &Value| {
        v.as_i64()
            .is_some_and(|t| t > 0 && t <= end && end - t <= 86400)
    };
    let mut data = Vec::new();
    for a in rows(&reg["agents"])
        .iter()
        .filter(|a| related(a, r, base))
        .take(12)
    {
        let mut events = Vec::new();
        let local = a["source"] == "observed";
        for e in rows(&a["events"]).iter().filter(|e| within(&e["at"])) {
            if !local && (e["pr"] != r["pr"] || r["pr"].as_u64().unwrap_or(0) == 0) {
                continue;
            }
            let paths: Vec<_> = rows(&e["resources"])
                .iter()
                .filter(|p| p.as_str().is_some_and(valid_path))
                .collect();
            let edit = local && e["edit"] == true && e["outcome"] == "finished";
            let link = edit
                && e["at"].as_i64() <= c["at"].as_i64()
                && paths.iter().any(|p| rows(&c["files"]).contains(p));
            events.push(json!({"at":e["at"],"type":if local{"tool"}else{"report"},"action":e["action"],"outcome":e["outcome"],"paths":paths,"touches":e["touches"],"edit":edit,"link":link}));
        }
        for d in rows(&a["drift"]["events"])
            .iter()
            .filter(|d| within(&d["at"]))
        {
            events
                .push(json!({"at":d["at"],"type":"scope","kind":d["kind"],"changes":d["changes"]}));
        }
        for g in rows(&a["requests"]).iter().filter(|g| {
            g["revision"].is_number() && g["revision"] == a["revision"] && within(&g["created"])
        }) {
            events.push(
                json!({"at":g["created"],"type":"gate","action":g["action"],"target":g["target"]}),
            );
            if within(&g["decided"]) {
                events.push(json!({"at":g["decided"],"type":"decision","state":g["state"],"target":g["target"]}));
            }
        }
        if !events.is_empty() {
            data.push(json!({"agent":a["id"],"node":a["node"],"source":a["source"],"via":if a["pr"].as_u64().unwrap_or(0)>0&&a["pr"]==r["pr"]{"PR"}else{"branch"},"events":events}));
        }
    }
    data
}
fn tree<'a>(s: &'a Value, repo: &str) -> &'a Value {
    rows(&s["worktrees"])
        .iter()
        .find(|w| w["repo"] == repo)
        .unwrap_or(&Value::Null)
}
fn matched(f: &Value, r: &Value) -> bool {
    f["run_id"] == r["id"]
        && f["attempt"] == r["attempt"]
        && f["sha"] == r["sha"]
        && f["repo"] == r["repo"]
}
#[derive(Clone, Default)]
pub(crate) struct Service(Arc<Mutex<Vec<(String, i64, Value)>>>, Client);
impl Service {
    pub(crate) fn load(
        &self,
        k: Key,
        api: &Client,
        status: &[u8],
        daily: &[u8],
        registry: &[u8],
    ) -> Value {
        // One bounded lookup at a time, independent of the collector and action controls.
        let Ok(mut cache) = self.0.try_lock() else {
            return json!({"error":"Another lookup is running. Try again shortly."});
        };
        let s: Value = serde_json::from_slice(status).unwrap_or_default();
        let day: Value = serde_json::from_slice(daily).unwrap_or_default();
        let runs = rows(&day["runs"]);
        let persist = |cache: &mut Vec<(String, i64, Value)>, name: String, v: Value, ttl: i64| {
            if cache.len() >= 48 {
                cache.remove(0);
            }
            cache.push((name, now() + ttl, v.clone()));
            v
        };
        cache.retain(|(_, expires, _)| *expires > now());
        let missing = json!({"error":"This selection is no longer in the collector snapshot."});
        let repos = rows(&s["repos"]);
        match k {
            Key::Releases(page) => {
                let size = crate::review::PAGE;
                let Some(start) = page
                    .checked_mul(size)
                    .filter(|n| *n < repos.len() || *n == 0)
                else {
                    return missing;
                };
                let slice = &repos[start..repos.len().min(start.saturating_add(size))];
                let key = format!("releases:{page}:{}", repos.len());
                let mut summary =
                    if let Some((_, _, v)) = cache.iter().find(|(name, _, _)| *name == key) {
                        v.clone()
                    } else {
                        persist(
                            &mut cache,
                            key,
                            crate::review::overview(&self.1, slice),
                            180,
                        )
                    };
                summary["repos"] = s["repos"].clone();
                summary["page"] = page.into();
                summary["size"] = size.into();
                summary
            }
            Key::Locate(id) => {
                let mut matches = rows(&s["diagnostics"]["failures"])
                    .iter()
                    .filter(|f| f["id"] == id && repos.contains(&f["repo"]));
                let Some(f) = matches.next() else {
                    return missing;
                };
                if matches.next().is_some() {
                    return missing;
                }
                let key = format!(
                    "locate:{}:{}:{}:{}:{}",
                    f["repo"], id, f["run_id"], f["attempt"], f["sha"]
                );
                if let Some((_, _, report)) = cache.iter().find(|(k, _, _)| k == &key) {
                    return report.clone();
                }
                let report = crate::locator::report(api, &s, f);
                if report.get("error").is_some() {
                    return report;
                }
                persist(&mut cache, key, report, 600)
            }
            Key::Run(id, attempt) => {
                let mut candidates = runs.iter().filter(|r| {
                    r["id"] == id && r["attempt"] == attempt && repos.contains(&r["repo"])
                });
                let Some(r) = candidates.next() else {
                    return missing;
                };
                let Some(repo) = r["repo"].as_str().filter(|s| valid_repo(s)) else {
                    return missing;
                };
                if candidates.next().is_some() {
                    return missing;
                }
                let hash = r["sha"].as_str().unwrap_or_default();
                let name = format!("{repo}/{hash}");
                let c = if !sha(hash) {
                    Value::Null
                } else if let Some((_, _, v)) = cache.iter().find(|(n, _, _)| n == &name) {
                    v.clone()
                } else if let Some((at, files)) = worktrees::commit_paths(repo, hash) {
                    persist(
                        &mut cache,
                        name,
                        commit(at, "Local Git", files, false),
                        3600,
                    )
                } else {
                    let v = api
                        .get::<Value>(&format!("repos/{repo}/commits/{hash}?per_page=100"))
                        .ok()
                        .and_then(|v| online(&v, hash))
                        .unwrap_or_default();
                    let ttl = if v.is_null() { 60 } else { 3600 };
                    persist(&mut cache, name, v, ttl)
                };
                let reg: Value = serde_json::from_slice(registry).unwrap_or_default();
                let head = rows(&tree(&s, repo)["tasks"])
                    .iter()
                    .find(|p| p["local"] == false && p["pr"] == r["pr"] && r["pr"].is_number())
                    .map(|t| &t["rev"]);
                let failures:Vec<_>=rows(&s["diagnostics"]["failures"]).iter().filter(|f|matched(f,r)).take(12)
                    .map(|f|json!({"job":f["job"],"step":f["step"],"id":f["id"],"runner":f["runner"],"runner_display":f["runner_display"],"locatable":crate::locator::supported(f)})).collect();
                json!({"run":r,"commit":c,"agents":connections(&reg,r,&c,rows(&s["artifacts"]["inventories"]).iter().find(|p|p["repo"]==r["repo"]).and_then(|p|p["default_branch"].as_str()).unwrap_or("")),"head":head,"failures":failures})
            }
            Key::Graph(slot) | Key::Review(slot) => {
                let Some(repo) = repos
                    .get(slot)
                    .and_then(Value::as_str)
                    .filter(|s| valid_repo(s))
                else {
                    return missing;
                };
                let w = tree(&s, repo);
                let mut out = if matches!(k, Key::Graph(_)) {
                    worktrees::history(repo, w)
                } else {
                    let name = format!("review:{repo}");
                    if let Some((_, _, v)) = cache.iter().find(|(n, _, _)| n == &name) {
                        v.clone()
                    } else {
                        let review = crate::review::read(&self.1, repo);
                        persist(&mut cache, name, review, 180)
                    }
                };
                out["repo"] = repo.into();
                out["repos"] = s["repos"].clone();
                let mut ids: Vec<_> = rows(&out["commits"]).iter().map(|c| &c["sha"]).collect();
                ids.push(&out["head"]);
                for t in rows(&out["tags"]) {
                    ids.push(&t["sha"]);
                }
                for d in rows(&out["environments"]) {
                    ids.extend([&d["sha"], &d["success"]["sha"]]);
                }
                for t in rows(&out["tips"]) {
                    ids.push(&t["rev"]);
                }
                // The digest is already bounded. A global truncation here would hide
                // failures for older commits when a newer commit has many checks.
                let hashes: std::collections::HashSet<_> = ids
                    .into_iter()
                    .filter_map(Value::as_str)
                    .filter(|s| sha(s))
                    .collect();
                let checks: Vec<_> = runs
                    .iter()
                    .filter(|r| {
                        r["repo"] == repo
                            && r["sha"].as_str().is_some_and(|h|hashes.contains(h))
                    })
                    .map(|r|json!({"id":r["id"],"attempt":r["attempt"],"sha":r["sha"],"repo":repo,
                        "end":r["end"],"workflow":r["workflow"],"result":r["result"],"outcome":r["outcome"]}))
                    .collect();
                out["checks"] = Value::Array(checks);
                out
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn strict_input() {
        assert_eq!(key("/locate/15"), Some(Key::Locate(15)));
        assert_eq!(key("/review/0"), Some(Key::Review(0)));
        assert_eq!(key("/releases/0"), Some(Key::Releases(0)));
        assert_eq!(key("/releases/0?repo=other"), None);
        for p in [
            "/locate/01",
            "/locate/0",
            "/locate/1/x",
            "/review/-1",
            "/review/01",
            "/graph/1/",
            "/investigate/1/0",
            "/investigate/2/1?x",
            "/graph/../status",
            "/investigate/0/2",
        ] {
            assert_eq!(key(p), None)
        }
    }
    #[test]
    fn no_patch_or_sensitive_path() {
        let h = "a".repeat(40);
        let raw = json!({"sha":h,"files":[{"filename":"src/game.rs","patch":"private"},{"filename":".env"},{"filename":"id_rsa"}],"commit":{"committer":{"date":"2026-12-01T19:00:00Z"}}});
        assert!(online(&raw, &"b".repeat(40)).is_none());
        let out = online(&raw, &h).unwrap();
        assert_eq!(out["files"], json!(["src/game.rs"]));
        assert_eq!(out["partial"], true);
        assert!(!out.to_string().contains("private"));
    }
    #[test]
    fn reused_branch_and_future_events() {
        let r = json!({"repo":"a/b","pr":1135,"branch":"topic","end":90,"attempt":2,"id":200,"sha":"z"});
        let a = json!({"repo":"a/b","pr":1145,"branch":"topic","source":"observed","revision":3,"pause":{"ticket":"private"},"requests":[{"revision":2,"created":26},{"revision":3,"created":40,"decided":95,"state":"approved","ticket":"private"}],"events":[{"at":12,"edit":true,"resources":["game.rs"],"outcome":"finished"},{"at":19,"resources":["game.rs"]},{"at":91},{"at":62,"edit":true,"outcome":"finished","resources":["game.rs"]}]});
        let mut reg = json!({"agents":[a]});
        let c = json!({"files":["game.rs"],"at":55});
        assert!(connections(&reg, &r, &c, "trunk").is_empty());
        reg["agents"][0]["pr"] = 1135.into();
        let v = connections(&reg, &r, &c, "trunk");
        let ev = rows(&v[0]["events"]);
        assert_eq!(ev.len(), 4);
        assert_eq!(ev.iter().filter(|e| e["link"] == true).count(), 1);
        assert!(!json!(v).to_string().contains("private"));
        assert!(!matched(
            &json!({"repo":"a/b","run_id":200,"attempt":1,"sha":"z"}),
            &r
        ));
    }
}
