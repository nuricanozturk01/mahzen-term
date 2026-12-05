//! Jobs: what is running in every pane of every tab and workspace, for how long, and what finished a moment ago.
//! Only a terminal knows this. The app reads the processes; this module tracks them and describes card and panel.

use mahzenterm_core::command::CommandSpec;
use mahzenterm_core::module::{Capability, Module, ModuleManifest};
use mahzenterm_core::workspace::{PaneId, TabId};
use mahzenterm_ui_kit::listpanel::{ListPanel, ListRow};
use mahzenterm_ui_kit::{InfoCard, InfoRow, InfoTone};

/// Command ids of this module.
pub mod id {
    pub const TOGGLE: &str = "jobs.toggle";
    pub const PANEL: &str = "jobs.panel";
}

/// Finished jobs that ran shorter than this are not remembered (`ls` is not news).
pub const NOTABLE_SECS: u64 = 10;
/// Finished jobs kept.
const KEEP_DONE: usize = 8;

/// `(pane, program, when, place, tone)` of one card or panel row.
type Entry = ((TabId, PaneId), String, String, String, InfoTone);

/// A program in the foreground of a pane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Running {
    pub pane: (TabId, PaneId),
    pub pid: u32,
    pub program: String,
    /// Where the pane is, such as `tab 2`.
    pub place: String,
    /// Seconds since the Unix epoch.
    pub started: u64,
}

/// A job that ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Done {
    pub job: Running,
    pub ended: u64,
    /// Exit status, known with shell integration.
    pub exit: Option<i32>,
}

/// What runs now and what ended.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tracker {
    pub running: Vec<Running>,
    /// Newest first.
    pub done: Vec<Done>,
}

impl Tracker {
    /// Take a new look. `exit_of` answers the last exit status of a pane.
    pub fn observe(
        &mut self,
        mut now_running: Vec<Running>,
        now: u64,
        exit_of: impl Fn((TabId, PaneId)) -> Option<i32>,
    ) {
        for old in std::mem::take(&mut self.running) {
            let still = now_running.iter().any(|r| r.pid == old.pid);
            if !still && now.saturating_sub(old.started) >= NOTABLE_SECS {
                let exit = exit_of(old.pane);
                self.done.insert(
                    0,
                    Done {
                        job: old,
                        ended: now,
                        exit,
                    },
                );
            }
        }
        self.done.truncate(KEEP_DONE);
        // Longest running first.
        now_running.sort_by_key(|r| (r.started, r.pid));
        self.running = now_running;
    }

    /// Panel and card order: running, then finished.
    fn entries(&self, now: u64) -> Vec<Entry> {
        let running = self.running.iter().map(|r| {
            (
                r.pane,
                r.program.clone(),
                duration(now.saturating_sub(r.started)),
                r.place.clone(),
                InfoTone::Accent,
            )
        });
        let done = self.done.iter().map(|d| {
            let (mark, tone) = match d.exit {
                Some(0) => ("\u{2713}".to_owned(), InfoTone::Good),
                Some(c) => (format!("exit {c}"), InfoTone::Bad),
                None => ("done".to_owned(), InfoTone::Dim),
            };
            (
                d.job.pane,
                d.job.program.clone(),
                format!("{mark} {} ago", duration(now.saturating_sub(d.ended))),
                d.job.place.clone(),
                tone,
            )
        });
        running.chain(done).collect()
    }

    pub fn card(&self, now: u64) -> InfoCard {
        let rows = self
            .entries(now)
            .into_iter()
            .take(mahzenterm_ui_kit::infocard::MAX_ROWS)
            .map(|(_, program, when, place, tone)| {
                InfoRow::new(program, format!("{when} \u{b7} {place}"), tone)
            })
            .collect();
        InfoCard {
            title: "Jobs".into(),
            badge: format!("{} running", self.running.len()),
            rows,
            empty: "every pane is at its prompt".into(),
        }
    }

    pub fn list(&self, selected: usize, now: u64) -> ListPanel {
        let rows: Vec<ListRow> = self
            .entries(now)
            .into_iter()
            .map(|(_, program, when, place, tone)| ListRow {
                tone,
                cells: vec![(program, 5), (when, 4), (place, 3)],
            })
            .collect();
        ListPanel {
            title: "JOBS".into(),
            badge: format!("{} running", self.running.len()),
            selected: selected.min(rows.len().saturating_sub(1)),
            rows,
            empty: "every pane is at its prompt".into(),
            prompt: None,
            hint: "enter go to the pane  up/down  esc close".into(),
        }
    }

    /// Number of rows in the list.
    pub fn len(&self) -> usize {
        self.running.len() + self.done.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The pane of row `index`.
    pub fn pane_at(&self, index: usize) -> Option<(TabId, PaneId)> {
        self.entries(0).get(index).map(|e| e.0)
    }
}

/// A finished command worth a notification: it took `after` seconds or more (0 turns it off).
pub fn worth_telling(took: u64, after: u64) -> bool {
    after > 0 && took >= after
}

/// `45s`, `12m`, `3h 05m`.
pub fn duration(secs: u64) -> String {
    match secs {
        0..=59 => format!("{secs}s"),
        60..=3599 => format!("{}m", secs / 60),
        _ => format!("{}h {:02}m", secs / 3600, secs % 3600 / 60),
    }
}

/// Module registration.
pub struct JobsModule;

impl Module for JobsModule {
    fn manifest(&self) -> ModuleManifest {
        ModuleManifest {
            id: "jobs",
            name: "Jobs",
            version: env!("CARGO_PKG_VERSION"),
            capabilities: vec![Capability::ProcessSpawn],
        }
    }

    fn commands(&self) -> Vec<CommandSpec> {
        vec![
            CommandSpec::new(id::TOGGLE, "Widgets: Jobs", "Widgets"),
            CommandSpec::new(id::PANEL, "Jobs: Running in All Panes", "Jobs").key("Ctrl+Alt+M"),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mahzenterm_core::workspace::{PaneKind, Window};

    fn pane() -> (TabId, PaneId) {
        let mut w = Window::with_tab_base(0);
        w.new_tab(PaneKind::terminal());
        (w.active_tab().id, w.active_tab().focus)
    }

    fn job(pid: u32, started: u64) -> Running {
        Running {
            pane: pane(),
            pid,
            program: "cargo".into(),
            place: "tab 1".into(),
            started,
        }
    }

    #[test]
    fn long_jobs_that_end_are_remembered_with_their_status() {
        let mut t = Tracker::default();
        t.observe(vec![job(1, 100), job(2, 195)], 200, |_| None);
        assert_eq!(t.running[0].pid, 1, "longest first");
        t.observe(Vec::new(), 201, |_| Some(1));
        assert_eq!(t.done.len(), 1, "the 6 s job is not news");
        let c = t.card(261);
        assert_eq!(c.badge, "0 running");
        assert_eq!(c.rows[0].value, "exit 1 1m ago \u{b7} tab 1");
        assert_eq!(c.rows[0].tone, InfoTone::Bad);
        assert_eq!(t.pane_at(0), Some(pane()));
    }

    #[test]
    fn only_long_commands_are_announced_and_zero_is_off() {
        assert!(worth_telling(30, 30));
        assert!(!worth_telling(29, 30));
        assert!(!worth_telling(999, 0));
    }

    #[test]
    fn durations_are_short() {
        assert_eq!(duration(45), "45s");
        assert_eq!(duration(725), "12m");
        assert_eq!(duration(11_100), "3h 05m");
    }

    #[test]
    fn module_is_valid() {
        mahzenterm_core::module::validate(&JobsModule).unwrap();
    }
}
