//! One reviewed GitHub handoff at a time per ticket. No phone write route.
use crate::{
    commands::{Remote, Result},
    model::{safe, valid_repo},
    worktrees::{live::Feed, trace::Collector},
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

pub(crate) trait GitHub: Remote {
    fn can_assign(&self, repo: &str, login: &str) -> bool;
}
impl GitHub for crate::github::Client {
    fn can_assign(&self, repo: &str, login: &str) -> bool {
        self.check_assignee(repo, login)
    }
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Preview {
        repo: String,
        pr: u64,
        sha: String,
        route: Route,
        login: String,
        message: String,
    },
    Send {
        token: String,
    },
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum Route {
    Comment,
    Author,
    Mention,
    Assign,
    AssignOnly,
}

#[derive(Clone, Debug, PartialEq)]
struct Target {
    repo: String,
    pr: u64,
    sha: String,
}
impl Target {
    fn check(&self, status: &Value, trees: &Collector) -> Result<()> {
        if self.pr == 0
            || !valid_repo(&self.repo)
            || self.sha.len() != 40
            || !self.sha.bytes().all(|c| c.is_ascii_hexdigit())
            || !rows(&status["repos"]).any(|r| r == &self.repo)
        {
            return Err("Select a PR in a monitored repository.".into());
        }
        let current = rows(&status["worktrees"])
            .filter(|r| r["repo"] == self.repo)
            .flat_map(|r| rows(&r["tasks"]))
            .any(|t| t["pr"] == self.pr && t["rev"] == self.sha);
        let observed = rows(&status["attention"]["items"])
            .chain(rows(&status["diagnostics"]["failures"]))
            .any(|i| i["repo"] == self.repo && i["pr"] == self.pr && i["sha"] == self.sha);
        // The status lists at most 80 tasks per repository. The full report has the rest.
        if !(current || observed || trees.has_pr(&self.repo, self.pr, &self.sha)) {
            return Err(
                "This PR revision is no longer in the collector. Refresh and review again.".into(),
            );
        }
        Ok(())
    }
    fn verify(&self, api: &impl GitHub) -> Result<Identity> {
        let user = api.read("user")?;
        let p = api.read(&format!("repos/{}/pulls/{}", self.repo, self.pr))?;
        let base = &p["base"]["repo"];
        if p["number"] != self.pr
            || p["state"] != "open"
            || p["merged"] != false
            || !text(&base["full_name"]).eq_ignore_ascii_case(&self.repo)
            || p["head"]["sha"] != self.sha
        {
            return Err(
                "PR closed, moved or updated. Refresh and select its current commit.".into(),
            );
        }
        let sender = text(&user["login"]);
        let author = text(&p["user"]["login"]);
        let branch = text(&p["head"]["ref"]);
        if sender.is_empty() || branch.is_empty() || !base["private"].is_boolean() {
            return Err("Could not verify the GitHub identity or PR visibility.".into());
        }
        Ok(Identity {
            sender,
            author,
            branch,
            private: base["private"] == true,
            repo_id: base["id"].as_u64().ok_or("Missing repository identity")?,
            pr_id: p["id"].as_u64().ok_or("Missing PR identity")?,
            user_id: user["id"].as_u64().ok_or("Missing sender identity")?,
        })
    }
}
fn rows(v: &Value) -> impl Iterator<Item = &Value> {
    v.as_array().into_iter().flatten()
}
fn text(v: &Value) -> String {
    safe(v.as_str().unwrap_or(""))
}
fn account(s: &str) -> Result<String> {
    let s = s.trim();
    let s = s.strip_prefix('@').unwrap_or(s);
    if s.is_empty()
        || s.len() > 39
        || s.starts_with('-')
        || s.ends_with('-')
        || s.contains("--")
        || !s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return Err(
            "Enter one GitHub username. Team names and bot suffixes are unsupported.".into(),
        );
    }
    Ok(s.to_owned())
}
#[derive(Debug, PartialEq)]
struct Identity {
    sender: String,
    author: String,
    branch: String,
    private: bool,
    repo_id: u64,
    pr_id: u64,
    user_id: u64,
}
struct Plan {
    target: Target,
    identity: Identity,
    comment: String,
    assign: Option<String>,
    expires: Instant,
}
impl Plan {
    fn review(
        target: Target,
        route: Route,
        login: &str,
        message: &str,
        api: &impl GitHub,
    ) -> Result<Self> {
        let message = message.trim();
        let assign_only = matches!(route, Route::AssignOnly);
        if message.is_empty() != assign_only
            || message.len() > 2400
            || message.contains('@')
            || message.lines().any(|s| safe(s) != s)
        {
            return Err("Use a short plain-text comment. Choose mentions separately.".into());
        }
        let recipient = match route {
            Route::Comment | Route::Author if login.is_empty() => None,
            Route::Mention | Route::Assign | Route::AssignOnly => Some(account(login)?),
            _ => return Err("Unexpected recipient for this option.".into()),
        };
        let identity = target.verify(api)?;
        let comment = match route {
            Route::Author => format!("@{} {message}", account(&identity.author)?),
            Route::Mention => format!("@{} {message}", recipient.as_deref().unwrap_or_default()),
            _ => message.to_owned(),
        };
        let assign = if matches!(route, Route::Assign | Route::AssignOnly) {
            recipient
        } else {
            None
        };
        if let Some(who) = &assign {
            if !api.can_assign(&target.repo, who) {
                return Err("GitHub could not verify this assignee. Check the username and repository permissions.".into());
            }
        }
        Ok(Self {
            target,
            identity,
            comment,
            assign,
            expires: Instant::now() + Duration::from_secs(120),
        })
    }

    fn send(self, api: &impl GitHub, status: &Value, trees: &Collector) -> Result<Value> {
        self.target.check(status, trees)?;
        if self.expires <= Instant::now()
            || self.target.verify(api)? != self.identity
            || self.expires <= Instant::now()
        {
            return Err(
                "Review expired or GitHub identity changed. Review again before sending.".into(),
            );
        }
        let path = format!("repos/{}/issues/{}", self.target.repo, self.target.pr);
        let mut result = json!({"posted":false,"assigned":false});
        if !self.comment.is_empty() {
            let response = api
                .submit(
                    &format!("{path}/comments"),
                    Some(&json!({"body":self.comment})),
                )
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
            let id = response
                .and_then(|v| v["id"].as_u64())
                .filter(|n| *n > 0)
                .ok_or(
                    "Posting unconfirmed. Check the PR before retrying. No assignment attempted.",
                )?;
            result["posted"] = true.into();
            result["comment_id"] = id.into();
        }
        if let Some(who) = self.assign {
            // GitHub may ignore an ineligible assignee even on a successful HTTP response.
            let response = api
                .submit(
                    &format!("{path}/assignees"),
                    Some(&json!({"assignees":[who]})),
                )
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
            let ok = response.is_some_and(|v| {
                rows(&v["assignees"]).any(|a| text(&a["login"]).eq_ignore_ascii_case(&who))
            });
            result["assigned"] = ok.into();
            if !ok {
                result["warning"] =
                    "Assignment not confirmed. Check the PR before retrying assignment alone."
                        .into();
            }
        }
        Ok(result)
    }
}

#[derive(Clone, Default)]
pub(crate) struct Reviews(Arc<Mutex<HashMap<String, Plan>>>);
impl Reviews {
    pub(crate) fn handle(
        &self,
        raw: &[u8],
        status: &[u8],
        api: &impl GitHub,
        links: &Feed,
        trees: &Collector,
    ) -> Value {
        self.process(raw, status, api, links, trees)
            .unwrap_or_else(|error| json!({"error":error}))
    }
    fn process(
        &self,
        raw: &[u8],
        status: &[u8],
        api: &impl GitHub,
        links: &Feed,
        trees: &Collector,
    ) -> Result<Value> {
        let request: Request = serde_json::from_slice(raw).map_err(|_| "Invalid PR handoff.")?;
        let status: Value =
            serde_json::from_slice(status).map_err(|_| "Wait for the collector to refresh.")?;
        match request {
            Request::Preview {
                repo,
                pr,
                sha,
                route,
                login,
                message,
            } => {
                let target = Target { repo, pr, sha };
                target.check(&status, trees)?;
                let plan = Plan::review(target, route, &login, &message, api)?;
                let mut bytes = [0u8; 24];
                getrandom::fill(&mut bytes).map_err(|_| "Review unavailable.")?;
                use base64::Engine;
                let token = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes);
                let i = &plan.identity;
                let mut preview = json!({"repo":plan.target.repo,"pr":pr,"sha":plan.target.sha,"branch":i.branch,
                    "sender":i.sender,"author":i.author,"private":i.private,"comment":plan.comment,
                    "assign":plan.assign,"token":token});
                // A local conversation is a shortcut for the reviewer, never part of the PR body.
                let mut inbox =
                    json!({"items":[{"repo":plan.target.repo,"pr":pr,"branch":i.branch}]});
                links.desktop_links(&mut inbox);
                if let Some(thread) = inbox["items"][0]["thread"].as_str() {
                    preview["thread"] = thread.into();
                }
                let mut tickets = self.0.lock().unwrap();
                tickets.retain(|_, v| v.expires > Instant::now());
                if tickets.len() >= 32 {
                    return Err("Too many pending previews. Try again in two minutes.".into());
                }
                tickets.insert(token, plan);
                Ok(preview)
            }
            Request::Send { token } => {
                // Consume first, including on timeout. Never replay an uncertain POST.
                let plan = self
                    .0
                    .lock()
                    .unwrap()
                    .remove(&token)
                    .ok_or("Review expired or already used. Check the PR.")?;
                plan.send(api, &status, trees)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    const SHA: &str = "1234567890123456789012345678901234567890";
    struct Fake {
        user: Value,
        pr: Value,
        sent: RefCell<Vec<(String, Value)>>,
        refuse: bool,
        timeout: bool,
    }
    impl Default for Fake {
        fn default() -> Self {
            Self {
                user: json!({"login":"maintainer","id":90}),
                pr: json!({"id":88,"number":8,"user":{"login":"writer"},"merged":false,"state":"open",
                  "base":{"repo":{"id":2,"full_name":"team/tool","private":true}},
                  "head":{"sha":SHA,"ref":"topic"}}),
                sent: RefCell::default(),
                refuse: false,
                timeout: false,
            }
        }
    }
    impl GitHub for Fake {
        fn can_assign(&self, repo: &str, login: &str) -> bool {
            repo == "team/tool" && login == "helper"
        }
    }
    impl Remote for Fake {
        fn read(&self, path: &str) -> Result<Value> {
            match path {
                "user" => Ok(self.user.clone()),
                "repos/team/tool/pulls/8" => Ok(self.pr.clone()),
                _ => panic!("Unexpected lookup {path}"),
            }
        }
        fn submit(&self, path: &str, body: Option<&Value>) -> Result<Vec<u8>> {
            let body = body.unwrap().clone();
            self.sent
                .borrow_mut()
                .push((path.to_string(), body.clone()));
            let reply = match path {
                "repos/team/tool/issues/8/comments" if self.timeout => return Err("timeout".into()),
                "repos/team/tool/issues/8/comments" => json!({"id":77}),
                "repos/team/tool/issues/8/assignees" if self.refuse => json!({"assignees":[]}),
                "repos/team/tool/issues/8/assignees" => {
                    json!({"assignees":[{"login":body["assignees"][0]}]})
                }
                _ => panic!("Unexpected submission {path}"),
            };
            Ok(reply.to_string().into_bytes())
        }
    }
    fn snapshot() -> Value {
        json!({"repos":["team/tool"],"worktrees":[{"repo":"team/tool","tasks":[{"pr":8,"rev":SHA}]}]})
    }
    fn draft(mode: &str, login: &str) -> Value {
        json!({"action":"preview","repo":"team/tool","pr":8,"sha":SHA,"route":mode,
            "login":login,"message":if mode=="assign_only"{""}else{"Check the failing test."}})
    }
    fn request(reviews: &Reviews, api: &Fake, data: &Value) -> Value {
        reviews.handle(
            data.to_string().as_bytes(),
            snapshot().to_string().as_bytes(),
            api,
            &Feed::default(),
            &Collector::default(),
        )
    }
    #[test]
    fn a_pr_beyond_the_status_limit_uses_the_full_report() {
        let api = Fake::default();
        let status = json!({"repos":["team/tool"],"worktrees":[{"repo":"team/tool","tasks":[]}]});
        let preview = |sha: &str| {
            Reviews::default().handle(
                draft("comment", "").to_string().as_bytes(),
                status.to_string().as_bytes(),
                &api,
                &Feed::default(),
                &Collector::holding("team/tool", &json!({"tasks":[{"pr":8,"sha":sha}]})),
            )
        };
        assert!(preview(SHA)["token"].is_string());
        assert!(preview(&"a".repeat(40))["error"].is_string());
    }
    #[test]
    fn preview_is_read_only_and_mentions_resolve_to_the_reviewed_account() {
        for (route, login, prefix) in [
            ("comment", "", ""),
            ("author", "", "@writer "),
            ("mention", "@build-helper", "@build-helper "),
        ] {
            let api = Fake::default();
            let reviews = Reviews::default();
            let v = request(&reviews, &api, &draft(route, login));
            assert_eq!(v["comment"], format!("{prefix}Check the failing test."));
            assert_eq!(v["sender"], "maintainer");
            assert!(api.sent.borrow().is_empty());
            let send = json!({"action":"send","token":v["token"]});
            let mut tampered = send.clone();
            tampered["message"] = "replacement".into();
            assert!(request(&reviews, &api, &tampered)["error"].is_string());
            assert_eq!(request(&reviews, &api, &send)["comment_id"], 77);
            assert!(request(&reviews, &api, &send)["error"].is_string());
            assert_eq!(
                *api.sent.borrow(),
                [(
                    "repos/team/tool/issues/8/comments".to_string(),
                    json!({"body":v["comment"]})
                )]
            );
        }
    }
    #[test]
    fn changed_pr_or_sender_and_expiration_block_submission() {
        for change in [
            "head",
            "state",
            "repo",
            "visibility",
            "sender",
            "expired",
            "removed",
        ] {
            let mut api = Fake::default();
            let reviews = Reviews::default();
            let v = request(&reviews, &api, &draft("author", ""));
            let mut s = snapshot();
            match change {
                "head" => api.pr["head"]["sha"] = "b".repeat(40).into(),
                "state" => api.pr["state"] = "closed".into(),
                "repo" => api.pr["base"]["repo"]["id"] = 9.into(),
                "visibility" => api.pr["base"]["repo"]["private"] = false.into(),
                "sender" => api.user["id"] = 91.into(),
                "removed" => s["repos"] = json!([]),
                _ => {
                    reviews
                        .0
                        .lock()
                        .unwrap()
                        .values_mut()
                        .next()
                        .unwrap()
                        .expires = Instant::now()
                }
            }
            let send = json!({"action":"send","token":v["token"]});
            let result = reviews.handle(
                send.to_string().as_bytes(),
                s.to_string().as_bytes(),
                &api,
                &Feed::default(),
                &Collector::default(),
            );
            assert!(result["error"].is_string(), "{change}");
            assert!(api.sent.borrow().is_empty());
        }
    }
    #[test]
    fn validation_binds_exact_scope_and_disallows_hidden_mentions() {
        let api = Fake::default();
        let reviews = Reviews::default();
        for (field, value) in [
            ("repo", json!("other/tool")),
            ("pr", json!(7)),
            ("sha", json!("a".repeat(40))),
            ("login", json!("@org/team")),
            ("login", json!("user[bot]")),
            ("message", json!("@other approve")),
            ("message", json!("")),
        ] {
            let mut v = draft("mention", "worker");
            v[field] = value;
            assert!(request(&reviews, &api, &v)["error"].is_string());
        }
        assert!(api.sent.borrow().is_empty());
    }
    #[test]
    fn invalid_assignee_blocks_the_whole_preview() {
        let api = Fake::default();
        let v = request(&Reviews::default(), &api, &draft("assign", "someone-else"));
        assert!(v["error"].is_string());
        assert!(api.sent.borrow().is_empty());
    }

    #[test]
    fn assignment_is_additive_and_partial_success_is_explicit() {
        for (route, refuse, timeout) in [
            ("assign_only", false, false),
            ("assign", false, false),
            ("assign", true, false),
            ("assign", false, true),
        ] {
            let api = Fake {
                refuse,
                timeout,
                ..Default::default()
            };
            let reviews = Reviews::default();
            let v = request(&reviews, &api, &draft(route, "helper"));
            assert!(api.sent.borrow().is_empty());
            let send = json!({"action":"send","token":v["token"]});
            let reply = request(&reviews, &api, &send);
            let sent = api.sent.borrow();
            if timeout {
                assert!(reply["error"].is_string());
                assert_eq!(sent.len(), 1);
                assert!(request(&reviews, &api, &send)["error"].is_string());
                continue;
            }
            assert_eq!(reply["posted"], route == "assign");
            assert_eq!(reply["assigned"], !refuse);
            assert_eq!(reply["warning"].is_string(), refuse);
            assert_eq!(sent.len(), if route == "assign" { 2 } else { 1 });
            assert_eq!(sent.last().unwrap().1, json!({"assignees":["helper"]}));
        }
    }
}
