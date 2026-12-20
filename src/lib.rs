mod artifacts;
mod attention;
mod commands;
mod dashboard;
mod diagnostics;
mod fleet;
mod local_ai;
mod profiles;
mod worktrees;
/// Fetch the read-only collector snapshot over loopback without another GitHub poll.
pub fn local_status() -> Result<String, String> {
    dashboard::read_status(false)
}
/// Only typed inspector requests may cross the phone bridge. The session
/// identifier comes from the viewer after authenticating the dedicated Pi key.
pub fn phone_inspector(raw: &[u8], session: Option<&str>) -> Option<Vec<u8>> {
    dashboard::phone_ai(&local_ai::packet(raw, session)?)
}
pub fn local_catchup() -> Result<String, String> {
    dashboard::get("/api/catchup")
}
mod disk;
mod github;
mod handoff;
mod host;
mod inspect;
mod investigation;
mod locator;
mod reports;
mod repositories;
mod review;
pub fn context_path(path: &str) -> bool {
    investigation::key(path).is_some()
}
pub fn local_context(path: &str) -> Result<String, String> {
    if !context_path(path) {
        return Err("Invalid context".into());
    }
    dashboard::get(&format!("/api{path}"))
}
mod metrics;
mod model;
#[cfg(windows)]
mod native;
mod registry;
/// A single authenticated, sealed mobile decision. No permissions are changed.
pub fn phone_decision(raw: &[u8]) -> bool {
    registry::gate::answer(raw)
}
#[cfg(test)]
mod tests;
mod ui;
mod usage;

use crossterm::{
    event::{
        self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEventKind, KeyModifiers,
        MouseButton, MouseEventKind,
    },
    execute,
    terminal::{self, EnterAlternateScreen, LeaveAlternateScreen},
};
use model::{now, Board};
use ratatui::{backend::CrosstermBackend, buffer::Buffer, layout::Rect, Terminal};
use serde::Deserialize;
use std::{
    env, fs,
    io::{self, IsTerminal},
    path::PathBuf,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use ui::{Ui, TABS};

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct Config {
    repos: Vec<String>,
    wsl: String,
    #[serde(skip)]
    serve: bool,
    #[serde(skip)]
    source: Option<(PathBuf, String)>,
}
fn config() -> Result<Option<(Config, bool)>, String> {
    if env::args().nth(1).as_deref() == Some("benchmark") {
        local_ai::benchmark::cli(&env::args().skip(2).collect::<Vec<_>>())?;
        return Ok(None);
    }
    if env::args().nth(1).as_deref() == Some("agent") {
        registry::cli(&env::args().skip(2).collect::<Vec<_>>())?;
        return Ok(None);
    }
    if env::args().nth(1).as_deref() == Some("reports") {
        reports::cli(&env::args().skip(2).collect::<Vec<_>>())?;
        return Ok(None);
    }
    if env::args().nth(1).as_deref() == Some("locate") {
        locator::cli(&env::args().skip(2).collect::<Vec<_>>())?;
        return Ok(None);
    }
    if env::args().nth(1).as_deref() == Some("attention") {
        attention::cli(&env::args().skip(2).collect::<Vec<_>>())?;
        return Ok(None);
    }
    if env::args().nth(1).as_deref() == Some("worktrees") {
        worktrees::cli(&env::args().skip(2).collect::<Vec<_>>())?;
        return Ok(None);
    }
    if env::args().nth(1).as_deref() == Some("archive") {
        artifacts::archive::cli(&env::args().skip(2).collect::<Vec<_>>())?;
        return Ok(None);
    }
    if matches!(
        env::args().nth(1).as_deref(),
        Some("doctor" | "diagnose" | "failures")
    ) {
        diagnostics::cli(&env::args().skip(1).collect::<Vec<_>>())?;
        return Ok(None);
    }
    let mut args = env::args().skip(1);
    let mut repos = Vec::new();
    let mut once = false;
    let mut serve = false;
    let mut path = env::current_exe()
        .map_err(|e| e.to_string())?
        .with_file_name("stq.json");
    let mut explicit = false;
    let mut history = None;
    while let Some(a) = args.next() {
        match a.as_str() {
            "-h" | "--help" => {
                println!("A    Agents\nstq agent drift [--json]    Permission changes and reference history\nstq agent preflight --help    Review proposed agent permissions\nstq agent --help    Register agents, inspect check-ins or revoke access");
                println!("stq reports --help    Preview or manage automatic PR failure comments");
                println!("stq locate JOB_ID [--json]    Rank likely commits and trace a failed pytest job\nN    Inbox\nstq attention [--json]    Current decisions, blockers and recovery steps");
                println!("Ctrl+K or F2    Workflow controls\nF3              Worktrees and intent conflicts\nstq worktrees --help    Inspect open PRs, local checkouts and proposed behavior");
                println!("stq usage [--json]    Local runner share and estimated GitHub costs");
                println!("stq archive --help    Review main builds, copy or verify local archives");
                println!("stq benchmark decisions [--tokens] [--json]    Replay local AI decisions offline");
                println!("stq history [--config file.json] [--pr N] [--run ID] [--failed] [--limit N] [--json]");
                println!("stq doctor [--json]    Check the collector and runner host\nstq diagnose [--repo owner/repo] [--pr N] [--run ID] [--job ID] [--json]\n");
                println!("STQueue — S. Taylor Queue\n\nstq [--repo owner/repo]... [--config file.json] [--once | --serve]\nstq --json     Read the running local dashboard\nstq --summary  Compact capacity report for agents\n\nReads GitHub Actions via authenticated gh CLI. Repos on the command line\noverride the repos in stq.json beside the executable. Press W for the browser or ? for keys.");
                return Ok(None);
            }
            "-V" | "--version" => {
                println!("STQueue {}", env!("CARGO_PKG_VERSION"));
                return Ok(None);
            }
            "history" => history = Some(Vec::new()),
            "usage" => {
                let raw = match (args.next().as_deref(), args.next()) {
                    (None, None) => false,
                    (Some("--json"), None) => true,
                    _ => return Err("Use stq usage [--json]".into()),
                };
                let report: serde_json::Value =
                    serde_json::from_str(&dashboard::read_status(true)?)
                        .map_err(|e| e.to_string())?;
                let usage: usage::Usage = serde_json::from_value(report["usage"].clone())
                    .map_err(|_| "Usage unavailable. Check collector version.")?;
                if raw {
                    println!("{}", report["usage"])
                } else {
                    usage.print()?
                }
                return Ok(None);
            }
            "--pr" | "--run" | "--limit" | "--json" | "--failed" if history.is_some() => {
                let flags = history.as_mut().unwrap();
                if matches!(a.as_str(), "--pr" | "--run" | "--limit") {
                    flags.push(a);
                    flags.push(args.next().ok_or("Missing value")?);
                } else {
                    flags.push(a)
                }
            }
            "--serve" => serve = true,
            "--summary" | "--json" if env::args().len() == 2 => {
                println!("{}", dashboard::read_status(a == "--summary")?);
                return Ok(None);
            }
            "--once" => once = true,
            "--repo" => repos.push(args.next().ok_or("Missing owner/repo")?),
            "--config" => {
                path = PathBuf::from(args.next().ok_or("Missing config path")?);
                explicit = true
            }
            _ => return Err(format!("Unknown option: {a}. Use --help")),
        }
    }
    let mut cfg: Config = if explicit || path.exists() {
        let raw = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut parsed: Config = serde_json::from_str(raw.trim_start_matches('\u{feff}'))
            .map_err(|e| format!("Configuration: {e}"))?;
        if repos.is_empty() {
            parsed.source = Some((path, raw))
        }
        parsed
    } else {
        Config::default()
    };
    if !repos.is_empty() {
        cfg.repos = repos
    }
    if cfg.repos.is_empty() && (cfg.source.is_none() || once || history.is_some()) {
        return Err("Use --repo owner/repo or place stq.json next to stq.exe".into());
    }
    if cfg.repos.iter().any(|s| !model::valid_repo(s)) {
        return Err("Each repository must use owner/repo syntax".into());
    }
    let mut seen = std::collections::HashSet::new();
    cfg.repos.retain(|s| seen.insert(s.to_ascii_lowercase()));
    if let Some(flags) = history {
        if serve || once {
            return Err("Use history on its own".into());
        }
        diagnostics::history(&cfg.repos, &flags)?;
        return Ok(None);
    }
    if serve && once {
        return Err("Choose --once or --serve".into());
    }
    cfg.serve = serve;
    Ok(Some((cfg, once)))
}

fn once(cfg: Config) -> Result<(), String> {
    let mut ui = Ui::default();
    let disk = disk::Disk::default();
    ui.host.sample();
    let h = thread::spawn(move || {
        let mut h = host::Host::default();
        h.scan_wsl(&cfg.wsl);
        h
    });
    let result = github::Poller::default().refresh(&cfg.repos);
    let err = result.error;
    ui.receive(result);
    ui.host.copy_scan(h.join().unwrap());
    ui.host.io = disk.read();
    ui.host.sample();
    let mut buf = Buffer::empty(Rect::new(0, 0, 146, 30));
    ui.render(&mut buf);
    for y in 0..buf.area.height {
        let line: String = (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect();
        println!("{}", line.trim_end());
    }
    println!(
        "WSL: {} ({})   Docker: {}",
        ui.host.wsl, ui.host.memory, ui.host.docker
    );
    for j in ui.board.jobs.iter().filter(|j| j.running()) {
        println!(
            "{}   {}   {}",
            model::safe(&j.data.name),
            model::safe(j.branch()),
            j.url()
        )
    }
    if err {
        Err("Incomplete GitHub snapshot".into())
    } else {
        Ok(())
    }
}

struct Restore;
impl Drop for Restore {
    fn drop(&mut self) {
        let _ = execute!(
            io::stdout(),
            DisableMouseCapture,
            LeaveAlternateScreen,
            crossterm::cursor::Show
        );
        let _ = terminal::disable_raw_mode();
    }
}
fn monitor(cfg: Config, desktop: bool) -> io::Result<()> {
    let mut poller = github::Poller::default();
    let scope = repositories::Scope::new(cfg.repos.clone());
    let mut web = match dashboard::Dashboard::start(scope.clone(),cfg.source.clone(),&cfg.wsl,poller.client()) {
        Ok(server) => Some(server),
        Err(_) if !cfg.serve && dashboard::read_board(&cfg.repos).is_ok() =>None,
        Err(e)=>return Err(io::Error::new(e.kind(),format!("Cannot start dashboard on {} ({e}). Check for another running instance or different repository settings.",dashboard::ADDR))),
    };
    let disk = disk::Disk::default();
    let attached = web.is_none();
    #[cfg(windows)]
    let mut window = if desktop {
        Some(native::Window::new()?)
    } else {
        None
    };
    let _restore = if cfg.serve || desktop {
        None
    } else {
        terminal::enable_raw_mode()?;
        Some(Restore)
    };
    let mut term = if cfg.serve || desktop {
        None
    } else {
        execute!(io::stdout(), EnterAlternateScreen, EnableMouseCapture)?;
        let mut t = Terminal::new(CrosstermBackend::new(io::stdout()))?;
        t.clear()?;
        Some(t)
    };
    let mut ui = Ui {
        board: Board {
            repos: cfg.repos.clone(),
            ..Default::default()
        },
        configured: cfg.repos.clone(),
        client: poller.client(),
        syncing: true,
        web_active: true,
        ..Default::default()
    };
    let (boards, results) = mpsc::channel();
    let watch = scope.clone();
    let mut active = cfg.repos.clone();
    let (force, requests) = mpsc::sync_channel(1);
    let (hosts, health) = mpsc::channel();
    thread::spawn(move || loop {
        let mut h = host::Host::default();
        h.scan_wsl(&cfg.wsl);
        if hosts.send(h).is_err() {
            break;
        }
        thread::sleep(Duration::from_secs(60))
    });
    thread::spawn(move || loop {
        let data = if attached {
            dashboard::read_board(&active)
                .or_else(|msg| {
                    // Only follow a collector expansion when our own config confirms it.
                    let next = repositories::expanded(cfg.source.as_ref(), &active).ok_or(msg)?;
                    let b = dashboard::read_board(&next)?;
                    active = next;
                    Ok::<_, String>(b)
                })
                .unwrap_or_else(|msg| Board {
                    repos: active.clone(),
                    error: true,
                    notices: vec![msg],
                    updated: now(),
                    ..Default::default()
                })
        } else {
            poller.refresh(&watch.get())
        };
        let delay = Duration::from_secs(if attached { 5 } else { data.poll as u64 });
        if boards.send(Some(data)).is_err() {
            break;
        }
        if matches!(
            requests.recv_timeout(delay),
            Err(mpsc::RecvTimeoutError::Disconnected)
        ) {
            break;
        }
        if boards.send(None).is_err() {
            break;
        }
    });
    let mut last = 0;
    let mut subscribed = cfg.repos.len();
    let mut redraw = true;
    let mut instant = Instant::now() - Duration::from_secs(10);
    loop {
        while let Ok(data) = results.try_recv() {
            if let Some(mut b) = data {
                if b.repos.len() > ui.configured.len() && b.repos.starts_with(&ui.configured) {
                    ui.configured = b.repos.clone();
                    ui.info(format!("Monitoring {} repositories", ui.configured.len()));
                }
                if web.is_some() {
                    b.diagnostics = ui.board.diagnostics.clone();
                }
                ui.receive(b)
            } else {
                ui.syncing = true
            }
            redraw = true
        }
        if let Ok(h) = health.try_recv() {
            ui.host.copy_scan(h);
            redraw = true
        }
        if last != now() {
            last = now();
            if !cfg.serve {
                ui.tick_worktrees();
            }
            ui.host.sample();
            ui.host.io = disk.read();
            if let Some(server) = &mut web {
                if scope.len() > subscribed {
                    subscribed = scope.len();
                    let _ = force.try_send(());
                }
                server.publish(&ui.host, &mut ui.board, last)
            }
            redraw = true
        }
        if cfg.serve {
            thread::sleep(Duration::from_millis(250));
            continue;
        }
        let incoming = if let Some(term) = &mut term {
            if redraw {
                term.draw(|f| ui.render(f.buffer_mut()))?;
                redraw = false;
            }
            if !event::poll(Duration::from_millis(200))? {
                continue;
            }
            event::read()?
        } else {
            #[cfg(windows)]
            {
                let w = window.as_mut().unwrap();
                if redraw {
                    w.draw(&mut ui);
                    redraw = false;
                }
                let Some(event) = w.next() else { continue };
                event
            }
            #[cfg(not(windows))]
            return Err(io::Error::other("Native view requires Windows"));
        };
        match incoming {
            Event::Resize(_, _) => redraw = true,
            Event::Key(k) if k.kind != KeyEventKind::Release => {
                redraw = true;
                if k.modifiers.contains(KeyModifiers::CONTROL) && k.code == KeyCode::Char('c') {
                    break;
                }
                if ui.command_key(k) {
                    continue;
                }
                if ui.detail_key(k.code) {
                    continue;
                }
                if ui.help {
                    ui.help = false;
                    continue;
                }
                match k.code {
                    KeyCode::Char('q' | 'Q') | KeyCode::Esc => break,
                    KeyCode::Char('?' | 'h' | 'H') => ui.help = true,
                    KeyCode::Char(n @ '1'..='8') => ui.change((n as usize) - ('1' as usize)),
                    KeyCode::Char('d' | 'D') => ui.change(5),
                    KeyCode::Char('x' | 'X') => ui.action('x'),
                    KeyCode::Char('m' | 'M') => ui.action('m'),
                    KeyCode::Char('l' | 'L') if ui.tab == 5 => ui.action('l'),
                    KeyCode::Tab | KeyCode::Right => ui.change(ui.tab + 1),
                    KeyCode::BackTab | KeyCode::Left => ui.change(ui.tab + TABS.len() - 1),
                    KeyCode::Char('j') | KeyCode::Down => ui.shift(1),
                    KeyCode::Char('k') | KeyCode::Up => ui.shift(-1),
                    KeyCode::Home => ui.sel = 0,
                    KeyCode::End => ui.shift(isize::MAX),
                    KeyCode::PageUp => ui.shift(-(ui.page as isize)),
                    KeyCode::PageDown => ui.shift(ui.page as isize),
                    KeyCode::Enter => ui.action('g'),
                    KeyCode::Char('i' | 'I') => ui.inspect_selected(),
                    KeyCode::Char(k @ ('g' | 'G' | 'p' | 'P' | 'y' | 'Y' | 'c' | 'C')) => {
                        ui.action(k.to_ascii_lowercase())
                    }
                    KeyCode::Char('f' | 'F') => {
                        ui.change(2);
                        ui.fail_only = !ui.fail_only
                    }
                    KeyCode::Char('+') => {
                        ui.info(host::open("http://127.0.0.1:47871/#repositories"))
                    }
                    KeyCode::Char('b' | 'B') => ui.rotate(),
                    KeyCode::Char('u' | 'U') => {
                        if ui.web_active {
                            ui.info(host::open("http://127.0.0.1:47871/#catchup"))
                        } else {
                            ui.info("Start the local dashboard to open Catch up.")
                        }
                    }
                    KeyCode::Char('a' | 'A') => {
                        ui.info(host::open("http://127.0.0.1:47871/agents"))
                    }
                    KeyCode::Char('n' | 'N') => {
                        if ui.web_active {
                            ui.info(host::open("http://127.0.0.1:47871/attention"))
                        } else {
                            ui.info("Start the local STQueue dashboard to open Inbox.")
                        }
                    }
                    KeyCode::Char('w' | 'W') => {
                        if ui.tab == 7 {
                            ui.action('g')
                        } else if ui.web_active {
                            ui.info(host::open("http://127.0.0.1:47871/"))
                        } else {
                            ui.info("Dashboard unavailable. Check port 47871.")
                        }
                    }
                    KeyCode::Char('r' | 'R') => {
                        if ui.syncing || instant.elapsed() < Duration::from_secs(5) {
                            ui.info("Refresh in progress or cooling down")
                        } else if force.try_send(()).is_ok() {
                            instant = Instant::now();
                            ui.syncing = true
                        }
                    }
                    _ => redraw = false,
                }
            }
            Event::Mouse(m) => {
                redraw = true;
                match m.kind {
                    MouseEventKind::Down(MouseButton::Left) => {
                        ui.click(m.column as usize, m.row as usize)
                    }
                    MouseEventKind::ScrollDown => ui.shift(1),
                    MouseEventKind::ScrollUp => ui.shift(-1),
                    _ => redraw = false,
                }
            }
            _ => {}
        }
    }
    Ok(())
}
pub fn run(desktop: bool) -> Result<(), String> {
    config().and_then(|opt| match opt {
        None => Ok(()),
        Some((cfg, true)) => once(cfg),
        Some((ref cfg, false))
            if !desktop
                && !cfg.serve
                && (!io::stdout().is_terminal() || !io::stdin().is_terminal()) =>
        {
            Err("An interactive terminal is required. Use --once for plain text.".into())
        }
        Some((cfg, false)) => monitor(cfg, desktop).map_err(|e| e.to_string()),
    })
}
