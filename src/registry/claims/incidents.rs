use super::*;

// The bridge accepts a run, never an incident ID from a caller. Only the
// collector's current, single-job cases can participate in a common lease.
pub(super) fn index(inbox: &mut Value) -> BTreeMap<(String, u64), Value> {
    let mut membership = BTreeMap::new();
    for incident in inbox
        .get_mut("incidents")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
    {
        let meta = json!({"id":incident["id"],"shared":incident["shared"],"jobs":incident["jobs"],
                        "prs":incident["prs"],"last":incident["last"]});
        let members = incident
            .as_object_mut()
            .unwrap()
            .remove("members")
            .unwrap_or_default();
        for member in items(&members) {
            let Some(job) = member[0].as_u64() else {
                continue;
            };
            let mut details = meta.clone();
            // Evidence belongs to the exact failing case. Never offer its own
            // future recovery as a precedent, even on historical replays.
            // The visible history is a sample, so use the member's own finish time.
            let end = member[1].as_u64().unwrap_or_default();
            let past = items(&incident["resolutions"]["pairs"])
                .filter(|p| {
                    p["status"] == "verified"
                        && number(&p["passed"], "end") > 0
                        && number(&p["passed"], "end") < end
                })
                .min_by_key(|p| {
                    (
                        p["returned"] == true,
                        std::cmp::Reverse(number(&p["passed"], "end")),
                    )
                });
            if let Some(pair) = past {
                details["prior_fix"] = pair.clone();
                details["has_prior_fix"] = true.into();
            }
            membership.insert((text(incident, "repo").to_owned(), job), details);
        }
    }
    membership
}

fn shared_id(case: &Value) -> Option<&str> {
    if case["job_count"] != 1 || case["incident"]["shared"] != true || case["fresh"] != true {
        return None;
    }
    case["incident"]["id"].as_str().filter(|s| !s.is_empty())
}

// Resolve the anchor under the same IMMEDIATE transaction as the lease write.
// A secondary run may see an owner but can never renew/release the anchor.
// If a late scan links two simultaneous investigations, the oldest lease wins.
pub(super) fn effective<'a>(
    open: &BTreeMap<Key, Value>,
    key: &Key,
    owner: impl Fn(&Key) -> Option<&'a Value>,
) -> Option<Value> {
    let Some(id) = open.get(key).and_then(shared_id) else {
        return owner(key).cloned();
    };
    let (anchor, held) = open
        .iter()
        .filter(|(k, v)| k.0 == key.0 && shared_id(v) == Some(id))
        .filter_map(|(k, _)| owner(k).map(|v| (k, v)))
        .min_by_key(|(k, v)| (number(v, "since"), k.1, k.2))?;
    let mut result = held.clone();
    if key != anchor {
        result["via_incident"] = id.into();
        result["run_id"] = anchor.1.into();
        result["attempt"] = anchor.2.into();
    }
    Some(result)
}

pub(super) fn decorate(inbox: &mut Value, cases: &[Value], available: bool) {
    let mut by_run = BTreeMap::new();
    for c in cases {
        by_run.insert(
            (text(c, "repo"), number(c, "run_id"), number(c, "attempt")),
            c,
        );
    }
    let mut active: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    for item in inbox["items"].as_array_mut().into_iter().flatten() {
        let repo = text(item, "repo").to_owned();
        let item_id = item["id"].clone();
        let runs = match item.get_mut("runs").and_then(Value::as_array_mut) {
            Some(runs) => runs.as_mut_slice(),
            None => std::slice::from_mut(item),
        };
        for run in runs {
            if run.get("investigation").is_none() {
                continue;
            }
            let key = (repo.as_str(), number(run, "run_id"), number(run, "attempt"));
            if let Some(c) = by_run.get(&key) {
                run["investigation"] = (*c).clone();
                let ids = c["incident"]["id"]
                    .as_str()
                    .into_iter()
                    .chain(items(&c["related_incidents"]).filter_map(Value::as_str));
                for id in ids {
                    active.entry(id.to_owned()).or_default().push(json!({
                        "item":item_id,"pr":c["pr"],"run_id":key.1,"attempt":key.2,
                        "fresh":c["fresh"],"owner":c["owner"],"mixed":c["jobs"]!=1,"shared":c["incident"]["shared"]==true
                    }));
                }
            }
        }
    }
    if let Some(rows) = inbox.get_mut("incidents").and_then(Value::as_array_mut) {
        for incident in &mut *rows {
            let live = active.remove(text(incident, "id")).unwrap_or_default();
            let state = if !available || live.iter().any(|r| r["fresh"] != true) {
                "unconfirmed"
            } else if live.is_empty() {
                "history"
            } else if live.iter().any(|r| r["owner"].is_object()) {
                "working"
            } else {
                "open"
            };
            incident["state"] = state.into();
            incident["active"] = Value::Array(live);
        }
        rows.sort_by_key(|r| {
            (
                items(&r["active"]).next().is_none(),
                std::cmp::Reverse(number(r, "last")),
            )
        });
    }
}
