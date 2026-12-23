use crate::{
    host::{self, Host},
    model::*,
};
use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Modifier, Style},
};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};
mod board;
mod detail;
mod palette;
#[cfg(windows)]
pub(crate) use board::Headline;

// The palette of src/theme.css. Amber marks what you can act on, including the
// selection. Green, yellow and red only report results.
const BG: Color = Color::Rgb(0, 0, 0);
const PANE: Color = Color::Rgb(26, 20, 7);
const BAR: Color = Color::Rgb(19, 48, 122);
const TEXT: Color = Color::Rgb(244, 239, 226);
const SUB: Color = Color::Rgb(181, 154, 98);
const AMBER: Color = Color::Rgb(255, 178, 36);
const GREEN: Color = Color::Rgb(92, 240, 138);
const YELLOW: Color = Color::Rgb(255, 226, 122);
const RED: Color = Color::Rgb(255, 107, 94);
/// The empty part of a meter on a selected row.
const SPENT: Color = Color::Rgb(196, 134, 20);
const DIM: Color = Color::Rgb(43, 35, 19);
const WARN: Color = Color::Rgb(33, 26, 5);
const BAD: Color = Color::Rgb(42, 15, 12);
/// The opening screen. It is last here and first on the tab line.
pub const BOARD: usize = 8;
pub const TABS: [&str; 9] = [
    "Runners",
    "Waiting",
    "History",
    "Health",
    "GitHub",
    "Diagnose",
    "Doctor",
    "Artifacts",
    "Board",
];
/// Tabs in the order they are drawn.
fn tab_order() -> impl Iterator<Item = (usize, &'static str)> {
    std::iter::once(BOARD).chain(0..BOARD).map(|i| (i, TABS[i]))
}
fn tab_width(w: usize, name: &str) -> usize {
    if w < 108 {
        (w - 1) / TABS.len()
    } else {
        name.len() + 5
    }
}
fn size(n: u64) -> String {
    if n >= 1 << 30 {
        format!("{:.2} GiB", n as f64 / 1073741824.)
    } else if n >= 1 << 20 {
        format!("{:.1} MiB", n as f64 / 1048576.)
    } else if n > 0 {
        format!("{:.1} KiB", n as f64 / 1024.)
    } else {
        "0 B".into()
    }
}

pub fn fit(s: &str, limit: usize, tail: bool) -> String {
    let s = safe(s);
    if s.width() <= limit {
        return s;
    }
    if limit == 0 {
        return String::new();
    }
    let mut used = 1;
    let mut keep = |c: &char| {
        used += c.width().unwrap_or(0);
        used <= limit
    };
    if tail {
        let mut v: Vec<_> = s.chars().rev().take_while(&mut keep).collect();
        v.reverse();
        format!("…{}", v.into_iter().collect::<String>())
    } else {
        format!("{}…", s.chars().take_while(keep).collect::<String>())
    }
}
struct Screen<'a> {
    buf: &'a mut Buffer,
    w: usize,
    h: usize,
}
impl Screen<'_> {
    fn write(&mut self, x: usize, y: usize, n: usize, s: &str, color: Color, bold: bool) {
        if x >= self.w || y >= self.h {
            return;
        }
        let text = fit(s, n.min(self.w - x), false);
        let mut style = Style::default().fg(color);
        if bold {
            style = style.add_modifier(Modifier::BOLD)
        }
        self.buf
            .set_stringn(x as u16, y as u16, text, n.min(self.w - x), style);
    }
    fn at(&mut self, x: usize, y: usize, n: usize, s: &str, c: Color) {
        self.write(x, y, n, s, c, false)
    }
    fn bold(&mut self, x: usize, y: usize, n: usize, s: &str, c: Color) {
        self.write(x, y, n, s, c, true)
    }
    fn right(&mut self, end: usize, y: usize, n: usize, s: &str, c: Color) {
        let t = fit(s, n, false);
        self.at(end.saturating_sub(t.width()), y, n, &t, c)
    }
    fn bg(&mut self, y: usize, n: usize, c: Color) {
        if y < self.h {
            self.buf.set_style(
                Rect::new(0, y as u16, self.w as u16, n.min(self.h - y) as u16),
                Style::default().bg(c).fg(TEXT),
            );
        }
    }
    fn bar(&mut self, x: usize, y: usize, len: usize, percent: u16, c: Color) {
        let count = (len * percent as usize + 50) / 100;
        self.at(x, y, count, &"▰".repeat(count), c);
        self.at(x + count, y, len - count, &"▱".repeat(len - count), DIM);
    }
    fn fill(&mut self, x: usize, y: usize, n: usize, c: Color) {
        if x < self.w && y < self.h {
            let area = Rect::new(x as u16, y as u16, n.min(self.w - x) as u16, 1);
            self.buf.set_style(area, Style::default().bg(c));
        }
    }
    /// A blue heading, as on every pane of the web app.
    fn heading(&mut self, y: usize) {
        self.bg(y, 1, BAR)
    }
    /// Mark finished cells as the selection. A red edge survives so a failure still shows.
    fn pick(&mut self, x: usize, y: usize, n: usize, lines: usize) {
        for y in y..(y + lines).min(self.h) {
            for x in x..(x + n).min(self.w) {
                let cell = &mut self.buf[(x as u16, y as u16)];
                if cell.symbol() == "▱" {
                    cell.fg = SPENT
                } else if x > 0 || cell.fg != RED {
                    cell.fg = BG;
                }
                cell.bg = AMBER;
            }
        }
    }
}
#[derive(Clone, Copy)]
struct Row<'a> {
    runner: Option<&'a Runner>,
    job: Option<&'a Job>,
    case: Option<&'a crate::diagnostics::Failure>,
    check: Option<usize>,
}
impl Row<'_> {
    fn id(&self) -> String {
        if let Some(f) = self.case {
            format!("failure {} {}", f.field("repo"), f.info["id"])
        } else if let Some(index) = self.check {
            format!("check {index}")
        } else if let Some(r) = self.runner {
            format!("{} {}", r.repo, r.name)
        } else if let Some(j) = self.job {
            format!("{} {}", j.repo, j.data.id)
        } else {
            String::new()
        }
    }
}
#[derive(Default)]
pub struct Ui {
    pub(crate) watch: crate::worktrees::Watch,
    pub(crate) palette: Option<palette::Palette>,
    pub(crate) configured: Vec<String>,
    pub(crate) client: crate::github::Client,
    pub(crate) inspector: detail::Inspector,
    pub board: Board,
    pub host: Host,
    pub tab: usize,
    pub sel: usize,
    pub help: bool,
    pub fail_only: bool,
    pub syncing: bool,
    pub web_active: bool,
    pub message: String,
    pub until: i64,
    pub page: usize,
    pub first: usize,
    pub pitch: usize,
    pub width: usize,
    pub height: usize,
    pub repo: usize,
    /// The desktop window draws the Board's headline at double size.
    pub large: bool,
    pub headline: Option<board::Headline>,
    pub(crate) picked: String,
    pub(crate) hits: Vec<board::Hit>,
}
impl Ui {
    fn visible(&self, repo: &str) -> bool {
        self.repo == 0
            || self
                .board
                .repos
                .get(self.repo - 1)
                .is_some_and(|r| r == repo)
    }
    fn rows(&self) -> Vec<Row<'_>> {
        let b = &self.board;
        if self.tab == BOARD {
            return self.problem_rows();
        }
        if self.tab == 7 {
            return b
                .artifacts
                .groups
                .iter()
                .enumerate()
                .filter(|(_, g)| self.visible(&g.repo))
                .map(|(i, _)| Row {
                    runner: None,
                    job: None,
                    case: None,
                    check: Some(i),
                })
                .collect();
        }
        if self.tab == 5 {
            return b
                .diagnostics
                .failures
                .iter()
                .filter(|f| self.visible(f.field("repo")))
                .map(|f| Row {
                    runner: None,
                    job: None,
                    case: Some(f),
                    check: None,
                })
                .collect();
        }
        if self.tab == 6 {
            return (0..b.diagnostics.doctor.len())
                .map(|i| Row {
                    runner: None,
                    job: None,
                    case: None,
                    check: Some(i),
                })
                .collect();
        }
        if self.tab == 0 || self.tab == 3 {
            return b
                .runners
                .iter()
                .filter(|r| self.visible(&r.repo))
                .map(|r| Row {
                    case: None,
                    check: None,
                    runner: Some(r),
                    job: b.assignment(r),
                })
                .collect();
        }
        let jobs = match self.tab {
            1 => b.queued(),
            2 => b
                .history()
                .into_iter()
                .filter(|j| !self.fail_only || j.failed())
                .collect(),
            _ => b
                .jobs
                .iter()
                .filter(|j| j.running() && !b.local(j))
                .collect(),
        };
        jobs.into_iter()
            .filter(|j| self.visible(&j.repo))
            .map(|j| Row {
                case: None,
                check: None,
                runner: None,
                job: Some(j),
            })
            .collect()
    }
    pub fn receive(&mut self, b: Board) {
        let key = self.rows().get(self.sel).map(|r| r.id());
        self.board = b;
        let next = key
            .and_then(|k| self.rows().iter().position(|r| r.id() == k))
            .or_else(|| self.rows().iter().position(|r| r.job.is_some()))
            .unwrap_or(0);
        self.sel = next;
        self.syncing = false;
    }
    pub fn info(&mut self, s: impl Into<String>) {
        self.message = s.into();
        self.until = now() + 5
    }
    pub fn change(&mut self, tab: usize) {
        self.inspector = Default::default();
        self.tab = tab % TABS.len();
        self.sel = 0;
        self.help = false
    }
    pub fn shift(&mut self, n: isize) {
        if let Some(p) = self.palette.as_mut() {
            p.shift(n);
            return;
        }
        self.inspector.press = None;
        if self.inspector.scroll(n) {
            return;
        }
        self.sel = self
            .sel
            .saturating_add_signed(n)
            .min(self.rows().len().saturating_sub(1));
        self.remember_problem();
    }
    pub fn rotate(&mut self) {
        self.repo = (self.repo + 1) % (self.board.repos.len() + 1);
        self.picked.clear();
        self.sel = 0
    }
    pub fn action(&mut self, k: char) {
        if self.tab == BOARD {
            self.board_action(k);
            return;
        }
        if self.tab == 7 {
            if k == 'g' {
                self.info(host::open("http://127.0.0.1:47871/artifacts"))
            }
            return;
        }
        if let Some(f) = self.rows().get(self.sel).and_then(|row| row.case) {
            let result = match k {
                'x' => host::copy(&f.handoff, "Agent handoff"),
                'm' if f.info["pr"].as_u64().is_some() && f.info["id"].as_u64().is_some() => {
                    host::open(&format!("http://127.0.0.1:47871/#handoff/{}", f.info["id"]))
                }
                'm' => "Select a failure with a pull request".into(),
                'g' => host::open(f.field("url")),
                'p' => {
                    if f.field("pr_url").is_empty() {
                        "No associated pull request".into()
                    } else {
                        host::open(f.field("pr_url"))
                    }
                }
                'y' => host::copy(f.field("url"), "Job link"),
                'c' => host::copy(f.field("sha"), "Commit SHA"),
                _ => return,
            };
            self.info(result);
            return;
        }
        if matches!(k, 'x' | 'm') {
            self.info("Select a failure in 6 Diagnose for an agent handoff");
            return;
        }
        let res = match self.rows().get(self.sel).and_then(|row| {
            row.job.or_else(|| {
                row.runner
                    .filter(|r| r.online() && !r.busy)
                    .and_then(|r| self.board.previous(r))
            })
        }) {
            None => "No job assigned to this runner".into(),
            Some(j) => match k {
                'g' => host::open(&j.url()),
                'p' => j
                    .pr_url()
                    .map_or_else(|| "No associated pull request".into(), |u| host::open(&u)),
                'y' => host::copy(&j.url(), "Job link"),
                'c' => {
                    let sha = &j.run.head_sha;
                    if matches!(sha.len(), 40 | 64) && sha.bytes().all(|b| b.is_ascii_hexdigit()) {
                        host::copy(sha, "Commit SHA")
                    } else {
                        "No full commit SHA available".into()
                    }
                }
                _ => String::new(),
            },
        };
        self.info(res);
    }
    pub fn click(&mut self, x: usize, y: usize) {
        if self.command_click(x, y) {
            return;
        }
        if self.detail_click(x, y) {
            return;
        }
        if self.help {
            self.help = false;
            return;
        }
        if y == 2 {
            let mut pos = 1;
            for (i, s) in tab_order() {
                let n = tab_width(self.width.max(64), s);
                if (pos..pos + n).contains(&x) {
                    self.change(i);
                    return;
                }
                pos += n;
            }
        }
        if self.tab == BOARD {
            self.board_click(x, y);
            return;
        }
        if self.tab == 7 && y == self.height.saturating_sub(3) {
            self.action('g');
            return;
        }
        if y == 3 {
            if self.board.stale(now())
                || !self.board.notices.is_empty()
                || self
                    .board
                    .runners
                    .iter()
                    .any(|r| self.visible(&r.repo) && !r.online())
            {
                self.change(3)
            } else if self.board.queued().iter().any(|j| self.visible(&j.repo)) {
                self.change(1)
            } else if self
                .board
                .history()
                .iter()
                .any(|j| self.visible(&j.repo) && j.failed() && now() - j.end < 1800)
            {
                self.change(2);
                self.fail_only = true;
            }
            return;
        }
        if y >= 6 && y < 6 + self.page * self.pitch {
            let index = self.first + (y - 6) / self.pitch;
            if index < self.rows().len() {
                self.sel = index;
                if self.tab >= 5 {
                    if self.tab == 5 && x + 4 >= self.width {
                        self.action('g')
                    }
                    return;
                }
                let col = Columns::new(self.width, self.tab);
                if self.tab != 3 && (y - 6).is_multiple_of(self.pitch) {
                    if x + 4 >= self.width {
                        self.action('g')
                    } else if (col.pr..col.branch - 1).contains(&x) {
                        self.action('p')
                    }
                }
            }
        }
    }
    pub fn render(&mut self, buf: &mut Buffer) {
        let w = buf.area.width as usize;
        let h = buf.area.height as usize;
        let mut s = Screen { buf, w, h };
        s.bg(0, h, BG);
        self.width = w;
        self.height = h;
        self.headline = None;
        self.hits.clear();
        if w < 64 || h < 17 {
            s.bold(1, 0, w, "STQ  |  S. Taylor Queue", AMBER);
            s.at(1, 2, w, "Resize to 64 x 17 or larger. Q quits.", SUB);
            self.page = 0;
            return;
        }
        let t = now();
        if let Some(p) = self.palette.as_mut() {
            p.draw(&mut s);
            return;
        }
        if self.inspector.draw(&mut s) {
            return;
        }
        if self.tab == BOARD {
            self.draw_board(&mut s, t);
            return;
        }
        let log_h = if self.tab == 0 && h >= 31 {
            (h - 29).min(4)
        } else {
            0
        };
        let list_h = h - 13 - log_h;
        // Drop the second line per runner when that shows the whole fleet on one page.
        let n = self.rows().len();
        let squeeze = self.tab == 0 && n * 2 > list_h && n <= list_h;
        self.pitch = if matches!(self.tab, 0 | 1 | 4) && list_h >= 16 && !squeeze {
            2
        } else {
            1
        };
        self.page = list_h / self.pitch;
        self.sel = self.sel.min(n.saturating_sub(1));
        self.first = (self.sel / self.page) * self.page;
        self.header(&mut s, t, n);
        if self.help {
            self.draw_help(&mut s);
            return;
        }
        if self.tab == 3 {
            self.health(&mut s, t);
            return;
        }
        if self.tab == 7 {
            self.artifact_view(&mut s);
            return;
        }
        if self.tab >= 5 {
            self.diagnostic_view(&mut s);
            return;
        }
        let rows = self.rows();
        let cols = Columns::new(w, self.tab);
        cols.titles(&mut s, self.tab);
        let clock = if self.board.stale(t) && self.board.updated != 0 {
            self.board.updated
        } else {
            t
        };
        for (i, row) in rows.iter().enumerate().skip(self.first).take(self.page) {
            let y = 6 + (i - self.first) * self.pitch;
            self.line(&mut s, &cols, row, i, y, clock);
            if i == self.sel {
                s.pick(0, y, w, self.pitch)
            }
        }
        if rows.is_empty() {
            let msg = if self.board.updated == 0 {
                "Connecting to GitHub Actions…"
            } else if self.board.error {
                "GitHub data unavailable or incomplete. See Health for details."
            } else {
                match self.tab {
                    0 => "No repository runners found.",
                    1 => "Queue clear. No jobs waiting.",
                    2 if self.fail_only => "No failed jobs in sampled history. F shows all jobs.",
                    2 => "No completed jobs in the current sample.",
                    _ => "No running jobs outside the local runner list.",
                }
            };
            s.at(2, 7, w - 4, msg, SUB);
        }
        if log_h > 0 {
            let start = h - 7 - log_h;
            s.heading(start);
            s.bold(
                1,
                start,
                w - 2,
                "COMPLETED RUNS  ENDED        RESULT       DURATION    PR / REF     WORKFLOW      · Double-click for details",
                TEXT,
            );
            for (i, r) in self
                .board
                .runs
                .iter()
                .filter(|r| self.visible(&r.repo))
                .take(log_h - 1)
                .enumerate()
            {
                let y = start + 1 + i;
                let failed = failed_status(&r.result);
                if failed {
                    s.bg(y, 1, BAD);
                    s.bold(0, y, 1, "▌", RED)
                }
                s.at(1, y, 15, &fit(&r.repo, 15, true), SUB);
                s.at(17, y, 11, &short_datetime(r.end), TEXT);
                s.at(
                    30,
                    y,
                    12,
                    &r.result,
                    match r.result.as_str() {
                        "success" => GREEN,
                        _ if failed => RED,
                        _ => SUB,
                    },
                );
                s.at(
                    43,
                    y,
                    10,
                    &r.duration_s.map(duration).unwrap_or_else(|| "—".into()),
                    SUB,
                );
                s.at(
                    55,
                    y,
                    11,
                    &r.pr
                        .map(|n| format!("#{n}"))
                        .unwrap_or_else(|| fit(&r.branch, 11, true)),
                    AMBER,
                );
                s.at(
                    68,
                    y,
                    w.saturating_sub(69),
                    &format!("{}   {}", r.workflow, r.branch),
                    if failed { RED } else { TEXT },
                );
            }
        }
        self.details(&mut s, rows.get(self.sel), clock);
    }
    fn header(&self, s: &mut Screen, t: i64, n: usize) {
        let w = s.w;
        let b = &self.board;
        let runners: Vec<_> = b.runners.iter().filter(|r| self.visible(&r.repo)).collect();
        let pool = |name: &str| {
            let group: Vec<_> = runners
                .iter()
                .filter(|r| r.os.eq_ignore_ascii_case(name))
                .collect();
            format!(
                "{}/{}",
                group.iter().filter(|r| b.occupied(r)).count(),
                group.len()
            )
        };
        let offline = runners.iter().filter(|r| !r.online()).count();
        let q: Vec<_> = b
            .queued()
            .into_iter()
            .filter(|j| self.visible(&j.repo))
            .collect();
        let label = if self.repo == 0 && b.repos.len() > 1 {
            format!("All {} repos", b.repos.len())
        } else {
            b.repos
                .get(self.repo.saturating_sub(1))
                .cloned()
                .unwrap_or_default()
        };
        s.bg(0, 2, PANE);
        s.bold(1, 0, 3, "STQ", AMBER);
        let count = if b.updated == 0 {
            "Connecting…".into()
        } else if b.stale(t) {
            "STALE DATA".into()
        } else {
            format!(
                "Busy  Linux {}  Win {}   Waiting {}",
                pool("linux"),
                pool("windows"),
                q.len()
            )
        };
        let space = w.saturating_sub(count.len() + 8);
        s.at(6, 0, space, &fit(&label, space, true), TEXT);
        s.right(
            w - 1,
            0,
            count.len(),
            &count,
            if b.stale(t) && b.updated > 0 {
                RED
            } else {
                GREEN
            },
        );
        let refresh = if b.updated == 0 {
            "loading".into()
        } else if self.syncing {
            "refreshing".into()
        } else {
            format!("sync {}s ago", t - b.updated)
        };
        let mut stats = format!(
            "{}   CPU {}   RAM {}   Disk {}",
            self.host.name,
            self.host.cpu_text(),
            self.host.memory_text(),
            self.host
                .io
                .busy
                .map(|v| format!("{v}%"))
                .unwrap_or_else(|| "--".into())
        );
        if w >= 103 {
            stats.push_str(&format!(
                "   {} GiB free",
                self.host.disk.map(host::gib).unwrap_or_else(|| "--".into())
            ));
        }
        if w >= 133 {
            if let (Some(r), Some(v)) = (self.host.io.read, self.host.io.write) {
                stats.push_str(&format!("   R {r:.1}  W {v:.1} MiB/s"));
            }
        }
        let stamp = format!("{}  {}", refresh, clock(t));
        s.at(1, 1, w.saturating_sub(stamp.len() + 4), &stats, SUB);
        s.right(w - 1, 1, stamp.len(), &stamp, SUB);
        let mut x = 1;
        for (i, name) in tab_order() {
            let width = tab_width(w, name);
            let key = if i == BOARD { 0 } else { i + 1 };
            let title = if w < 108 {
                format!("{key} {}", &name[..name.len().min(width - 3)])
            } else {
                format!("{key} {name}")
            };
            if i == self.tab {
                s.fill(x - 1, 2, title.len() + 2, AMBER);
                s.bold(x, 2, width, &title, BG)
            } else if i == 5
                && b.diagnostics
                    .failures
                    .iter()
                    .any(|f| self.visible(f.field("repo")))
            {
                s.at(x, 2, width, &title, RED)
            } else {
                s.at(x, 2, width, &title, AMBER)
            }
            x += width;
        }
        let pages = if n > self.page {
            format!(
                "{}–{}/{}",
                self.first + 1,
                (self.first + self.page).min(n),
                n
            )
        } else {
            format!("{} rows", n)
        };
        if self.web_active {
            let badge = if b.paused_agents > 0 {
                format!("N Inbox {} / {} paused", b.attention_count, b.paused_agents)
            } else {
                format!("N Inbox {}", b.attention_count)
            };
            if w > x + badge.len() + 2 {
                s.bold(
                    x + 1,
                    2,
                    badge.len(),
                    &badge,
                    if b.paused_agents > 0 { YELLOW } else { AMBER },
                );
                x += badge.len() + 1;
            }
        }
        if self.web_active {
            let badge = format!("A Agents {}", b.agent_count);
            if w > x + badge.len() + 2 {
                s.bold(x + 1, 2, badge.len(), &badge, AMBER);
                x += badge.len() + 1;
            }
        }
        if let Some((badge, color)) = self.worktree_badge(t) {
            if w > x + badge.len() + 2 {
                s.bold(x + 1, 2, badge.len(), &badge, color);
                x += badge.len() + 1;
            }
        }
        if self.tab != BOARD && w > x + pages.len() + 2 {
            s.right(w - 1, 2, pages.len(), &pages, SUB)
        }
        if self.tab == BOARD {
            s.at(0, 3, w, &"─".repeat(w), AMBER);
            self.footer(s);
            return;
        }
        let e = if self.until > t {
            (self.message.clone(), AMBER, PANE)
        } else if let Some(note) = b.notices.first() {
            (
                note.clone(),
                if b.error { RED } else { YELLOW },
                if b.error { BAD } else { WARN },
            )
        } else if b.updated == 0 {
            (
                "Reading assignments and previous successful job times…".into(),
                SUB,
                PANE,
            )
        } else if b.stale(t) {
            (
                "Sync delayed. Times frozen at the last snapshot.".into(),
                YELLOW,
                WARN,
            )
        } else if offline > 0 {
            (
                format!("! {offline} runner(s) offline   4 Health"),
                RED,
                BAD,
            )
        } else if let Some(j) = q.first() {
            let msg = format!(
                "Oldest wait {}   {}   {}   {}   {}   2 Waiting",
                duration(j.wait(t)),
                reference(j),
                j.data.name,
                j.pool(),
                j.branch()
            );
            if j.wait(t) >= 300 {
                (msg, YELLOW, WARN)
            } else {
                (msg, TEXT, PANE)
            }
        } else if let Some(job) = b
            .history()
            .into_iter()
            .find(|j| self.visible(&j.repo) && j.failed() && t - j.end < 1800)
        {
            (
                format!(
                    "Recent failure   {}   {}   {}   F Failures",
                    reference(job),
                    job.data.name,
                    short_datetime(job.end)
                ),
                RED,
                BAD,
            )
        } else {
            ("Queue clear   No jobs waiting.".into(), GREEN, PANE)
        };
        s.bg(3, 1, e.2);
        s.at(1, 3, w - 2, &e.0, e.1);
        if self.tab < 5 {
            let name = self
                .repo
                .checked_sub(1)
                .and_then(|i| b.repos.get(i))
                .map_or("", String::as_str);
            if let Some(scope) = b.usage.scopes.iter().find(|s| s.repo == name) {
                let week = &scope.week;
                let tone = match week.on_target {
                    Some(true) => GREEN,
                    Some(false) => YELLOW,
                    None => SUB,
                };
                let share = week.local_pct.map_or("—".into(), |n| format!("{n:.2}%"));
                let compute = week.compute_usd.map_or("—".into(), |v| format!("${v:.3}"));
                let storage = scope
                    .artifact_month_usd
                    .map_or("—".into(), |v| format!("${v:.2}/mo"));
                let mut line = format!(
                    "7d local {share} / {}% goal   GH est {compute}{}",
                    b.usage.target_pct,
                    if week.unpriced_jobs > 0 { "*" } else { "" }
                );
                for extra in [
                    format!("   Artifacts ~{storage}"),
                    format!(
                        "   {} local / {} GH jobs",
                        week.local_jobs, week.hosted_jobs
                    ),
                    format!("   {} blocked", week.blocked),
                    format!("   {} runs missing jobs", week.missing_attempts),
                ] {
                    if line.len() + extra.len() > w - 2 {
                        break;
                    }
                    line.push_str(&extra);
                }
                s.at(1, 4, w - 2, &line, tone);
            }
        }
        self.footer(s);
    }
    fn footer(&self, s: &mut Screen) {
        let (w, h) = (s.w, s.h);
        let legend = match self.tab {
            BOARD if self.until > now() => self.message.as_str(),
            BOARD => "Problems first   ·   the same evidence as the web Board   ·   W opens it",
            1 => "Oldest first  ·  WAIT is time since job creation",
            2 if self.fail_only => "FAILURES   F all jobs  ·  sampled recent runs",
            2 => "Recent jobs   F failures only  ·  sampled recent runs",
            3 => "Service and resource checks   ·   local machine",
            4 => "Running jobs outside the repository runner list",
            5 => "Recent failed jobs   ·   X copy for agent   ·   7 Runner Doctor",
            6 => "Current checks only   ·   6 Diagnose for past failures",
            7 if self
                .board
                .artifacts
                .inventories
                .iter()
                .any(|p| self.visible(&p.repo) && p.managed) =>
            {
                "Managed repositories · verified PR packages only · 7 days minimum"
            }
            7 => "GitHub Actions inventory · Read only",
            _ => "~ runtime estimate   + over median   x/y steps when no baseline",
        };
        s.at(1, h - 2, w - 2, legend, SUB);
        s.bg(h - 1, 1, PANE);
        s.at(
            1,
            h - 1,
            w - 2,
            if self.tab == BOARD {
                if w >= 108 {
                    "Ctrl+K commands  ↑↓ select  I details  X copy for agent  G job  P PR  M handoff  N Inbox  B repos  + add repo  R refresh  ? help"
                } else {
                    "↑↓ select  I details  X copy  G job  P PR  N Inbox  ? help"
                }
            } else if self.tab==7{
                "Ctrl+K commands  ↑↓ select  Enter artifacts  W web  Q quit"
            }else if self.tab==5{
                "I details  X copy for agent  M PR handoff  G job  P PR"
            }else if w >= 121 {
                "Ctrl+K commands  ↑↓ select  I details  G job  P PR  C SHA  Y URL  B repos  + add repo  F fails  U catch up  W web  R refresh  ? help"
            }else if w >= 108 {
                "Ctrl+K commands  ↑↓ select  I details  G job  P PR  C SHA  Y URL  B repos  F fails  W web  R refresh  ? help"
            } else {
                "Ctrl+K commands  ↑↓ select  I details  G job  W web  ? help"
            },
            AMBER,
        );
    }
    fn line(&self, s: &mut Screen, c: &Columns, r: &Row, i: usize, y: usize, t: i64) {
        let b = &self.board;
        let selected = i == self.sel;
        let j = r.job;
        let status_color = match r.runner {
            Some(a) if !a.online() => RED,
            Some(a) if a.busy && j.is_none() => YELLOW,
            _ if self.tab == 1 => YELLOW,
            _ if j.is_some_and(|v| v.failed()) => RED,
            _ if j.is_some() => AMBER,
            _ => SUB,
        };
        if status_color == RED {
            s.bg(y, self.pitch, BAD);
            if selected {
                s.bold(0, y, 1, "▌", RED)
            }
        }
        let runner = if let Some(r) = r.runner {
            &r.display_name()
        } else if let Some(j) = j {
            if self.tab == 1 || j.runner().is_empty() {
                j.pool()
            } else {
                &Runner::for_job(&self.board.runners, &j.repo, j.runner(), j.data.runner_id)
                    .map_or_else(|| j.runner().to_owned(), Runner::display_name)
            }
        } else {
            "-"
        };
        let glyph = if status_color == RED {
            "×"
        } else if self.tab == 1 {
            "◆"
        } else if j.is_none() {
            "·"
        } else {
            "●"
        };
        s.at(1, y, 1, glyph, status_color);
        s.write(3, y, c.pr - 4, &fit(runner, c.pr - 4, true), TEXT, selected);
        let Some(j) = j else {
            if let Some(r) = r.runner {
                let state = if !r.online() {
                    "OFFLINE"
                } else if self.board.occupied(r) {
                    "Busy · syncing assignment"
                } else {
                    "Idle"
                };
                s.at(c.job, y, s.w - c.job - 1, state, status_color);
                if r.online() && !r.busy {
                    if let Some(last) = b.previous(r) {
                        s.at(c.pr, y, c.branch - c.pr - 1, &c.reference(last), SUB);
                        if c.branch < c.job {
                            s.at(
                                c.branch,
                                y,
                                c.job - c.branch - 1,
                                &fit(last.branch(), c.job - c.branch - 1, true),
                                SUB,
                            )
                        }
                        s.at(
                            c.job,
                            y,
                            c.meter - c.job - 1,
                            &format!("Idle · {}", last.data.name),
                            SUB,
                        );
                        s.at(
                            c.meter,
                            y,
                            c.run - c.meter - 1,
                            &format!("last {}", last.conclusion()),
                            if last.failed() { RED } else { SUB },
                        );
                        s.right(c.left - 1, y, 7, &duration(last.elapsed(t)), SUB);
                        s.right(s.w - 5, y, 8, "-", SUB);
                        s.at(s.w - 3, y, 2, "↗", AMBER);
                        if self.pitch > 1 {
                            s.at(
                                3,
                                y + 1,
                                s.w - 5,
                                &format!(
                                    "Last  {}  {}  {}  ·  {}",
                                    short_datetime(last.end),
                                    last.short_sha(),
                                    if c.branch == c.job {
                                        last.branch()
                                    } else {
                                        last.run.flow()
                                    },
                                    if c.branch == c.job {
                                        last.run.flow()
                                    } else {
                                        &last.run.display_title
                                    }
                                ),
                                SUB,
                            )
                        }
                    }
                } else if self.pitch > 1 {
                    s.at(3, y + 1, s.w - 5, &format!("{}  /  {}", r.repo, r.os), SUB)
                }
            }
            return;
        };
        let reference = c.reference(j);
        s.at(c.pr, y, c.branch - c.pr - 1, &reference, AMBER);
        if c.branch < c.job {
            s.at(
                c.branch,
                y,
                c.job - c.branch - 1,
                &fit(j.branch(), c.job - c.branch - 1, true),
                SUB,
            )
        }
        let job = j
            .data
            .name
            .replace(" (windows-latest)", " · Win")
            .replace(" (ubuntu-latest)", " · Linux");
        s.write(
            c.job,
            y,
            c.meter - c.job - 1,
            &job,
            if j.failed() { RED } else { TEXT },
            j.failed(),
        );
        let available = c.run - c.meter - 1;
        let (elapsed, left) = if self.tab == 1 {
            let label = if b.local(j) { "Local" } else { "GitHub" };
            s.at(
                c.meter,
                y,
                available,
                &format!("{} {}", label, j.data.status),
                YELLOW,
            );
            (duration(j.wait(t)), short_datetime(j.created))
        } else if self.tab == 2 {
            s.at(
                c.meter,
                y,
                available,
                j.conclusion(),
                if j.failed() {
                    RED
                } else if j.conclusion() == "success" {
                    GREEN
                } else {
                    SUB
                },
            );
            (duration(j.elapsed(t)), short_datetime(j.end))
        } else {
            let (pc, label, remaining) = j.progress(t);
            let color = if label == "late" { YELLOW } else { AMBER };
            let n = available.saturating_sub(7);
            if n > 1 {
                s.bar(c.meter, y, n, pc, color)
            }
            s.right(c.run - 1, y, available.min(7), &label, color);
            (duration(j.elapsed(t)), remaining)
        };
        s.right(c.left - 1, y, 7, &elapsed, SUB);
        s.right(
            s.w - 5,
            y,
            c.time_width,
            &left,
            if left.starts_with('+') { YELLOW } else { TEXT },
        );
        s.at(s.w - 3, y, 2, "↗", AMBER);
        if self.pitch > 1 {
            let repo = if b.repos.len() > 1 {
                format!("{}  ", j.repo)
            } else {
                String::new()
            };
            let source = if c.branch == c.job {
                format!("{}  ", j.branch())
            } else {
                String::new()
            };
            let text = format!(
                "{}{}{}  {}  ·  {}",
                repo,
                source,
                j.short_sha(),
                j.run.flow(),
                j.step()
            );
            s.at(3, y + 1, s.w - 5, &text, SUB);
        }
    }
    fn details(&self, s: &mut Screen, r: Option<&Row>, t: i64) {
        let y = s.h - 7;
        let w = s.w - 2;
        s.bg(y, 5, PANE);
        let Some(row) = r else { return };
        let Some(j) = row.job else {
            if let Some(a) = row.runner {
                s.bold(
                    1,
                    y,
                    w,
                    &format!("{}    {}    {}", a.display_name(), a.os, a.status),
                    if a.online() { GREEN } else { RED },
                );
                s.at(
                    1,
                    y + 1,
                    w,
                    &format!(
                        "{}   {}",
                        a.repo,
                        a.labels
                            .iter()
                            .map(|x| x.name.as_str())
                            .collect::<Vec<_>>()
                            .join(" / ")
                    ),
                    SUB,
                );
                if let Some(last) = self.board.previous(a) {
                    s.at(
                        1,
                        y + 2,
                        w,
                        &format!(
                            "Last job   {} / {}   {}   {}",
                            last.run.flow(),
                            last.data.name,
                            last.conclusion(),
                            short_datetime(last.end)
                        ),
                        if last.failed() { RED } else { TEXT },
                    );
                    s.at(
                        1,
                        y + 3,
                        w,
                        &format!(
                            "{}   {}   {}   {}",
                            reference(last),
                            last.branch(),
                            last.short_sha(),
                            last.run.display_title
                        ),
                        SUB,
                    );
                    if a.online() && !a.busy {
                        s.at(
                            1,
                            y + 4,
                            w,
                            "G opens last job   ·   P opens its pull request",
                            AMBER,
                        )
                    }
                }
            }
            return;
        };
        let status = if j.finished() {
            j.conclusion()
        } else {
            &j.data.status
        };
        let first = format!(
            "{}  {}   {} / {}",
            status.replace('_', " ").to_uppercase(),
            reference(j),
            j.run.flow(),
            j.data.name
        );
        s.bold(
            1,
            y,
            w,
            &first,
            if j.failed() {
                RED
            } else if j.conclusion() == "success" {
                GREEN
            } else if j.running() {
                AMBER
            } else {
                YELLOW
            },
        );
        let base = j.base().map(|b| format!(" → {b}")).unwrap_or_default();
        let source = format!("{}   {}{}", j.repo, j.branch(), base);
        let sha = if source.width() + 3 + j.run.head_sha.len() <= w {
            j.run.head_sha.as_str()
        } else {
            j.short_sha()
        };
        let source = if source.width() + sha.len() + 3 <= w {
            source
        } else {
            let space = w.saturating_sub(sha.len() + 3);
            let repo = fit(&j.repo, space / 3, true);
            let refs = fit(
                &format!("{}{base}", j.branch()),
                space.saturating_sub(repo.width() + 3),
                true,
            );
            format!("{repo}   {refs}")
        };
        s.at(1, y + 1, w, &format!("{source}   {sha}"), AMBER);
        s.at(
            1,
            y + 2,
            w,
            &format!("{}   {}", j.run.event, j.run.display_title),
            TEXT,
        );
        let step = if self.tab == 1 {
            format!(
                "Pool   {}    Created {}    Wait {}",
                j.pool(),
                short_datetime(j.created),
                duration(j.wait(t))
            )
        } else {
            format!(
                "{}   {}",
                if j.failed() {
                    "Failed step"
                } else if j.finished() {
                    "Result"
                } else {
                    "Step"
                },
                j.step()
            )
        };
        s.at(1, y + 3, w, &step, if j.failed() { RED } else { TEXT });
        let timing = if let Some((median, n)) = j.expected {
            format!("median {} (n={n})", duration(median))
        } else {
            format!("attempt {}", j.run.run_attempt)
        };
        s.at(
            1,
            y + 4,
            w,
            &format!(
                "Job {}   Run {}   {}   waited {}",
                j.data.id,
                j.run.id,
                timing,
                duration(j.wait(t))
            ),
            SUB,
        );
    }
    fn health(&self, s: &mut Screen, t: i64) {
        let w = s.w;
        s.heading(5);
        s.at(
            1,
            5,
            w - 2,
            "RUNNER                OS          STATUS      REPOSITORY / LABELS",
            TEXT,
        );
        for (i, row) in self
            .rows()
            .iter()
            .enumerate()
            .skip(self.first)
            .take(self.page)
        {
            let r = row.runner.unwrap();
            let y = 6 + i - self.first;
            s.at(1, y, 20, &fit(&r.display_name(), 20, true), TEXT);
            s.at(23, y, 10, &r.os, SUB);
            s.at(
                35,
                y,
                10,
                if !r.online() {
                    "offline"
                } else if self.board.occupied(r) {
                    "busy"
                } else {
                    "idle"
                },
                if r.online() { GREEN } else { RED },
            );
            s.at(
                47,
                y,
                w - 48,
                &format!(
                    "{}  {}",
                    r.repo,
                    r.labels
                        .iter()
                        .map(|l| l.name.as_str())
                        .collect::<Vec<_>>()
                        .join(" ")
                ),
                TEXT,
            );
            if i == self.sel {
                s.pick(0, y, w, 1)
            }
        }
        let y = s.h - 7;
        s.bg(y, 5, PANE);
        let host = &self.host;
        s.bold(
            1,
            y,
            w - 2,
            &format!(
                "{}    CPU {}   Memory {}   Disk free {} GiB",
                host.name,
                host.cpu_text(),
                host.memory_text(),
                host.disk.map(host::gib).unwrap_or_else(|| "-".into())
            ),
            TEXT,
        );
        s.at(
            1,
            y + 1,
            w - 2,
            &format!(
                "WSL  {}    Memory {}    Docker {}",
                host.wsl, host.memory, host.docker
            ),
            if host.docker == "active" {
                GREEN
            } else {
                YELLOW
            },
        );
        s.at(
            1,
            y + 2,
            w - 2,
            &format!(
                "WSL checked {}    GitHub checked {}   Next poll interval {}s",
                clock(host.sampled),
                clock(self.board.updated),
                self.board.poll
            ),
            SUB,
        );
        s.at(
            1,
            y + 3,
            w - 2,
            &format!(
                "{} repositories  /  {} sampled jobs  /  {} available runner records",
                self.board.repos.len(),
                self.board.jobs.len(),
                self.board.runners.len()
            ),
            SUB,
        );
        s.at(
            1,
            y + 4,
            w - 2,
            &self.board.notices.join(" | "),
            if self.board.stale(t) { RED } else { YELLOW },
        );
    }
    fn artifact_view(&self, s: &mut Screen) {
        let a = &self.board.artifacts;
        let rows = self.rows();
        let (w, y) = (s.w, s.h - 7);
        let (mut local, mut cloud, mut reclaim) = (0, 0, 0);
        for g in a.groups.iter().filter(|g| self.visible(&g.repo)) {
            if g.source != "github" {
                local += g.bytes
            } else {
                cloud += g.bytes
            }
            reclaim += g.reclaim;
        }
        let total = local + cloud;
        s.bold(
            1,
            4,
            w - 2,
            &format!(
                "PC {}   GitHub {}   Eligible {}",
                size(local),
                size(cloud),
                size(reclaim)
            ),
            TEXT,
        );
        s.heading(5);
        s.at(1, 5, 8, "STORAGE", TEXT);
        s.at(10, 5, w - 47, "PACKAGE / RUNNER", TEXT);
        for (end, title) in [(w - 30, "FILES"), (w - 18, "SIZE"), (w - 1, "ELIGIBLE")] {
            s.right(end, 5, 10, title, TEXT)
        }
        for (j, r) in rows.iter().skip(self.first).take(self.page).enumerate() {
            let g = &a.groups[r.check.unwrap()];
            let line = 6 + j;
            s.at(
                1,
                line,
                8,
                match g.source.as_str() {
                    "local" => "PC",
                    "archive" => "Archive",
                    _ => "GitHub",
                },
                SUB,
            );
            s.at(10, line, w - 47, &g.name, TEXT);
            s.right(w - 30, line, 6, &g.count.to_string(), SUB);
            s.right(w - 18, line, 11, &size(g.bytes), TEXT);
            s.right(
                w - 1,
                line,
                16,
                &format!("{} · {}", g.ready, size(g.reclaim)),
                if g.ready == 0 { SUB } else { YELLOW },
            );
            if j + self.first == self.sel {
                s.pick(0, line, w, 1)
            }
        }
        if rows.is_empty() {
            s.at(
                1,
                6,
                w - 2,
                if a.busy.is_empty() {
                    "No packages found"
                } else {
                    "Collecting inventory…"
                },
                SUB,
            )
        }
        s.bg(y, 5, PANE);
        if let Some(r) = rows.get(self.sel) {
            let g = &a.groups[r.check.unwrap()];
            s.at(
                1,
                y,
                w - 2,
                &format!("{}   ·   {}   ·   {}", g.repo, g.name, size(g.bytes)),
                TEXT,
            );
        }
        if total > 0 {
            s.bar(
                1,
                y + 1,
                (w - 3).min(48),
                (reclaim as f64 * 100. / total as f64) as u16,
                YELLOW,
            );
            if w > 85 {
                s.at(52, y + 1, w - 53, "Eligible share of stored bytes", SUB)
            }
        }
        let msg = if !a.busy.is_empty() {
            a.busy.clone()
        } else {
            format!(
                "PC scan {}   GitHub scan {}",
                clock(a.local_at),
                clock(a.updated)
            )
        };
        s.at(1, y + 2, w - 2, &msg, SUB);
        let problem = !a.notes.is_empty() || a.result.contains("Stopped");
        s.write(
            1,
            y + 3,
            w - 2,
            a.notes.first().unwrap_or(&a.result),
            if problem { RED } else { SUB },
            problem,
        );
        s.bold(
            1,
            y + 4,
            w - 2,
            "↗  Open inventory and review cleanup in browser   [Enter]",
            AMBER,
        );
    }
    fn diagnostic_view(&self, s: &mut Screen) {
        let w = s.w;
        let y = s.h - 7;
        let report = &self.board.diagnostics;
        let rows = self.rows();
        s.heading(5);
        s.bg(y, 5, PANE);
        if self.tab == 6 {
            s.bold(
                1,
                5,
                w - 2,
                "RUNNER DOCTOR          STATE     CURRENT OBSERVATION",
                TEXT,
            );
            for (index, check) in report
                .doctor
                .iter()
                .enumerate()
                .skip(self.first)
                .take(self.page)
            {
                let at = 6 + index - self.first;
                s.at(1, at, 21, &check.name, TEXT);
                s.bold(
                    24,
                    at,
                    9,
                    &check.state.to_uppercase(),
                    match check.state.as_str() {
                        "pass" => GREEN,
                        "warn"
                            if matches!(
                                check.name.as_str(),
                                "Docker" | "WSL" | "Runner fleet" | "Runner routing"
                            ) =>
                        {
                            RED
                        }
                        code if failed_status(code) => RED,
                        _ => YELLOW,
                    },
                );
                s.at(34, at, w - 35, &check.detail, SUB);
                if index == self.sel {
                    s.pick(0, at, w, 1)
                }
            }
            s.bold(
                1,
                y,
                w - 2,
                &format!(
                    "{}    {} cached jobs    {} workflow attempts",
                    if report.persistent {
                        "SQLite"
                    } else {
                        "Session"
                    },
                    report.jobs,
                    report.runs
                ),
                TEXT,
            );
            if let Some(c) = report.doctor.get(self.sel) {
                s.at(1, y + 1, w - 2, &c.name, AMBER);
                s.at(1, y + 2, w - 2, &c.detail, TEXT);
            }
            s.at(1, y + 4, w - 2, &report.warning, YELLOW);
            return;
        }
        s.bold(
            1,
            5,
            w - 2,
            "ENDED        PR / REF    JOB                   FINDING",
            TEXT,
        );
        for (i, row) in rows.iter().enumerate().skip(self.first).take(self.page) {
            let f = row.case.unwrap();
            let at = 6 + i - self.first;
            if i == self.sel {
                s.bold(0, at, 1, "▌", RED)
            }
            s.at(
                1,
                at,
                11,
                &short_datetime(f.info["end"].as_i64().unwrap_or(0)),
                SUB,
            );
            s.at(14, at, 10, &f.reference(), AMBER);
            s.at(26, at, 20, f.field("job"), TEXT);
            s.write(48, at, w - 52, &f.diagnosis.title, RED, i == self.sel);
            s.at(w - 3, at, 2, "↗", AMBER);
            if i == self.sel {
                s.pick(0, at, w, 1)
            }
        }
        if let Some(f) = rows.get(self.sel).and_then(|r| r.case) {
            let d = &f.diagnosis;
            s.bold(
                1,
                y,
                w - 2,
                &format!(
                    "{}  ·  {} confidence  ·  {}  ·  {} other matches",
                    d.title, d.confidence, d.source, f.similar
                ),
                RED,
            );
            s.at(
                1,
                y + 1,
                w - 2,
                &format!(
                    "{}   {}   {}   {}",
                    f.field("repo"),
                    f.reference(),
                    f.field("branch"),
                    f.runner_display()
                ),
                AMBER,
            );
            s.at(
                1,
                y + 2,
                w - 2,
                &format!("Step    {}", f.field("step")),
                RED,
            );
            s.at(
                1,
                y + 3,
                w - 2,
                &format!("Evidence    {}", d.evidence),
                TEXT,
            );
            s.at(1, y + 4, w - 2, &format!("Next    {}", d.next), AMBER);
        } else {
            s.at(
                1,
                6,
                w - 2,
                if !report.warning.is_empty() {
                    &report.warning
                } else if report.updated == 0 || report.missing > 0 {
                    "Waiting for job evidence. See 7 Doctor for status."
                } else {
                    "No recorded failures in this selection."
                },
                SUB,
            )
        }
    }
    fn draw_help(&self, s: &mut Screen) {
        let lines = [
            "STQueue  /  S. Taylor Queue     ? or Esc to close",
            "0  Board      1  Runners    2  Waiting    3  History    4  Health",
            "5  GitHub / other active jobs     F  Failures only",
            "6  Diagnose   X  Copy for agent   M  PR handoff   7  Doctor   8  Artifacts",
            "Ctrl+K / F2 Commands   F3 Worktrees   N Inbox   A Agents   B Repos   + Add repo",
            "Up / Down  Select    I or double-click  Run details",
            "G or Enter  GitHub job    P  Pull request    Y  Copy link",
            "C  Copy commit SHA   W  Open local web dashboard    U  Catch up",
            "~%   Estimated using median successful job times.",
            "+    Over the median. No baseline? Completed / total steps.",
            "Wait measures job creation to start. Queue order is by age.",
            "Q or Ctrl+C  Quit. No workflows are changed.",
        ];
        for (i, l) in lines.iter().enumerate() {
            s.at(2, 5 + i, s.w - 4, l, if i == 0 { AMBER } else { TEXT })
        }
    }
}
fn reference(j: &Job) -> String {
    j.pr()
        .map(|n| format!("#{n}"))
        .unwrap_or_else(|| fit(j.branch(), 7, true))
}

struct Columns {
    pr: usize,
    branch: usize,
    job: usize,
    meter: usize,
    run: usize,
    left: usize,
    time_width: usize,
}
impl Columns {
    fn new(w: usize, tab: usize) -> Self {
        let pr = if w >= 90 {
            24
        } else if w >= 83 {
            18
        } else {
            13
        };
        let branch = pr + 8;
        let extra = if w >= 106 {
            (w - 85).min(32) + (w.saturating_sub(148) / 3).min(14)
        } else {
            0
        };
        let job = branch + extra;
        // Created and Ended span days. Keep the narrower ETA on live rows.
        let time_width = if matches!(tab, 1 | 2) { 11 } else { 8 };
        let left = w - 5 - time_width;
        let run = left - 8;
        // Reserve at most 22 cells for the actual bar, even on ultrawide displays.
        // Give the remaining space to job names and the distinguishing part of a ref.
        let available = run - job;
        let meter = run - (available * 42 / 100).clamp(10, 30);
        Self {
            pr,
            branch,
            job,
            meter,
            run,
            left,
            time_width,
        }
    }
    fn reference(&self, j: &Job) -> String {
        if j.pr().is_none() && self.branch < self.job {
            match j.run.event.as_str() {
                "workflow_dispatch" => "manual".into(),
                "schedule" => "timer".into(),
                "pull_request" => "PR".into(),
                "" => "—".into(),
                event => fit(event, 7, false),
            }
        } else {
            reference(j)
        }
    }
    fn titles(&self, s: &mut Screen, tab: usize) {
        let y = 5;
        s.heading(y);
        s.at(1, y, 10, if tab == 1 { "POOL" } else { "RUNNER" }, TEXT);
        s.at(self.pr, y, 7, "PR/REF", TEXT);
        if self.branch != self.job {
            s.at(self.branch, y, 8, "BRANCH", TEXT)
        }
        s.at(self.job, y, 5, "JOB", TEXT);
        s.at(
            self.meter,
            y,
            self.run - self.meter - 1,
            match tab {
                1 => "QUEUE",
                2 => "RESULT",
                _ => "PROGRESS",
            },
            TEXT,
        );
        s.right(
            self.left - 1,
            y,
            7,
            if tab == 1 { "WAIT" } else { "RUN" },
            TEXT,
        );
        s.right(
            s.w - 5,
            y,
            self.time_width,
            match tab {
                1 => "CREATED",
                2 => "ENDED",
                _ => "LEFT",
            },
            TEXT,
        );
        s.at(s.w - 3, y, 2, "GH", TEXT);
    }
}
