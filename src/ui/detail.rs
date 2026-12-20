use super::*;
use crate::inspect::{Detail, Key};
use crossterm::event::KeyCode;
use serde_json::Value;
use std::{
    sync::mpsc::{self, Receiver},
    time::Instant,
};

#[derive(Default)]
pub(crate) struct Inspector {
    pub(super) press: Option<Press>,
    open: Option<Panel>,
}
pub(super) struct Press {
    time: Instant,
    x: usize,
    y: usize,
    target: (Key, u64),
}
struct Panel {
    key: Key,
    job: u64,
    data: Detail,
    offset: usize,
    pending: Option<Receiver<Option<Detail>>>,
    message: String,
}
fn double_click_ms() -> u128 {
    #[cfg(windows)]
    {
        unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime() as u128 }
    }
    #[cfg(not(windows))]
    {
        500
    }
}
impl Ui {
    pub(super) fn command_target(&self) -> Option<crate::commands::Target> {
        if let Some(p) = self.inspector.open.as_ref() {
            return Self::make_target(&p.key, p.job, &p.data);
        }
        let (key, id) = self.target(self.sel)?;
        Self::make_target(&key, id, &key.snapshot(&self.board)?)
    }
    fn make_target(key: &Key, id: u64, d: &Detail) -> Option<crate::commands::Target> {
        let r = &d.run;
        let j = d.jobs.iter().find(|j| j["id"] == id);
        Some(crate::commands::Target {
            repo: key.repo.clone(),
            run: key.id,
            attempt: key.attempt,
            job: id,
            name: r["workflow"].as_str()?.into(),
            branch: r["branch"].as_str()?.into(),
            status: r["result"].as_str()?.into(),
            commit: r["sha"].as_str()?.into(),
            job_name: j.and_then(|v| v["job"].as_str()).unwrap_or_default().into(),
            job_status: j
                .and_then(|v| v["status"].as_str())
                .unwrap_or_default()
                .into(),
        })
    }
    fn target(&self, i: usize) -> Option<(Key, u64)> {
        let row = *self.rows().get(i)?;
        if let Some(f) = row.case {
            return Some((
                Key::new(
                    f.field("repo"),
                    f.info["run_id"].as_u64()?,
                    f.info["attempt"].as_u64()?,
                )?,
                f.info["id"].as_u64()?,
            ));
        }
        let j = row.job.or_else(|| {
            row.runner
                .filter(|r| r.online() && !r.busy)
                .and_then(|r| self.board.previous(r))
        })?;
        Some((
            Key::new(&j.repo, j.run.id, j.run.run_attempt.max(1))?,
            j.data.id,
        ))
    }
    fn open_detail(&mut self, (key, job): (Key, u64)) {
        let Some(data) = key.snapshot(&self.board) else {
            return;
        };
        let pending = if data.incomplete() && self.web_active {
            let (tx, rx) = mpsc::channel();
            let query = key.clone();
            std::thread::spawn(move || {
                let reply = crate::dashboard::get(&query.path())
                    .ok()
                    .and_then(|text| serde_json::from_str::<Detail>(&text).ok())
                    .filter(|d| {
                        d.run["repo"] == query.repo
                            && d.run["id"] == query.id
                            && d.run["attempt"] == query.attempt
                    });
                let _ = tx.send(reply);
            });
            Some(rx)
        } else {
            None
        };
        self.inspector.open = Some(Panel {
            key,
            job,
            data,
            offset: 0,
            pending,
            message: String::new(),
        });
    }
    pub fn inspect_selected(&mut self) {
        if let Some(target) = self.target(self.sel) {
            self.open_detail(target)
        } else if self.tab == 7 {
            self.action('g')
        } else {
            self.info("No workflow run on this row")
        }
    }
    pub fn detail_key(&mut self, k: KeyCode) -> bool {
        self.inspector.press = None;
        let Some(panel) = self.inspector.open.as_mut() else {
            return false;
        };
        let page = self.height.saturating_sub(8) as isize;
        match k {
            KeyCode::Esc | KeyCode::Backspace | KeyCode::Char('i' | 'I' | 'q' | 'Q') => {
                self.inspector.open = None
            }
            KeyCode::Char('g' | 'G') | KeyCode::Enter => {
                panel.message = host::open(&panel.key.url())
            }
            KeyCode::Char('y' | 'Y') => panel.message = host::copy(&panel.key.url(), "Run link"),
            KeyCode::Char('c' | 'C') => {
                if let Some(sha) = panel.data.run["sha"].as_str().filter(|s| {
                    matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
                }) {
                    panel.message = host::copy(sha, "Commit SHA");
                }
            }
            KeyCode::Char('p' | 'P') => {
                if let Some(pr) = panel.data.run["pr"].as_u64() {
                    panel.message =
                        host::open(&format!("https://github.com/{}/pull/{pr}", panel.key.repo))
                }
            }
            KeyCode::Home => panel.offset = 0,
            KeyCode::End => panel.offset = usize::MAX,
            KeyCode::Down | KeyCode::Char('j') => self.shift(1),
            KeyCode::Up | KeyCode::Char('k') => self.shift(-1),
            KeyCode::PageDown => self.shift(page),
            KeyCode::PageUp => self.shift(-page),
            _ => (),
        }
        true
    }
    pub(super) fn detail_click(&mut self, x: usize, y: usize) -> bool {
        let previous = self.inspector.press.take();
        if self.inspector.open.is_some() {
            if y == 0 && x + 14 >= self.width {
                self.detail_key(KeyCode::Esc);
            } else if y == self.height.saturating_sub(1) && (17..32).contains(&x) {
                self.detail_key(KeyCode::Enter);
            }
            return true;
        }
        if self.help || self.width < 64 || self.height < 17 || self.pitch == 0 {
            return false;
        }
        let log = if self.tab == 0 && self.height >= 31 {
            (self.height - 29).min(4)
        } else {
            0
        };
        let start = self.height - 6 - log;
        let target = if (start..self.height - 7).contains(&y) {
            self.board
                .runs
                .iter()
                .filter(|r| self.visible(&r.repo))
                .nth(y - start)
                .and_then(|r| Some((Key::new(&r.repo, r.id, r.attempt)?, 0)))
        } else if (6..6 + self.page * self.pitch).contains(&y) && self.tab < 6 {
            let col = Columns::new(self.width, self.tab);
            let first = (y - 6).is_multiple_of(self.pitch);
            let link = self.tab != 3
                && first
                && (x + 4 >= self.width || (self.tab < 5 && (col.pr..col.branch - 1).contains(&x)));
            if link {
                return false;
            }
            self.target(self.first + (y - 6) / self.pitch)
        } else {
            None
        };
        let Some(target) = target else { return false };
        if previous.is_some_and(|p| {
            p.y == y
                && p.x.abs_diff(x) <= 1
                && p.target == target
                && p.time.elapsed().as_millis() <= double_click_ms()
        }) {
            self.open_detail(target);
            return true;
        }
        self.inspector.press = Some(Press {
            time: Instant::now(),
            x,
            y,
            target,
        });
        false
    }
}
fn color(status: &str) -> Color {
    match status {
        s if failed_status(s) => RED,
        "success" => GREEN,
        "in_progress" => BLUE,
        "skipped" | "completed" => SUB,
        _ => AMBER,
    }
}
fn val<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("—")
}
fn timing(v: &Value) -> String {
    v.as_i64().map(duration).unwrap_or_else(|| "—".into())
}
impl Inspector {
    pub(super) fn scroll(&mut self, n: isize) -> bool {
        let Some(p) = self.open.as_mut() else {
            return false;
        };
        p.offset = p.offset.saturating_add_signed(n);
        true
    }
    pub(super) fn draw(&mut self, s: &mut Screen) -> bool {
        let Some(p) = self.open.as_mut() else {
            return false;
        };
        if let Some(rx) = p.pending.take() {
            match rx.try_recv() {
                Ok(Some(data)) => p.data = data,
                Err(mpsc::TryRecvError::Empty) => p.pending = Some(rx),
                _ => p.message = "Using local data".into(),
            }
        }
        let (w, h) = (s.w, s.h);
        let run = &p.data.run;
        let status = val(run, "result");
        s.bg(0, 1, PICK);
        s.bold(
            1,
            0,
            w - 15,
            &format!(
                "RUN DETAILS    {}   ·   Attempt {}",
                p.key.id, p.key.attempt
            ),
            GREEN,
        );
        s.right(w - 1, 0, 13, "[ Esc Back ]", TEXT);
        s.bg(1, 4, PANE);
        s.bold(
            1,
            1,
            16,
            &status.replace('_', " ").to_uppercase(),
            color(status),
        );
        s.bold(18, 1, w - 29, val(run, "workflow"), TEXT);
        s.right(w - 1, 1, 10, &timing(&run["duration_s"]), GREEN);
        let pr = run["pr"]
            .as_u64()
            .map(|n| format!("  ·  #{n}"))
            .unwrap_or_default();
        s.at(
            1,
            2,
            w - 2,
            &format!(
                "{}  ·  {}{pr}  ·  {}",
                p.key.repo,
                val(run, "event"),
                val(run, "branch")
            ),
            BLUE,
        );
        s.at(
            1,
            3,
            w - 2,
            &format!(
                "{}   {}",
                run["end"]
                    .as_i64()
                    .filter(|&t| t > 0)
                    .map(|t| format!("Ended {}", full_datetime(t)))
                    .unwrap_or_default(),
                val(run, "sha")
            ),
            SUB,
        );
        s.at(
            1,
            4,
            w - 2,
            run["title"]
                .as_str()
                .filter(|t| !t.is_empty())
                .unwrap_or(val(run, "workflow")),
            TEXT,
        );
        let mut jobs: Vec<_> = p.data.jobs.iter().collect();
        jobs.sort_by_key(|j| (j["id"] != p.job, color(val(j, "status")) != RED));
        let mut lines = Vec::new();
        for j in &jobs {
            let st = val(j, "status");
            let runner = j["runner_display"]
                .as_str()
                .or_else(|| j["runner"].as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or(val(j, "pool"));
            let label = format!(
                "{} {}",
                if j["id"] == p.job { "›" } else { " " },
                val(j, "job")
            );
            let width = w.saturating_sub(56);
            let name = fit(&label, width, false);
            let pad = " ".repeat(width - name.width());
            lines.push((
                true,
                color(st),
                format!(
                    "{:<13} {name}{pad}  {:<20} {:>8} {:>8}",
                    fit(st, 13, false),
                    fit(runner, 20, true),
                    timing(&j["wait_s"]),
                    timing(&j["duration_s"])
                ),
            ));
            if let Some(step) = j["step"]
                .as_str()
                .filter(|_| color(st) == RED || st == "in_progress")
            {
                lines.push((
                    false,
                    color(st),
                    format!(
                        "  {} · {step}",
                        if color(st) == RED {
                            "Failed step"
                        } else {
                            "Running"
                        }
                    ),
                ));
            }
            for (name, key) in [("9B", "quick"), ("27B", "deep")] {
                if let Some(why) = j["ai"][key]["why"].as_str() {
                    lines.push((false, BLUE, format!("  Local {name} · {why}")));
                    lines.push((
                        false,
                        TEXT,
                        format!("  Check · {}", val(&j["ai"][key], "check")),
                    ));
                }
            }
            let diag = &j["diagnosis"];
            for field in ["title", "evidence", "next"] {
                if let Some(txt) = diag[field].as_str().filter(|v| !v.is_empty()) {
                    lines.push((
                        false,
                        match field {
                            "title" => RED,
                            "next" => BLUE,
                            _ => TEXT,
                        },
                        format!("  {txt}"),
                    ));
                }
            }
            if let Some(steps) = j["steps"].as_array().filter(|a| !a.is_empty()) {
                for (i, step) in steps.iter().enumerate() {
                    let state = step["conclusion"].as_str().unwrap_or(val(step, "status"));
                    let c = if state == "success" {
                        SUB
                    } else {
                        color(state)
                    };
                    lines.push((
                        false,
                        c,
                        format!("  {:>2}  {:<13} {}", i + 1, state, val(step, "name")),
                    ));
                }
            } else if color(st) != RED && st != "in_progress" {
                lines.push((false, SUB, format!("      {}", val(j, "step"))))
            }
        }
        if lines.is_empty() {
            lines.push((
                false,
                SUB,
                if p.pending.is_some() {
                    "Loading jobs…"
                } else {
                    "No jobs available here. G opens the run on GitHub."
                }
                .into(),
            ))
        }
        s.at(1, 5, 13, "STATUS", SUB);
        s.at(16, 5, w - 52, &format!("{} JOBS", jobs.len()), SUB);
        s.at(w - 34, 5, 33, "RUNNER              WAIT      RUN", SUB);
        let cap = h - 8;
        p.offset = p.offset.min(lines.len().saturating_sub(cap));
        for (i, (bold, c, text)) in lines.iter().skip(p.offset).take(cap).enumerate() {
            if *c == RED {
                s.bg(6 + i, 1, BAD);
                s.bold(0, 6 + i, 1, "▌", RED);
            } else if *bold {
                s.bg(6 + i, 1, PANE)
            }
            s.write(1, 6 + i, w - 2, text, *c, *bold || *c == RED);
        }
        s.at(
            1,
            h - 2,
            w - 17,
            if p.pending.is_some() {
                "Loading job details…"
            } else if !p.message.is_empty() {
                &p.message
            } else {
                &p.data.source
            },
            SUB,
        );
        s.right(
            w - 1,
            h - 2,
            16,
            &format!(
                "{}–{} / {}",
                p.offset + 1,
                (p.offset + cap).min(lines.len()),
                lines.len()
            ),
            SUB,
        );
        s.bg(h - 1, 1, PANE);
        s.at(
            1,
            h - 1,
            w - 2,
            "Ctrl+K commands  G GitHub run ↗  ↑↓ scroll  Esc back  C SHA  Y link  P PR",
            GREEN,
        );
        true
    }
}

#[cfg(test)]
#[test]
fn independent_presses_never_open_a_different_job() {
    let mut ui = Ui::default();
    ui.receive(crate::tests::board());
    ui.change(2);
    ui.render(&mut Buffer::empty(Rect::new(0, 0, 120, 34)));
    ui.click(1, 6);
    ui.inspector.press.as_mut().unwrap().time -= std::time::Duration::from_secs(10);
    ui.click(1, 6);
    assert!(ui.inspector.open.is_none());
    ui.click(1, 7);
    assert!(ui.inspector.open.is_none());
    ui.click(1, 7);
    assert_eq!(ui.inspector.open.as_ref().unwrap().job, 180);
}
