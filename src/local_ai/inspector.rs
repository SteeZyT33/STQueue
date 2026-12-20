//! Requests pass through the dashboard loopback and same-origin checks.
use super::*;
#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
pub(super) enum Action {
    Inspect { key: Key },
    Refresh { key: Key },
    Research { key: Key, approved: Vec<pi::Tool> },
    Stop { key: Key },
}
impl Action {
    fn key(&self) -> &Key {
        match self {
            Self::Inspect { key }
            | Self::Refresh { key }
            | Self::Research { key, .. }
            | Self::Stop { key } => key,
        }
    }
}
impl Queue {
    fn quick_block(&self, t: i64) -> Option<&str> {
        if self.requested.is_some() || self.active.is_some() {
            return Some("Local model in use");
        }
        if self.cooldown > t {
            return Some(&self.reason);
        }
        self.gate.block(false, true, t)
    }
    fn review_block(&self, t: i64) -> String {
        self.manual_block(t, true).unwrap_or_default().to_owned()
    }
    pub(super) fn inspect(
        &mut self,
        action: &Action,
        enabled: bool,
        t: i64,
    ) -> Result<(Value, u64), String> {
        let k = action.key();
        let row = self
            .items
            .iter()
            .find(|i| i.quick.key == *k)
            .ok_or("Failure is no longer available. Refresh STQueue.")?;
        let quick = row.quick.hash;
        let running = self.active.as_ref().filter(|a| a.key == *k);
        let pending = self.requested.as_ref().filter(|a| a.key == *k);
        let active = running.or(pending);
        match action {
            Action::Inspect { .. } => {
                return Ok((
                    json!({
                        "quick":self.answers.get(&quick),"deep":self.answers.get(&row.deep.hash),
                        "active":active.map(Task::label),"stopping":self.cancel && running.is_some(),
                        "can_stop":running.is_some_and(|a|a.deep),
                        "pi":enabled,"pi_block":self.review_block(t),"quick_block":self.quick_block(t)
                    }),
                    quick,
                ))
            }
            Action::Refresh { .. } => {
                if let Some(s) = self.quick_block(t) {
                    return Err(s.to_owned());
                }
                self.requested = Some(row.quick.clone());
                self.errors.remove(&quick);
            }
            Action::Research { approved, .. } => {
                if !enabled {
                    return Err("Pi is unavailable. Check the installation and policy.".into());
                }
                if !pi::valid(approved) {
                    return Err("Approve one or more distinct summary reads.".into());
                }
                let reason = self.review_block(t);
                if !reason.is_empty() {
                    return Err(reason);
                }
                let mut task = row.deep.clone();
                task.pi = approved.clone();
                self.requested = Some(task);
            }
            Action::Stop { .. } => {
                if !running.is_some_and(|a| a.deep) {
                    return Err("No active manual review for this attempt.".into());
                }
                self.cancel = true;
            }
        }
        Ok((json!({"accepted":true}), quick))
    }
}

impl Service {
    pub(crate) fn inspect(&self, raw: &[u8]) -> Value {
        let result = (|| -> Result<Value, String> {
            let local = self.local.as_ref().ok_or("Local AI disabled")?;
            let action: Action = serde_json::from_slice(raw)
                .map_err(|_| "Select an exact failure and valid action.")?;
            let enabled = pi::available(&local.config, &local.runtime());
            let (mut response, quick) =
                local
                    .queue
                    .lock()
                    .unwrap()
                    .inspect(&action, enabled, now())?;
            if matches!(action, Action::Inspect { .. }) {
                let events = audit::history(&local.cache, action.key(), quick)
                    .map_err(|_| "Cannot load the local review history.")?;
                response["history"] = json!(events);
            }
            Ok(response)
        })();
        result.unwrap_or_else(|e| json!({"error":e}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local_ai::tests::{answer, ready};
    use pi::Tool;
    #[test]
    fn scope_guard_and_stop_are_job_specific() {
        let mut q = ready();
        let k = q.items[0].quick.key.clone();
        let other = Key {
            repo: "different/app".into(),
            ..k.clone()
        };
        let request = |key: Key| Action::Research {
            key,
            approved: vec![Tool::Timing],
        };
        let t = now();
        assert!(q.inspect(&request(other.clone()), true, t).is_err());
        assert!(q.inspect(&request(k.clone()), false, t).is_err());
        assert!(q
            .inspect(
                &Action::Research {
                    key: k.clone(),
                    approved: vec![]
                },
                true,
                t
            )
            .is_err());
        q.gate.idle = false;
        assert!(q.inspect(&request(k.clone()), true, t).is_err());
        q.gate.idle = true;
        q.gate.free = 6000;
        assert!(q.inspect(&request(k.clone()), true, t).is_err());
        q.gate.free = 12000;
        assert!(q.request(k.clone(), t).is_err());
        q.inspect(&request(k.clone()), true, t).unwrap();
        assert!(q.inspect(&request(k.clone()), true, t).is_err());
        let task = q.take(t).unwrap();
        assert!(!task.large() && task.deep && task.pi == [Tool::Timing]);
        q.active = Some(task.clone());
        assert!(q.blocked(&task, true).is_none());
        q.gate.free = 6000;
        assert!(q.blocked(&task, true).is_some());
        assert!(q.blocked(&task, false).is_none());
        q.gate.free = 12000;
        q.gate.idle = false;
        assert!(q.blocked(&task, false).is_some());
        q.gate.idle = true;
        assert!(q.inspect(&Action::Stop { key: other }, true, t).is_err());
        assert!(q.blocked(&task, false).is_none());
        q.inspect(&Action::Stop { key: k }, true, t).unwrap();
        assert_eq!(q.blocked(&task, false), Some("Stopped by operator"));
    }
    #[test]
    fn reject_arbitrary_prompts_paths_and_tools() {
        for bad in [
            json!({"approved":["shell"]}),
            json!({"approved":["timing"],"prompt":"read"}),
            json!({"approved":["signals"],"path":"."}),
        ] {
            let mut action = json!({"action":"research","key":ready().items[0].quick.key});
            action
                .as_object_mut()
                .unwrap()
                .extend(bad.as_object().unwrap().clone());
            assert!(serde_json::from_value::<Action>(action).is_err());
        }
    }
    #[test]
    fn durable_receipts_are_scoped_and_recover_interrupted_reviews() {
        let p =
            std::env::temp_dir().join(format!("stq-audit-{}-{}.sqlite", std::process::id(), now()));
        load_cache(&p);
        let q = ready();
        let task = &q.items[0].quick;
        let key = &task.key;
        let c = Config {
            quick: "quick.gguf".into(),
            completion: "".into(),
            deep: None,
            wsl: None,
            pi: None,
        };
        let mut log = audit::Log::start(&p, task, &c, &q.gate).unwrap();
        log.event("test", json!({"test":1})).unwrap();
        log.finish(&Ok(answer())).unwrap();
        drop(log);
        let other = Key {
            id: 19,
            ..key.clone()
        };
        let records = audit::history(&p, &other, task.hash).unwrap();
        assert_eq!(records[0]["reused"], true);
        assert_eq!(records[0]["events"][0]["data"]["test"], 1);
        assert!(audit::history(&p, &other, 434).unwrap().is_empty());
        assert!(audit::history(
            &p,
            &Key {
                repo: "different/app".into(),
                ..other
            },
            task.hash
        )
        .unwrap()
        .is_empty());
        drop(audit::Log::start(&p, &q.items[0].deep, &c, &q.gate).unwrap());
        load_cache(&p);
        assert_eq!(
            audit::history(&p, key, task.hash).unwrap()[0]["state"],
            "interrupted"
        );
        let _ = fs::remove_file(p);
    }
}
