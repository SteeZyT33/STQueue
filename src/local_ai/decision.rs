//! Shadow rules only. No queue, tools or host access. None means keep the model call.
use super::{pi, Answer, Value};

// A forced choice cannot change what evidence the final explanation sees.
pub(super) fn forced_read(approved: &[pi::Tool]) -> Option<pi::Tool> {
    match approved {
        [only] => Some(*only),
        _ => None,
    }
}

pub(super) struct Match {
    pub rule: &'static str,
    pub answer: Answer,
}

// Use only what the quick model would receive. A marker can establish a symptom
// without proving which change caused it. Keep mixed evidence with the model.
pub(super) fn quick(input: &Value) -> Option<Match> {
    if input["timed_out"] != false
        || !matches!(
            input["source"].as_str()?,
            "job log" | "partial log" | "annotation"
        )
    {
        return None;
    }
    let signals = input["observations"].as_array()?;
    let has = |key: &str| signals.iter().any(|s| s == key);
    let only = |allowed: &[&str]| {
        signals
            .iter()
            .all(|s| s.as_str().is_some_and(|v| allowed.contains(&v)))
    };
    let (rule, why, check) = match (input["confidence"].as_str()?, input["finding"].as_str()?) {
        ("High", "Actions budget") if signals.is_empty() => (
            "actions_budget",
            "GitHub blocked this job under an Actions spending limit.",
            "What spending limit does the job's billing message identify?",
        ),
        ("High", "Artifact storage quota") if signals.is_empty() => (
            "artifact_quota",
            "GitHub refused an artifact upload because its storage quota was reached.",
            "Which upload step first reported the storage quota error?",
        ),
        ("High", "Disk space exhausted") if only(&["PostgreSQL write-ahead log"]) => (
            "disk_capacity",
            "A write failed for lack of space, but the error alone cannot identify the full volume.",
            "Which path or volume appears in the first failed write?",
        ),
        ("Medium", "Pytest failure") if input["source"] == "job log"
            && input["failed_tests"].as_u64()? > 0 => {
            if has("fixture source mismatch") && only(&["fixture source mismatch", "assertion failed"]) {
                ("fixture_mismatch",
                "The test reported a fixture source mismatch, which could reflect a change in the input or the expected fixture.",
                "Which expected and observed sources appear in the first mismatch?")
            } else if has("Unix socket path too long") && only(&["Unix socket path too long", "boolean assertion evaluated to false", "assertion failed"]) {
                ("socket_length",
                "The log reports a Unix socket path over the length limit, which can prevent a service from starting.",
                "Which socket path appears in the first length error?")
            } else if has("dependent database objects prevent schema change") && only(&["dependent database objects prevent schema change", "PostgreSQL client exception"]) {
                ("schema_dependency",
                "A schema change was blocked by dependent database objects.",
                "Which dependency does the first database error name?")
            } else {
                return None;
            }
        }
        _ => return None,
    };
    Some(Match {
        rule,
        answer: Answer {
            why: why.into(),
            check: check.into(),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local_ai::{inference, pi::Tool::*};
    use serde_json::json;

    #[test]
    fn no_selection_without_exactly_one_read() {
        assert_eq!(forced_read(&[Timing]), Some(Timing));
        assert_eq!(forced_read(&[Signals]), Some(Signals));
        assert_eq!(forced_read(&[]), None);
        assert_eq!(forced_read(&[Timing, Timing]), None);
        assert_eq!(forced_read(&[Timing, Recurrence]), None);
    }

    #[test]
    fn bounded_answers_pass_the_same_validation_as_model_output() {
        for (title, signal, expected) in [
            ("Actions budget", None, "actions_budget"),
            ("Artifact storage quota", None, "artifact_quota"),
            (
                "Disk space exhausted",
                Some("PostgreSQL write-ahead log"),
                "disk_capacity",
            ),
            (
                "Pytest failure",
                Some("Unix socket path too long"),
                "socket_length",
            ),
            (
                "Pytest failure",
                Some("fixture source mismatch"),
                "fixture_mismatch",
            ),
            (
                "Pytest failure",
                Some("dependent database objects prevent schema change"),
                "schema_dependency",
            ),
        ] {
            let mut input = json!({"finding":title, "source":"job log", "timed_out":false,
                "confidence":if title=="Pytest failure" {"Medium"} else {"High"},
                "observations":signal.into_iter().collect::<Vec<_>>(), "failed_tests":1});
            let hit = quick(&input).unwrap();
            assert_eq!(hit.rule, expected);
            assert_eq!(
                inference::parse(&serde_json::to_vec(&hit.answer).unwrap()),
                Some(hit.answer)
            );
            input["observations"]
                .as_array_mut()
                .unwrap()
                .push(json!("permission denied"));
            assert!(quick(&input).is_none());
        }
    }

    #[test]
    fn hints_missing_inputs_and_ambiguous_causes_do_not_trigger_a_rule() {
        let base = json!({"finding":"Pytest failure","source":"job log","confidence":"Medium",
            "context_keywords":["fixture"], "observations":["fixture source mismatch","assertion failed"],
            "failed_tests":1,"timed_out":false});
        for (field, value) in [
            ("source", json!("partial log")),
            ("confidence", json!("Low")),
            ("timed_out", json!(true)),
            ("observations", json!(["assertion failed"])),
            (
                "observations",
                json!(["fixture source mismatch", "Unix socket path too long"]),
            ),
            ("finding", json!("Inconclusive")),
            ("failed_tests", json!(null)),
        ] {
            let mut changed = base.clone();
            changed[field] = value;
            assert!(quick(&changed).is_none());
        }
    }
}
