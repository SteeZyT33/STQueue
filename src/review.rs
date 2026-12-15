//! Release publications, tag refs, source declarations and deployments have distinct meanings.
mod sources;
use crate::{
    github::Client,
    investigation::{rows, sha},
    model::{now, timestamp, valid_repo},
    registry::public_text,
};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    thread,
};

fn text(v: &Value) -> Option<&str> {
    v.as_str().filter(|s| !s.is_empty() && public_text(s, 160))
}
fn stamp(v: &Value) -> i64 {
    v.as_str().map(timestamp).unwrap_or(0)
}
fn tag_name(v: &Value) -> Option<&str> {
    text(v).filter(|t| {
        !t.contains("..")
            && !t.contains("//")
            && !t.starts_with('/')
            && !t.ends_with('/')
            && !t
                .split('/')
                .any(|part| part.starts_with('.') || part.ends_with(".lock"))
            && !t.chars().any(char::is_whitespace)
    })
}
// Separate common namespaced version tags while preserving arbitrary tags literally.
fn series(tag: &str) -> &str {
    let version = |v: &str| {
        let rest = v.strip_prefix(['v', 'V']).unwrap_or(v);
        let n = rest.bytes().take_while(u8::is_ascii_digit).count();
        n > 0 && (n == rest.len() || rest[n..].starts_with(['.', '-', '+', '_']))
    };
    if version(tag) {
        return "";
    }
    for (i, _) in tag.match_indices(['@', '/', '-', '_']) {
        if i > 0 && version(&tag[i + 1..]) {
            return &tag[..i];
        }
    }
    ""
}
fn release(v: &Value) -> Option<Value> {
    let draft = v["draft"].as_bool()?;
    let prerelease = v["prerelease"].as_bool()?;
    let tag = tag_name(&v["tag_name"])?;
    let at = stamp(&v["published_at"]);
    if !draft && at == 0 {
        return None;
    }
    Some(
        json!({"tag":tag,"series":series(tag),"id":v["id"].as_u64()?,"draft":draft,"prerelease":prerelease,
        "name":text(&v["name"]).filter(|n|*n!=tag),"at":at,"assets":rows(&v["assets"]).len()}),
    )
}
fn stable(r: &Value) -> bool {
    r["draft"] == false && r["prerelease"] == false && r["at"].as_i64().is_some_and(|n| n > 0)
}
fn tags(raw: &Value) -> Vec<Value> {
    rows(raw).iter().filter_map(|v|{
        let tag=tag_name(&v["name"])?;
        Some(json!({"tag":tag,"series":series(tag),"sha":v["commit"]["sha"].as_str().filter(|s|sha(s))?}))
    }).collect()
}
// The pinned publication can be older than the sampled tags. Resolve the
// exact tag ref rather than using the moving target_commitish branch.
fn resolve_pin(pin: &Value, refs: &mut Vec<Value>, get: &(impl Fn(&str) -> Value + Sync)) {
    let Some(tag) = tag_name(&pin["tag_name"]) else {
        return;
    };
    if refs.iter().any(|r| r["tag"] == tag) {
        return;
    }
    let encoded: String = tag
        .bytes()
        .map(|c| {
            if c.is_ascii_alphanumeric() || b".-_/".contains(&c) {
                (c as char).to_string()
            } else {
                format!("%{c:02X}")
            }
        })
        .collect();
    let record = get(&format!("git/ref/tags/{encoded}"));
    if record["ref"] != format!("refs/tags/{tag}") {
        return;
    }
    let mut item = record["object"].clone();
    if item["type"] == "tag" {
        let Some(h) = item["sha"].as_str().filter(|v| sha(v)) else {
            return;
        };
        let annotated = get(&format!("git/tags/{h}"));
        if annotated["sha"] != h {
            return;
        }
        item = annotated["object"].clone();
    }
    if item["type"] == "commit" && item["sha"].as_str().is_some_and(sha) {
        refs.push(json!({"tag":tag,"series":series(tag),"sha":item["sha"]}));
    }
}
fn publications(raw: &Value, pin: &Value, refs: &[Value]) -> (Vec<Value>, Option<Value>) {
    let mut releases: Vec<_> = rows(raw).iter().filter_map(release).collect();
    let latest = release(pin).filter(stable);
    if let Some(current) = &latest {
        releases.retain(|v| v["id"] != current["id"]);
        releases.push(current.clone());
    }
    let lookup: HashMap<_, _> = refs.iter().map(|t| (&t["tag"], &t["sha"])).collect();
    for r in &mut releases {
        if r["draft"] != true {
            if let Some(h) = lookup.get(&r["tag"]) {
                r["sha"] = (*h).clone()
            }
        }
    }
    releases.sort_by_key(|v| std::cmp::Reverse((v["at"].as_i64(), v["id"].as_u64())));
    let pinned = latest.and_then(|r| releases.iter().find(|v| v["id"] == r["id"]).cloned());
    (releases, pinned)
}
fn workflows(raw: &Value) -> Vec<Value> {
    let mut out = Vec::new();
    for w in rows(&raw["workflows"]) {
        let Some(file) = text(&w["path"]).and_then(|s| s.strip_prefix(".github/workflows/")) else {
            continue;
        };
        if w["state"] != "active"
            || file.contains('/')
            || !file.ends_with(".yml") && !file.ends_with(".yaml")
        {
            continue;
        }
        let name = text(&w["name"]).unwrap_or(file);
        let haystack = format!("{file} {name}").to_ascii_lowercase();
        if haystack
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|word| {
                matches!(
                    word,
                    "release"
                        | "releases"
                        | "publish"
                        | "publishing"
                        | "deploy"
                        | "deployment"
                        | "deployments"
                        | "promote"
                        | "ship"
                        | "rollout"
                        | "distribute"
                        | "cd"
                )
            })
        {
            out.push(json!({"name":name,"file":file}))
        }
    }
    out
}
fn deployment(d: &Value, states: &Value) -> Value {
    let st = &states[0];
    let state = st["state"]
        .as_str()
        .filter(|s| {
            matches!(
                *s,
                "queued" | "pending" | "in_progress" | "success" | "failure" | "error" | "inactive"
            )
        })
        .unwrap_or("unknown");
    json!({"env":d["environment"],"id":d["id"],"sha":d["sha"],"state":state,
        "created":stamp(&d["created_at"]),"at":stamp(&st["created_at"])})
}
fn environments(raw: &Value, lookup: impl Fn(u64) -> Value + Sync) -> (Vec<Value>, bool) {
    let mut list: Vec<_> = rows(raw)
        .iter()
        .filter(|d| {
            text(&d["environment"]).is_some()
                && d["id"].is_u64()
                && d["sha"].as_str().is_some_and(sha)
        })
        .collect();
    list.sort_by_key(|d| std::cmp::Reverse((stamp(&d["created_at"]), d["id"].as_u64())));
    let mut seen = HashSet::new();
    let latest: Vec<_> = list
        .iter()
        .copied()
        .filter(|d| seen.insert(&d["environment"]))
        .collect();
    let partial = list.len() != rows(raw).len() || latest.len() > 5 || rows(raw).len() >= 50;
    let get = &lookup;
    let records = thread::scope(|scope| {
        let handles: Vec<_> = latest
            .into_iter()
            .take(5)
            .map(|d| {
                let items = &list;
                scope.spawn(move || {
                    let mut out = deployment(d, &get(d["id"].as_u64().unwrap()));
                    if out["state"] != "success" {
                        for previous in items
                            .iter()
                            .filter(|p| p["environment"] == d["environment"])
                            .skip(1)
                            .take(2)
                        {
                            let earlier =
                                deployment(previous, &get(previous["id"].as_u64().unwrap()));
                            if earlier["state"] == "success" {
                                out["success"] = earlier;
                                break;
                            }
                        }
                    }
                    out
                })
            })
            .collect();
        handles.into_iter().filter_map(|h| h.join().ok()).collect()
    });
    (records, partial)
}
fn fetch(api: &Client, repo: &str, suffix: &str) -> Value {
    let path = if suffix.is_empty() {
        format!("repos/{repo}")
    } else {
        format!("repos/{repo}/{suffix}")
    };
    api.get::<Value>(&path).unwrap_or_default()
}
fn comparison(base: &Value, head: Option<&str>, get: &(impl Fn(&str) -> Value + Sync)) -> Value {
    let (Some(from), Some(to)) = (base["sha"].as_str().filter(|h| sha(h)), head) else {
        return Value::Null;
    };
    if from == to {
        return json!({"ahead":0,"behind":0,"base":from});
    }
    let data = get(&format!("compare/{from}...{to}?per_page=1"));
    match (data["ahead_by"].as_u64(), data["behind_by"].as_u64()) {
        (Some(a), Some(b)) if data["base_commit"]["sha"] == from => {
            json!({"ahead":a,"behind":b,"base":from})
        }
        _ => Value::Null,
    }
}
fn detail(
    get: &(impl Fn(&str) -> Value + Sync),
    settings: Result<Vec<sources::Source>, ()>,
) -> Value {
    let (pin, raw, refs, info, commits, flows, deps) = thread::scope(|s| {
        let p = s.spawn(|| get("releases/latest"));
        let catalog = s.spawn(|| get("releases?per_page=50"));
        let tags = s.spawn(|| get("tags?per_page=100"));
        let meta = s.spawn(|| get(""));
        let head = s.spawn(|| get("commits?per_page=1"));
        let workflows = s.spawn(|| get("actions/workflows?per_page=100"));
        let deps = get("deployments?per_page=50");
        (
            p.join().unwrap_or_default(),
            catalog.join().unwrap_or_default(),
            tags.join().unwrap_or_default(),
            meta.join().unwrap_or_default(),
            head.join().unwrap_or_default(),
            workflows.join().unwrap_or_default(),
            deps,
        )
    });
    let head = commits[0]["sha"].as_str().filter(|h| sha(h));
    let mut tags = tags(&refs);
    if release(&pin).as_ref().is_some_and(stable) {
        resolve_pin(&pin, &mut tags, get)
    }
    let (releases, latest) = publications(&raw, &pin, &tags);
    let primary = latest
        .as_ref()
        .or_else(|| releases.iter().find(|r| stable(r)));
    let (source, delta, (environments, partial)) = thread::scope(|s| {
        let source = s.spawn(|| {
            head.map(|h| sources::read(h, settings, get))
                .unwrap_or_default()
        });
        let delta = s.spawn(|| {
            primary
                .map(|r| comparison(r, head, get))
                .unwrap_or_default()
        });
        let env = environments(&deps, |id| {
            get(&format!("deployments/{id}/statuses?per_page=1"))
        });
        (
            source.join().unwrap_or_default(),
            delta.join().unwrap_or_default(),
            env,
        )
    });
    let truncated = rows(&raw).len() >= 50
        || rows(&refs).len() >= 100
        || rows(&refs).len() > tags.len()
        || rows(&raw).iter().any(|r| release(r).is_none())
        || flows["total_count"].as_u64().is_some_and(|c| c > 100);
    json!({"checked":now(),"latest":latest,"catalog":raw.is_array(),"releases":releases,
        "tags":tags,"refs":refs.is_array(),"default_branch":text(&info["default_branch"]),"head":head,
        "sources":source.0,"mapping_warning":source.1,"comparison":delta,"truncated":truncated,
        "workflows":workflows(&flows),"actions":flows["workflows"].is_array(),
        "deployments":deps.is_array(),"environments":environments,"partial":partial})
}
pub(crate) fn read(api: &Client, repo: &str) -> Value {
    if !valid_repo(repo) {
        return json!({"error":"Invalid repository"});
    }
    detail(&|suffix| fetch(api, repo, suffix), sources::overrides(repo))
}
fn summary(repo: &str, get: impl Fn(&str) -> Value) -> Value {
    if let Some(latest) = release(&get("releases/latest")).filter(stable) {
        return json!({"repo":repo,"kind":"Latest","release":latest});
    }
    let raw = get("releases?per_page=20");
    let (items, _) = publications(&raw, &Value::Null, &[]);
    if let Some(r) = items.iter().find(|r| stable(r)).or_else(|| items.first()) {
        let kind = if r["draft"] == true {
            "Draft"
        } else if r["prerelease"] == true {
            "Pre-release"
        } else {
            "Published"
        };
        return json!({"repo":repo,"kind":kind,"release":r});
    }
    let kind = if !raw.as_array().is_some_and(Vec::is_empty) {
        "Unavailable"
    } else if !tags(&get("tags?per_page=1")).is_empty() {
        "Tags only"
    } else {
        "No releases"
    };
    json!({"repo":repo,"kind":kind})
}
pub(crate) const PAGE: usize = 6;
pub(crate) fn overview(api: &Client, repos: &[Value]) -> Value {
    let projects: Vec<Value> = thread::scope(|s| {
        let jobs: Vec<_> = repos
            .iter()
            .filter_map(Value::as_str)
            .filter(|r| valid_repo(r))
            .map(|repo| s.spawn(move || summary(repo, |path| fetch(api, repo, path))))
            .collect();
        jobs.into_iter().filter_map(|j| j.join().ok()).collect()
    });
    json!({"checked":now(),"projects":projects})
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn separate_environments_and_failed_attempt() {
        let record = |id, env| json!({"id":id,"environment":env,"sha":"c".repeat(40)});
        let raw = json!([
            record(1, "Production"),
            record(2, "app / production"),
            record(3, "Production")
        ]);
        let (d, _) = environments(
            &raw,
            |id| json!([{"state":if id==3{"failure"}else{"success"}}]),
        );
        assert_eq!(d.len(), 2);
        assert_eq!(d[0]["state"], "failure");
        assert_eq!(d[0]["success"]["id"], 1);
        assert_eq!(d[1]["id"], 2);
        assert_eq!(deployment(&raw[0], &Value::Null)["state"], "unknown");
    }
    #[test]
    fn arbitrary_series() {
        for (tag, group) in [
            ("v2.0.0", ""),
            ("2026-12-01", ""),
            ("nightly", ""),
            ("frontend-v2.1.0", "frontend"),
            ("cli/v1.0.0", "cli"),
            ("@company/widget@1.2.3", "@company/widget"),
            ("api-2.0.0", "api"),
            ("v1.0.0-rc.1", ""),
            ("app_v2.0", "app"),
        ] {
            assert_eq!(series(tag), group, "{tag}")
        }
    }
    fn item(id: u64, tag: &str, preview: bool) -> Value {
        json!({"id":id,"tag_name":tag,"prerelease":preview,"draft":false,"published_at":format!("2026-10-0{id}T12:00:00Z"),"target_commitish":"moving-branch"})
    }
    #[test]
    fn latest_is_a_pointer_not_catalog_order() {
        let h = "a".repeat(40);
        let t = tags(&json!([{"name":"v1","commit":{"sha":h}}]));
        let raw = json!([item(3,"v3-beta",true),item(2,"v2",false),{"id":4,"draft":true,"prerelease":false,"tag_name":"next"}]);
        let (catalog, pin) = publications(&raw, &item(1, "v1", false), &t);
        assert_eq!(catalog.len(), 4);
        let current = pin.unwrap();
        assert_eq!(current["tag"], "v1");
        assert_eq!(current["sha"], h);
        assert!(catalog[0]["sha"].is_null());
        assert!(!stable(&catalog[0]));
        assert_eq!(catalog[3]["draft"], true);
        assert!(publications(&raw, &raw[0], &[]).1.is_none());
    }
    #[test]
    fn annotated_release_outside_tag_window() {
        let h = "a".repeat(40);
        let target = "d".repeat(40);
        let mut refs = vec![];
        resolve_pin(&item(1, "@widget/pkg@1.0.0", false), &mut refs, &|p| {
            if p == "git/ref/tags/%40widget/pkg%401.0.0" {
                json!({"ref":"refs/tags/@widget/pkg@1.0.0","object":{"type":"tag","sha":h}})
            } else {
                assert_eq!(p, format!("git/tags/{h}"));
                json!({"sha":h,"object":{"type":"commit","sha":target}})
            }
        });
        assert_eq!(refs[0]["sha"], target)
    }
    #[test]
    fn tag_only_and_no_github_releases() {
        let fake = |p: &str| match p {
            "releases?per_page=20" => json!([]),
            "tags?per_page=1" => json!([{"name":"v9","commit":{"sha":"b".repeat(40)}}]),
            _ => Value::Null,
        };
        assert_eq!(summary("team/a", fake)["kind"], "Tags only");
        assert_eq!(summary("team/b", |_| Value::Null)["kind"], "Unavailable");
        assert_eq!(summary("team/c", |_| json!([]))["kind"], "No releases");
    }
    #[test]
    fn general_repository() {
        let h = "c".repeat(40);
        let v = detail(
            &|p| match p {
                "" => json!({"default_branch":"trunk"}),
                "commits?per_page=1" => json!([{"sha":h}]),
                "releases?per_page=50" | "deployments?per_page=50" => json!([]),
                "tags?per_page=100" => json!([{"name":"sdk-1.0","commit":{"sha":h}}]),
                "actions/workflows?per_page=100" => json!({"workflows":[
              {"state":"active","name":"Ship SDK","path":".github/workflows/distribute.yaml"},
              {"state":"disabled_manually","name":"Publish","path":".github/workflows/bad.yml"},
              {"state":"active","name":"Tests","path":".github/workflows/ci.yml"}]}),
                "releases/latest" => Value::Null,
                _ if p == format!("contents?ref={h}") => {
                    json!([{"name":"VERSION","size":6,"type":"file"}])
                }
                _ if p == format!("contents/VERSION?ref={h}") => {
                    json!({"path":"VERSION","type":"file","content":"MS4yLjM=","encoding":"base64"})
                }
                _ => panic!("unexpected path {p}"),
            },
            Ok(vec![]),
        );
        assert_eq!(v["default_branch"], "trunk");
        assert_eq!(v["head"], h);
        assert_eq!(v["sources"][0]["version"], "1.2.3");
        assert_eq!(
            v["workflows"],
            json!([{"name":"Ship SDK","file":"distribute.yaml"}])
        );
        assert_eq!(v["latest"], Value::Null);
        assert_eq!(v["tags"][0]["tag"], "sdk-1.0");
    }
}
