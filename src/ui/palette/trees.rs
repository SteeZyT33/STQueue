use super::*;
#[derive(Default)]
pub(super) struct TreeView {
    pub tab: Option<usize>,
    pub expanded: bool,
    pub offset: usize,
    pub max: usize,
}
impl Palette {
    pub(super) fn tree_tab(&mut self, tab: usize) {
        self.trees = TreeView {
            tab: Some(tab),
            ..Default::default()
        };
        self.selected = 0;
        self.first = 0;
        self.notice.clear();
    }
    pub(super) fn tree_input(&mut self, key: K) -> bool {
        let tab = self.trees.tab.unwrap_or_default();
        match key {
            K::Char(n @ '1'..='4') => self.tree_tab(n as usize - '1' as usize),
            K::Right | K::Tab => self.tree_tab((tab + 1) % 4),
            K::Left | K::BackTab => self.tree_tab((tab + 3) % 4),
            K::Enter if self.count > 0 => {
                self.trees.expanded = !self.trees.expanded;
                self.trees.offset = 0
            }
            K::Esc if self.trees.expanded => self.trees.expanded = false,
            K::Home if self.trees.expanded => self.trees.offset = 0,
            _ => return false,
        }
        true
    }
    pub(super) fn draw_trees(&mut self, s: &mut Screen) {
        let (w, h) = (s.w, s.h);
        let (running, snapshot) = self.watch.state(&self.repo);
        s.heading(0);
        s.bold(1, 0, 18, "STQ  /  WORKTREES", TEXT);
        s.at(21, 0, w - 36, &self.repo, TEXT);
        s.right(w - 1, 0, 13, "[ Esc Back ]", TEXT);
        let Some(r) = snapshot else {
            s.at(
                2,
                3,
                w - 4,
                "Checking branches, worktrees and open PRs…",
                SUB,
            );
            return;
        };
        let counts = r.counts();
        let tab = *self.trees.tab.get_or_insert_with(|| {
            if counts[2] > 0 {
                2
            } else if counts[0] == 0 {
                1
            } else {
                0
            }
        });
        for (i, label) in ["Local", "Open PRs", "Alerts", "Shared"].iter().enumerate() {
            let x = w * i / 4;
            let color = if i == 2 && counts[i] > 0 {
                if r.flags.iter().any(|f| f.level == "conflict") {
                    RED
                } else {
                    YELLOW
                }
            } else if i == tab {
                AMBER
            } else {
                SUB
            };
            let text = format!("{} {}  {}", i + 1, label, counts[i]);
            s.write(x + 1, 2, w / 4 - 1, &text, color, i == tab);
            s.at(
                x,
                3,
                w / 4,
                &"─".repeat(w / 4),
                if i == tab { color } else { DIM },
            );
        }
        let stale = now() - r.checked > 360;
        let status = if running {
            "Refreshing"
        } else if stale {
            "Stale scan"
        } else {
            "Checked"
        };
        s.right(
            w - 2,
            1,
            25,
            &format!("{status} {}", clock(r.checked)),
            if stale { YELLOW } else { SUB },
        );
        let count = counts[tab];
        self.count = count;
        self.selected = self.selected.min(count.saturating_sub(1));
        if count == 0 {
            self.trees.expanded = false
        }
        let rows = r.board(tab, self.selected);
        let expanded = self.trees.expanded;
        let sync = w >= 118 && tab == 0;
        let cols = if sync {
            (w - 54, w - 20)
        } else if w >= 100 {
            (w - 37, w - 20)
        } else {
            (w - 15, w)
        };
        let show = if expanded {
            0
        } else {
            (h.saturating_sub(12) * 3 / 5).max(2).min(count)
        };
        self.limit = show.max(1);
        self.first = self.selected / self.limit * self.limit;
        let summary = if tab == 0 {
            "BRANCH"
        } else if tab == 1 {
            "PULL REQUEST"
        } else {
            "BRANCH PAIR"
        };
        if !expanded {
            s.heading(5);
            s.bold(2, 5, 11, "STATE", TEXT);
            s.bold(15, 5, cols.0 - 16, summary, TEXT);
            if sync {
                s.bold(w - 38, 5, 17, "↓ BEHIND  ↑ AHEAD", TEXT)
            }
            s.bold(
                cols.0,
                5,
                14,
                ["CHANGES", "PATCH", "RIGHT", "OVERLAP"][tab],
                TEXT,
            );
            if cols.1 < w {
                s.bold(cols.1, 5, 18, if tab < 2 { "OWNER" } else { "LEFT" }, TEXT)
            }
            if count == 0 {
                s.at(
                    2,
                    7,
                    w - 4,
                    [
                        "No local worktrees.",
                        "No open pull requests.",
                        "No conflicts or reviews flagged.",
                        "No shared paths detected.",
                    ][tab],
                    SUB,
                )
            }
            for (i, row) in rows.iter().enumerate().skip(self.first).take(show) {
                let y = 6 + i - self.first;
                let color = match row.tone {
                    "review" => YELLOW,
                    "conflict" => RED,
                    "shared" => TEXT,
                    "ok" => GREEN,
                    _ => SUB,
                };
                let pick = i == self.selected;
                if pick {
                    s.bold(0, y, 1, "›", color)
                }
                s.write(2, y, 12, &row.state, color, pick);
                s.write(15, y, cols.0 - 16, &row.title, TEXT, pick);
                if sync {
                    s.at(
                        w - 38,
                        y,
                        17,
                        &row.sync,
                        if row.sync == "In sync" { GREEN } else { SUB },
                    )
                }
                s.at(
                    cols.0,
                    y,
                    cols.1 - cols.0 - 1,
                    &row.stat,
                    if row.stat == "Clean" { GREEN } else { SUB },
                );
                if cols.1 < w {
                    s.at(cols.1, y, w - cols.1 - 1, &row.owner, SUB)
                }
                if pick {
                    s.pick(0, y, w, 1)
                }
            }
        }
        if let Some(row) = rows.get(self.selected) {
            let top = if expanded { 5 } else { 7 + show };
            let room = h.saturating_sub(top + 4);
            s.bg(top, 1, PANE);
            s.bold(2, top, w - 20, &row.title, AMBER);
            s.right(
                w - 2,
                top,
                15,
                &format!("{} / {}", self.selected + 1, count),
                SUB,
            );
            let mut details = vec![];
            for (label, text) in &row.detail {
                if text.is_empty() {
                    continue;
                }
                let mut lines = Vec::new();
                wrap(&mut lines, TEXT, text, w - 16);
                for (i, (_, line)) in lines.into_iter().enumerate() {
                    details.push((if i == 0 { *label } else { "" }, line));
                }
            }
            self.trees.max = details.len().saturating_sub(room);
            self.trees.offset = self.trees.offset.min(self.trees.max);
            if expanded {
                self.limit = room.max(1)
            }
            for (i, (label, line)) in details
                .iter()
                .skip(self.trees.offset)
                .take(room)
                .enumerate()
            {
                s.at(2, top + 1 + i, 10, label, SUB);
                s.at(
                    14,
                    top + 1 + i,
                    w - 16,
                    line,
                    if *label == "Next" { AMBER } else { TEXT },
                );
            }
            if self.trees.max > 0 {
                let more = if expanded {
                    format!(
                        "Lines {}–{} / {}  ·  ↑↓ scroll",
                        self.trees.offset + 1,
                        self.trees.offset + room,
                        details.len()
                    )
                } else {
                    "Enter  View full details".into()
                };
                s.at(2, h - 3, w - 4, &more, AMBER);
            }
        }
        if !self.notice.is_empty() {
            s.at(2, h - 2, w - 4, &self.notice, YELLOW)
        }
        s.bg(h - 1, 1, PANE);
        let hint = if expanded {
            "↑↓ scroll   Enter back   X copy   V trace   F3 close"
        } else if w < 90 {
            "←→ tabs  ↑↓ row  Enter details  G graph  L releases  F3 close"
        } else {
            "←→ tabs  ↑↓ row  Enter details  G graph  L releases  T worktrees  V trace  X copy  R refresh  F3 close"
        };
        s.at(1, h - 1, w - 2, hint, AMBER);
    }
}
