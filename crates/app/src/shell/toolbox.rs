//! The shell's side of Tasks, Errors, History, Health, CI and Clipboard: gather what each module needs, show its
//! card and panel and carry out the key that was pressed. Also notices long commands that ended.

use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use iced::keyboard::{key::Named, Key as IcedKey, Modifiers};
use iced::{Element, Task};
use mahzenterm_ci as ci;
use mahzenterm_cliptools as clip;
use mahzenterm_core::config::Config;
use mahzenterm_core::workspace::PaneKind;
use mahzenterm_errors as errors;
use mahzenterm_health as health;
use mahzenterm_history as history;
use mahzenterm_jobs as jobs;
use mahzenterm_platform::{net, notify};
use mahzenterm_tasks as tasks;
use mahzenterm_ui_kit::listpanel::ListPanel;
use mahzenterm_ui_kit::{InfoCard, InfoTone};

use super::widgets::Widget;
use super::{Message, PaneKey, Shell};
use crate::project::RunCommand;

/// Lines of each pane that are searched for errors.
const SCAN_LINES: usize = 1500;
/// Most of a history file that is read (its end).
const HISTORY_BYTES: u64 = 1024 * 1024;
/// How long after output a pane is looked at to see what runs in it.
const LOOK_AFTER: Duration = Duration::from_millis(1500);

/// A pane's key, its place and its recent lines.
type PaneText = (PaneKey, String, Vec<(usize, String)>);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Tool {
    Tasks,
    Errors,
    History,
    Health,
    Ci,
    Clip,
}

impl Tool {
    fn widget(self) -> Widget {
        match self {
            Self::Tasks => Widget::Tasks,
            Self::Errors => Widget::Errors,
            Self::History => Widget::History,
            Self::Health => Widget::Health,
            Self::Ci => Widget::Ci,
            Self::Clip => Widget::Clip,
        }
    }

    fn of(w: Widget) -> Option<Self> {
        [
            Self::Tasks,
            Self::Errors,
            Self::History,
            Self::Health,
            Self::Ci,
            Self::Clip,
        ]
        .into_iter()
        .find(|t| t.widget() == w)
    }
}

#[derive(Debug, Clone)]
pub(super) struct OpenPanel {
    tool: Tool,
    selected: usize,
    /// What was typed (History filters by it).
    query: String,
    notice: Option<String>,
}

/// An error and where it is: pane and line from the top of that pane's history.
#[derive(Debug, Clone)]
pub struct Located {
    entry: errors::Entry,
    pane: PaneKey,
    row: usize,
}

#[derive(Debug, Clone)]
pub enum Msg {
    Tasks(PathBuf, Vec<RunCommand>),
    Errors(Vec<Located>),
    History(Vec<history::Entry>, Vec<history::Entry>),
    Health(Vec<(String, health::Probe)>),
    Ci(Result<ci::Report, String>),
    Clip(Option<String>),
    /// Time to see what a pane runs.
    Look(PaneKey),
    Saved,
}

pub(super) struct Toolbox {
    pub panel: Option<OpenPanel>,
    root: PathBuf,
    runs: Vec<RunCommand>,
    results: tasks::Results,
    /// Panes that run a task: its command line and when it started.
    task_panes: HashMap<PaneKey, (String, Instant)>,
    errors: Vec<Located>,
    shell_history: Vec<history::Entry>,
    recorded: Vec<history::Entry>,
    /// Our record of commands and the shell's own file. Only a real start knows them, never a test.
    record_file: Option<PathBuf>,
    shell_file: Option<PathBuf>,
    health_urls: Vec<String>,
    services: Vec<health::Service>,
    ci: Option<Result<ci::Report, String>>,
    clip: Option<clip::Decoded>,
    notify_after: u64,
    /// Foreground program of panes without shell integration: pid, name, when first seen.
    seen: HashMap<PaneKey, (u32, String, Instant)>,
    looking: HashSet<PaneKey>,
}

#[derive(Debug, Clone, serde::Deserialize)]
#[serde(default)]
struct JobsSettings {
    /// Seconds a command must take before its end is announced; 0 turns notifications off.
    notify_after: u64,
}

impl Default for JobsSettings {
    fn default() -> Self {
        Self { notify_after: 30 }
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn tail(path: &Path) -> String {
    let mut out = Vec::new();
    if let Ok(mut f) = std::fs::File::open(path) {
        let len = f.metadata().map_or(0, |m| m.len());
        let _ = f.seek(SeekFrom::Start(len.saturating_sub(HISTORY_BYTES)));
        let _ = f.take(HISTORY_BYTES).read_to_end(&mut out);
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn read_recorded(path: &Path) -> Vec<history::Entry> {
    tail(path)
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}

impl Toolbox {
    pub fn new(config: &Config) -> Self {
        let health: health::Settings = config.module("health").unwrap_or_default();
        let jobs: JobsSettings = config.module("jobs").unwrap_or_default();
        Self {
            panel: None,
            root: PathBuf::new(),
            runs: Vec::new(),
            results: tasks::Results::new(),
            task_panes: HashMap::new(),
            errors: Vec::new(),
            shell_history: Vec::new(),
            recorded: Vec::new(),
            record_file: None,
            shell_file: None,
            health_urls: health.urls(),
            services: Vec::new(),
            ci: None,
            clip: None,
            notify_after: jobs.notify_after,
            seen: HashMap::new(),
            looking: HashSet::new(),
        }
    }

    pub fn configure(&mut self, config: &Config) {
        let fresh = Self::new(config);
        self.health_urls = fresh.health_urls;
        self.notify_after = fresh.notify_after;
    }

    pub fn use_history_files(&mut self, config_dir: &Path) {
        self.record_file = Some(config_dir.join("history.jsonl"));
        let home = mahzenterm_platform::home_dir();
        self.shell_file = std::env::var_os("HISTFILE")
            .map(PathBuf::from)
            .into_iter()
            .chain(home.iter().flat_map(|h| {
                [
                    ".zsh_history",
                    ".bash_history",
                    ".local/share/fish/fish_history",
                ]
                .map(|f| h.join(f))
            }))
            .find(|p| p.is_file());
    }

    fn titles(&self) -> Vec<(String, String)> {
        self.runs
            .iter()
            .map(|r| (r.title.clone(), r.line()))
            .collect()
    }

    fn history_all(&self) -> Vec<history::Entry> {
        history::merged(&self.shell_history, &self.recorded)
    }

    fn error_entries(&self) -> Vec<errors::Entry> {
        self.errors.iter().map(|l| l.entry.clone()).collect()
    }
}

impl Shell {
    fn here(&self) -> PathBuf {
        self.focused_cwd()
            .or_else(mahzenterm_platform::home_dir)
            .unwrap_or_else(|| PathBuf::from("."))
    }

    /// The query behind a widget whose data the shell keeps; `None` for the others.
    pub(super) fn widget_query(&mut self, w: Widget) -> Option<Task<Message>> {
        if w == Widget::Jobs {
            return Some(self.jobs_query());
        }
        Some(self.tool_query(Tool::of(w)?))
    }

    fn tool_query(&mut self, tool: Tool) -> Task<Message> {
        match tool {
            Tool::Tasks => {
                self.check_task_panes();
                let root = self
                    .project
                    .as_ref()
                    .map_or_else(|| crate::project::root_of(&self.here()), |p| p.root.clone());
                crate::offload::task(
                    move || {
                        let runs = crate::project::run_commands(&root, None);
                        (root, runs)
                    },
                    |(root, runs)| Message::Toolbox(Msg::Tasks(root, runs)),
                )
            }
            Tool::Errors => {
                let panes: Vec<PaneText> = self
                    .runtimes
                    .iter()
                    .filter_map(|(k, rt)| {
                        let lines = rt.session()?.recent_lines(SCAN_LINES);
                        Some((*k, self.pane_place(*k), lines))
                    })
                    .collect();
                crate::offload::task(
                    move || find_errors(panes),
                    |v| Message::Toolbox(Msg::Errors(v)),
                )
            }
            Tool::History => {
                let (shell, record) = (
                    self.toolbox.shell_file.clone(),
                    self.toolbox.record_file.clone(),
                );
                crate::offload::task(
                    move || {
                        (
                            shell
                                .map_or_else(Vec::new, |p| history::parse_shell_history(&tail(&p))),
                            record.map_or_else(Vec::new, |p| read_recorded(&p)),
                        )
                    },
                    |(s, r)| Message::Toolbox(Msg::History(s, r)),
                )
            }
            Tool::Health => {
                let urls = self.toolbox.health_urls.clone();
                crate::offload::task(
                    move || {
                        let asking: Vec<_> = urls
                            .into_iter()
                            .map(|u| {
                                std::thread::spawn(move || {
                                    let p = health::probe(&u);
                                    (u, p)
                                })
                            })
                            .collect();
                        asking.into_iter().filter_map(|t| t.join().ok()).collect()
                    },
                    |v| Message::Toolbox(Msg::Health(v)),
                )
            }
            Tool::Ci => {
                let dir = self.here();
                crate::offload::task(move || ci::fetch(&dir), |r| Message::Toolbox(Msg::Ci(r)))
            }
            Tool::Clip => iced::clipboard::read().map(|t| Message::Toolbox(Msg::Clip(t))),
        }
    }

    /// Tasks report their end with a line of the run wrapper.
    fn check_task_panes(&mut self) {
        let mut ended = Vec::new();
        for (key, (line, began)) in &self.toolbox.task_panes {
            let Some(session) = self.runtimes.get(key).and_then(|rt| rt.session()) else {
                ended.push((*key, line.clone(), None));
                continue;
            };
            let code = session
                .recent_lines(60)
                .iter()
                .rev()
                .find_map(|(_, l)| tasks::exit_in(l));
            if let Some(code) = code {
                let secs = began.elapsed().as_secs();
                ended.push((
                    *key,
                    line.clone(),
                    Some(tasks::Status::Ended { code, secs }),
                ));
            }
        }
        for (key, line, status) in ended {
            self.toolbox.task_panes.remove(&key);
            match status {
                Some(s) => self.toolbox.results.insert(line, s),
                None => self.toolbox.results.remove(&line),
            };
        }
    }

    fn tool_card(&self, tool: Tool) -> InfoCard {
        let t = &self.toolbox;
        match tool {
            Tool::Tasks => {
                let name = t.root.file_name().map(|n| n.to_string_lossy().into_owned());
                tasks::card(&name.unwrap_or_default(), &t.titles(), &t.results)
            }
            Tool::Errors => errors::card(&t.error_entries()),
            Tool::History => {
                let all = t.history_all();
                let folder = self.here().display().to_string();
                history::card(&history::search(&all, "", &folder))
            }
            Tool::Health => health::card(&t.services),
            Tool::Ci => ci::card(
                t.ci.as_ref()
                    .unwrap_or(&Err("asking GitHub\u{2026}".to_owned())),
            ),
            Tool::Clip => clip::card(t.clip.as_ref()),
        }
    }

    fn publish(&mut self, tool: Tool) -> Task<Message> {
        let w = tool.widget();
        if self.widget_wanted(w) {
            let card = self.tool_card(tool);
            return self.on_widget_data(w, card);
        }
        self.widget_loading.remove(&w);
        Task::none()
    }

    pub(super) fn on_toolbox(&mut self, msg: Msg) -> Task<Message> {
        match msg {
            Msg::Tasks(root, runs) => {
                self.toolbox.root = root;
                self.toolbox.runs = runs;
                self.publish(Tool::Tasks)
            }
            Msg::Errors(found) => {
                self.toolbox.errors = found;
                self.publish(Tool::Errors)
            }
            Msg::History(shell, recorded) => {
                self.toolbox.shell_history = shell;
                if self.toolbox.record_file.is_some() {
                    self.toolbox.recorded = recorded;
                }
                self.publish(Tool::History)
            }
            Msg::Health(answers) => {
                for url in health::record(&mut self.toolbox.services, answers) {
                    notify::notify("Service is down", &url);
                }
                self.publish(Tool::Health)
            }
            Msg::Ci(result) => {
                if let (Some(Ok(old)), Ok(new)) = (&self.toolbox.ci, &result) {
                    if old.repo == new.repo {
                        for run in ci::newly_finished(old, new) {
                            notify::notify(
                                &format!("CI {}: {}", run.state, run.name),
                                &format!("{} \u{b7} {}", new.repo, new.branch),
                            );
                        }
                    }
                }
                self.toolbox.ci = Some(result);
                self.publish(Tool::Ci)
            }
            Msg::Clip(text) => {
                let decoded =
                    text.and_then(|t| clip::decode(&t, i64::try_from(now()).unwrap_or(0)));
                self.toolbox.clip = decoded;
                self.publish(Tool::Clip)
            }
            Msg::Look(key) => {
                self.look(key);
                Task::none()
            }
            Msg::Saved => Task::none(),
        }
    }

    /// Whether the user is looking at this pane right now.
    fn watching(&self, key: PaneKey) -> bool {
        key == self.focused_key() && (!self.saw_focus_event || !self.focused_windows.is_empty())
    }

    fn announce(&self, key: PaneKey, what: &str, took: u64, exit: Option<i32>) {
        if !jobs::worth_telling(took, self.toolbox.notify_after) || self.watching(key) {
            return;
        }
        let how = match exit {
            Some(0) | None => "finished",
            Some(_) => "failed",
        };
        notify::notify(
            &format!("{what} {how}"),
            &format!("after {} in {}", jobs::duration(took), self.pane_place(key)),
        );
    }

    /// A pane printed something: remember finished commands and, without shell integration, look again shortly.
    pub(super) fn after_output(&mut self, key: PaneKey) -> Task<Message> {
        let Some(session) = self.runtimes.get(&key).and_then(|rt| rt.session()) else {
            return Task::none();
        };
        let done = session.take_commands();
        let integrated = session.has_prompts();
        let mut fresh = Vec::new();
        if !done.is_empty() {
            let folder = session
                .pid()
                .and_then(mahzenterm_platform::process_cwd)
                .map(|p| p.display().to_string())
                .unwrap_or_default();
            for c in done {
                let secs = c.took.as_secs();
                // Only the program's name goes into a notification: arguments may hold secrets.
                let program = c.command.split_whitespace().next().unwrap_or("command");
                self.announce(key, program, secs, c.exit);
                if history::keep(&c.command) {
                    fresh.push(history::Entry {
                        command: c.command,
                        folder: folder.clone(),
                        exit: c.exit,
                        secs,
                        at: now(),
                    });
                }
            }
        }
        let save = self.remember(fresh);
        if integrated || self.toolbox.notify_after == 0 || !self.toolbox.looking.insert(key) {
            return save;
        }
        Task::batch([
            save,
            Task::perform(crate::offload::sleep(LOOK_AFTER), move |()| {
                Message::Toolbox(Msg::Look(key))
            }),
        ])
    }

    fn remember(&mut self, fresh: Vec<history::Entry>) -> Task<Message> {
        if fresh.is_empty() {
            return Task::none();
        }
        self.toolbox.recorded.extend(fresh.iter().cloned());
        let Some(path) = self.toolbox.record_file.clone() else {
            return Task::none();
        };
        crate::offload::task(
            move || {
                let mut all = read_recorded(&path);
                all.extend(fresh);
                let skip = all.len().saturating_sub(history::KEEP);
                let text: String = all
                    .iter()
                    .skip(skip)
                    .filter_map(|e| serde_json::to_string(e).ok())
                    .map(|l| l + "\n")
                    .collect();
                if let Err(e) = mahzenterm_platform::write_private(&path, text.as_bytes()) {
                    tracing::warn!(error = %e, "cannot save the command history");
                }
            },
            |()| Message::Toolbox(Msg::Saved),
        )
    }

    fn look(&mut self, key: PaneKey) {
        self.toolbox.looking.remove(&key);
        let pid = self.runtimes.get(&key).and_then(|rt| rt.session()?.pid());
        let front = pid.and_then(net::foreground_command);
        if let Some((old, name, since)) = self.toolbox.seen.get(&key).cloned() {
            if front.as_ref().is_some_and(|(p, _)| *p == old) {
                return;
            }
            self.toolbox.seen.remove(&key);
            self.announce(key, &name, since.elapsed().as_secs(), None);
        }
        if let Some((pid, cmd)) = front {
            let name = mahzenterm_ports::label("command", &cmd);
            self.toolbox.seen.insert(key, (pid, name, Instant::now()));
        }
    }

    pub(super) fn open_tool(&mut self, tool: Tool) -> Task<Message> {
        self.palette = None;
        self.toolbox.panel = Some(OpenPanel {
            tool,
            selected: 0,
            query: String::new(),
            notice: None,
        });
        self.tool_query(tool)
    }

    fn history_hits(&self, query: &str) -> Vec<history::Entry> {
        let all = self.toolbox.history_all();
        history::search(&all, query, &self.here().display().to_string())
            .into_iter()
            .cloned()
            .collect()
    }

    fn tool_list(&self, p: &OpenPanel) -> ListPanel {
        let t = &self.toolbox;
        let (title, rows, hint, empty) = match p.tool {
            Tool::Tasks => (
                "TASKS",
                tasks::rows(&t.titles(), &t.results),
                "enter run in a pane  c copy  r refresh  esc close",
                "no tasks in this folder",
            ),
            Tool::Errors => (
                "ERRORS",
                errors::rows(&t.error_entries()),
                "enter go to it  o open the file  c copy  r rescan  esc close",
                "no errors in any pane",
            ),
            Tool::History => (
                "HISTORY",
                history::rows(&self.history_hits(&p.query).iter().collect::<Vec<_>>()),
                "type to search  enter put on the command line  esc close",
                "nothing matches",
            ),
            Tool::Health => (
                "HEALTH",
                health::rows(&t.services),
                "enter open  c copy url  r check now  esc close",
                "add [modules.health] urls = [\"http://...\"] to config.toml",
            ),
            Tool::Ci => (
                "CI",
                t.ci.as_ref()
                    .and_then(|r| r.as_ref().ok())
                    .map_or_else(Vec::new, ci::rows),
                "enter open the run  l failed log (needs gh)  r refresh  esc close",
                match &t.ci {
                    Some(Err(e)) => e.as_str(),
                    Some(Ok(_)) => "no runs for this branch",
                    None => "asking GitHub...",
                },
            ),
            Tool::Clip => (
                "CLIPBOARD",
                clip::rows(t.clip.as_ref()),
                "enter copy the decoded text  r read again  esc close",
                "copy a JWT, JSON, base64 or timestamp first",
            ),
        };
        let badge = match p.tool {
            Tool::History => format!("\u{203a} {}\u{258f}", p.query),
            Tool::Clip => t.clip.as_ref().map_or_else(String::new, |d| d.kind.into()),
            Tool::Ci => match &t.ci {
                Some(Ok(r)) => format!("{} \u{b7} {}", r.repo, r.branch),
                _ => String::new(),
            },
            _ => format!("{}", rows.len()),
        };
        ListPanel {
            title: title.into(),
            badge,
            selected: p.selected.min(rows.len().saturating_sub(1)),
            rows,
            empty: empty.into(),
            prompt: p.notice.clone().map(|n| (n, InfoTone::Good)),
            hint: hint.into(),
        }
    }

    pub(super) fn toolbox_view(&self) -> Option<Element<'_, Message>> {
        let p = self.toolbox.panel.as_ref()?;
        Some(mahzenterm_ui_kit::listpanel::view(
            self.tool_list(p),
            self.tokens,
            Message::ToolsClose,
        ))
    }

    pub(super) fn toolbox_key(
        &mut self,
        key: &IcedKey,
        modifiers: Modifiers,
        text: Option<&str>,
    ) -> Task<Message> {
        let Some(mut p) = self.toolbox.panel.clone() else {
            return Task::none();
        };
        let n = self.tool_list(&p).rows.len();
        let at = p.selected.min(n.saturating_sub(1));
        let typed = text.filter(|t| {
            !modifiers.control() && !modifiers.alt() && !t.chars().any(char::is_control)
        });
        match key {
            IcedKey::Named(Named::Escape) => {
                self.toolbox.panel = None;
                return Task::none();
            }
            IcedKey::Named(Named::ArrowUp) if n > 0 => p.selected = (at + n - 1) % n,
            IcedKey::Named(Named::ArrowDown) if n > 0 => p.selected = (at + 1) % n,
            IcedKey::Named(Named::Enter) if n > 0 => return self.tool_enter(&p, at),
            IcedKey::Named(Named::Backspace) => {
                p.query.pop();
                p.selected = 0;
            }
            _ => {
                let Some(t) = typed else {
                    return Task::none();
                };
                if p.tool == Tool::History {
                    p.query.push_str(t);
                    p.selected = 0;
                } else if t == "q" {
                    self.toolbox.panel = None;
                    return Task::none();
                } else if t == "r" {
                    return self.tool_query(p.tool);
                } else if n > 0 {
                    return self.tool_letter(p, at, t);
                }
            }
        }
        self.toolbox.panel = Some(p);
        Task::none()
    }

    fn browse(&mut self, url: String) {
        self.toolbox.panel = None;
        self.split_with(PaneKind::Terminal {
            cwd: None,
            shell: Some(super::dock::tf_program()),
            args: vec!["web".into(), url],
        });
    }

    fn tool_enter(&mut self, p: &OpenPanel, at: usize) -> Task<Message> {
        match p.tool {
            Tool::Tasks => {
                if let Some(run) = self.toolbox.runs.get(at).cloned() {
                    self.toolbox.panel = None;
                    self.run_in_pane(&run);
                    let key = self.focused_key();
                    self.toolbox
                        .results
                        .insert(run.line(), tasks::Status::Running);
                    self.toolbox
                        .task_panes
                        .insert(key, (run.line(), Instant::now()));
                    self.widget_refresh_now(Widget::Tasks);
                }
            }
            Tool::Errors => {
                if let Some(found) = self.toolbox.errors.get(at).cloned() {
                    self.toolbox.panel = None;
                    let task = self.go_to_pane(found.pane);
                    if let Some(s) = self.runtimes.get(&found.pane).and_then(|rt| rt.session()) {
                        s.scroll_to_line(found.row);
                    }
                    return task;
                }
            }
            Tool::History => {
                if let Some(e) = self.history_hits(&p.query).get(at) {
                    // Put on the command line only: the user presses Enter.
                    let command: String = e.command.chars().filter(|c| !c.is_control()).collect();
                    self.toolbox.panel = None;
                    if let Some(s) = self.focused_runtime().and_then(|rt| rt.session()) {
                        s.paste(&command);
                    }
                }
            }
            Tool::Health => {
                if let Some(s) = self.toolbox.services.get(at) {
                    let url = s.url.clone();
                    self.browse(url);
                }
            }
            Tool::Ci => {
                let url = match &self.toolbox.ci {
                    Some(Ok(r)) => r.runs.get(at).map(|x| x.url.clone()),
                    _ => None,
                };
                if let Some(url) = url.filter(|u| u.starts_with("https://github.com/")) {
                    self.browse(url);
                }
            }
            Tool::Clip => {
                if let Some(d) = &self.toolbox.clip {
                    let result = d.result.clone();
                    self.toolbox.panel = None;
                    return iced::clipboard::write(result);
                }
            }
        }
        Task::none()
    }

    fn tool_letter(&mut self, mut p: OpenPanel, at: usize, letter: &str) -> Task<Message> {
        let copy = match (p.tool, letter) {
            (Tool::Tasks, "c") => self.toolbox.runs.get(at).map(RunCommand::line),
            (Tool::Errors, "c") => self
                .toolbox
                .errors
                .get(at)
                .map(|e| e.entry.finding.block.clone()),
            (Tool::Health, "c") => self.toolbox.services.get(at).map(|s| s.url.clone()),
            (Tool::Errors, "o") => {
                let found = self.toolbox.errors.get(at).cloned();
                if let Some((pane, (path, line, col))) =
                    found.and_then(|f| Some((f.pane, f.entry.finding.location?)))
                {
                    let cwd = self
                        .runtimes
                        .get(&pane)
                        .and_then(|rt| rt.session()?.pid())
                        .and_then(mahzenterm_platform::process_cwd)
                        .unwrap_or_else(|| self.here());
                    let full = cwd.join(&path);
                    if full.is_file() {
                        self.toolbox.panel = None;
                        self.open_in_editor(&mahzenterm_editor_bridge::Location {
                            path: full,
                            line: Some(line),
                            col: Some(col),
                        });
                        return Task::none();
                    }
                    p.notice = Some(format!("{path} was not found from that pane's folder"));
                }
                None
            }
            (Tool::Ci, "l") => {
                let run = match &self.toolbox.ci {
                    Some(Ok(r)) if r.logs => r.runs.get(at).map(|x| (r.repo.clone(), x.id)),
                    _ => None,
                };
                match run {
                    Some((repo, id)) => {
                        let cmd = RunCommand {
                            title: "log".into(),
                            program: "gh".into(),
                            args: [
                                "run",
                                "view",
                                &id.to_string(),
                                "--repo",
                                &repo,
                                "--log-failed",
                            ]
                            .map(str::to_owned)
                            .to_vec(),
                            cwd: self.here(),
                        };
                        self.toolbox.panel = None;
                        self.run_in_pane(&cmd);
                        return Task::none();
                    }
                    None => p.notice = Some("logs need the gh program, signed in".into()),
                }
                None
            }
            _ => None,
        };
        let task = match copy {
            Some(text) => {
                p.notice = Some("copied".into());
                iced::clipboard::write(text)
            }
            None => Task::none(),
        };
        self.toolbox.panel = Some(p);
        task
    }
}

/// Newest errors first.
fn find_errors(panes: Vec<PaneText>) -> Vec<Located> {
    let mut out = Vec::new();
    for (pane, place, lines) in panes {
        let text: Vec<&str> = lines.iter().map(|(_, l)| l.as_str()).collect();
        for finding in errors::scan(&text).into_iter().rev().take(20) {
            let row = lines.get(finding.line).map_or(0, |l| l.0);
            out.push(Located {
                entry: errors::Entry {
                    place: place.clone(),
                    finding,
                },
                pane,
                row,
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shell() -> Shell {
        super::super::tests::shell()
    }

    fn press(s: &mut Shell, t: &str) {
        let _ = s.toolbox_key(&IcedKey::Character(t.into()), Modifiers::empty(), Some(t));
    }

    #[test]
    fn a_test_shell_never_touches_history_files() {
        let s = shell();
        assert!(s.toolbox.record_file.is_none() && s.toolbox.shell_file.is_none());
    }

    #[test]
    fn running_a_task_opens_a_pane_and_marks_it_running() {
        let mut s = shell();
        let _ = s.run_command(tasks::id::PANEL);
        let run = RunCommand {
            title: "t".into(),
            program: "true".into(),
            args: Vec::new(),
            cwd: std::env::temp_dir(),
        };
        let _ = s.on_toolbox(Msg::Tasks(std::env::temp_dir(), vec![run.clone()]));
        let panes = s.window.active_tab().pane_ids().len();
        let _ = s.toolbox_key(&IcedKey::Named(Named::Enter), Modifiers::empty(), None);
        assert!(s.toolbox.panel.is_none());
        assert_eq!(s.window.active_tab().pane_ids().len(), panes + 1);
        assert_eq!(
            s.toolbox.results.get(&run.line()),
            Some(&tasks::Status::Running)
        );
    }

    #[test]
    fn typing_filters_history_and_every_tool_has_a_card_and_a_panel() {
        let mut s = shell();
        let entry = |c: &str| history::Entry {
            command: c.into(),
            folder: String::new(),
            exit: None,
            secs: 0,
            at: 0,
        };
        let _ = s.run_command(history::id::PANEL);
        let _ = s.on_toolbox(Msg::History(
            vec![entry("make all"), entry("ls -la")],
            Vec::new(),
        ));
        press(&mut s, "m");
        press(&mut s, "a");
        let p = s.toolbox.panel.clone().unwrap();
        assert_eq!(s.tool_list(&p).rows.len(), 1);
        for w in Widget::ALL {
            if let Some(tool) = Tool::of(w) {
                assert!(!s.tool_card(tool).title.is_empty());
                let _ = s.open_tool(tool);
                assert!(s.toolbox_view().is_some());
            }
        }
        let _ = s.toolbox_key(&IcedKey::Named(Named::Escape), Modifiers::empty(), None);
        assert!(s.toolbox.panel.is_none());
    }

    #[test]
    fn errors_are_listed_per_pane_and_clipboard_text_is_decoded() {
        let mut s = shell();
        let key = s.focused_key();
        let found = find_errors(vec![(
            key,
            "tab 1".into(),
            vec![(40, "ok".into()), (41, "error: boom".into())],
        )]);
        assert_eq!((found.len(), found[0].row), (1, 41));
        let _ = s.on_toolbox(Msg::Clip(Some("aGVsbG8gd29ybGQ=".into())));
        assert_eq!(s.toolbox.clip.as_ref().unwrap().result, "hello world");
    }
}
