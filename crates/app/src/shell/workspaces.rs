//! Workspaces: named groups of tabs. Each OS window shows one; the others keep their terminals running in the
//! background.
//!
//! The model is `core::workspace::Workspaces`; this file connects it to the shell (runtimes, editors, saving, windows).
//!
//! `Shell::window` is always the workspace of the window that has the keyboard focus, so every handler that works
//! on "the current tab" keeps working. A window that does not have the focus shows its workspace from the parked
//! copy; when it gains the focus the two swap (`focus_window`). A workspace is shown in at most one window.

use iced::widget::{button, column, container, row, text, Space};
use iced::{window, Alignment, Element, Length, Padding, Size, Task};
use mahzenterm_core::workspace::Window;

use super::{layout, Message, Shell};

/// Most workspaces open at once (the picker and `Ctrl+Shift+1..9` reach the first nine).
const MAX_WORKSPACES: usize = 20;

/// Height of the tab strip of a workspace window.
const STRIP_H: f32 = 30.0;

/// Size a new workspace window opens with.
const NEW_WINDOW: Size = Size::new(1100.0, 700.0);

impl Shell {
    /// Every window of every workspace: the shown one first, then the parked ones.
    pub(super) fn all_windows(&self) -> impl Iterator<Item = &Window> {
        std::iter::once(&self.window).chain(self.workspaces.parked_windows())
    }

    /// Bring runtimes and the screen in line after the shown workspace changed.
    fn workspace_changed(&mut self) {
        self.state_dirty = true;
        self.profile_check = true;
        self.explorer_followed = None;
        self.sync();
    }

    // ---- which window shows which workspace -------------------------------------------------------------------

    /// The window that has (or last had) the keyboard focus; the main window before any focus was seen.
    pub(super) fn focused_window(&self) -> Option<window::Id> {
        self.last_focused.or(self.main_window)
    }

    /// The window that shows workspace `ws_id`, if any.
    fn window_of(&self, ws_id: u64) -> Option<window::Id> {
        if self.main_ws == ws_id {
            return self.main_window;
        }
        self.ws_windows
            .iter()
            .find(|(_, w)| **w == ws_id)
            .map(|(id, _)| *id)
    }

    fn set_window_ws(&mut self, win: window::Id, ws_id: u64) {
        if self.main_window == Some(win) {
            self.main_ws = ws_id;
        } else if let Some(slot) = self.ws_windows.get_mut(&win) {
            *slot = ws_id;
        } else {
            // Before the main window is known (tests, start-up): the main window is the one that changes.
            self.main_ws = ws_id;
        }
    }

    /// Make the workspace with id `ws_id` the shown one (swap windows); false when there is no such workspace.
    fn make_current(&mut self, ws_id: u64) -> bool {
        let Some(index) = self.workspaces.index_of(ws_id) else {
            return false;
        };
        index == self.workspaces.current()
            || self.workspaces.switch(&mut self.window, index).is_ok()
    }

    /// A window gained the keyboard focus: later workspace commands act for it.
    pub(super) fn focus_window(&mut self, win: window::Id) {
        self.last_focused = Some(win);
    }

    /// The workspace a message is about, when it is not the main window's: a key typed in a workspace window, a
    /// click on a tab or pane of it, an editor event of it.
    fn message_workspace(&self, m: &Message) -> Option<u64> {
        let tab = match m {
            Message::KeyIn(win, _) | Message::FileDropped(win, _) => {
                return self.ws_windows.get(win).copied()
            }
            Message::SelectTab(t) | Message::CloseTab(t) => *t,
            Message::FocusPane(k)
            | Message::View(k, _)
            | Message::PaneCommand(k, _)
            | Message::PasteTo(k, _)
            | Message::EditorMsg(k, _) => k.0,
            _ => return None,
        };
        let index = self.workspaces.locate_tab(&self.window, tab)?;
        self.workspaces.id(index)
    }

    /// Make the workspace a message is about the current one, when it is not already. True when that was done and
    /// [`Shell::leave_workspace_window`] must follow.
    pub(super) fn enter_workspace_of(&mut self, m: &Message) -> bool {
        let Some(id) = self.message_workspace(m) else {
            return false;
        };
        if self.workspaces.id(self.workspaces.current()) == Some(id) {
            return false;
        }
        if let Message::KeyIn(win, _) = m {
            self.last_focused = Some(*win);
        }
        self.make_current(id)
    }

    /// Back to the main window's workspace as the current one.
    pub(super) fn leave_workspace_window(&mut self) {
        let main = self.main_ws;
        if self.workspaces.index_of(main).is_none() {
            // The main window's workspace was closed meanwhile: it shows whatever is current now.
            self.main_ws = self.workspaces.id(self.workspaces.current()).unwrap_or(0);
        } else if self.make_current(main) {
            self.workspace_changed();
        }
    }

    /// Show workspace `index` in the focused window. When another window already shows it, that window is
    /// brought forward instead (a workspace is never in two windows).
    fn show_workspace(&mut self, index: usize) -> Task<Message> {
        let Some(target) = self.workspaces.id(index) else {
            return Task::none();
        };
        let focused = self.focused_window();
        if let Some(w) = self.window_of(target) {
            if Some(w) != focused {
                return window::gain_focus(w);
            }
            return Task::none();
        }
        if let Some(f) = focused {
            self.set_window_ws(f, target);
        }
        if self.make_current(target) {
            self.workspace_changed();
        }
        Task::none()
    }

    /// Whether workspace `index` is shown in a window other than the focused one.
    fn shown_elsewhere(&self, index: usize) -> bool {
        let Some(id) = self.workspaces.id(index) else {
            return false;
        };
        self.window_of(id)
            .is_some_and(|w| Some(w) != self.focused_window())
    }

    // ---- commands ----------------------------------------------------------------------------------------------

    /// `workspace.new`.
    pub(super) fn workspace_new(&mut self) {
        if self.workspaces.len() >= MAX_WORKSPACES {
            self.problem = Some(format!(
                "{MAX_WORKSPACES} workspaces are open already: close one (Workspace: Close) before opening another"
            ));
            return;
        }
        let at = self.workspaces.create(&mut self.window, None);
        if let (Some(f), Some(id)) = (self.focused_window(), self.workspaces.id(at)) {
            self.set_window_ws(f, id);
        }
        self.workspace_changed();
    }

    /// `workspace.goto_N` and the picker: show workspace `index`.
    pub(super) fn workspace_goto(&mut self, index: usize) -> Task<Message> {
        if index >= self.workspaces.len() {
            self.problem = Some(format!(
                "there is no workspace {}: {} open (Ctrl+Shift+N opens one)",
                index + 1,
                self.workspaces.len()
            ));
            return Task::none();
        }
        self.show_workspace(index)
    }

    /// `workspace.next` / `workspace.prev`: the next workspace that no other window shows.
    pub(super) fn workspace_cycle(&mut self, step: isize) -> Task<Message> {
        let n = self.workspaces.len() as isize;
        let cur = self.workspaces.current() as isize;
        for k in 1..n {
            let idx = (cur + step * k).rem_euclid(n) as usize;
            if !self.shown_elsewhere(idx) {
                return self.show_workspace(idx);
            }
        }
        Task::none()
    }

    /// `workspace.move_tab_*`: send the active tab to workspace `index`; with `follow` the view goes along.
    pub(super) fn workspace_move_tab(&mut self, index: usize, follow: bool) -> Task<Message> {
        if index >= self.workspaces.len() {
            self.problem = Some(format!(
                "there is no workspace {}: {} open (Ctrl+Shift+N opens one)",
                index + 1,
                self.workspaces.len()
            ));
            return Task::none();
        }
        let id = self.window.active;
        match self.workspaces.move_tab(&mut self.window, id, index) {
            Ok(()) if index == self.workspaces.current() => Task::none(),
            Ok(()) => {
                self.workspace_changed();
                if follow {
                    return self.show_workspace(index);
                }
                Task::none()
            }
            // The only tab of a workspace cannot leave it. Whoever pressed the "move" key most likely wanted to go there,
            // so go there, and say what the key did.
            Err(mahzenterm_core::workspace::WorkspaceError::LastTabOfWorkspace) => {
                self.problem = Some(format!(
                    "this is the only tab of the workspace, so it stays; went to workspace {} instead (the switch keys are Ctrl+Shift+1..9)",
                    index + 1
                ));
                self.show_workspace(index)
            }
            Err(e) => {
                self.problem = Some(e.to_string());
                Task::none()
            }
        }
    }

    /// `workspace.close`: closes the shown workspace and everything running in it (asks about unsaved files first).
    pub(super) fn workspace_close(&mut self) {
        if self.workspaces.len() < 2 {
            self.problem = Some("this is the only workspace: it cannot be closed".into());
            return;
        }
        let n = self.workspaces.len();
        let cur = self.workspaces.current();
        let Some(next) = (1..n)
            .map(|k| (cur + k) % n)
            .find(|i| !self.shown_elsewhere(*i))
        else {
            self.problem = Some(
                "every other workspace is shown in a window of its own: close one of those windows first".into(),
            );
            return;
        };
        let ids: Vec<_> = self.window.tabs.iter().map(|t| t.id).collect();
        let keys = self.panes_of_tabs(&ids);
        if self.stop_close_for_unsaved(&keys) {
            return;
        }
        let closing = self.workspaces.id(cur);
        let _ = self.show_workspace(next);
        if let Some(idx) = closing.and_then(|id| self.workspaces.index_of(id)) {
            let _ = self.workspaces.close_parked(idx);
        }
        self.workspace_changed();
    }

    /// `workspace.detach`: the shown workspace moves into a window of its own (for another screen); the window that
    /// had it shows another workspace. Closing the new window leaves the workspace in the program, shown anywhere.
    pub(super) fn workspace_detach(&mut self) -> Task<Message> {
        let n = self.workspaces.len();
        let cur = self.workspaces.current();
        let Some(other) = (1..n)
            .map(|k| (cur + k) % n)
            .find(|i| !self.shown_elsewhere(*i))
        else {
            self.problem = Some(
                "a window needs a workspace to keep showing: open another one first (Ctrl+Shift+N)"
                    .into(),
            );
            return Task::none();
        };
        let Some(moved) = self.workspaces.id(cur) else {
            return Task::none();
        };
        let (id, open) = window::open(window::Settings {
            size: NEW_WINDOW,
            min_size: Some(Size::new(320.0, 200.0)),
            ..crate::window_defaults()
        });
        self.ws_windows.insert(id, moved);
        self.win_sizes.insert(id, NEW_WINDOW);
        let task = self.show_workspace(other);
        // The old window now shows `other`; the workspace that moved is parked until its window is focused.
        self.workspace_changed();
        Task::batch([open.map(|_| Message::Noop), task])
    }

    /// A workspace window was closed: its workspace stays, shown wherever the user puts it next.
    pub(super) fn workspace_window_closed(&mut self, win: window::Id) -> bool {
        if self.ws_windows.remove(&win).is_none() {
            return false;
        }
        self.win_sizes.remove(&win);
        if self.last_focused == Some(win) {
            self.last_focused = self.main_window;
            if let Some(main) = self.main_window {
                self.focus_window(main);
            }
        }
        self.state_dirty = true;
        self.sync();
        true
    }

    /// `workspace.overview`: every workspace with its tabs; type to narrow, Enter goes there.
    pub(super) fn open_workspace_picker(&mut self) {
        let mut rows = Vec::new();
        for i in 0..self.workspaces.len() {
            let window = if i == self.workspaces.current() {
                Some(&self.window)
            } else {
                self.workspaces.parked(i)
            };
            let Some(window) = window else { continue };
            let titles: Vec<String> = window
                .tabs
                .iter()
                .enumerate()
                .map(|(n, t)| self.tab_label(t, n))
                .collect();
            let mark = if i == self.workspaces.current() {
                "  (here)"
            } else if self
                .workspaces
                .id(i)
                .and_then(|id| self.window_of(id))
                .is_some()
            {
                "  (open window)"
            } else {
                ""
            };
            rows.push(format!(
                "{}  {}{mark}  \u{b7}  {}",
                i + 1,
                self.workspaces.name(i).unwrap_or(""),
                titles.join(", ")
            ));
        }
        self.palette = None;
        let mut f =
            super::finder::Finder::new(super::finder::Mode::Workspaces, std::path::PathBuf::new());
        f.index = Some(rows);
        f.busy = false;
        f.rank_files();
        self.finder = Some(f);
    }

    /// `workspace.name_after_project`: the shown workspace takes the open project's name.
    pub(super) fn workspace_name_after_project(&mut self) {
        let Some(name) = self.project_name().map(str::to_owned) else {
            self.problem = Some("no project is open: open one with Ctrl+Alt+O first".into());
            return;
        };
        let at = self.workspaces.current();
        let _ = self.workspaces.rename(at, &name);
        self.state_dirty = true;
    }

    /// The label of the workspace chip: `2/3 name`, only with several workspaces.
    pub(super) fn workspace_label(&self) -> Option<String> {
        (self.workspaces.len() > 1).then(|| {
            let (n, total) = (self.workspaces.current() + 1, self.workspaces.len());
            let name = self
                .workspaces
                .name(self.workspaces.current())
                .unwrap_or("");
            // A name that is just its own number adds nothing.
            if name == n.to_string() {
                format!("{n}/{total}")
            } else {
                format!("{n}/{total} {name}")
            }
        })
    }

    /// Dispatch the `workspace.*` command ids. `None` when `id` is not one of them.
    pub(super) fn run_workspace_command(&mut self, id: &str) -> Option<Task<Message>> {
        let rest = id.strip_prefix("workspace.")?;
        let task = match rest {
            "new" => {
                self.workspace_new();
                Task::none()
            }
            "next" => self.workspace_cycle(1),
            "prev" => self.workspace_cycle(-1),
            "close" => {
                self.workspace_close();
                Task::none()
            }
            "detach" => self.workspace_detach(),
            "overview" => {
                self.open_workspace_picker();
                Task::none()
            }
            "name_after_project" => {
                self.workspace_name_after_project();
                Task::none()
            }
            "move_tab_next" | "move_tab_prev" => {
                let n = self.workspaces.len();
                if n > 1 {
                    let cur = self.workspaces.current();
                    let to = if rest == "move_tab_next" {
                        (cur + 1) % n
                    } else {
                        (cur + n - 1) % n
                    };
                    self.workspace_move_tab(to, true)
                } else {
                    Task::none()
                }
            }
            other => {
                if let Some(n) = other
                    .strip_prefix("goto_")
                    .and_then(|n| n.parse::<usize>().ok())
                {
                    self.workspace_goto(n.saturating_sub(1))
                } else {
                    let n = other
                        .strip_prefix("move_tab_")
                        .and_then(|n| n.parse::<usize>().ok())?;
                    self.workspace_move_tab(n.saturating_sub(1), false)
                }
            }
        };
        Some(task)
    }

    // ---- a workspace in a window of its own: size, runtimes, view ------------------------------------------------

    /// The workspace of window `win` (the shown one is `self.window`, the others are parked).
    fn window_workspace(&self, win: window::Id) -> Option<&Window> {
        let ws_id = self.ws_windows.get(&win)?;
        let index = self.workspaces.index_of(*ws_id)?;
        if index == self.workspaces.current() {
            Some(&self.window)
        } else {
            self.workspaces.parked(index)
        }
    }

    /// The pane area of a workspace window of this size.
    fn ws_area(size: Size) -> Size {
        Size::new(size.width.max(1.0), (size.height - STRIP_H).max(1.0))
    }

    /// Size and start the terminals of the active tab of every workspace window.
    pub(super) fn sync_workspace_windows(&mut self) {
        let wins: Vec<(window::Id, Size)> = self
            .ws_windows
            .keys()
            .map(|id| (*id, self.win_sizes.get(id).copied().unwrap_or(NEW_WINDOW)))
            .collect();
        for (win, size) in wins {
            let Some(tab) = self.window_workspace(win).map(|w| w.active_tab().clone()) else {
                continue;
            };
            let area = Self::ws_area(size);
            let env = self.profile_env();
            for p in layout::panes(&tab, area) {
                let key = (tab.id, p.id);
                let grid = self.metrics.grid_for(p.body.size());
                let metrics = self.metrics;
                if let Some(rt) = self.runtimes.get_mut(&key) {
                    rt.resize(grid, metrics);
                } else if let Some(pane) = tab.pane(p.id).filter(|pn| {
                    !matches!(pn.kind, mahzenterm_core::workspace::PaneKind::Panel { .. })
                }) {
                    let rt = super::PaneRuntime::spawn(
                        &pane.kind,
                        grid,
                        metrics,
                        key,
                        self.wake_tx.clone(),
                        super::SpawnCtx {
                            default_shell: self.shell.as_deref(),
                            palette: self.theme.palette.clone(),
                            env: env.clone(),
                            options: self.session_options,
                        },
                    );
                    self.runtimes.insert(key, rt);
                }
            }
        }
    }

    /// The window title of a workspace window.
    pub(super) fn workspace_window_title(&self, win: window::Id) -> Option<String> {
        let id = self.ws_windows.get(&win)?;
        let index = self.workspaces.index_of(*id)?;
        Some(format!(
            "{} - {}",
            self.workspaces.name(index).unwrap_or("workspace"),
            mahzenterm_core::NAME
        ))
    }

    /// The content of a workspace window: a strip of its tabs and the panes of the active tab.
    pub(super) fn workspace_window_view(&self, win: window::Id) -> Element<'_, Message> {
        let t = self.tokens;
        let Some(window) = self.window_workspace(win) else {
            return Space::new().into();
        };
        let size = self.win_sizes.get(&win).copied().unwrap_or(NEW_WINDOW);
        let tab = window.active_tab();
        let mut strip = row![].spacing(4).align_y(Alignment::Center);
        for (i, tb) in window.tabs.iter().enumerate() {
            let active = tb.id == window.active;
            strip = strip.push(
                button(
                    text(super::truncate(&self.tab_label(tb, i), 24))
                        .size(12)
                        .color(if active { t.text } else { t.text_dim }),
                )
                .padding(Padding::from([4.0, 10.0]))
                .on_press(Message::SelectTab(tb.id))
                .style(move |_, status| super::flat_button(t, status, active, false)),
            );
        }
        let strip = container(strip)
            .width(Length::Fill)
            .height(Length::Fixed(STRIP_H))
            .padding(Padding::from([0.0, 8.0]))
            .align_y(Alignment::Center)
            .style(move |_| container::background(t.surface));
        let area = Self::ws_area(size);
        let strips = layout::show_strips(tab);
        let mut layers: Vec<Element<'_, Message>> = Vec::new();
        for p in layout::panes(tab, area) {
            layers.push(
                iced::widget::pin(self.pane_view(tab, &p, strips))
                    .x(p.outer.x)
                    .y(p.outer.y)
                    .into(),
            );
        }
        for s in layout::sashes(tab, area) {
            layers.push(
                iced::widget::pin(
                    container(Space::new())
                        .width(Length::Fixed(s.line.width))
                        .height(Length::Fixed(s.line.height))
                        .style(move |_| container::background(t.border)),
                )
                .x(s.line.x)
                .y(s.line.y)
                .into(),
            );
        }
        let content = container(
            iced::widget::stack(layers)
                .width(Length::Fill)
                .height(Length::Fill),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| container::background(t.bg));
        column![strip, content].into()
    }

    /// A workspace window changed size.
    pub(super) fn workspace_window_resized(&mut self, win: window::Id, size: Size) -> bool {
        if !self.ws_windows.contains_key(&win) {
            return false;
        }
        self.win_sizes.insert(win, size);
        self.sync();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::shell;
    use super::super::Message;
    use crate::commands::id;
    use mahzenterm_core::workspace::PaneKind;

    #[test]
    fn a_workspace_keeps_its_tabs_and_terminals_while_another_is_shown() {
        let mut s = shell();
        s.window.new_tab(PaneKind::terminal());
        s.sync();
        let first: Vec<_> = s.window.tabs.iter().map(|t| t.id).collect();
        let sessions_before = s.runtimes.len();
        let _ = s.run_command("workspace.new");
        assert_eq!((s.workspaces.current(), s.workspaces.len()), (1, 2));
        assert_eq!(
            s.window.tabs.len(),
            1,
            "the new workspace has its own single tab"
        );
        assert!(
            s.runtimes.len() >= sessions_before,
            "terminals of the hidden workspace were not stopped"
        );
        for id in &first {
            assert!(
                s.runtimes.keys().any(|k| k.0 == *id) || s.window.tabs.iter().all(|t| t.id != *id),
                "{id:?}"
            );
        }
        let _ = s.run_command("workspace.goto_1");
        assert_eq!(
            s.window.tabs.iter().map(|t| t.id).collect::<Vec<_>>(),
            first
        );
        assert_eq!(s.workspace_label(), Some("1/2".to_owned()));
    }

    #[test]
    fn moving_a_tab_sends_it_over_and_next_prev_follow_it() {
        let mut s = shell();
        let _ = s.run_command("workspace.new");
        let _ = s.run_command("workspace.goto_1");
        s.window.new_tab(PaneKind::terminal());
        let moved = s.window.active;
        let _ = s.run_command("workspace.move_tab_2");
        assert!(
            s.window.tabs.iter().all(|t| t.id != moved),
            "left this workspace"
        );
        assert_eq!(s.workspaces.current(), 0, "move_tab_N does not follow");
        let _ = s.run_command("workspace.next");
        assert_eq!(s.window.active, moved, "it is the active tab over there");
        let _ = s.run_command("workspace.move_tab_prev");
        assert_eq!(
            s.workspaces.current(),
            0,
            "move_tab_prev follows the tab back"
        );
        assert_eq!(s.window.active, moved);
        // The only tab of a workspace cannot leave it: the key goes there instead and says why.
        let _ = s.run_command("workspace.goto_2");
        let only = s.window.active;
        let _ = s.run_command("workspace.move_tab_1");
        assert!(
            s.problem.as_deref().unwrap_or("").contains("only tab"),
            "{:?}",
            s.problem
        );
        assert_eq!(s.workspaces.current(), 0, "went to workspace 1 instead");
        assert!(
            s.workspaces
                .parked(1)
                .is_some_and(|w| w.tabs.iter().any(|t| t.id == only)),
            "the tab stayed"
        );
    }

    #[test]
    fn closing_a_workspace_needs_another_one_and_unknown_numbers_explain_themselves() {
        let mut s = shell();
        let _ = s.run_command("workspace.close");
        assert!(s
            .problem
            .as_deref()
            .unwrap_or("")
            .contains("only workspace"));
        s.problem = None;
        let _ = s.run_command("workspace.goto_5");
        assert!(s
            .problem
            .as_deref()
            .unwrap_or("")
            .contains("no workspace 5"));
        let _ = s.run_command("workspace.new");
        let _ = s.run_command("workspace.close");
        assert_eq!((s.workspaces.len(), s.workspaces.current()), (1, 0));
        assert_eq!(s.workspace_label(), None, "one workspace: no chip");
    }

    #[test]
    fn the_picker_lists_workspaces_with_their_tabs_and_enter_goes_there() {
        let mut s = shell();
        let _ = s.run_command("workspace.new");
        s.window.new_tab(PaneKind::terminal());
        let _ = s.run_command("workspace.overview");
        let f = s.finder.as_ref().expect("the picker is open");
        assert_eq!(f.items.len(), 2);
        assert!(f.items[0].path.starts_with("1  "), "{:?}", f.items[0].path);
        assert!(f.items.iter().any(|i| i.path.contains("(here)")));
        // Pick workspace 1.
        let n = f
            .items
            .iter()
            .position(|i| i.path.starts_with("1  "))
            .unwrap();
        s.finder.as_mut().unwrap().selected = n;
        let _ = s.finder_open(None, false);
        assert_eq!(s.workspaces.current(), 0);
        // Ctrl+Enter sends the active tab to the picked workspace and follows it.
        s.window.new_tab(PaneKind::terminal());
        let moving = s.window.active;
        let _ = s.run_command("workspace.overview");
        let n = s
            .finder
            .as_ref()
            .unwrap()
            .items
            .iter()
            .position(|i| i.path.starts_with("2  "))
            .unwrap();
        s.finder.as_mut().unwrap().selected = n;
        let _ = s.finder_open(None, true);
        assert_eq!(s.workspaces.current(), 1);
        assert_eq!(s.window.active, moving);
    }

    #[test]
    fn a_numbered_workspace_takes_the_project_name_and_a_command_can_rename_it() {
        let dir = tempfile::tempdir().unwrap();
        let proj = dir.path().join("shop");
        std::fs::create_dir_all(&proj).unwrap();
        std::fs::write(proj.join("Cargo.toml"), "[package]\nname = \"shop\"\n").unwrap();
        let mut s = shell();
        let _ = s.run_command("workspace.new");
        s.open_project(&proj);
        assert_eq!(s.workspaces.name(1), Some("shop"));
        // A name chosen on purpose is not overwritten by opening another project.
        let other = dir.path().join("blog");
        std::fs::create_dir_all(&other).unwrap();
        s.open_project(&other);
        assert_eq!(s.workspaces.name(1), Some("shop"));
        let _ = s.run_command("workspace.name_after_project");
        assert_eq!(s.workspaces.name(1), Some("blog"));
    }

    fn key_event() -> iced::keyboard::Event {
        iced::keyboard::Event::KeyPressed {
            key: iced::keyboard::Key::Character("x".into()),
            modified_key: iced::keyboard::Key::Character("x".into()),
            physical_key: iced::keyboard::key::Physical::Unidentified(
                iced::keyboard::key::NativeCode::Unidentified,
            ),
            location: iced::keyboard::Location::Standard,
            modifiers: iced::keyboard::Modifiers::empty(),
            text: Some("x".into()),
            repeat: false,
        }
    }

    #[test]
    fn a_workspace_moves_to_a_window_of_its_own_and_the_main_window_keeps_its_own() {
        let mut s = shell();
        let main = iced::window::Id::unique();
        s.main_window = Some(main);
        let _ = s.run_command("workspace.new");
        let _ = s.run_command("workspace.new");
        assert_eq!(s.workspaces.len(), 3);
        let moved = s.workspaces.id(s.workspaces.current()).unwrap();
        // Detach the third workspace: it gets a window, the main window shows another one.
        let _ = s.run_command("workspace.detach");
        assert_eq!(s.ws_windows.len(), 1);
        let (win, ws) = s.ws_windows.iter().map(|(a, b)| (*a, *b)).next().unwrap();
        assert_eq!(ws, moved);
        assert_ne!(s.main_ws, moved, "the main window shows something else now");
        // Outside of handling a message the current workspace is always the main window's.
        assert_eq!(s.workspaces.id(s.workspaces.current()), Some(s.main_ws));
        assert!(
            s.window_workspace(win).is_some(),
            "the new window is drawn from the parked copy"
        );
        // A key typed in the new window is handled with its workspace as the current one, then main comes back.
        let msg = Message::KeyIn(win, key_event());
        assert!(s.enter_workspace_of(&msg));
        assert_eq!(s.workspaces.id(s.workspaces.current()), Some(moved));
        assert_eq!(s.focused_window(), Some(win));
        // "next" in the new window skips the workspace the main window shows and updates this window's mapping.
        let shown_in_main = s.main_ws;
        let _ = s.run_command("workspace.next");
        let now = s.ws_windows[&win];
        assert_ne!(now, moved);
        assert_ne!(now, shown_in_main);
        s.leave_workspace_window();
        assert_eq!(
            s.workspaces.id(s.workspaces.current()),
            Some(shown_in_main),
            "main is current again"
        );
        assert_eq!(s.main_ws, shown_in_main, "and kept its workspace");
        // From the new window, going to the workspace the main window shows brings that window forward.
        assert!(s.enter_workspace_of(&Message::KeyIn(win, key_event())));
        let to_main = s.workspaces.index_of(shown_in_main).unwrap();
        let _ = s.workspace_goto(to_main);
        assert_eq!(s.ws_windows[&win], now, "nothing changed for this window");
        s.leave_workspace_window();
        // Closing the workspace window keeps its workspace.
        assert!(s.workspace_window_closed(win));
        assert!(s.ws_windows.is_empty());
        assert_eq!(s.workspaces.len(), 3);
        assert_eq!(s.workspaces.id(s.workspaces.current()), Some(s.main_ws));
    }

    #[test]
    fn a_window_cannot_take_the_only_workspace_and_a_click_is_handled_in_its_own_workspace() {
        let mut s = shell();
        let _ = s.workspace_detach();
        assert!(s.ws_windows.is_empty());
        assert!(s
            .problem
            .as_deref()
            .unwrap_or("")
            .contains("another one first"));
        let _ = s.run_command("workspace.new");
        s.window.new_tab(PaneKind::terminal());
        let tab_in_second = s.window.active;
        let _ = s.run_command("workspace.goto_1");
        assert_eq!(s.workspaces.current(), 0);
        // A message about a tab of the other workspace makes that workspace current while it is handled.
        let msg = Message::SelectTab(tab_in_second);
        assert!(s.enter_workspace_of(&msg));
        assert_eq!(s.workspaces.current(), 1);
        s.main_ws = s.workspaces.id(0).unwrap();
        s.leave_workspace_window();
        assert_eq!(s.workspaces.current(), 0);
    }

    #[test]
    fn the_workspace_commands_have_keys_in_their_own_family() {
        // The plain (non-Mac) defaults: on a Mac `builtin_registry` adds Cmd keys next to these.
        let r = crate::commands::builtin_registry_for(&mahzenterm_ui_kit::Themes::builtin(), false);
        let key = |id: &str| {
            r.iter()
                .find(|c| c.id == id)
                .map(|c| c.default_keys.clone())
        };
        assert_eq!(
            key("workspace.goto_3"),
            Some(vec!["Ctrl+Shift+3".to_owned()])
        );
        assert_eq!(
            key("workspace.move_tab_3"),
            Some(vec!["Ctrl+Alt+Shift+3".to_owned()])
        );
        assert_eq!(key("workspace.new"), Some(vec!["Ctrl+Shift+N".to_owned()]));
        let _ = id::TAB_NEW;
    }
}
