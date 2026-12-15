use super::*;
use crate::{
    commands::{workflows, Action, Dispatch, Request, Result, Review, Target, Workflow},
    github::Client,
    worktrees,
};
use crossterm::event::{KeyCode as K, KeyEvent, KeyModifiers as Mod};
use std::sync::mpsc::{self, Receiver};
mod trees;

#[derive(Clone, Copy)]
enum Cmd {
    Run,
    Inspect,
    Job(Action),
    Link,
    SelectRepo,
}
enum Stage {
    Menu,
    Repos,
    Flows(Vec<Workflow>),
    Branch(Workflow),
    Fields(Dispatch),
    Review(Review),
    Worktrees,
    Busy(&'static str, bool),
    Done(String, bool),
}
pub(crate) struct Palette {
    trees: trees::TreeView,
    watch: worktrees::Watch,
    api: Client,
    repos: Vec<String>,
    repo: String,
    target: Option<Target>,
    stage: Stage,
    rx: Option<Receiver<Result<Stage>>>,
    typed: String,
    selected: usize,
    first: usize,
    limit: usize,
    count: usize,
    notice: String,
}
impl Ui {
    fn watch_repo(&self) -> Option<&str> {
        if self.repo == 0 && self.configured.len() != 1 {
            return None;
        }
        let repo = self
            .board
            .repos
            .get(self.repo.saturating_sub(1))
            .or(self.configured.first())?;
        self.configured.contains(repo).then_some(repo.as_str())
    }
    pub(crate) fn tick_worktrees(&self) {
        if let Some(p) = &self.palette {
            if matches!(p.stage, Stage::Worktrees) {
                self.watch.refresh(&self.client, &p.repo, false);
                return;
            }
        }
        if let Some(r) = self.watch_repo() {
            if worktrees::default_root(r).is_some() {
                self.watch.refresh(&self.client, r, false);
            }
        }
    }
    pub(super) fn worktree_badge(&self, t: i64) -> Option<(String, Color)> {
        let (running, r) = self.watch.state(self.watch_repo()?);
        let Some(r) = r else {
            return running.then(|| ("F3 Scanning…".into(), SUB));
        };
        let count = |level: &str| r.flags.iter().filter(|f| f.level == level).count();
        let partial = !r.warnings.is_empty() || t - r.checked > 360;
        let (mut text, color) = if count("conflict") > 0 {
            (format!("F3 {} conflict", count("conflict")), RED)
        } else if partial {
            ("F3 Check scan".into(), AMBER)
        } else if count("review") > 0 {
            (format!("F3 {} review", count("review")), AMBER)
        } else {
            (format!("F3 {} overlap", count("overlap")), BLUE)
        };
        if running {
            text.push('…')
        }
        Some((text, color))
    }
    fn open_worktrees(&mut self) {
        let repo = self.watch_repo().map(str::to_owned);
        self.launch_commands();
        if let Some(p) = self.palette.as_mut() {
            if let Some(repo) = repo {
                p.repo = repo;
            }
            p.inspect();
        }
    }
    fn launch_commands(&mut self) {
        self.help = false;
        self.inspector.press = None;
        let t = self
            .command_target()
            .filter(|t| self.configured.contains(&t.repo));
        let repo = t
            .as_ref()
            .map(|t| &t.repo)
            .or_else(|| self.configured.get(self.repo.saturating_sub(1)))
            .or(self.configured.first())
            .cloned()
            .unwrap_or_default();
        self.palette = Some(Palette {
            trees: Default::default(),
            watch: self.watch.clone(),
            api: self.client.clone(),
            repos: self.configured.clone(),
            repo,
            target: t,
            stage: Stage::Menu,
            rx: None,
            typed: String::new(),
            selected: 0,
            first: 0,
            count: 0,
            limit: 1,
            notice: String::new(),
        })
    }
    pub fn command_key(&mut self, key: KeyEvent) -> bool {
        let hot = key.code == K::F(2)
            || (key.modifiers.contains(Mod::CONTROL) && matches!(key.code, K::Char('k' | 'K')));
        if let Some(p) = self.palette.as_mut() {
            if !p.handle(key, hot) {
                self.palette = None
            }
            return true;
        }
        if key.code == K::F(3) {
            self.open_worktrees();
            return true;
        }
        if hot {
            self.launch_commands()
        }
        hot
    }
    pub(super) fn command_click(&mut self, x: usize, y: usize) -> bool {
        let footer = self.height.saturating_sub(1);
        if let Some(p) = self.palette.as_mut() {
            if y == 0 && x + 14 >= self.width {
                if !p.handle(KeyEvent::from(K::Esc), false) {
                    self.palette = None
                }
            } else if matches!(p.stage, Stage::Worktrees) && (p.trees.expanded || y == 2) {
                if y == 2 {
                    p.tree_tab((x * 4 / self.width.max(1)).min(3));
                }
            } else if (6..6 + p.limit).contains(&y) && p.first + y - 6 < p.count {
                p.selected = p.first + y - 6;
                if matches!(p.stage, Stage::Menu | Stage::Repos | Stage::Flows(_)) {
                    p.enter()
                } else if matches!(p.stage, Stage::Fields(_)) {
                    if p.selected + 1 == p.count {
                        p.enter()
                    } else {
                        p.cycle(1)
                    }
                }
            } else if y == footer && x <= 16 && !matches!(p.stage, Stage::Review(_)) {
                p.enter()
            }
            return true;
        }
        if y == 2 && !self.help && self.height >= 17 && self.width >= 64 {
            let start = 2 + TABS.iter().map(|n| tab_width(self.width, n)).sum::<usize>();
            if self.worktree_badge(now()).is_some_and(|(label, _)| {
                self.width > start + label.len() + 1 && (start..start + label.len()).contains(&x)
            }) {
                self.open_worktrees();
                return true;
            }
        }
        if y == footer && x < 16 && !self.help && self.height >= 17 {
            self.launch_commands();
            return true;
        }
        false
    }
}
fn wrap(out: &mut Vec<(Color, String)>, color: Color, line: &str, width: usize) {
    let line = safe(line);
    let mut piece = String::new();
    let mut len = 0;
    for ch in line.chars() {
        let n = ch.width().unwrap_or(0);
        if len + n > width {
            out.push((color, std::mem::take(&mut piece)));
            len = 0;
        }
        piece.push(ch);
        len += n;
    }
    out.push((color, piece))
}
impl Palette {
    fn inspect(&mut self) {
        self.trees = Default::default();
        self.change(Stage::Worktrees);
        self.watch.refresh(&self.api, &self.repo, false);
    }
    fn menu(&self) -> Vec<(Cmd, &'static str, Color)> {
        let mut list = vec![
            (Cmd::Run, "Run workflow on a branch", GREEN),
            (
                Cmd::Inspect,
                "Worktrees · PR overlap and intent conflicts",
                BLUE,
            ),
        ];
        if self.repos.len() > 1 {
            list.push((Cmd::SelectRepo, "Switch repository", BLUE))
        }
        if let Some(t) = &self.target {
            for a in [
                Action::RetryFailed,
                Action::RetryJob,
                Action::RetryAll,
                Action::Cancel,
            ] {
                if a.eligible(t) {
                    list.push((
                        Cmd::Job(a),
                        a.title(),
                        if a == Action::Cancel { RED } else { TEXT },
                    ))
                }
            }
            list.push((Cmd::Link, "Open this attempt on GitHub", BLUE))
        }
        list.retain(|(_, s, _)| self.matches(s));
        list
    }
    fn matches(&self, s: &str) -> bool {
        let name = s.to_lowercase();
        self.typed
            .to_lowercase()
            .split_whitespace()
            .all(|w| name.contains(w))
    }
    fn change(&mut self, s: Stage) {
        self.stage = s;
        self.rx = None;
        self.typed.clear();
        self.notice.clear();
        self.first = 0;
        self.selected = 0;
        self.count = 0;
    }
    fn background(
        &mut self,
        label: &'static str,
        writing: bool,
        f: impl FnOnce(Client, Vec<String>, String) -> Result<Stage> + Send + 'static,
    ) {
        let api = self.api.clone();
        let repos = self.repos.clone();
        let repo = self.repo.clone();
        let (tx, rx) = mpsc::channel();
        self.change(Stage::Busy(label, writing));
        self.rx = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(f(api, repos, repo));
        });
    }
    fn poll(&mut self) {
        if let Some(rx) = &self.rx {
            match rx.try_recv() {
                Ok(Ok(s)) => self.change(s),
                Ok(Err(err)) => self.change(Stage::Done(err, false)),
                Err(mpsc::TryRecvError::Empty) => (),
                _ => self.change(Stage::Done(
                    "Worker stopped. Check GitHub before retrying.".into(),
                    false,
                )),
            }
        }
    }
    fn review(&mut self, request: Request) {
        self.background(
            "Checking GitHub before review…",
            false,
            move |api, repos, _| Review::prepare(request, &api, &repos).map(Stage::Review),
        )
    }
    fn flows(&self, flows: &[Workflow]) -> Vec<Workflow> {
        flows
            .iter()
            .filter(|f| self.matches(&format!("{} {}", f.name, f.path)))
            .cloned()
            .collect()
    }
    fn enter(&mut self) {
        match &self.stage {
            Stage::Menu => match self.menu().get(self.selected).map(|v| v.0) {
                Some(Cmd::Run) => {
                    self.background("Loading active workflows…", false, |api, repos, repo| {
                        workflows(&api, &repos, &repo).map(Stage::Flows)
                    })
                }
                Some(Cmd::SelectRepo) => self.change(Stage::Repos),
                Some(Cmd::Inspect) => self.inspect(),
                Some(Cmd::Job(a)) => {
                    if let Some(t) = self.target.clone() {
                        self.review(Request::Existing(a, t))
                    }
                }
                Some(Cmd::Link) => {
                    if let Some(t) = &self.target {
                        self.notice = host::open(&format!(
                            "https://github.com/{}/actions/runs/{}/attempts/{}",
                            t.repo, t.run, t.attempt
                        ))
                    }
                }
                None => (),
            },
            Stage::Repos => {
                if let Some(repo) = self
                    .repos
                    .iter()
                    .filter(|r| self.matches(r))
                    .nth(self.selected)
                    .cloned()
                {
                    if self.repo != repo {
                        self.target = None
                    }
                    self.repo = repo;
                    self.change(Stage::Menu)
                }
            }
            Stage::Flows(list) => {
                if let Some(f) = self.flows(list).get(self.selected).cloned() {
                    self.change(Stage::Branch(f));
                    self.typed = self
                        .target
                        .as_ref()
                        .filter(|t| !t.branch.starts_with('('))
                        .map(|t| t.branch.clone())
                        .unwrap_or_default();
                }
            }
            Stage::Branch(f) => {
                let branch = self.typed.trim().to_owned();
                let f = f.clone();
                self.background(
                    "Loading trigger and inputs from the branch…",
                    false,
                    move |api, repos, repo| {
                        Dispatch::load(&api, &repos, repo, f, branch).map(Stage::Fields)
                    },
                )
            }
            Stage::Fields(d) => {
                if self.selected < d.fields.len() {
                    self.selected += 1;
                    return;
                }
                if let Err(e) = d.validate() {
                    self.notice = e;
                    return;
                }
                self.review(Request::Start(d.clone()))
            }
            Stage::Review(r) => {
                if self.typed != r.request.word() {
                    self.notice =
                        format!("Type {} to confirm, or Esc to discard.", r.request.word());
                    return;
                }
                let Stage::Review(review) = std::mem::replace(&mut self.stage, Stage::Menu) else {
                    return;
                };
                let word = self.typed.clone();
                self.background(
                    "Rechecking the target and sending one request…",
                    true,
                    move |api, repos, _| {
                        review
                            .confirm(&api, &repos, &word)
                            .map(|s| Stage::Done(s, true))
                    },
                )
            }
            Stage::Done(..) | Stage::Worktrees => self.change(Stage::Menu),
            Stage::Busy(..) => (),
        }
    }
    fn edit(&mut self, text: &str, remove: bool, clear: bool) {
        if safe(text) != text {
            return;
        }
        let mut text = text.to_owned();
        let input = match &mut self.stage {
            Stage::Fields(d) => {
                if let Some(f) = d
                    .fields
                    .get_mut(self.selected)
                    .filter(|f| f.choices.is_empty())
                {
                    &mut f.value
                } else {
                    return;
                }
            }
            Stage::Menu | Stage::Repos | Stage::Flows(_) => {
                self.selected = 0;
                &mut self.typed
            }
            Stage::Branch(_) => &mut self.typed,
            Stage::Review(_) => {
                text.make_ascii_uppercase();
                &mut self.typed
            }
            _ => return,
        };
        self.notice.clear();
        if clear {
            input.clear()
        } else if remove {
            input.pop();
        } else if input.len() + text.len() <= 1024 {
            input.push_str(&text)
        }
    }
    fn cycle(&mut self, delta: isize) {
        if let Stage::Fields(d) = &mut self.stage {
            if let Some(f) = d.fields.get_mut(self.selected) {
                if let Some(pos) = f.choices.iter().position(|v| v == &f.value) {
                    let index = (pos as isize + delta).rem_euclid(f.choices.len() as isize);
                    f.value = f.choices[index as usize].clone();
                }
            }
        }
    }
    pub(super) fn shift(&mut self, n: isize) {
        if matches!(self.stage, Stage::Worktrees) && self.trees.expanded {
            self.trees.offset = self
                .trees
                .offset
                .saturating_add_signed(n)
                .min(self.trees.max);
            return;
        }
        self.selected = self
            .selected
            .saturating_add_signed(n)
            .min(self.count.saturating_sub(1));
    }
    fn handle(&mut self, key: KeyEvent, hot: bool) -> bool {
        if matches!(self.stage, Stage::Worktrees) && self.tree_input(key.code) {
            return true;
        }
        if matches!(self.stage, Stage::Busy(_, true)) {
            return true;
        }
        if hot {
            return false;
        }
        if key.modifiers.contains(Mod::CONTROL) {
            if matches!(key.code, K::Char('u' | 'U')) {
                self.edit("", false, true)
            }
            #[cfg(windows)]
            if matches!(key.code, K::Char('v' | 'V'))
                && matches!(self.stage, Stage::Fields(_) | Stage::Branch(_))
            {
                if let Some(line) = crate::native::paste_line() {
                    self.edit(line.trim_end_matches(['\r', '\n']), false, false)
                }
            }
            return true;
        }
        match key.code {
            K::Esc => {
                if matches!(self.stage, Stage::Menu | Stage::Done(..)) {
                    return false;
                } else {
                    self.change(Stage::Menu)
                }
            }
            K::Down | K::Tab => self.shift(1),
            K::Up | K::BackTab => self.shift(-1),
            K::PageUp => self.shift(-(self.limit as isize)),
            K::PageDown => self.shift(self.limit as isize),
            K::Home => self.selected = 0,
            K::End => self.shift(isize::MAX),
            K::Right => self.cycle(1),
            K::Left => self.cycle(-1),
            K::Enter => self.enter(),
            K::Char('t' | 'T') if matches!(self.stage, Stage::Worktrees) => {
                self.notice = host::open("http://127.0.0.1:47871/worktrees")
            }
            K::Char(k @ ('g' | 'G' | 'l' | 'L')) if matches!(self.stage, Stage::Worktrees) => {
                let kind = if matches!(k, 'g' | 'G') {
                    "graph"
                } else {
                    "review"
                };
                if let Some(i) = self.repos.iter().position(|repo| repo == &self.repo) {
                    self.notice =
                        host::open(&format!("http://127.0.0.1:47871/worktrees#{kind}/{i}"))
                }
            }
            K::Char('v' | 'V') if matches!(self.stage, Stage::Worktrees) => {
                self.notice = host::open("http://127.0.0.1:47871/conflicts")
            }
            K::Char('x' | 'X') if matches!(self.stage, Stage::Worktrees) => {
                if let Some(report) = self.watch.state(&self.repo).1 {
                    self.notice = host::copy(&report.handoff(), "Agent handoff");
                }
            }
            K::Char('r' | 'R') if matches!(self.stage, Stage::Worktrees) => {
                self.watch.refresh(&self.api, &self.repo, true);
            }
            K::F(3) if matches!(self.stage, Stage::Worktrees) => return false,
            K::Backspace => self.edit("", true, false),
            K::Char(' ') if matches!(&self.stage,Stage::Fields(d) if d.fields.get(self.selected).is_some_and(|f|!f.choices.is_empty())) => {
                self.cycle(1)
            }
            K::Char(c) if !c.is_control() => self.edit(&c.to_string(), false, false),
            _ => (),
        }
        true
    }
    pub(super) fn draw(&mut self, s: &mut Screen) {
        self.poll();
        if matches!(self.stage, Stage::Worktrees) {
            self.draw_trees(s);
            return;
        }
        let (w, h) = (s.w, s.h);
        let width = w - 6;
        self.limit = h - 10;
        let mut rows: Vec<(Color, String)> = vec![];
        let mut hint = "Enter select   ↑↓ move   Type to filter   Esc back";
        let mut description = "".to_owned();
        let mut input = format!("Search   {}▏", fit(&self.typed, width - 12, true));
        let mut tint = GREEN;
        let mut selectable = true;
        let title = match &self.stage {
            Stage::Menu => {
                if let Some(t) = &self.target {
                    description = format!(
                        "{}  ·  {}  ·  {}  ·  {}",
                        t.name, t.branch, t.job_name, t.status
                    );
                }
                rows = self
                    .menu()
                    .into_iter()
                    .map(|(_, name, c)| (c, name.to_owned()))
                    .collect();
                "COMMANDS"
            }
            Stage::Repos => {
                rows = self
                    .repos
                    .iter()
                    .filter(|r| self.matches(r))
                    .map(|r| (BLUE, r.clone()))
                    .collect();
                "REPOSITORY"
            }
            Stage::Flows(list) => {
                description =
                    "Choose a workflow. STQ checks for a manual trigger on the next screen.".into();
                rows = self
                    .flows(list)
                    .iter()
                    .map(|v| (TEXT, format!("{}   ·   {}", v.name, v.path)))
                    .collect();
                "WORKFLOW"
            }
            Stage::Branch(f) => {
                description = f.name.clone();
                input = format!("Branch   {}▏", fit(&self.typed, width - 12, true));
                hint = "Enter load inputs   Ctrl+U clear   Ctrl+V paste   Esc back";
                rows.push((
                    SUB,
                    "Branch names are case-sensitive. Review the resolved SHA before starting."
                        .into(),
                ));
                selectable = false;
                "TARGET BRANCH"
            }
            Stage::Fields(d) => {
                description = format!("{}  ·  {}  ·  {}", d.workflow.name, d.branch, d.commit);
                input = "* Required    ◀ ▶ Choices    Omit secrets. Inputs are visible.".into();
                for (i, f) in d.fields.iter().enumerate() {
                    let choice = !f.choices.is_empty();
                    let label = format!(
                        "{} {:<25}  ",
                        if f.required { "*" } else { " " },
                        fit(&f.name, 25, false)
                    );
                    let v = fit(&f.value, width - 32, true);
                    rows.push((
                        if f.required && v.is_empty() {
                            AMBER
                        } else {
                            TEXT
                        },
                        format!(
                            "{label}{}{}{}",
                            if choice { "◀ " } else { "" },
                            v,
                            if choice {
                                " ▶"
                            } else if i == self.selected {
                                "▏"
                            } else {
                                ""
                            }
                        ),
                    ));
                }
                rows.push((GREEN, "Review dispatch  →".into()));
                hint = "Enter next   ↑↓ field   ←→ change   Ctrl+U clear   Esc back";
                "INPUTS"
            }
            Stage::Review(r) => {
                selectable = false;
                tint = AMBER;
                description = format!(
                    "{}  ·  Confirm only after checking this target",
                    r.request.title()
                );
                input = format!(
                    "Type {}   {}▏",
                    r.request.word(),
                    fit(&self.typed, 16, true)
                );
                hint = "Enter confirm once   ↑↓ review   Esc discard";
                let mut line = |c, s: &str| wrap(&mut rows, c, s, width);
                match &r.request {
                    Request::Existing(a, t) => {
                        line(
                            TEXT,
                            &format!("{}   ·   Run {}   ·   Attempt {}", t.name, t.run, t.attempt),
                        );
                        line(BLUE, &format!("{}   ·   {}", t.branch, t.commit));
                        match a {
                            Action::Cancel => line(
                                RED,
                                "Cancel the entire workflow, including other running jobs.",
                            ),
                            Action::RetryJob => line(
                                AMBER,
                                &format!("Job {} · {} and dependent jobs", t.job, t.job_name),
                            ),
                            Action::RetryAll => {
                                line(AMBER, "All jobs can run again, including successful jobs.")
                            }
                            Action::RetryFailed => {
                                line(AMBER, "Retry failed jobs and their dependents.")
                            }
                        }
                    }
                    Request::Start(d) => {
                        line(
                            TEXT,
                            &format!("{}  ·  {}", d.workflow.name, d.workflow.path),
                        );
                        line(BLUE, &format!("{}  ·  {}", d.branch, d.commit));
                        for f in &d.fields {
                            line(
                                TEXT,
                                &format!(
                                    "{} = {}",
                                    f.name,
                                    if f.value.is_empty() {
                                        "(omitted)"
                                    } else {
                                        &f.value
                                    }
                                ),
                            );
                        }
                    }
                }
                if !matches!(r.request, Request::Existing(Action::Cancel, _)) {
                    line(AMBER,"This can spend Actions budget or trigger publishing or deployments. Review permissions and inputs.");
                }
                "REVIEW"
            }
            Stage::Worktrees => unreachable!("Worktrees use their own layout"),
            Stage::Busy(msg, write) => {
                selectable = false;
                input = msg.to_string();
                hint = if *write {
                    "Waiting for GitHub · do not submit again"
                } else {
                    "Esc back"
                };
                "WORKING"
            }
            Stage::Done(msg, ok) => {
                selectable = false;
                tint = if *ok { GREEN } else { RED };
                input = if *ok {
                    "Request accepted. Watch the next board refresh."
                } else {
                    "Check the message below."
                }
                .into();
                wrap(&mut rows, tint, msg, width);
                hint = "Enter commands   Esc close";
                if *ok {
                    "SUBMITTED"
                } else {
                    "UNAVAILABLE"
                }
            }
        };
        self.count = rows.len();
        self.selected = self.selected.min(self.count.saturating_sub(1));
        self.first = if selectable {
            self.selected / self.limit * self.limit
        } else {
            self.selected.min(self.count.saturating_sub(self.limit))
        };
        s.bg(0, 1, if tint == RED { BAD } else { PICK });
        s.bold(1, 0, w - 16, &format!("STQ   /   {title}"), tint);
        s.right(w - 1, 0, 13, "[ Esc Back ]", TEXT);
        s.bold(
            2,
            1,
            w - 4,
            &format!(
                "{}    {}",
                self.repo,
                self.target
                    .as_ref()
                    .filter(|_| !matches!(self.stage, Stage::Worktrees))
                    .map(|t| format!("Run {} · Attempt {}", t.run, t.attempt))
                    .unwrap_or_default()
            ),
            BLUE,
        );
        s.at(2, 2, w - 4, &description, SUB);
        s.bg(4, 1, PANE);
        s.bold(2, 4, w - 4, &input, tint);
        if rows.is_empty() && selectable {
            s.at(2, 6, w - 4, "No matches. Ctrl+U clears the search.", SUB)
        }
        for (i, (c, line)) in rows.iter().enumerate().skip(self.first).take(self.limit) {
            let y = 6 + i - self.first;
            let pick = selectable && i == self.selected;
            if pick {
                s.bg(y, 1, if *c == RED { FAIL_PICK } else { PICK });
                s.bold(1, y, 1, "›", *c)
            }
            s.write(3, y, width, line, *c, pick)
        }
        if self.count > self.limit {
            s.right(
                w - 2,
                h - 4,
                20,
                &format!(
                    "{}–{} / {}",
                    self.first + 1,
                    (self.first + self.limit).min(self.count),
                    self.count
                ),
                SUB,
            )
        }
        if !self.notice.is_empty() {
            s.bold(2, h - 3, w - 4, &self.notice, AMBER)
        } else if let Stage::Fields(d) = &self.stage {
            if let Some(f) = d.fields.get(self.selected) {
                wrap_hint(
                    s,
                    h - 3,
                    &format!("{}   {}   {}", f.name, f.kind, f.description),
                )
            }
        }
        s.bg(h - 1, 1, PANE);
        s.at(1, h - 1, w - 2, hint, GREEN)
    }
}
fn wrap_hint(s: &mut Screen, y: usize, text: &str) {
    let width = s.w - 4;
    let mut lines = vec![];
    wrap(&mut lines, SUB, text, width);
    for (i, (_, part)) in lines.iter().take(2).enumerate() {
        s.at(2, y + i, width, part, SUB)
    }
}
