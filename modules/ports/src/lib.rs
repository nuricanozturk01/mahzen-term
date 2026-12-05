//! Ports: which local servers are listening, which program and folder each one is, and one key to open it or free
//! the port. The app reads the sockets (OS code lives in `platform`); this module holds the model, card and panel.

use std::path::PathBuf;

use mahzenterm_core::command::CommandSpec;
use mahzenterm_core::module::{Capability, Module, ModuleManifest};
use mahzenterm_ui_kit::listpanel::{ListPanel, ListRow};
use mahzenterm_ui_kit::{InfoCard, InfoRow, InfoTone};

/// Command ids of this module.
pub mod id {
    pub const TOGGLE: &str = "ports.toggle";
    pub const PANEL: &str = "ports.panel";
}

/// One listening server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Server {
    pub port: u16,
    pub pid: u32,
    /// Short program label (see [`label`]).
    pub program: String,
    pub folder: Option<PathBuf>,
    /// Other machines can reach it.
    pub exposed: bool,
}

impl Server {
    pub fn url(&self) -> String {
        format!("http://localhost:{}", self.port)
    }

    fn place(&self) -> String {
        self.folder
            .as_ref()
            .and_then(|f| f.file_name())
            .map(|n| clean(&n.to_string_lossy(), 24))
            .unwrap_or_default()
    }
}

/// Drop control characters and cut to `max`: process data is not trusted.
fn clean(s: &str, max: usize) -> String {
    s.chars().filter(|c| !c.is_control()).take(max).collect()
}

/// `vite`, `node server.js`, `java app.jar`: the program, plus the script an interpreter runs. Other arguments are
/// left out on purpose, they may hold passwords or tokens.
pub fn label(name: &str, cmd: &[String]) -> String {
    const INTERPRETERS: [&str; 9] = [
        "node", "python", "python3", "java", "ruby", "deno", "bun", "php", "sh",
    ];
    let base = |s: &str| s.rsplit(['/', '\\']).next().unwrap_or(s).to_owned();
    let program = cmd.first().map_or_else(|| name.to_owned(), |c| base(c));
    let program = program.trim_end_matches(".exe").to_owned();
    if !INTERPRETERS.contains(&program.as_str()) {
        return clean(&program, 32);
    }
    let script = cmd
        .iter()
        .skip(1)
        .find(|a| !a.starts_with('-') && !a.contains('='));
    match script {
        Some(s) => clean(&format!("{program} {}", base(s)), 32),
        None => clean(&program, 32),
    }
}

/// The info card.
pub fn card(result: &Result<Vec<Server>, String>) -> InfoCard {
    let mut card = InfoCard {
        title: "Ports".into(),
        ..InfoCard::default()
    };
    let list = match result {
        Ok(l) => l,
        Err(e) => {
            card.badge = "unavailable".into();
            card.empty = e.clone();
            return card;
        }
    };
    let exposed = list.iter().filter(|s| s.exposed).count();
    card.badge = if exposed > 0 {
        format!("{} up \u{b7} {exposed} LAN", list.len())
    } else {
        format!("{} up", list.len())
    };
    card.empty = "nothing is listening".into();
    let room = mahzenterm_ui_kit::infocard::MAX_ROWS;
    let take = if list.len() > room { room - 1 } else { room };
    for s in list.iter().take(take) {
        let place = s.place();
        let value = if place.is_empty() {
            s.program.clone()
        } else {
            format!("{} \u{b7} {place}", s.program)
        };
        let tone = if s.exposed {
            InfoTone::Warn
        } else {
            InfoTone::Good
        };
        card.rows
            .push(InfoRow::new(format!(":{}", s.port), value, tone));
    }
    if list.len() > room {
        card.rows.push(InfoRow::new(
            format!("+{} more", list.len() - take),
            "",
            InfoTone::Dim,
        ));
    }
    card
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    Enter,
    Escape,
    Text(String),
}

/// Something the app must do for the panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Show the page in the built-in browser.
    Open(String),
    Copy(String),
    /// A terminal in the server's folder.
    Terminal(PathBuf),
    /// Stop the process that holds the port.
    Stop {
        pid: u32,
        port: u16,
    },
    Refresh,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    None,
    Close,
    Do(Action),
}

/// The panel.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Panel {
    pub servers: Vec<Server>,
    pub selected: usize,
    /// A stop that waits for `y`.
    pub confirm: Option<Server>,
    pub notice: Option<(String, bool)>,
    pub loaded: bool,
}

impl Panel {
    pub fn current(&self) -> Option<&Server> {
        self.servers.get(self.selected)
    }

    /// A new list; the selection stays on the same server.
    pub fn set(&mut self, result: Result<Vec<Server>, String>) {
        self.loaded = true;
        match result {
            Ok(list) => {
                let keep = self.current().map(|s| (s.port, s.pid));
                self.selected = keep
                    .and_then(|k| list.iter().position(|s| (s.port, s.pid) == k))
                    .unwrap_or(0);
                self.servers = list;
            }
            Err(e) => {
                self.servers.clear();
                self.notice = Some((e, true));
            }
        }
    }

    pub fn key(&mut self, key: Key) -> Outcome {
        if let Some(s) = self.confirm.take() {
            if key == Key::Text("y".into()) {
                return Outcome::Do(Action::Stop {
                    pid: s.pid,
                    port: s.port,
                });
            }
            self.notice = Some(("cancelled".into(), false));
            return Outcome::None;
        }
        let n = self.servers.len();
        let cur = self.current().cloned();
        match key {
            Key::Escape => Outcome::Close,
            Key::Up if n > 0 => {
                self.selected = (self.selected + n - 1) % n;
                Outcome::None
            }
            Key::Down if n > 0 => {
                self.selected = (self.selected + 1) % n;
                Outcome::None
            }
            Key::Enter => cur.map_or(Outcome::None, |s| Outcome::Do(Action::Open(s.url()))),
            Key::Text(t) => match (t.as_str(), cur) {
                ("q", _) => Outcome::Close,
                ("r", _) => Outcome::Do(Action::Refresh),
                ("c", Some(s)) => Outcome::Do(Action::Copy(s.url())),
                ("t", Some(s)) => s
                    .folder
                    .map_or(Outcome::None, |f| Outcome::Do(Action::Terminal(f))),
                ("k", Some(s)) => {
                    self.confirm = Some(s);
                    Outcome::None
                }
                _ => Outcome::None,
            },
            _ => Outcome::None,
        }
    }

    /// What to draw.
    pub fn list(&self) -> ListPanel {
        let rows = self
            .servers
            .iter()
            .map(|s| ListRow {
                tone: if s.exposed {
                    InfoTone::Warn
                } else {
                    InfoTone::Good
                },
                cells: vec![
                    (format!(":{}", s.port), 2),
                    (s.program.clone(), 4),
                    (
                        s.folder
                            .as_ref()
                            .map(|f| clean(&f.to_string_lossy(), 60))
                            .unwrap_or_default(),
                        6,
                    ),
                    (if s.exposed { "LAN" } else { "local" }.to_owned(), 1),
                ],
            })
            .collect();
        let prompt = match (&self.confirm, &self.notice) {
            (Some(s), _) => Some((
                format!(
                    "stop {} (pid {}) to free :{}? press y to confirm",
                    s.program, s.pid, s.port
                ),
                InfoTone::Warn,
            )),
            (None, Some((m, bad))) => {
                Some((m.clone(), if *bad { InfoTone::Bad } else { InfoTone::Good }))
            }
            _ => None,
        };
        ListPanel {
            title: "PORTS".into(),
            badge: format!("{} listening", self.servers.len()),
            rows,
            selected: self.selected,
            empty: if self.loaded {
                "nothing is listening"
            } else {
                "reading..."
            }
            .into(),
            prompt,
            hint: "enter open  c copy url  t terminal there  k free port  r refresh  esc close"
                .into(),
        }
    }
}

/// Module registration.
pub struct PortsModule;

impl Module for PortsModule {
    fn manifest(&self) -> ModuleManifest {
        ModuleManifest {
            id: "ports",
            name: "Ports",
            version: env!("CARGO_PKG_VERSION"),
            capabilities: vec![Capability::ProcessSpawn],
        }
    }

    fn commands(&self) -> Vec<CommandSpec> {
        vec![
            CommandSpec::new(id::TOGGLE, "Widgets: Ports", "Widgets"),
            CommandSpec::new(id::PANEL, "Ports: Listening Servers", "Ports").key("Ctrl+Alt+N"),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(port: u16, exposed: bool) -> Server {
        Server {
            port,
            pid: u32::from(port),
            program: "vite".into(),
            folder: Some("/w/web".into()),
            exposed,
        }
    }

    fn words(s: &str) -> Vec<String> {
        s.split(' ').map(str::to_owned).collect()
    }

    #[test]
    fn labels_name_the_script_but_never_other_arguments() {
        assert_eq!(
            label(
                "node",
                &words("/usr/bin/node --inspect /a/b/server.js --token abc")
            ),
            "node server.js"
        );
        assert_eq!(label("postgres", &words("postgres -D /data")), "postgres");
        assert_eq!(label("x", &[]), "x");
    }

    #[test]
    fn the_card_warns_about_servers_open_to_the_network() {
        let c = card(&Ok(vec![server(3000, false), server(8080, true)]));
        assert_eq!(c.badge, "2 up \u{b7} 1 LAN");
        assert_eq!(c.rows[0].label, ":3000");
        assert_eq!(c.rows[0].value, "vite \u{b7} web");
        assert_eq!(c.rows[1].tone, InfoTone::Warn);
        assert_eq!(card(&Err("no".into())).empty, "no");
    }

    #[test]
    fn stopping_needs_a_yes_and_enter_opens() {
        let mut p = Panel::default();
        p.set(Ok(vec![server(3000, false)]));
        let t = |s: &str| Key::Text(s.into());
        assert_eq!(
            p.key(Key::Enter),
            Outcome::Do(Action::Open("http://localhost:3000".into()))
        );
        assert_eq!(p.key(t("k")), Outcome::None);
        assert_eq!(p.key(t("n")), Outcome::None);
        assert!(p.confirm.is_none());
        p.key(t("k"));
        assert_eq!(
            p.key(t("y")),
            Outcome::Do(Action::Stop {
                pid: 3000,
                port: 3000
            })
        );
    }

    #[test]
    fn module_is_valid() {
        mahzenterm_core::module::validate(&PortsModule).unwrap();
    }
}
