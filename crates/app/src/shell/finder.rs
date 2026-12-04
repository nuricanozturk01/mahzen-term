//! "Go to File" (Ctrl+Alt+P) and "Find in Files" (Ctrl+Alt+F): one overlay with a query line and a result list.
//!
//! The file index is built in the background when the overlay opens. File-name ranking is instant; text search runs
//! in the background after a short pause in typing, and answers for an older query are dropped. Enter opens the
//! result in the built-in editor (at the matching line for text hits).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use iced::keyboard::{key::Named, Key, Modifiers};
use iced::widget::{column, container, mouse_area, row, text, Space};
use iced::{Background, Border, Element, Length, Padding, Task};
use mahzenterm_project_search as ps;
use mahzenterm_ui_kit::Tokens;

use super::{Message, Shell};

/// Rows shown at once.
const VISIBLE: usize = 12;
/// Pause after the last keystroke before a text search starts.
const PAUSE: Duration = Duration::from_millis(180);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Files,
    Text,
    /// Recent and found projects; Enter opens one.
    Projects,
    /// Where a symbol is used (from the language server); Enter opens the place.
    References,
    /// The outline of the open file; Enter jumps there.
    Symbols,
    /// What the project can run; Enter starts it in a pane below.
    Run,
    /// The workspaces and their tabs; Enter goes there, Ctrl+Enter sends the active tab there.
    Workspaces,
    /// Language servers: which are installed, Enter offers to install one.
    Languages,
}

/// One result row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub path: String,
    /// 1-based line and column for text hits.
    pub at: Option<(usize, usize)>,
    pub detail: String,
}

/// The overlay state.
#[derive(Debug)]
pub struct Finder {
    pub mode: Mode,
    pub query: String,
    pub selected: usize,
    pub root: PathBuf,
    /// `None` while the index is being built.
    pub index: Option<Vec<String>>,
    pub items: Vec<Item>,
    pub regex: bool,
    pub case_sensitive: bool,
    pub error: Option<String>,
    pub busy: bool,
    /// For [`Mode::Run`]: the commands behind the rows.
    pub runs: Vec<crate::project::RunCommand>,
    /// For [`Mode::References`] and [`Mode::Symbols`]: every row, narrowed by what is typed.
    pub all: Vec<Item>,
    /// For [`Mode::Symbols`]: the file the outline belongs to.
    pub file: Option<PathBuf>,
    /// Latest query generation, shared with the background searches so stale ones stop early.
    pub generation: Arc<AtomicU64>,
}

impl Finder {
    pub(super) fn new(mode: Mode, root: PathBuf) -> Self {
        Self {
            mode,
            query: String::new(),
            selected: 0,
            root,
            index: None,
            items: Vec::new(),
            regex: false,
            case_sensitive: false,
            error: None,
            busy: true,
            runs: Vec::new(),
            all: Vec::new(),
            file: None,
            generation: Arc::new(AtomicU64::new(0)),
        }
    }

    fn first_visible(&self) -> usize {
        self.selected.saturating_sub(VISIBLE - 1)
    }

    /// Narrow the ready-made rows by what is typed (every word must appear in the name or the detail).
    fn narrow_all(&mut self) {
        let words: Vec<String> = self
            .query
            .split_whitespace()
            .map(str::to_lowercase)
            .collect();
        self.items = self
            .all
            .iter()
            .filter(|i| {
                let hay = format!("{} {}", i.path, i.detail).to_lowercase();
                words.iter().all(|w| hay.contains(w))
            })
            .take(500)
            .cloned()
            .collect();
        self.selected = 0;
    }

    /// Recompute file results from the index (instant).
    pub(super) fn rank_files(&mut self) {
        if matches!(self.mode, Mode::References | Mode::Symbols) {
            self.narrow_all();
            return;
        }
        let Some(index) = &self.index else { return };
        self.items = ps::rank(index, &self.query)
            .into_iter()
            .map(|p| Item {
                path: p,
                at: None,
                detail: String::new(),
            })
            .collect();
        if self.mode == Mode::Projects {
            // What kind of project each folder is, for the rows that can be seen soon.
            for item in self.items.iter_mut().take(60) {
                item.detail = crate::project::Project::at(Path::new(&item.path)).kinds_label();
            }
        }
        self.selected = 0;
    }
}

/// The project folder of `dir`: the nearest ancestor with a `.git`, else `dir` itself.
pub fn project_root(dir: &Path) -> PathBuf {
    dir.ancestors()
        .find(|a| a.join(".git").exists())
        .unwrap_or(dir)
        .to_path_buf()
}

/// One list entry per location (at most 500), reading each file once.
pub(super) fn reference_items(root: &Path, locations: &[mahzenterm_lsp::Location]) -> Vec<Item> {
    let mut by_file: std::collections::HashMap<PathBuf, Vec<String>> =
        std::collections::HashMap::new();
    let mut items = Vec::new();
    for loc in locations.iter().take(500) {
        let lines = by_file.entry(loc.path.clone()).or_insert_with(|| {
            std::fs::read_to_string(&loc.path)
                .map(|t| t.lines().map(str::to_owned).collect())
                .unwrap_or_default()
        });
        let text = lines.get(loc.line).cloned().unwrap_or_default();
        let col = mahzenterm_lsp::char_col(&text, loc.col) + 1;
        let shown = loc
            .path
            .strip_prefix(root)
            .unwrap_or(&loc.path)
            .to_string_lossy()
            .into_owned();
        items.push(Item {
            path: shown,
            at: Some((loc.line + 1, col)),
            detail: format!(
                "{}: {}",
                loc.line + 1,
                text.trim().chars().take(100).collect::<String>()
            ),
        });
    }
    items
}

impl Shell {
    pub(super) fn open_finder(&mut self, mode: Mode) -> Task<Message> {
        let dir = self
            .explorer
            .as_ref()
            .map(|e| e.root().to_path_buf())
            .or_else(|| self.focused_cwd())
            .or_else(mahzenterm_platform::home_dir)
            .unwrap_or_else(|| PathBuf::from("."));
        let root = self
            .project
            .as_ref()
            .map(|p| p.root.clone())
            .unwrap_or_else(|| project_root(&dir));
        self.palette = None;
        self.finder = Some(Finder::new(mode, root.clone()));
        crate::offload::task(
            move || (root.clone(), ps::collect(&root)),
            |(root, idx)| Message::FinderIndex(root, idx),
        )
    }

    pub(super) fn on_finder_index(&mut self, root: &Path, index: Vec<String>) -> Task<Message> {
        let Some(f) = self.finder.as_mut().filter(|f| f.root == root) else {
            return Task::none();
        };
        f.index = Some(index);
        f.busy = false;
        match f.mode {
            Mode::Files
            | Mode::Projects
            | Mode::Run
            | Mode::References
            | Mode::Symbols
            | Mode::Workspaces
            | Mode::Languages => {
                f.rank_files();
                Task::none()
            }
            Mode::Text => self.finder_search(),
        }
    }

    /// The project picker: recent projects first, then the ones found under the home folder.
    pub(super) fn open_project_picker(&mut self) {
        let home = mahzenterm_platform::home_dir().unwrap_or_else(|| PathBuf::from("."));
        let mut list: Vec<String> = self
            .state
            .recent_projects
            .iter()
            .filter(|p| Path::new(p).is_dir())
            .cloned()
            .collect();
        for found in crate::project::scan(&home, 3, 300) {
            let s = found.to_string_lossy().into_owned();
            if !list.contains(&s) {
                list.push(s);
            }
        }
        self.palette = None;
        let mut f = Finder::new(Mode::Projects, home);
        f.index = Some(list);
        f.busy = false;
        f.rank_files();
        self.finder = Some(f);
    }

    /// The list of places where a symbol is used, with the text of each line. The files are read off the UI thread.
    pub(super) fn open_references_picker(&mut self, locations: &[mahzenterm_lsp::Location]) {
        let root = self
            .project
            .as_ref()
            .map(|p| p.root.clone())
            .unwrap_or_default();
        let locations = locations.to_vec();
        let read = crate::offload::task(
            move || {
                let items = reference_items(&root, &locations);
                (root, items)
            },
            |(root, items)| Message::References(root, items),
        );
        self.queued.push(read);
    }

    /// The lines of the references have been read: show them.
    pub(super) fn show_references(&mut self, root: PathBuf, items: Vec<Item>) {
        self.palette = None;
        let mut f = Finder::new(Mode::References, root);
        f.all = items;
        f.busy = false;
        f.narrow_all();
        self.finder = Some(f);
    }

    /// The outline of a file: every named thing in it, to jump to.
    pub(super) fn open_symbols_picker(
        &mut self,
        file: &Path,
        symbols: &[mahzenterm_lsp::Symbol],
        lines: &[String],
    ) {
        let items = symbols
            .iter()
            .map(|s| Item {
                path: s.name.clone(),
                at: Some((
                    s.line + 1,
                    mahzenterm_lsp::char_col(lines.get(s.line).map_or("", String::as_str), s.col)
                        + 1,
                )),
                detail: if s.container.is_empty() {
                    s.kind.to_owned()
                } else {
                    format!("{} in {}", s.kind, s.container)
                },
            })
            .collect();
        self.palette = None;
        let mut f = Finder::new(
            Mode::Symbols,
            file.parent().map(Path::to_path_buf).unwrap_or_default(),
        );
        f.all = items;
        f.file = Some(file.to_path_buf());
        f.busy = false;
        f.narrow_all();
        self.finder = Some(f);
    }

    /// The "Run" picker for the current project (and the file being edited).
    pub(super) fn open_run_picker(&mut self) {
        let file = self
            .focused_editor_key()
            .and_then(|k| self.editors.get(&k))
            .and_then(|p| p.state.buffer.path().map(Path::to_path_buf));
        let root = self
            .project
            .as_ref()
            .map(|p| p.root.clone())
            .or_else(|| file.as_deref().map(crate::project::root_of))
            .or_else(|| self.focused_cwd().map(|d| crate::project::root_of(&d)));
        let Some(root) = root else {
            self.problem = Some("open a project or a file first".into());
            return;
        };
        let runs = crate::project::run_commands(&root, file.as_deref());
        if runs.is_empty() {
            self.problem = Some(format!(
                "nothing to run in {}: no Cargo.toml, package.json, go.mod, Makefile ... found",
                root.display()
            ));
            return;
        }
        self.palette = None;
        let mut f = Finder::new(Mode::Run, root);
        f.index = Some(runs.iter().map(|r| r.title.clone()).collect());
        f.runs = runs;
        f.busy = false;
        f.rank_files();
        self.finder = Some(f);
    }

    /// Start `cmd` in a pane below the focused one; the pane stays after it ends, so the output can be read.
    pub(super) fn run_in_pane(&mut self, cmd: &crate::project::RunCommand) {
        let (program, args) = crate::project::in_terminal(cmd);
        self.split_with_axis(
            mahzenterm_core::workspace::Axis::Vertical,
            mahzenterm_core::workspace::PaneKind::Terminal {
                cwd: Some(cmd.cwd.clone()),
                shell: Some(program),
                args,
            },
        );
    }

    /// Start a text search for the current query (after a pause; older searches are dropped).
    fn finder_search(&mut self) -> Task<Message> {
        let Some(f) = self.finder.as_mut() else {
            return Task::none();
        };
        let (Some(index), Mode::Text) = (f.index.clone(), f.mode) else {
            return Task::none();
        };
        let generation = f.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let latest = Arc::clone(&f.generation);
        let (root, query) = (
            f.root.clone(),
            ps::Query {
                pattern: f.query.clone(),
                regex: f.regex,
                case_sensitive: f.case_sensitive,
            },
        );
        f.busy = !query.pattern.is_empty();
        crate::offload::task(
            move || {
                std::thread::sleep(PAUSE);
                if latest.load(Ordering::SeqCst) != generation {
                    return (generation, None);
                }
                (generation, Some(ps::grep(&root, &index, &query)))
            },
            |(g, r)| Message::FinderHits(g, r),
        )
    }

    pub(super) fn on_finder_hits(
        &mut self,
        generation: u64,
        result: Option<Result<Vec<ps::Hit>, String>>,
    ) {
        let Some(f) = self.finder.as_mut() else {
            return;
        };
        if f.generation.load(Ordering::SeqCst) != generation {
            return;
        }
        f.busy = false;
        let Some(result) = result else { return };
        match result {
            Ok(hits) => {
                f.error = None;
                f.items = hits
                    .into_iter()
                    .map(|h| Item {
                        detail: format!("{}: {}", h.line, h.text),
                        at: Some((h.line, h.col)),
                        path: h.path,
                    })
                    .collect();
            }
            Err(e) => {
                f.error = Some(e);
                f.items.clear();
            }
        }
        f.selected = 0;
    }

    /// Keys while the overlay is open.
    pub(super) fn finder_key(
        &mut self,
        key: &Key,
        modifiers: Modifiers,
        text: Option<&str>,
    ) -> Task<Message> {
        let Some(f) = self.finder.as_mut() else {
            return Task::none();
        };
        let n = f.items.len();
        let mut changed = false;
        match key {
            Key::Named(Named::Escape) => {
                self.finder = None;
                return Task::none();
            }
            // Ctrl+Enter opens the file beside the current pane instead of in a tab.
            Key::Named(Named::Enter) => return self.finder_open(None, modifiers.control()),
            Key::Named(Named::ArrowUp) if n > 0 => f.selected = (f.selected + n - 1) % n,
            Key::Named(Named::ArrowDown) if n > 0 => f.selected = (f.selected + 1) % n,
            Key::Named(Named::Backspace) => changed = f.query.pop().is_some(),
            Key::Character(c) if modifiers.alt() && c.eq_ignore_ascii_case("r") => {
                f.regex = !f.regex;
                changed = true;
            }
            Key::Character(c) if modifiers.alt() && c.eq_ignore_ascii_case("c") => {
                f.case_sensitive = !f.case_sensitive;
                changed = true;
            }
            _ => {
                if let Some(t) = text.filter(|t| {
                    !modifiers.control() && !modifiers.alt() && !t.chars().any(char::is_control)
                }) {
                    f.query.push_str(t);
                    changed = true;
                }
            }
        }
        if !changed {
            return Task::none();
        }
        match f.mode {
            Mode::Files
            | Mode::Projects
            | Mode::Run
            | Mode::References
            | Mode::Symbols
            | Mode::Workspaces
            | Mode::Languages => {
                f.rank_files();
                Task::none()
            }
            Mode::Text => self.finder_search(),
        }
    }

    /// Open the chosen (or given) row in the editor and close the overlay.
    pub(super) fn finder_open(&mut self, row: Option<usize>, side: bool) -> Task<Message> {
        let Some(f) = self.finder.take() else {
            return Task::none();
        };
        let Some(item) = f.items.get(row.unwrap_or(f.selected)) else {
            self.finder = Some(f);
            return Task::none();
        };
        match f.mode {
            Mode::Projects => {
                let root = PathBuf::from(&item.path);
                self.open_project(&root);
                return Task::none();
            }
            Mode::Run => {
                let title = item.path.clone();
                if let Some(cmd) = f.runs.iter().find(|r| r.title == title).cloned() {
                    self.run_in_pane(&cmd);
                }
                return Task::none();
            }
            Mode::Symbols => {
                if let Some(file) = f.file.clone() {
                    self.open_editor_file(&file, item.at);
                }
                return Task::none();
            }
            Mode::Workspaces => {
                // Rows start with the workspace number.
                let n = item
                    .path
                    .split_whitespace()
                    .next()
                    .and_then(|n| n.parse::<usize>().ok())
                    .unwrap_or(0);
                return if side {
                    self.workspace_move_tab(n.saturating_sub(1), true)
                } else {
                    self.workspace_goto(n.saturating_sub(1))
                };
            }
            Mode::Languages => {
                let lang = item.path.split_whitespace().next().unwrap_or("").to_owned();
                self.install_language(&lang);
                return Task::none();
            }
            Mode::References | Mode::Files | Mode::Text => {}
        }
        let path = f.root.join(&item.path);
        if side {
            self.open_file_side(&path, item.at);
        } else {
            self.open_editor_file(&path, item.at);
        }
        Task::none()
    }

    pub(super) fn finder_view(&self, t: Tokens) -> Option<Element<'_, Message>> {
        let f = self.finder.as_ref()?;
        let title = match f.mode {
            Mode::Files => "GO TO FILE",
            Mode::Text => "FIND IN FILES",
            Mode::Projects => "OPEN PROJECT",
            Mode::Run => "RUN",
            Mode::References => "USES",
            Mode::Symbols => "SYMBOLS",
            Mode::Workspaces => "WORKSPACES",
            Mode::Languages => "LANGUAGES",
        };
        let placeholder = match f.mode {
            Mode::Files => "File name...",
            Mode::Text => "Text to find...",
            Mode::Projects => "Project name or folder...",
            Mode::Run => "What to run...",
            Mode::References => "Narrow the list...",
            Mode::Symbols => "Symbol name...",
            Mode::Workspaces => "Workspace or tab name... (Ctrl+Enter: send this tab there)",
            Mode::Languages => "Language... (Enter: install its server)",
        };
        let query = if f.query.is_empty() {
            row![
                text("\u{203a}").size(16).color(t.accent),
                text(placeholder).size(15).color(t.text_dim)
            ]
        } else {
            row![
                text("\u{203a}").size(16).color(t.accent),
                text(format!("{}\u{258f}", f.query)).size(15).color(t.text)
            ]
        }
        .spacing(10)
        .align_y(iced::Alignment::Center);
        let mut list = column![].spacing(1);
        for (i, item) in f
            .items
            .iter()
            .enumerate()
            .skip(f.first_visible())
            .take(VISIBLE)
        {
            let selected = i == f.selected;
            let line = row![
                text(item.path.clone())
                    .size(13)
                    .color(if selected { t.text } else { t.text_dim }),
                text(item.detail.clone()).size(12).color(t.text_dim),
            ]
            .spacing(12)
            .align_y(iced::Alignment::Center);
            let rowbox = container(line)
                .width(Length::Fill)
                .padding(Padding::from([6.0, 12.0]))
                .style(move |_| container::Style {
                    background: selected.then_some(Background::Color(t.surface_hi)),
                    border: Border::default().rounded(6.0),
                    ..container::Style::default()
                });
            list = list.push(mouse_area(rowbox).on_press(Message::FinderRow(i)));
        }
        if f.items.is_empty() {
            let msg = if let Some(e) = &f.error {
                e.clone()
            } else if f.busy {
                "searching...".to_owned()
            } else if f.query.is_empty() && f.mode == Mode::Text {
                "type to search the project".to_owned()
            } else {
                "no matches".to_owned()
            };
            list = list.push(
                container(text(msg).size(13).color(t.text_dim))
                    .padding(Padding::from([10.0, 14.0])),
            );
        }
        let flags = if f.mode == Mode::Text {
            format!(
                "alt+r regex {}  alt+c case {}",
                if f.regex { "on" } else { "off" },
                if f.case_sensitive { "on" } else { "off" }
            )
        } else {
            String::new()
        };
        let footer = row![
            text("\u{2191}\u{2193} navigate   \u{23ce} open   esc close")
                .size(11)
                .color(t.text_dim),
            Space::new().width(Length::Fill),
            text(flags).size(11).color(t.text_dim),
            text(format!(
                "  {}",
                f.root
                    .file_name()
                    .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
            ))
            .size(11)
            .color(t.accent),
        ];
        let card = container(
            column![
                container(crate::chrome::tag(title, t, true)).padding(Padding::from([2.0, 8.0])),
                container(query).padding(Padding::from([4.0, 8.0])),
                container(Space::new())
                    .width(Length::Fill)
                    .height(Length::Fixed(1.0))
                    .style(move |_| container::background(t.border)),
                list,
                container(footer).padding(Padding::from([4.0, 8.0])),
            ]
            .spacing(8),
        )
        .width(Length::Fixed(760.0))
        .padding(10)
        .style(move |_| container::Style {
            background: Some(Background::Color(t.surface)),
            border: Border {
                color: t.border,
                width: 1.0,
                radius: 12.0.into(),
            },
            ..container::Style::default()
        });
        let backdrop = mouse_area(
            container(Space::new())
                .width(Length::Fill)
                .height(Length::Fill),
        )
        .on_press(Message::FinderClose);
        Some(
            iced::widget::stack![
                backdrop,
                container(card)
                    .width(Length::Fill)
                    .align_x(iced::Alignment::Center)
                    .padding(Padding {
                        top: 64.0 + self.motion.overlay_dy(std::time::Instant::now()),
                        ..Padding::ZERO
                    })
            ]
            .into(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn type_into(s: &mut Shell, text: &str) {
        for ch in text.chars() {
            let t = ch.to_string();
            let _ = s.finder_key(
                &Key::Character(t.as_str().into()),
                Modifiers::empty(),
                Some(&t),
            );
        }
    }

    #[test]
    fn go_to_file_ranks_names_and_enter_opens_the_editor() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join(".git")).unwrap();
        std::fs::create_dir_all(d.path().join("src")).unwrap();
        std::fs::write(d.path().join("src/main.rs"), "fn main() {}\n").unwrap();
        std::fs::write(d.path().join("README.md"), "hi\n").unwrap();
        let mut s = super::super::tests::shell();
        s.finder = Some(Finder::new(Mode::Files, d.path().to_path_buf()));
        let _ = s.on_finder_index(d.path(), ps::collect(d.path()));
        type_into(&mut s, "main");
        assert_eq!(s.finder.as_ref().unwrap().items[0].path, "src/main.rs");
        let tabs = s.window.tabs.len();
        let _ = s.finder_key(&Key::Named(Named::Enter), Modifiers::empty(), None);
        assert!(s.finder.is_none(), "the overlay closes");
        assert_eq!(s.window.tabs.len(), tabs + 1, "an editor tab opened");
    }

    #[test]
    fn text_hits_open_at_their_line_and_stale_answers_are_dropped() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.txt"), "one\ntwo needle\n").unwrap();
        let mut s = super::super::tests::shell();
        s.finder = Some(Finder::new(Mode::Text, d.path().to_path_buf()));
        let _ = s.on_finder_index(d.path(), vec!["a.txt".into()]);
        type_into(&mut s, "needle");
        let g = s.finder.as_ref().unwrap().generation.load(Ordering::SeqCst);
        // An answer for an older query changes nothing.
        s.on_finder_hits(g - 1, Some(Ok(Vec::new())));
        assert!(s.finder.as_ref().unwrap().busy);
        let q = ps::Query {
            pattern: "needle".into(),
            regex: false,
            case_sensitive: false,
        };
        let hits = ps::grep(d.path(), &["a.txt".into()], &q);
        s.on_finder_hits(g, Some(hits));
        let f = s.finder.as_ref().unwrap();
        assert_eq!(f.items[0].at, Some((2, 5)));
        let _ = s.finder_open(None, false);
        let tab = s.window.active_tab();
        assert!(super::super::editor_pane::path_of(&tab.pane(tab.focus).unwrap().kind).is_some());
        // Bad patterns show a message instead of results.
        s.finder = Some(Finder::new(Mode::Text, d.path().to_path_buf()));
        s.finder.as_mut().unwrap().regex = true;
        let g = s
            .finder
            .as_ref()
            .unwrap()
            .generation
            .fetch_add(1, Ordering::SeqCst)
            + 1;
        s.on_finder_hits(g, Some(Err("bad pattern: x".into())));
        assert_eq!(
            s.finder.as_ref().unwrap().error.as_deref(),
            Some("bad pattern: x")
        );
    }

    #[test]
    fn project_root_is_the_nearest_git_folder() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("repo/.git")).unwrap();
        std::fs::create_dir_all(d.path().join("repo/src/deep")).unwrap();
        assert_eq!(
            project_root(&d.path().join("repo/src/deep")),
            d.path().join("repo")
        );
        let plain = d.path().join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        // No repository above (the temp dir itself has none): the folder itself.
        assert_eq!(project_root(&plain).file_name(), plain.file_name());
    }
}
