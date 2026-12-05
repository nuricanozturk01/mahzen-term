//! History: commands you ran, with folder, exit status and duration (from shell integration), merged with the
//! shell's own history file. Lines that look like they hold a secret are never kept.

use mahzenterm_core::command::CommandSpec;
use mahzenterm_core::module::{Capability, Module, ModuleManifest};
use mahzenterm_ui_kit::listpanel::ListRow;
use mahzenterm_ui_kit::{InfoCard, InfoRow, InfoTone};

/// One command.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Entry {
    pub command: String,
    /// Empty when it comes from the shell's history file.
    #[serde(default)]
    pub folder: String,
    #[serde(default)]
    pub exit: Option<i32>,
    #[serde(default)]
    pub secs: u64,
    /// Seconds since the Unix epoch, 0 when unknown.
    #[serde(default)]
    pub at: u64,
}

/// Commands kept in the file.
pub const KEEP: usize = 2000;

/// Whether a command line may carry a password or token.
pub fn looks_secret(command: &str) -> bool {
    let l = command.to_ascii_lowercase();
    [
        "password",
        "passwd",
        "secret",
        "token",
        "apikey",
        "api_key",
        "api-key",
        "authorization:",
        "bearer ",
        "private_key",
        "access_key",
        " -p'",
        "://",
    ]
    .iter()
    .any(|w| {
        if *w == "://" {
            // user:password@host inside a URL.
            l.split("://").skip(1).any(|r| {
                r.split(['/', ' '])
                    .next()
                    .is_some_and(|a| a.contains('@') && a.contains(':'))
            })
        } else {
            l.contains(w)
        }
    })
}

/// Whether a command is worth remembering. A leading space means "do not".
pub fn keep(command: &str) -> bool {
    !command.starts_with(' ') && command.trim().len() > 2 && !looks_secret(command)
}

/// Commands of a zsh, bash or fish history file, oldest first.
pub fn parse_shell_history(text: &str) -> Vec<Entry> {
    text.lines()
        .filter_map(|line| {
            let command = if let Some(rest) = line.strip_prefix("- cmd: ") {
                rest
            } else if line.starts_with(": ") {
                line.split_once(';')?.1
            } else if line.starts_with('#') || line.starts_with("  ") {
                return None;
            } else {
                line
            };
            keep(command).then(|| Entry {
                command: command.trim().to_owned(),
                folder: String::new(),
                exit: None,
                secs: 0,
                at: 0,
            })
        })
        .collect()
}

/// One entry per command line, newest first; a recorded run (with folder) beats a bare history line.
pub fn merged(shell: &[Entry], recorded: &[Entry]) -> Vec<Entry> {
    let mut seen = std::collections::HashSet::new();
    recorded
        .iter()
        .rev()
        .chain(shell.iter().rev())
        .filter(|e| seen.insert(e.command.clone()))
        .cloned()
        .collect()
}

/// Entries matching every word of `query`; those run in `folder` come first.
pub fn search<'a>(all: &'a [Entry], query: &str, folder: &str) -> Vec<&'a Entry> {
    let words: Vec<String> = query
        .to_lowercase()
        .split_whitespace()
        .map(str::to_owned)
        .collect();
    let mut hits: Vec<&Entry> = all
        .iter()
        .filter(|e| {
            let hay = format!("{} {}", e.command, e.folder).to_lowercase();
            words.iter().all(|w| hay.contains(w))
        })
        .collect();
    hits.sort_by_key(|e| folder.is_empty() || e.folder != folder);
    hits.truncate(200);
    hits
}

fn outcome(e: &Entry) -> (String, InfoTone) {
    match e.exit {
        Some(0) => (format!("\u{2713} {}s", e.secs), InfoTone::Good),
        Some(c) => (format!("exit {c}"), InfoTone::Bad),
        None => (String::new(), InfoTone::Dim),
    }
}

fn folder_name(f: &str) -> String {
    f.rsplit(['/', '\\']).next().unwrap_or(f).to_owned()
}

pub fn card(hits: &[&Entry]) -> InfoCard {
    InfoCard {
        title: "History".into(),
        badge: "here first".into(),
        rows: hits
            .iter()
            .take(mahzenterm_ui_kit::infocard::MAX_ROWS)
            .map(|e| {
                let (value, tone) = outcome(e);
                InfoRow::new(e.command.chars().take(28).collect::<String>(), value, tone)
            })
            .collect(),
        empty: "nothing remembered yet".into(),
    }
}

pub fn rows(hits: &[&Entry]) -> Vec<ListRow> {
    hits.iter()
        .map(|e| {
            let (value, tone) = outcome(e);
            ListRow {
                tone,
                cells: vec![
                    (e.command.chars().take(60).collect(), 8),
                    (folder_name(&e.folder), 2),
                    (value, 2),
                ],
            }
        })
        .collect()
}

/// Command ids of this module.
pub mod id {
    pub const TOGGLE: &str = "history.toggle";
    pub const PANEL: &str = "history.panel";
}

/// Module registration.
pub struct HistoryModule;

impl Module for HistoryModule {
    fn manifest(&self) -> ModuleManifest {
        ModuleManifest {
            id: "history",
            name: "History",
            version: env!("CARGO_PKG_VERSION"),
            capabilities: vec![Capability::ProcessSpawn],
        }
    }

    fn commands(&self) -> Vec<CommandSpec> {
        vec![
            CommandSpec::new(id::TOGGLE, "Widgets: History", "Widgets"),
            CommandSpec::new(id::PANEL, "History: Search Past Commands", "History")
                .key("Ctrl+Alt+H"),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_files_are_read_and_secrets_left_out() {
        let h = parse_shell_history(": 1700000000:0;cargo test\n#123\nexport API_TOKEN=abc\n hidden cmd\ngit clone https://u:pw@host/x\n- cmd: ls -la\n  when: 1\ncurl https://a.io/x\n");
        let got: Vec<&str> = h.iter().map(|e| e.command.as_str()).collect();
        assert_eq!(got, ["cargo test", "ls -la", "curl https://a.io/x"]);
    }

    #[test]
    fn this_folder_comes_first_and_duplicates_go() {
        let rec = |c: &str, f: &str| Entry {
            command: c.into(),
            folder: f.into(),
            exit: Some(0),
            secs: 1,
            at: 1,
        };
        let all = merged(
            &parse_shell_history("make a\nmake b"),
            &[rec("make a", "/p"), rec("make c", "/q")],
        );
        assert_eq!(all.len(), 3);
        let hits = search(&all, "make", "/p");
        assert_eq!(hits[0].command, "make a");
        assert!(search(&all, "zzz", "/p").is_empty());
    }

    #[test]
    fn module_is_valid() {
        mahzenterm_core::module::validate(&HistoryModule).unwrap();
    }
}
