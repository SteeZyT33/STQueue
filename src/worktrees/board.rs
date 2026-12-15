//! Condensed worktree rows. Expensive text belongs to the selected row only.
use super::*;
pub(crate) struct Row {
    pub state: String,
    pub title: String,
    pub stat: String,
    pub sync: String,
    pub owner: String,
    pub tone: &'static str,
    pub detail: Vec<(&'static str, String)>,
}
impl Report {
    pub(crate) fn counts(&self) -> [usize; 4] {
        let shared = self.flags.iter().filter(|f| f.level == "overlap").count();
        [
            self.tasks.iter().filter(|t| t.worktree.is_some()).count(),
            self.tasks.iter().filter(|t| t.pr.is_some()).count(),
            self.flags.len() - shared + self.warnings.len(),
            shared,
        ]
    }
    pub(crate) fn board(&self, tab: usize, selected: usize) -> Vec<Row> {
        let mut rows = vec![];
        if tab >= 2 {
            if tab == 2 {
                for w in &self.warnings {
                    rows.push(Row {
                        state: "CHECK".into(),
                        sync: String::new(),
                        title: w.clone(),
                        stat: "Scan".into(),
                        owner: String::new(),
                        tone: "review",
                        detail: vec![("Warning", w.clone())],
                    });
                }
            }
            for f in self
                .flags
                .iter()
                .filter(|f| (f.level == "overlap") == (tab == 3))
            {
                let tone = match f.level.as_str() {
                    "conflict" => "conflict",
                    "overlap" => "shared",
                    _ => "review",
                };
                let mut detail = vec![];
                if rows.len() == selected {
                    detail.push(("Branches", format!("{}  /  {}", f.left, f.right)));
                    if tab == 3 {
                        if let Some((why, files)) = f.why.split_once(" · ") {
                            detail.push(("Overlap", why.into()));
                            for path in files.split(", ") {
                                detail.push(("Path", path.into()))
                            }
                        } else {
                            detail.push(("Overlap", f.why.clone()))
                        }
                    } else {
                        detail.push(("Reason", f.why.clone()))
                    }
                    detail.push(("Next", f.next.clone()));
                }
                let short = |name: &str| {
                    if name.starts_with('#') {
                        name.split_whitespace().next().unwrap_or(name).to_owned()
                    } else {
                        name.to_owned()
                    }
                };
                rows.push(Row {
                    state: tone.to_uppercase(),
                    sync: String::new(),
                    title: format!("{}  /  {}", f.left, f.right),
                    stat: if tab == 3 {
                        f.why
                            .split_once(" · ")
                            .map(|(s, _)| s.replace("path(s)", "paths"))
                            .unwrap_or_default()
                    } else {
                        short(&f.right)
                    },
                    owner: short(&f.left),
                    tone,
                    detail,
                });
            }
        } else {
            for t in self.tasks.iter().filter(|t| {
                if tab == 0 {
                    t.worktree.is_some()
                } else {
                    t.pr.is_some()
                }
            }) {
                let mut detail = vec![];
                let c = t.checkout.as_ref();
                let state = c
                    .map(|x| x.pr_state.as_str())
                    .filter(|v| !v.is_empty())
                    .unwrap_or(if t.pr.is_some() { "open" } else { "local" });
                let tone = match state {
                    "blocked" | "conflicting" => "conflict",
                    "merged" | "closed" => "dim",
                    _ if t.uncommitted > 0 => "review",
                    _ => "ok",
                };
                let owner = t
                    .assignment
                    .as_ref()
                    .map(|a| a.agent.as_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or(if t.owner.is_empty() {
                        &t.author
                    } else {
                        &t.owner
                    })
                    .to_owned();
                if rows.len() == selected {
                    if !t.name.is_empty() && t.name != t.branch {
                        detail.push(("Task", t.name.clone()));
                    }
                    if let Some(c) = c {
                        detail.push(("Base", c.summary()))
                    }
                    if let Some(path) = &t.worktree {
                        detail.push(("Folder", path.clone()))
                    }
                    if let Some(a) = &t.assignment {
                        detail.push((
                            "Agent",
                            format!("{}   ·   {}", owner, crate::model::clock(a.at)),
                        ));
                        detail.push(("Intent", a.intent.clone()));
                        for path in &a.paths {
                            detail.push(("Scope", path.clone()))
                        }
                    }
                    if let Some(track) = &t.tracking {
                        detail.push(("Tracking", track.clone()))
                    }
                    detail.push(("Commit", t.sha.clone()));
                    for d in &t.decisions {
                        detail.push((
                            "Decision",
                            format!("{} {} {} · {}", d.op, d.key, d.value, d.evidence),
                        ))
                    }
                    for c in &t.contracts {
                        detail.push(("Contract", c.clone()))
                    }
                }
                let title = if tab == 0 {
                    t.label()
                } else {
                    format!(
                        "#{}  {}",
                        t.pr.unwrap_or_default(),
                        if t.name.is_empty() {
                            &t.branch
                        } else {
                            &t.name
                        }
                    )
                };
                if tab == 1 && rows.len() == selected {
                    detail.insert(0, ("Branch", t.branch.clone()))
                }
                rows.push(Row {
                    state: state.to_uppercase(),
                    sync: c.map(|c| c.counts()).unwrap_or_default(),
                    title,
                    stat: if tab == 0 {
                        if t.uncommitted > 0 {
                            format!("{} edits", t.uncommitted)
                        } else {
                            "Clean".into()
                        }
                    } else {
                        format!("{} paths", t.paths.len())
                    },
                    owner,
                    tone,
                    detail,
                });
            }
        }
        rows
    }
}
