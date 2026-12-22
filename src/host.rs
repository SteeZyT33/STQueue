use crate::github::quiet;
use std::{io::Write, process::Command};

#[derive(Clone, Default)]
pub struct Host {
    pub name: String,
    pub cpu: Option<u64>,
    pub io: crate::disk::Reading,
    pub ram: Option<(u64, u64)>,
    pub disk: Option<u64>,
    pub wsl: String,
    pub docker: String,
    pub memory: String,
    pub sampled: i64,
    pub clock_delta_ms: Option<i64>,
    pub clock_uncertainty_ms: i64,
    pub timesync: String,
    #[cfg(windows)]
    previous: Option<(u64, u64)>,
}
#[cfg(windows)]
mod win {
    use super::*;
    #[repr(C)]
    #[derive(Default)]
    struct Memory {
        len: u32,
        load: u32,
        total: u64,
        available: u64,
        more: [u64; 5],
    }
    #[repr(C)]
    #[derive(Default)]
    struct FileTime {
        lo: u32,
        hi: u32,
    }
    impl FileTime {
        fn ticks(self) -> u64 {
            ((self.hi as u64) << 32) | self.lo as u64
        }
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GlobalMemoryStatusEx(p: *mut Memory) -> i32;
        fn GetSystemTimes(idle: *mut FileTime, kernel: *mut FileTime, user: *mut FileTime) -> i32;
        fn GetDiskFreeSpaceExW(
            path: *const u16,
            free: *mut u64,
            total: *mut u64,
            all: *mut u64,
        ) -> i32;
    }
    pub fn sample(host: &mut Host) {
        let mut memory = Memory {
            len: std::mem::size_of::<Memory>() as u32,
            ..Default::default()
        };
        let (mut idle, mut kernel, mut user) = (
            FileTime::default(),
            FileTime::default(),
            FileTime::default(),
        );
        let mut free = 0u64;
        // Win32 writes into correctly sized, initialized stack buffers. A null
        // path selects the app's current drive. No handles are retained.
        unsafe {
            if GlobalMemoryStatusEx(&mut memory) != 0 {
                host.ram = Some((memory.total - memory.available, memory.total))
            }
            if GetSystemTimes(&mut idle, &mut kernel, &mut user) != 0 {
                let total = kernel.ticks() + user.ticks();
                let idle = idle.ticks();
                if let Some((old_total, old_idle)) = host.previous {
                    let diff = total.saturating_sub(old_total);
                    host.cpu = (100 * diff.saturating_sub(idle.saturating_sub(old_idle)))
                        .checked_div(diff);
                }
                host.previous = Some((total, idle));
            }
            if GetDiskFreeSpaceExW(
                std::ptr::null(),
                &mut free,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            ) != 0
            {
                host.disk = Some(free)
            }
        }
    }
}
pub fn gib(n: u64) -> String {
    format!("{:.1}", n as f64 / 1073741824.0)
}
impl Host {
    pub fn sample(&mut self) {
        self.name = std::env::var("COMPUTERNAME")
            .or_else(|_| std::env::var("HOSTNAME"))
            .unwrap_or_else(|_| "local".into());
        #[cfg(windows)]
        win::sample(self);
    }
    pub fn memory_text(&self) -> String {
        self.ram
            .map(|(n, m)| format!("{}/{} GiB", gib(n), gib(m)))
            .unwrap_or_else(|| "n/a".into())
    }
    pub fn cpu_text(&self) -> String {
        self.cpu
            .map(|n| format!("{n}%"))
            .unwrap_or_else(|| "--".into())
    }
    pub fn scan_wsl(&mut self, distro: &str) {
        self.sampled = crate::model::now();
        self.docker = "unavailable".into();
        self.memory = "unavailable".into();
        if !cfg!(windows) || distro.is_empty() {
            self.wsl = "disabled".into();
            return;
        }
        let query = |a: &[&str]| {
            let mut c = Command::new("wsl.exe");
            c.env("WSL_UTF8", "1").args(a);
            crate::github::output(&mut c, 5).ok().map(|(_, s)| {
                String::from_utf8_lossy(&s)
                    .replace('\0', "")
                    .trim()
                    .to_owned()
            })
        };
        let Some(names) = query(&["--list", "--running", "--quiet"]) else {
            self.wsl = "unknown".into();
            return;
        };
        if !names.lines().any(|s| s.trim().eq_ignore_ascii_case(distro)) {
            self.wsl = format!("{distro} not running");
            return;
        }
        self.wsl = format!("{distro} running");
        let ms = || (time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64;
        let before = ms();
        let clock = query(&["-d", distro, "--cd", "~", "--exec", "/bin/date", "+%s%3N"]);
        let after = ms();
        self.clock_uncertainty_ms = (after - before).abs() / 2 + 1;
        self.clock_delta_ms = clock
            .and_then(|x| x.parse::<i64>().ok())
            .filter(|v| *v > 0 && *v < i64::MAX / 2)
            .map(|v| v - (before + after) / 2);
        self.timesync = query(&[
            "-d",
            distro,
            "--cd",
            "~",
            "--exec",
            "/usr/bin/systemctl",
            "is-active",
            "systemd-timesyncd",
        ])
        .unwrap_or_default();
        if let Some(raw) = query(&[
            "-d",
            distro,
            "--cd",
            "~",
            "--exec",
            "/bin/cat",
            "/proc/meminfo",
        ]) {
            let val = |key: &str| {
                raw.lines()
                    .find(|s| s.starts_with(key))
                    .and_then(|s| s.split_whitespace().nth(1)?.parse::<u64>().ok())
            };
            if let (Some(total), Some(free)) = (val("MemTotal:"), val("MemAvailable:")) {
                self.memory = format!(
                    "{}/{} GiB",
                    gib(total.saturating_sub(free) * 1024),
                    gib(total * 1024)
                );
            }
        }
        if let Some(status) = query(&[
            "-d",
            distro,
            "--cd",
            "~",
            "--exec",
            "/usr/bin/systemctl",
            "is-active",
            "docker",
        ]) {
            if !status.is_empty() {
                self.docker = status
            }
        }
    }
    pub fn copy_scan(&mut self, other: Host) {
        self.sampled = other.sampled;
        self.wsl = other.wsl;
        self.docker = other.docker;
        self.memory = other.memory;
        self.clock_delta_ms = other.clock_delta_ms;
        self.clock_uncertainty_ms = other.clock_uncertainty_ms;
        self.timesync = other.timesync;
    }
}

fn dashboard_page(url: &str) -> bool {
    let Some(path) = url.strip_prefix("http://127.0.0.1:47871/") else {
        return false;
    };
    matches!(
        path,
        "" | "artifacts"
            | "conflicts"
            | "worktrees"
            | "agents"
            | "attention"
            | "#catchup"
            | "#repositories"
    ) || path.strip_prefix("#handoff/").is_some_and(|key| {
        key.parse::<u64>()
            .is_ok_and(|id| id > 0 && id.to_string() == key)
    }) || path.strip_prefix("worktrees#").is_some_and(|key| {
        matches!(
            crate::investigation::key(&format!("/{key}")),
            Some(crate::investigation::Key::Graph(_) | crate::investigation::Key::Review(_))
        )
    })
}
#[test]
fn dashboard_links_are_local_and_typed() {
    for path in [
        "worktrees#graph/0",
        "#handoff/42",
        "worktrees#review/1",
        "#repositories",
        "#catchup",
        "agents",
        "attention",
    ] {
        assert!(dashboard_page(&format!("http://127.0.0.1:47871/{path}")));
    }
    for path in [
        "worktrees#graph/../1",
        "#handoff/0",
        "#handoff/42?send=1",
        "worktrees#investigate/1/2",
        "worktrees#review/1?secret",
        "api/status",
        "//other",
    ] {
        assert!(!dashboard_page(&format!("http://127.0.0.1:47871/{path}")));
    }
}
pub fn open(url: &str) -> String {
    if !url.starts_with("https://github.com/") && !dashboard_page(url) {
        return "Invalid GitHub link".into();
    }
    let tool = if cfg!(windows) {
        "explorer.exe"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let mut cmd = Command::new(tool);
    quiet(&mut cmd);
    match cmd.arg(url).spawn() {
        Ok(mut child) => {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            if url.starts_with("http://127.") {
                "Opening STQueue".into()
            } else {
                "Opening GitHub".into()
            }
        }
        Err(e) => e.to_string(),
    }
}
pub fn copy(value: &str, description: &str) -> String {
    let tool = if cfg!(windows) {
        "clip.exe"
    } else if cfg!(target_os = "macos") {
        "pbcopy"
    } else {
        "wl-copy"
    };
    let mut cmd = Command::new(tool);
    quiet(&mut cmd);
    let done = cmd
        .stdin(std::process::Stdio::piped())
        .spawn()
        .and_then(|mut p| {
            let mut input = p.stdin.take().unwrap();
            if cfg!(windows) && !value.is_ascii() {
                // clip.exe otherwise interprets UTF-8 as the console code page.
                let wide: Vec<_> = value.encode_utf16().flat_map(u16::to_le_bytes).collect();
                input.write_all(&wide)?;
            } else {
                input.write_all(value.as_bytes())?;
            }
            drop(input);
            p.wait()
        });
    if done.is_ok_and(|c| c.success()) {
        format!("{description} copied")
    } else {
        "Clipboard unavailable".into()
    }
}
