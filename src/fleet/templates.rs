//! Local, declarative expectations. No executable text, paths, credentials or grants.
use super::*;
use rusqlite::{Connection, OptionalExtension};
use std::path::PathBuf;
pub(super) const TOOLS: [&str; 7] = ["git", "node", "python", "rust", "pwsh", "dotnet", "java"];
const ERROR: &str = "Template storage unavailable. Check the local STQueue data directory.";
const STALE: &str = "Templates changed. Refresh and review the latest version.";
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Template {
    pub id: u64,
    pub name: String,
    pub platform: String,
    pub labels: Vec<String>,
    pub tools: Vec<String>,
    pub disk_gib: u64,
    pub ram_gib: u64,
}
impl Template {
    fn validate(&self) -> Result<(), String> {
        if !matches!(self.platform.as_str(), "LINUX" | "WIN")
            || !(1..=48).contains(&self.name.len())
            || self.name.trim() != self.name
            || !self
                .name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b" ._-()+".contains(&b))
            || !self.name.as_bytes()[0].is_ascii_alphanumeric()
            || ["Linux base", "Windows base"]
                .iter()
                .any(|n| self.name.eq_ignore_ascii_case(n))
        {
            return Err(
                "Use a unique 1–48 character name starting with a letter or number.".into(),
            );
        }
        if self.labels.len() > 5
            || self.labels.iter().enumerate().any(|(i, s)| {
                !safe_arg(s)
                    || s.len() > 32
                    || s.to_ascii_lowercase() != *s
                    || s.starts_with("stq-")
                    || matches!(
                        s.as_str(),
                        "self-hosted"
                            | "linux"
                            | "windows"
                            | "macos"
                            | "x86"
                            | "x64"
                            | "arm"
                            | "arm64"
                    )
                    || self.labels[..i].contains(s)
            })
        {
            return Err("Use up to five unique lowercase labels of 1–32 letters, digits, dots, dashes or underscores. OS, architecture and stq-* labels are reserved.".into());
        }
        if self
            .tools
            .iter()
            .enumerate()
            .any(|(i, s)| !TOOLS.contains(&s.as_str()) || self.tools[..i].contains(s))
            || self.disk_gib > 4096
            || self.ram_gib > 1024
        {
            return Err("Choose listed tools and valid whole GiB thresholds.".into());
        }
        Ok(())
    }
    // Only a single ASCII word crosses both PowerShell process boundaries.
    pub fn encoded(&self) -> Result<String, String> {
        self.validate()?;
        let mut word = String::from("L");
        for byte in self.labels.join(",").bytes() {
            use std::fmt::Write;
            let _ = write!(word, "{byte:02X}");
        }
        Ok(word)
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Reference {
    rid: u64,
    repo: String,
    registered: String,
    template: u64,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(super) struct Library {
    pub revision: u64,
    items: Vec<Template>,
    links: Vec<Reference>,
    #[serde(skip)]
    unavailable: bool,
}
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub(super) enum Edit {
    Save { item: Template },
    Delete { id: u64 },
    Compare { repo: String, runner: u64, id: u64 },
    Forget { rid: u64, registered: String },
}
fn database() -> Result<Connection, String> {
    let dir: PathBuf = std::env::current_exe()
        .map_err(|_| ERROR)?
        .with_file_name(".local");
    std::fs::create_dir_all(&dir).map_err(|_| ERROR)?;
    let file = dir.join("runner-templates.sqlite3");
    if dir.is_symlink() || file.is_symlink() {
        return Err(ERROR.into());
    }
    let db = Connection::open(file).map_err(|_| ERROR)?;
    db.busy_timeout(std::time::Duration::from_millis(500))
        .map_err(|_| ERROR)?;
    Ok(db)
}
impl Library {
    fn read(db: &Connection) -> Result<Self, String> {
        db.execute_batch("CREATE TABLE IF NOT EXISTS library (id INTEGER PRIMARY KEY, rev INTEGER NOT NULL, data TEXT NOT NULL)").map_err(|_|ERROR)?;
        let row = db
            .query_row("SELECT rev,data FROM library WHERE id=1", [], |r| {
                Ok((r.get::<_, u64>(0)?, r.get::<_, String>(1)?))
            })
            .optional()
            .map_err(|_| ERROR)?;
        let Some((rev, raw)) = row else {
            return Ok(Self::default());
        };
        let lib: Self = serde_json::from_str(&raw).map_err(|_| ERROR)?;
        if rev != lib.revision || lib.items.iter().any(|p| p.validate().is_err() || p.id == 0) {
            return Err(ERROR.into());
        }
        Ok(lib)
    }
    pub fn open() -> Self {
        database()
            .and_then(|db| Self::read(&db))
            .unwrap_or_else(|_| Self {
                unavailable: true,
                ..Self::default()
            })
    }
    pub fn view(&self) -> Value {
        json!({"revision":self.revision,"items":self.items,"links":self.links,"tools":TOOLS,"unavailable":self.unavailable})
    }
    fn commit(&mut self, mut next: Self, db: &Connection) -> Result<(), String> {
        next.revision = self.revision.checked_add(1).ok_or(ERROR)?;
        let data = serde_json::to_string(&next).map_err(|_| ERROR)?;
        let n = if self.revision == 0 {
            db.execute("INSERT OR IGNORE INTO library VALUES(1,1,?1)", [&data])
        } else {
            db.execute(
                "UPDATE library SET rev=rev+1,data=?1 WHERE id=1 AND rev=?2",
                rusqlite::params![data, self.revision],
            )
        }
        .map_err(|_| ERROR)?;
        if n != 1 {
            return Err(STALE.into());
        }
        *self = next;
        Ok(())
    }
    pub fn find(&self, id: u64, platform: &str) -> Result<&Template, String> {
        self.items
            .iter()
            .find(|p| id != 0 && p.id == id && p.platform == platform)
            .ok_or_else(|| STALE.into())
    }
    pub fn assigned(&self, p: &Plan) -> Option<&Template> {
        let link = self
            .links
            .iter()
            .find(|r| r.rid == p.rid && r.registered == p.registered)?;
        self.find(link.template, &p.target.platform).ok()
    }
    fn link(&mut self, p: &Plan, id: u64) -> Result<(), String> {
        if id > 0 {
            self.find(id, &p.target.platform)?;
        }
        self.links
            .retain(|v| v.rid != p.rid || v.registered != p.registered);
        if id > 0 {
            self.links.push(Reference {
                rid: p.rid,
                repo: p.repo.clone(),
                registered: p.registered.clone(),
                template: id,
            })
        }
        Ok(())
    }
    pub fn installed(&mut self, p: &Plan) -> Result<(), String> {
        let id = p.template.as_ref().map_or(0, |v| v.id);
        if id == 0 && self.assigned(p).is_none() {
            return Ok(());
        }
        let mut next = self.clone();
        next.link(p, id)?;
        self.commit(next, &database()?)
    }
    fn change(&mut self, edit: Edit, engine: &maintenance::Engine) -> Result<(), String> {
        match edit {
            Edit::Save { mut item } => {
                item.validate()?;
                if self
                    .items
                    .iter()
                    .any(|p| p.id != item.id && p.name.eq_ignore_ascii_case(&item.name))
                {
                    return Err("That name is in use.".into());
                }
                if item.id == 0 {
                    if self.items.len() >= 32 {
                        return Err("This PC already has 32 custom templates.".into());
                    }
                    item.id = self.revision.checked_add(1).ok_or(ERROR)?;
                    self.items.push(item);
                } else {
                    let old = self
                        .items
                        .iter_mut()
                        .find(|p| p.id == item.id)
                        .ok_or(STALE)?;
                    if old.platform != item.platform
                        && self.links.iter().any(|l| l.template == item.id)
                    {
                        return Err("Detach its comparisons before changing platform.".into());
                    }
                    *old = item;
                }
            }
            Edit::Delete { id } => {
                if self.links.iter().any(|l| l.template == id) {
                    return Err("Detach its comparisons before deleting this template.".into());
                }
                let index = self.items.iter().position(|v| v.id == id).ok_or(STALE)?;
                self.items.remove(index);
            }
            Edit::Compare { repo, runner, id } => {
                let p = engine
                    .subjects()
                    .find(|s| s.plan.repo == repo && s.plan.id == runner)
                    .ok_or("Local registration changed. Refresh Health.")?
                    .plan;
                self.link(p, id)?;
            }
            Edit::Forget { rid, registered } => {
                let index = self
                    .links
                    .iter()
                    .position(|v| v.rid == rid && v.registered == registered)
                    .ok_or(STALE)?;
                self.links.remove(index);
            }
        }
        Ok(())
    }
    pub fn edit(
        &mut self,
        revision: u64,
        edit: Edit,
        engine: &maintenance::Engine,
    ) -> Result<(), String> {
        if self.unavailable {
            return Err(ERROR.into());
        }
        if self.revision != revision {
            return Err(STALE.into());
        }
        let mut next = self.clone();
        next.change(edit, engine)?;
        self.commit(next, &database()?)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn item() -> Template {
        Template {
            id: 0,
            name: "API builder".into(),
            platform: "LINUX".into(),
            labels: vec!["api".into(), "v2".into()],
            tools: vec!["git".into()],
            disk_gib: 12,
            ram_gib: 2,
        }
    }
    #[test]
    fn persistent_edits_and_concurrent_writes() {
        let db = Connection::open_in_memory().unwrap();
        let mut a = Library::read(&db).unwrap();
        let mut stale = a.clone();
        let engine = maintenance::Engine::default();
        let mut next = a.clone();
        next.change(Edit::Save { item: item() }, &engine).unwrap();
        a.commit(next, &db).unwrap();
        assert!(stale.commit(a.clone(), &db).is_err());
        let mut b = Library::read(&db).unwrap();
        assert_eq!(b.revision, 1);
        assert!(b.change(Edit::Save { item: item() }, &engine).is_err());
        let mut edited = item();
        edited.id = 1;
        edited.name = "Renamed".into();
        b.change(
            Edit::Save {
                item: edited.clone(),
            },
            &engine,
        )
        .unwrap();
        assert_eq!(b.find(1, "LINUX").unwrap(), &edited);
        assert!(b.find(1, "WIN").is_err());
        b.links.push(Reference {
            registered: "test".into(),
            rid: 1,
            repo: "one/two".into(),
            template: 1,
        });
        assert!(b.change(Edit::Delete { id: 1 }, &engine).is_err());
        b.change(
            Edit::Forget {
                rid: 1,
                registered: "test".into(),
            },
            &engine,
        )
        .unwrap();
        b.change(Edit::Delete { id: 1 }, &engine).unwrap();
        a.commit(b, &db).unwrap();
        assert!(Library::read(&db).unwrap().items.is_empty());
    }
    #[test]
    fn comparison_is_scoped_and_never_a_service_action() {
        let stamp = now();
        let mut b = crate::model::Board {
            updated: stamp,
            poll: 60,
            ..Default::default()
        };
        let repo = "owner/example".to_string();
        b.repos.push(repo.clone());
        b.artifacts.inventories.push(crate::artifacts::Inventory {
            repo: repo.clone(),
            rid: 51,
            ..Default::default()
        });
        b.runners.push(Runner {
            repo: repo.clone(),
            name: name("LINUX", 7),
            id: 23,
            status: "online".into(),
            os: "Linux".into(),
            ..Default::default()
        });
        let mgr = Manager {
            distro: "Ubuntu".into(),
            ..Manager::default()
        };
        mgr.tick(&b, &json!({}), stamp);
        let state = mgr.state.lock().unwrap();
        let mut catalog = Library::default();
        catalog
            .change(Edit::Save { item: item() }, &state.engine)
            .unwrap();
        let edit = |repo: String, runner, id| Edit::Compare { repo, runner, id };
        assert!(catalog
            .change(edit("owner/other".into(), 23, 1), &state.engine)
            .is_err());
        assert!(catalog
            .change(edit(repo.clone(), 24, 1), &state.engine)
            .is_err());
        catalog
            .change(edit(repo.clone(), 23, 1), &state.engine)
            .unwrap();
        let mut plan = state.engine.subjects().next().unwrap().plan.clone();
        assert_eq!(catalog.assigned(&plan).unwrap().name, "API builder");
        plan.rid = 52;
        assert!(catalog.assigned(&plan).is_none());
        catalog.change(edit(repo, 23, 0), &state.engine).unwrap();
        assert!(catalog.links.is_empty());
        assert!(!state.running && state.pending.is_none());
    }
    #[test]
    fn stale_or_unexpected_template_requests_are_rejected_locally() {
        let mgr = Manager::default();
        for raw in [
            r#"{"action":"templates","revision":7,"edit":{"kind":"delete","id":1}}"#,
            r#"{"action":"templates","revision":0,"edit":{"kind":"compare","id":1,"runner":123,"repo":"owner/test","command":"x"}}"#,
            r#"{"action":"inspect","unit":"example.service"}"#,
            r#"{"action":"plan","op":"install","repo":"owner/test","template":1,"revision":0,"labels":["custom"]}"#,
        ] {
            assert!(mgr.handle(raw.as_bytes())["error"].is_string(), "{raw}")
        }
    }
    #[test]
    fn declarative_labels_only() {
        assert_eq!(item().encoded().unwrap(), "L6170692C7632");
        for s in [
            "", "x y", "a,foo", "-flag", "api", "stq-win", "linux", "x64", "$(echo)", "a/b", "X",
            "x;id", "a\nb",
        ] {
            let mut p = item();
            p.labels.push(s.into());
            assert!(p.encoded().is_err(), "{s}");
        }
        let mut p = item();
        p.tools.push("sh".into());
        assert!(p.validate().is_err());
        assert!(serde_json::from_str::<Edit>(r#"{"kind":"delete","id":1,"command":"x"}"#).is_err());
    }
}
