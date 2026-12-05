//! Tasks: the commands this project offers (package scripts, make targets, cargo, ...) and how each ended last time.
//! The app finds the tasks and runs them in a pane; this module keeps their state and describes card and panel.

use std::collections::HashMap;

use mahzenterm_core::command::CommandSpec;
use mahzenterm_core::module::{Capability, Module, ModuleManifest};
use mahzenterm_ui_kit::listpanel::ListRow;
use mahzenterm_ui_kit::{InfoCard, InfoRow, InfoTone};

/// How a task's last run went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Running,
    Ended { code: i32, secs: u64 },
}

/// Results by task command line.
pub type Results = HashMap<String, Status>;

/// The exit status the run wrapper prints when the task is over.
pub fn exit_in(line: &str) -> Option<i32> {
    line.trim()
        .strip_prefix("[exit ")?
        .strip_suffix("] press Enter to close")?
        .parse()
        .ok()
}

fn describe(status: Option<&Status>) -> (String, InfoTone) {
    match status {
        None => ("-".into(), InfoTone::Dim),
        Some(Status::Running) => ("running".into(), InfoTone::Accent),
        Some(Status::Ended { code: 0, secs }) => (format!("\u{2713} {secs}s"), InfoTone::Good),
        Some(Status::Ended { code, secs }) => {
            (format!("exit {code} \u{b7} {secs}s"), InfoTone::Bad)
        }
    }
}

/// `titles` are `(title, command line)` of each task.
pub fn card(project: &str, titles: &[(String, String)], results: &Results) -> InfoCard {
    let room = mahzenterm_ui_kit::infocard::MAX_ROWS;
    InfoCard {
        title: "Tasks".into(),
        badge: project.chars().take(18).collect(),
        rows: titles
            .iter()
            .take(room)
            .map(|(title, line)| {
                let (value, tone) = describe(results.get(line));
                InfoRow::new(title.clone(), value, tone)
            })
            .collect(),
        empty: "no tasks in this folder".into(),
    }
}

pub fn rows(titles: &[(String, String)], results: &Results) -> Vec<ListRow> {
    titles
        .iter()
        .map(|(title, line)| {
            let (value, tone) = describe(results.get(line));
            ListRow {
                tone,
                cells: vec![(title.clone(), 4), (line.clone(), 5), (value, 2)],
            }
        })
        .collect()
}

/// Command ids of this module.
pub mod id {
    pub const TOGGLE: &str = "tasks.toggle";
    pub const PANEL: &str = "tasks.panel";
}

/// Module registration.
pub struct TasksModule;

impl Module for TasksModule {
    fn manifest(&self) -> ModuleManifest {
        ModuleManifest {
            id: "tasks",
            name: "Tasks",
            version: env!("CARGO_PKG_VERSION"),
            capabilities: vec![Capability::ProcessSpawn],
        }
    }

    fn commands(&self) -> Vec<CommandSpec> {
        vec![
            CommandSpec::new(id::TOGGLE, "Widgets: Tasks", "Widgets"),
            CommandSpec::new(id::PANEL, "Tasks: Run a Project Task", "Tasks").key("Ctrl+Alt+Z"),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_exit_line_is_read_and_shown() {
        assert_eq!(exit_in("[exit 101] press Enter to close  "), Some(101));
        assert_eq!(exit_in("exit 1"), None);
        let titles = vec![("test".to_owned(), "cargo test".to_owned())];
        let mut r = Results::new();
        r.insert("cargo test".into(), Status::Ended { code: 1, secs: 9 });
        let c = card("api", &titles, &r);
        assert_eq!(c.rows[0].value, "exit 1 \u{b7} 9s");
        assert_eq!(c.rows[0].tone, InfoTone::Bad);
    }

    #[test]
    fn module_is_valid() {
        mahzenterm_core::module::validate(&TasksModule).unwrap();
    }
}
