use crate::{host::Host, metrics::Metrics, model::Board};
use std::{
    io::{self, BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};

pub const ADDR: &str = "127.0.0.1:47871";
#[derive(Default, Clone)]
struct State {
    repositories: crate::repositories::Manager,
    fleet: crate::fleet::Manager,
    context: crate::investigation::Service,
    registry: crate::registry::Registry,
    attention: Arc<Vec<u8>>,
    history_path: Option<std::path::PathBuf>,
    agents: crate::worktrees::live::Feed,
    handoffs: crate::handoff::Reviews,
    reports: crate::reports::Service,
    ai: crate::local_ai::Service,
    traces: crate::worktrees::trace::Collector,
    api: crate::github::Client,
    lookup: Arc<Mutex<()>>,
    artifacts: crate::artifacts::Store,
    diagnostics: Arc<Vec<u8>>,
    catchup: Arc<Vec<u8>>,
    status: Arc<Vec<u8>>,
    audit: Arc<Vec<u8>>,
    board: Arc<Vec<u8>>,
    summary: Arc<Vec<u8>>,
}
pub struct Dashboard {
    monitored: usize,
    inbox: crate::attention::Inbox,
    diagnostics: crate::diagnostics::Engine,
    data: Arc<Mutex<State>>,
    metrics: Metrics,
    last_archive: i64,
    last_board: i64,
}
impl Dashboard {
    pub fn start(
        scope: crate::repositories::Scope,
        source: Option<(std::path::PathBuf, String)>,
        wsl: &str,
        api: crate::github::Client,
    ) -> io::Result<Self> {
        let socket = TcpListener::bind(ADDR)?;
        let repos = &scope.get();
        let agents = crate::worktrees::live::Feed::start(scope.clone());
        let data = Arc::new(Mutex::new(State {
            ai: crate::local_ai::Service::start(api.clone()),
            reports: crate::reports::Service::start(api.clone()),
            repositories: crate::repositories::Manager::new(scope.clone(), source),
            fleet: crate::fleet::Manager::new(scope.clone(), wsl),
            registry: crate::registry::Registry::start(scope.clone(), agents.clone()),
            agents,
            traces: crate::worktrees::trace::Collector::start(scope.clone(), api.clone()),
            api: api.clone(),
            artifacts: crate::artifacts::Store::start(scope, wsl.into(), api.clone()),
            ..State::default()
        }));
        let local_ai = data.lock().unwrap().ai.enabled();
        let cache = data.clone();
        thread::spawn(move || {
            for stream in socket.incoming().flatten() {
                let snapshot = cache.lock().unwrap().clone();
                let _ = respond(stream, snapshot);
            }
        });
        let metrics = Metrics::open(repos);
        Ok(Self {
            monitored: repos.len(),
            inbox: Default::default(),
            diagnostics: crate::diagnostics::Engine::new(
                metrics.history_path(),
                repos,
                api,
                local_ai,
            ),
            data,
            metrics,
            last_archive: 0,
            last_board: 0,
        })
    }
    pub fn publish(&mut self, h: &Host, b: &mut Board, t: i64) {
        if b.repos.len() > self.monitored {
            let metrics = Metrics::open(&b.repos);
            let api = self.data.lock().unwrap().api.clone();
            self.diagnostics = crate::diagnostics::Engine::new(
                metrics.history_path(),
                &b.repos,
                api,
                self.data.lock().unwrap().ai.enabled(),
            );
            self.metrics = metrics;
            self.monitored = b.repos.len();
            self.last_board = 0;
        }
        let mut status = self.metrics.tick(h, b, t);
        b.artifacts = self.data.lock().unwrap().artifacts.summary();
        status["artifacts"] = serde_json::to_value(&b.artifacts).unwrap_or_default();
        let fleet = self.data.lock().unwrap().fleet.clone();
        status["maintenance"] = fleet.tick(b, &status, t);
        status["service_health"] = fleet.diagnostics(t);
        status["worktrees"] = self.data.lock().unwrap().traces.phone();
        let registry = self.data.lock().unwrap().registry.clone();
        status["registry"] = registry.compact();
        status["agent_counts"] = status["registry"]["counts"].clone();
        b.agent_count = status["agent_counts"]["total"].as_u64().unwrap_or_default() as usize;
        b.paused_agents = status["agent_counts"]["paused"]
            .as_u64()
            .unwrap_or_default() as usize;
        status["agent_activity"] =
            serde_json::Value::Array(self.data.lock().unwrap().agents.snapshot());
        let changed =
            self.diagnostics
                .refresh(b, h, self.metrics.archive_runs(), t, &status["capacity"]);
        let ai = self.data.lock().unwrap().ai.clone();
        let changed = ai.tick(b, &status, t, changed) || changed;
        self.diagnostics.merge_history(&mut status);
        for field in ["jobs", "waiting"] {
            for job in status[field].as_array_mut().into_iter().flatten() {
                crate::model::Runner::label_job(&b.runners, job);
            }
        }
        for runner in status["runners"].as_array_mut().into_iter().flatten() {
            crate::model::Runner::label_job(&b.runners, &mut runner["job"]);
        }
        status["catchup_rev"] = b.diagnostics.catchup.revision.clone().into();
        b.usage = b.diagnostics.usage.clone();
        b.usage.add_storage(&b.artifacts);
        status["usage"] = serde_json::to_value(&b.usage).unwrap_or_default();
        status["diagnostics"] = serde_json::to_value(&b.diagnostics).unwrap_or_default();
        // Include hosted and overflow jobs when deciding if a failure is already being retried.
        let ongoing: Vec<_> = b
            .jobs
            .iter()
            .filter(|j| !j.finished())
            .map(|j| {
                let mut job = crate::metrics::job_info(j, t);
                crate::model::Runner::label_job(&b.runners, &mut job);
                job
            })
            .collect();
        // The runner table omits hosted jobs. Include a bounded sample for the live board.
        let mut running = Vec::new();
        let mut totals = serde_json::json!({});
        for job in &ongoing {
            let repo = job["repo"].as_str().unwrap_or_default();
            let active = job["status"] == "in_progress";
            let key = if active { "running" } else { "waiting" };
            let count = totals[repo][key].as_u64().unwrap_or_default();
            totals[repo][key] = (count + 1).into();
            if active && running.len() < 40 {
                running.push(job);
            }
        }
        status["running"] = serde_json::json!(running);
        status["job_totals"] = totals;
        let mut inbox = self.inbox.update(&status, t, &ongoing);
        let incident_limit = crate::diagnostics::incidents::MAX_SERIES;
        inbox["incidents_limited"] = (b.diagnostics.incidents.len() > incident_limit).into();
        inbox["incidents"] = serde_json::json!(
            &b.diagnostics.incidents[..b.diagnostics.incidents.len().min(incident_limit)]
        );
        inbox["incident_history_persistent"] = b.diagnostics.persistent.into();
        registry.1.publish(&mut inbox, &status, t);
        let reports = self.data.lock().unwrap().reports.clone();
        inbox["reporting"] = reports.snapshot(&status);
        b.attention_count = inbox["items"].as_array().map_or(0, Vec::len);
        let mut desktop = inbox.clone();
        self.data.lock().unwrap().agents.desktop_links(&mut desktop);
        let attention = Arc::new(serde_json::to_vec(&desktop).unwrap_or_default());
        status["attention_count"] = b.attention_count.into();
        status["attention"] = inbox;
        let bytes = serde_json::to_vec(&status).unwrap_or_default();
        if let Some(fields) = status.as_object_mut() {
            fields.retain(|k, _| {
                matches!(
                    k.as_str(),
                    "schema"
                        | "attention_count"
                        | "agent_counts"
                        | "version"
                        | "current"
                        | "capacity"
                        | "maintenance"
                        | "service_health"
                        | "usage"
                        | "github_at"
                        | "poll_s"
                        | "notices"
                        | "error"
                        | "host"
                )
            });
        }
        let mut state = self.data.lock().unwrap();
        state.attention = attention;
        state.history_path = self.metrics.history_path();
        state.catchup = b.diagnostics.catchup.bytes.clone();
        state.status = Arc::new(bytes);
        reports.observe(state.status.clone());
        state.summary = Arc::new(serde_json::to_vec(&status).unwrap_or_default());
        if changed || self.last_board != b.updated || state.board.is_empty() || t % 5 == 0 {
            state.diagnostics = Arc::new(serde_json::to_vec(&b.diagnostics).unwrap_or_default());
            state.board = Arc::new(serde_json::to_vec(b).unwrap_or_default());
        }
        if t - self.last_archive >= 5 || self.last_board != b.updated {
            state.audit = Arc::new(self.metrics.audit());
            self.last_archive = t;
            self.last_board = b.updated;
        }
    }
}
fn route(request: &str) -> Option<&str> {
    let mut lines = request.lines();
    let mut fields = lines.next()?.split_whitespace();
    if fields.next() != Some("GET") {
        return None;
    }
    let path = fields.next()?;
    if fields.next() != Some("HTTP/1.1") || fields.next().is_some() {
        return None;
    }
    let mut host = false;
    for line in lines {
        if line.is_empty() {
            break;
        }
        let (key, val) = line.split_once(':')?;
        let val = val.trim();
        match key.to_ascii_lowercase().as_str() {
            "host" if host || val != ADDR => return None,
            "host" => host = true,
            "origin" if val != "http://127.0.0.1:47871" => return None,
            "sec-fetch-site" if !matches!(val, "none" | "same-origin") => return None,
            _ => (),
        }
    }
    host.then_some(path)
}
fn artifact_post(headers: &str) -> Option<usize> {
    local_post(headers, "artifacts")
}
fn local_post(headers: &str, api: &str) -> Option<usize> {
    let (first, rest) = headers.split_once("\r\n")?;
    if first != format!("POST /api/{api} HTTP/1.1") {
        return None;
    }
    let mut fields = std::collections::HashMap::new();
    for line in rest.lines().take_while(|l| !l.is_empty()) {
        let (name, value) = line.split_once(':')?;
        if name.trim() != name
            || fields
                .insert(name.to_ascii_lowercase(), value.trim())
                .is_some()
        {
            return None;
        }
    }
    if fields.get("host") != Some(&ADDR)
        || fields.get("origin") != Some(&"http://127.0.0.1:47871")
        || fields.get("content-type") != Some(&"application/json")
        || fields.get("x-stqueue") != Some(&api)
        || fields.contains_key("transfer-encoding")
        || fields
            .get("sec-fetch-site")
            .is_some_and(|s| *s != "same-origin")
    {
        return None;
    }
    fields
        .get("content-length")?
        .parse::<usize>()
        .ok()
        .filter(|n| (1..=4096).contains(n))
}
fn respond(stream: TcpStream, state: State) -> io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_millis(500)))?;
    stream.set_write_timeout(Some(Duration::from_secs(1)))?;
    let mut request = Vec::new();
    let mut reader = BufReader::new((&stream).take(8192));
    while reader.read_until(b'\n', &mut request)? > 0 {
        if request.ends_with(b"\r\n\r\n") {
            break;
        }
    }
    let headers = std::str::from_utf8(&request)
        .ok()
        .filter(|s| s.ends_with("\r\n\r\n"));
    let path = headers.and_then(route);
    if let Some(n) = headers.and_then(|s| local_post(s, "resolution")) {
        let mut raw = vec![0; n];
        reader.read_exact(&mut raw)?;
        thread::spawn(move || {
            let ok = crate::diagnostics::resolutions::review(
                state.history_path.as_deref(),
                &state.attention,
                &raw,
            );
            let (code, body) = if ok {
                ("200 OK", r#"{"saved":true}"#)
            } else {
                (
                    "409 Conflict",
                    r#"{"error":"Review unavailable. Refresh the collector and check the job pair."}"#,
                )
            };
            let _ = response(stream, code, "application/json", body.as_bytes());
        });
        return Ok(());
    }
    if let Some(n) = headers.and_then(|s| local_post(s, "fleet")) {
        let mut raw = vec![0; n];
        reader.read_exact(&mut raw)?;
        thread::spawn(move || {
            let v = state.fleet.handle(&raw);
            let code = if v["error"].is_string() {
                "409 Conflict"
            } else {
                "200 OK"
            };
            let _ = response(stream, code, "application/json", v.to_string().as_bytes());
        });
        return Ok(());
    }
    if let Some(n) = headers.and_then(|s| local_post(s, "repositories")) {
        let mut raw = vec![0; n];
        reader.read_exact(&mut raw)?;
        thread::spawn(move || {
            let result = state.repositories.handle(&raw);
            if result["added"].is_string() {
                state.traces.added();
                state.artifacts.added();
            }
            let code = if result["error"].is_string() {
                "409 Conflict"
            } else {
                "200 OK"
            };
            let _ = response(
                stream,
                code,
                "application/json",
                result.to_string().as_bytes(),
            );
        });
        return Ok(());
    }
    if let Some(key) = path
        .and_then(|p| p.strip_prefix("/api"))
        .and_then(crate::investigation::key)
    {
        thread::spawn(move || {
            let data = state.context.load(
                key,
                &state.api,
                &state.status,
                &state.catchup,
                &state.registry.full(),
            );
            let _ = response(
                stream,
                "200 OK",
                "application/json",
                data.to_string().as_bytes(),
            );
        });
        return Ok(());
    }
    if let Some(key) = path.and_then(crate::inspect::Key::parse) {
        // Never wait for GitHub on the single loopback listener.
        let Ok(b) = serde_json::from_slice::<Board>(&state.board) else {
            return respond_detail(stream, None);
        };
        if !b.repos.contains(&key.repo) {
            return respond_detail(stream, None);
        }
        let local = key.snapshot(&b);
        if local.as_ref().is_some_and(|d| !d.incomplete()) {
            return respond_detail(stream, local);
        }
        // Accept only records already exposed on this dashboard, including
        // archived packages and jobs that have aged out of the live board.
        if local.is_none() && !state.artifacts.has_run(&key) {
            let known = serde_json::from_slice::<serde_json::Value>(&state.status)
                .ok()
                .is_some_and(|s| {
                    s["jobs"]
                        .as_array()
                        .is_some_and(|a| a.iter().any(|j| key.matches(j)))
                        || s["runs"].as_array().is_some_and(|a| {
                            a.iter().any(|r| {
                                r["repo"] == key.repo
                                    && r["id"] == key.id
                                    && r["attempt"] == key.attempt
                            })
                        })
                });
            if !known {
                return respond_detail(stream, None);
            }
        }
        thread::spawn(move || {
            let result = state
                .lookup
                .try_lock()
                .ok()
                .and_then(|_guard| key.fetch(&state.api, &b));
            let _ = respond_detail(stream, result.or(local));
        });
        return Ok(());
    }
    let json;
    let listing;
    let preflight = headers.and_then(|s| local_post(s, "preflight"));
    let reference = headers.and_then(|s| local_post(s, "agent-reference"));
    let handoff = headers.and_then(|s| local_post(s, "handoff"));
    let reports = headers.and_then(|s| local_post(s, "pr-reports"));
    let phone_ai = headers.and_then(|s| local_post(s, "phone-ai"));
    let inspector = headers.and_then(|s| local_post(s, "ai-inspector"));
    let deeper = headers.and_then(|s| local_post(s, "local-ai"));
    if let Some(n) = preflight
        .or(reference)
        .or(handoff)
        .or(reports)
        .or(deeper)
        .or(inspector)
        .or(phone_ai)
        .or_else(|| headers.and_then(|s| local_post(s, "worktree-actions")))
    {
        let mut raw = vec![0; n];
        reader.read_exact(&mut raw)?;
        thread::spawn(move || {
            let result = if preflight.is_some() {
                crate::registry::preflight::check(&raw, &state.traces)
            } else if phone_ai.is_some() {
                state.ai.phone(&raw)
            } else if inspector.is_some() {
                state.ai.inspect(&raw)
            } else if deeper.is_some() {
                state.ai.request(&raw)
            } else if reports.is_some() {
                crate::reports::handle(&raw, &state.status, &state.api)
            } else if handoff.is_some() {
                state
                    .handoffs
                    .handle(&raw, &state.status, &state.api, &state.agents)
            } else if reference.is_some() {
                crate::registry::drift::review(&raw, &state.registry.full())
            } else {
                state.traces.action(&raw, &state.api)
            };
            let code = if result.get("error").is_some() {
                "409 Conflict"
            } else {
                "200 OK"
            };
            let _ = response(
                stream,
                code,
                "application/json",
                &serde_json::to_vec(&result).unwrap_or_default(),
            );
        });
        return Ok(());
    }
    let post = if let Some(n) = headers.and_then(artifact_post) {
        let mut raw = vec![0; n];
        reader.read_exact(&mut raw)?;
        Some(state.artifacts.post(&raw))
    } else {
        None
    };
    let (code, mime, body): (&str, &str, &[u8]) = match path {
        Some("/api/fleet") => {
            json = state.fleet.info().to_string().into_bytes();
            ("200 OK", "application/json", json.as_slice())
        }
        Some("/api/repositories") => {
            json = state.repositories.info().to_string().into_bytes();
            ("200 OK", "application/json", &json)
        }
        Some("/repositories.js") => (
            "200 OK",
            "text/javascript",
            include_bytes!("repositories.js"),
        ),
        Some("/repositories.css") => ("200 OK", "text/css", include_bytes!("repositories.css")),
        None if post.is_some() => {
            let bad = post.as_ref().is_some_and(|v| v.get("error").is_some());
            json = serde_json::to_vec(&post)?;
            (
                if bad { "409 Conflict" } else { "200 OK" },
                "application/json",
                &json,
            )
        }
        Some(p)
            if p == "/api/conflicts"
                || p.starts_with("/api/conflicts/")
                || p.starts_with("/api/worktrees/") =>
        {
            json = state.traces.query(p);
            ("200 OK", "application/json", &json)
        }
        Some("/api/agents") => {
            let full = state.registry.full();
            if full.is_empty() {
                return response(
                    stream,
                    "503 Service Unavailable",
                    "application/json",
                    br#"{"error":"Starting"}"#,
                );
            }
            return response(stream, "200 OK", "application/json", &full);
        }
        Some("/agents") => ("200 OK", "text/html", include_bytes!("registry/index.html")),
        Some("/agents.js") => (
            "200 OK",
            "text/javascript",
            include_bytes!("registry/view.js"),
        ),
        Some("/agents.css") => ("200 OK", "text/css", include_bytes!("registry/style.css")),
        Some("/agent-audit.js") => (
            "200 OK",
            "text/javascript",
            include_bytes!("registry/audit.js"),
        ),
        Some("/preflight.css") => (
            "200 OK",
            "text/css",
            include_bytes!("registry/preflight.css"),
        ),
        Some("/preflight.js") => (
            "200 OK",
            "text/javascript",
            include_bytes!("registry/preflight.js"),
        ),
        Some("/preflight.json") => (
            "200 OK",
            "application/json",
            include_bytes!("registry/policy.json"),
        ),
        Some("/api/agent-activity") => {
            json = serde_json::to_vec(&state.agents.snapshot())?;
            ("200 OK", "application/json", &json)
        }
        Some("/attention") => (
            "200 OK",
            "text/html",
            include_bytes!("attention/index.html"),
        ),
        Some("/focus.js") => (
            "200 OK",
            "text/javascript",
            include_bytes!("attention/focus.js"),
        ),
        Some("/focus.css") => ("200 OK", "text/css", include_bytes!("attention/focus.css")),
        Some("/attention.js") => (
            "200 OK",
            "text/javascript",
            include_bytes!("attention/view.js"),
        ),
        Some("/attention.css") => ("200 OK", "text/css", include_bytes!("attention/style.css")),
        Some("/api/attention") if !state.attention.is_empty() => {
            ("200 OK", "application/json", &state.attention)
        }
        Some("/worktrees") => (
            "200 OK",
            "text/html",
            include_bytes!("worktrees/trees.html"),
        ),
        Some("/trees.js") => (
            "200 OK",
            "text/javascript",
            include_bytes!("worktrees/trees.js"),
        ),
        Some("/trees.css") => ("200 OK", "text/css", include_bytes!("worktrees/trees.css")),
        Some("/activity.js") => (
            "200 OK",
            "text/javascript",
            include_bytes!("worktrees/activity.js"),
        ),
        Some("/activity.css") => (
            "200 OK",
            "text/css",
            include_bytes!("worktrees/activity.css"),
        ),
        Some("/conflicts") => (
            "200 OK",
            "text/html",
            include_bytes!("worktrees/index.html"),
        ),
        Some("/trace.css") => ("200 OK", "text/css", include_bytes!("worktrees/trace.css")),
        Some("/trace.js") => (
            "200 OK",
            "text/javascript",
            include_bytes!("worktrees/trace.js"),
        ),
        Some("/api/artifacts/state") => {
            json = serde_json::to_vec(&state.artifacts.web_summary())?;
            ("200 OK", "application/json", &json)
        }
        Some("/api/artifacts") => {
            listing = state.artifacts.list();
            (
                "200 OK",
                "application/json",
                if listing.is_empty() {
                    br#"{"items":[],"revision":""}"#
                } else {
                    &listing
                },
            )
        }
        Some("/artifacts") => (
            "200 OK",
            "text/html",
            include_bytes!("artifacts/index.html"),
        ),
        Some("/artifacts.css") => ("200 OK", "text/css", include_bytes!("artifacts/style.css")),
        Some("/artifacts.js") => (
            "200 OK",
            "text/javascript",
            include_bytes!("artifacts/view.js"),
        ),
        Some("/") => ("200 OK", "text/html", include_bytes!("index.html")),
        Some("/favicon.ico" | "/stqueue.png") => (
            "200 OK",
            "image/png",
            include_bytes!(concat!(env!("OUT_DIR"), "/stq-180.png")),
        ),
        Some("/style.css") => ("200 OK", "text/css", include_bytes!("style.css")),
        Some("/catchup.css") => ("200 OK", "text/css", include_bytes!("catchup.css")),
        Some("/lens.js") => ("200 OK", "text/javascript", include_bytes!("lens.js")),
        Some("/lens.css") => ("200 OK", "text/css", include_bytes!("lens.css")),
        Some("/catchup.js") => ("200 OK", "text/javascript", include_bytes!("catchup.js")),
        Some("/api/catchup") if !state.catchup.is_empty() => {
            ("200 OK", "application/json", &state.catchup)
        }
        Some("/stq.js") => ("200 OK", "text/javascript", include_bytes!("stq.js")),
        Some("/inspect.js") => ("200 OK", "text/javascript", include_bytes!("inspect.js")),
        Some("/local-ai.js") => ("200 OK", "text/javascript", include_bytes!("local-ai.js")),
        Some("/local-ai.css") => ("200 OK", "text/css", include_bytes!("local-ai.css")),
        Some("/handoff.js") => ("200 OK", "text/javascript", include_bytes!("handoff.js")),
        Some("/pr-handoff.js") => ("200 OK", "text/javascript", include_bytes!("pr-handoff.js")),
        Some("/pr-handoff.css") => ("200 OK", "text/css", include_bytes!("pr-handoff.css")),
        Some("/api/status") if !state.status.is_empty() => {
            ("200 OK", "application/json", &state.status)
        }
        Some("/api/audit") if !state.audit.is_empty() => {
            ("200 OK", "application/json", &state.audit)
        }
        Some("/api/summary") if !state.summary.is_empty() => {
            ("200 OK", "application/json", &state.summary)
        }
        Some("/api/board") if !state.board.is_empty() => {
            ("200 OK", "application/json", &state.board)
        }
        Some("/api/diagnostics") if !state.diagnostics.is_empty() => {
            ("200 OK", "application/json", &state.diagnostics)
        }
        Some(
            "/api/attention" | "/api/status" | "/api/audit" | "/api/summary" | "/api/board"
            | "/api/diagnostics" | "/api/catchup",
        ) => (
            "503 Service Unavailable",
            "application/json",
            br#"{"error":"starting"}"#,
        ),
        Some(_) => ("404 Not Found", "text/plain", b"Not found"),
        None => ("403 Forbidden", "text/plain", b"Forbidden"),
    };
    response(stream, code, mime, body)
}
fn respond_detail(stream: TcpStream, detail: Option<crate::inspect::Detail>) -> io::Result<()> {
    response(
        stream,
        if detail.is_some() {
            "200 OK"
        } else {
            "404 Not Found"
        },
        "application/json",
        &serde_json::to_vec(&detail)?,
    )
}
fn response(mut stream: TcpStream, code: &str, mime: &str, body: &[u8]) -> io::Result<()> {
    write!(stream,"HTTP/1.1 {code}\r\nContent-Type: {mime}; charset=utf-8\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nContent-Security-Policy: default-src 'self'; base-uri 'none'; frame-ancestors 'none'; object-src 'none'; form-action 'none'\r\nReferrer-Policy: no-referrer\r\nCross-Origin-Resource-Policy: same-origin\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",body.len())?;
    stream.write_all(body)
}

/// Fixed loopback destination. No phone-provided HTTP headers, methods or paths.
pub(crate) fn phone_ai(packet: &[u8]) -> Option<Vec<u8>> {
    if packet.len() > 4096 {
        return None;
    }
    let mut s = TcpStream::connect(ADDR).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(4))).ok()?;
    s.set_write_timeout(Some(Duration::from_secs(2))).ok()?;
    write!(s,"POST /api/phone-ai HTTP/1.1\r\nHost: {ADDR}\r\nOrigin: http://{ADDR}\r\nX-STQueue: phone-ai\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",packet.len()).ok()?;
    s.write_all(packet).ok()?;
    let mut data = String::new();
    s.take(512 * 1024).read_to_string(&mut data).ok()?;
    let (header, body) = data.split_once("\r\n\r\n")?;
    if !(header.starts_with("HTTP/1.1 200 ") || header.starts_with("HTTP/1.1 409 ")) {
        return None;
    }
    let result: serde_json::Value = serde_json::from_str(body).ok()?;
    result.is_object().then(|| body.as_bytes().to_vec())
}
pub(crate) fn get(path: &str) -> Result<String, String> {
    let mut s = TcpStream::connect(ADDR).map_err(|_| "Start STQueue first")?;
    s.set_read_timeout(Some(Duration::from_secs(
        if path.strip_prefix("/api").is_some_and(crate::context_path) {
            55
        } else if path.starts_with("/api/run/") {
            20
        } else {
            3
        },
    )))
    .map_err(|e| e.to_string())?;
    write!(
        s,
        "GET {path} HTTP/1.1\r\nHost: {ADDR}\r\nConnection: close\r\n\r\n"
    )
    .map_err(|e| e.to_string())?;
    let mut data = String::new();
    s.take(if matches!(path, "/api/agents" | "/api/status") {
        64_000_000
    } else {
        4_000_000
    })
    .read_to_string(&mut data)
    .map_err(|e| e.to_string())?;
    let (_, body) = data
        .split_once("\r\n\r\n")
        .ok_or("Invalid status response")?;
    Ok(body.to_owned())
}
pub fn read_board(repos: &[String]) -> Result<Board, String> {
    let board: Board = serde_json::from_str(&get("/api/board")?).map_err(|e| e.to_string())?;
    if board.repos != repos || board.jobs.iter().any(|j| !repos.contains(&j.repo)) {
        return Err("Dashboard repositories differ from your selection".into());
    }
    Ok(board)
}
pub fn read_status(summary: bool) -> Result<String, String> {
    let body = get(if summary {
        "/api/summary"
    } else {
        "/api/status"
    })?;
    let value: serde_json::Value = serde_json::from_str(&body).map_err(|e| e.to_string())?;
    if value["schema"] != 1 {
        return Err("STQueue status is unavailable".into());
    }
    Ok(value.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn changes_require_exact_same_origin_json_requests() {
        let s=format!("POST /api/artifacts HTTP/1.1\r\nHost: {ADDR}\r\nOrigin: http://{ADDR}\r\nContent-Type: application/json\r\nX-STQueue: artifacts\r\nContent-Length: 20\r\n\r\n");
        assert_eq!(artifact_post(&s), Some(20));
        let review = s.replace("artifacts", "resolution");
        assert_eq!(local_post(&review, "resolution"), Some(20));
        assert_eq!(
            local_post(&review.replace("Origin:", "Other:"), "resolution"),
            None
        );
        assert_eq!(
            local_post(
                &review.replace("X-STQueue: resolution", "X-STQueue: phone-ai"),
                "resolution"
            ),
            None
        );
        let inspector = s.replace("artifacts", "ai-inspector");
        assert_eq!(local_post(&inspector, "ai-inspector"), Some(20));
        assert_eq!(
            local_post(&inspector.replace("Origin:", "Other:"), "ai-inspector"),
            None
        );
        assert_eq!(
            local_post(
                &inspector.replace("X-STQueue: ai-inspector", "X-STQueue: local-ai"),
                "ai-inspector"
            ),
            None
        );
        let deeper = s.replace("artifacts", "local-ai");
        assert_eq!(local_post(&deeper, "local-ai"), Some(20));
        assert_eq!(
            local_post(&deeper.replace("Origin:", "Other:"), "local-ai"),
            None
        );
        assert_eq!(
            local_post(
                &deeper.replace("X-STQueue: local-ai", "X-STQueue: handoff"),
                "local-ai"
            ),
            None
        );
        let reports = s.replace("artifacts", "pr-reports");
        assert_eq!(local_post(&reports, "pr-reports"), Some(20));
        assert_eq!(
            local_post(
                &reports.replace("X-STQueue: pr-reports", "X-STQueue: other"),
                "pr-reports"
            ),
            None
        );
        let handoff = s.replace("artifacts", "handoff");
        assert_eq!(local_post(&handoff, "handoff"), Some(20));
        assert_eq!(
            local_post(&handoff.replace("Origin:", "Other:"), "handoff"),
            None
        );
        assert_eq!(
            local_post(
                &handoff.replace("X-STQueue: handoff", "X-STQueue: artifacts"),
                "handoff"
            ),
            None
        );
        let tree = s.replace("artifacts", "worktree-actions");
        let repos = s.replace("artifacts", "repositories");
        assert_eq!(local_post(&repos, "repositories"), Some(20));
        assert_eq!(
            local_post(
                &repos
                    .replace("same-origin", "cross-site")
                    .replace("http://127", "http://128"),
                "repositories"
            ),
            None
        );
        assert_eq!(
            local_post(&repos.replace("X-STQueue", "Other"), "repositories"),
            None
        );
        assert_eq!(local_post(&tree, "worktree-actions"), Some(20));
        let scan = s.replace("artifacts", "preflight");
        let review = s.replace("artifacts", "agent-reference");
        assert_eq!(local_post(&review, "agent-reference"), Some(20));
        assert_eq!(
            local_post(&review.replace("Origin:", "Other:"), "agent-reference"),
            None
        );
        assert_eq!(local_post(&review, "worktree-actions"), None);
        assert_eq!(local_post(&scan, "preflight"), Some(20));
        assert_eq!(
            local_post(&scan.replace("Origin:", "Other:"), "preflight"),
            None
        );
        assert_eq!(
            local_post(&scan.replace("20\r\n", "4097\r\n"), "preflight"),
            None
        );
        assert_eq!(artifact_post(&tree), None);
        assert_eq!(local_post(&s, "worktree-actions"), None);
        for bad in [
            s.replace("POST", "GET"),
            s.replace("/api/artifacts", "/api/status"),
            s.replace("http://127.0.0.1", "https://outside.example"),
            s.replace("X-STQueue", "X-Other"),
            s.replace("application/json", "text/plain"),
            s.replace("Host:", "Host: 127.0.0.1:47871\r\nHost:"),
            s.replace("Length: 20", "Length: 8192"),
            s.replace("Length: 20", "Length: 20\r\nTransfer-Encoding: chunked"),
            s.replace("Origin:", "Sec-Fetch-Site: cross-site\r\nOrigin:"),
        ] {
            assert!(artifact_post(&bad).is_none());
            assert!(local_post(
                &bad.replace("artifacts", "worktree-actions"),
                "worktree-actions"
            )
            .is_none())
        }
    }
    #[test]
    fn accepts_only_local_read_requests() {
        let s = format!("GET /api/status HTTP/1.1\r\nHost: {ADDR}\r\n");
        assert_eq!(route(&s), Some("/api/status"));
        for bad in [
            s.replace(ADDR, "somewhere.example"),
            s.replace("GET", "POST"),
            format!("{s}Origin: https://example.org\r\n"),
            format!("{s}Sec-Fetch-Site: cross-site\r\n"),
        ] {
            assert_eq!(route(&bad), None);
        }
    }
}
