//! Local, declarative configuration. A repository cannot opt itself in.
use serde::Deserialize;
use std::{collections::HashSet, fs, sync::OnceLock};
#[derive(Debug, Default, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Minimum {
    pub key: String,
    pub phrases: Vec<String>,
}
#[derive(Debug, Default, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Binding {
    pub name: String,
    pub platform: String,
    pub slot: u8,
    pub id: u64,
}
#[derive(Debug, Default, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Project {
    pub repo: String,
    pub id: u64,
    provider: String,
    pub notes: Vec<String>,
    pub minimums: Vec<Minimum>,
    pub runners: Vec<Binding>,
}
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Config {
    pub machine: String,
    projects: Vec<Project>,
}
impl Config {
    fn parse(data: &[u8]) -> Option<Self> {
        let c: Self = serde_json::from_slice(data).ok()?;
        let mut names = HashSet::new();
        let mut ids = HashSet::new();
        let mut slots = HashSet::new();
        if !c.machine.is_empty()
            && (!(2..=12).contains(&c.machine.len())
                || !c
                    .machine
                    .bytes()
                    .all(|x| x.is_ascii_uppercase() || x.is_ascii_digit()))
        {
            return None;
        }
        for p in &c.projects {
            if !crate::model::valid_repo(&p.repo)
                || p.id == 0
                || !names.insert(p.repo.to_ascii_lowercase())
                || !ids.insert(p.id)
                || !matches!(p.provider.as_str(), "" | "stats-magic-v1")
            {
                return None;
            }
            if p.notes.iter().any(|p| {
                !p.ends_with('/') || p.starts_with('/') || p.contains("..") || p.contains('\\')
            }) {
                return None;
            }
            if p.minimums
                .iter()
                .any(|m| !m.key.contains('#') || m.phrases.iter().any(|s| s.trim().is_empty()))
            {
                return None;
            }
            let mut runner_ids = HashSet::new();
            for b in &p.runners {
                if b.id == 0
                    || !runner_ids.insert(b.id)
                    || !(1..=99).contains(&b.slot)
                    || !matches!(b.platform.as_str(), "LINUX" | "WIN")
                    || !slots.insert((b.platform.clone(), b.slot))
                {
                    return None;
                }
            }
        }
        Some(c)
    }
    pub fn find(&self, repo: &str) -> Option<&Project> {
        self.projects
            .iter()
            .find(|p| p.repo.eq_ignore_ascii_case(repo))
    }
    pub fn managed(&self, repo: &str, id: u64) -> bool {
        self.find(repo)
            .is_some_and(|p| p.id == id && id != 0 && p.provider == "stats-magic-v1")
    }
    pub fn reserved(&self, platform: &str, slot: u8) -> bool {
        self.projects
            .iter()
            .flat_map(|p| &p.runners)
            .any(|b| b.platform == platform && b.slot == slot)
    }
}
fn read() -> Option<Config> {
    let path = std::env::current_exe()
        .ok()?
        .parent()?
        .join(".local/integrations.json");
    match fs::symlink_metadata(&path) {
        Ok(m) if m.is_file() && m.len() <= 65536 => Config::parse(&fs::read(path).ok()?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(Config::default()),
        _ => None,
    }
}
pub(crate) fn current() -> &'static Config {
    static C: OnceLock<Config> = OnceLock::new();
    C.get_or_init(|| read().unwrap_or_default())
}
pub(crate) fn enabled(repo: &str, id: u64) -> bool {
    current().managed(repo, id) && read().is_some_and(|c| c.managed(repo, id))
}
pub(crate) fn inventory(repo: &str, id: u64, branch: &str) -> (bool, Option<&'static str>) {
    let Some(c) = read() else {
        return (false, Some("Invalid integrations.json. Inventory only"));
    };
    let Some(p) = c.find(repo) else {
        return (false, None);
    };
    if p.id != id {
        return (false, Some("Integration ID mismatch. Inventory only"));
    }
    if p.provider.is_empty() {
        return (false, None);
    }
    if branch != crate::artifacts::adapter::BRANCH {
        return (false, Some("Unsupported archive branch. Inventory only"));
    }
    if !current().managed(repo, id) {
        return (false, Some("Restart STQueue to activate this integration"));
    }
    (true, None)
}
#[test]
fn pin_name_and_id() {
    let c =
        Config::parse(br#"{"projects":[{"repo":"team/one","id":43,"provider":"stats-magic-v1"}]}"#)
            .unwrap();
    assert!(c.managed("TEAM/One", 43));
    assert!(!c.managed("team/one", 44));
    assert!(!c.managed("team/two", 43));
    assert!(
        Config::parse(br#"{"projects":[{"repo":"a/b","id":5},{"repo":"A/B","id":6}]}"#).is_none()
    );
    assert!(Config::parse(br#"{"machine":"..","projects":[]}"#).is_none());
}
