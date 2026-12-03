//! Projects in the shell: open a folder as the project (command, picker or command line), remember the recent ones,
//! point the explorer, the file finder, new terminals and language servers at it, and run things in it.

use std::path::{Path, PathBuf};

use mahzenterm_core::workspace::PaneKind;
use mahzenterm_explorer::Explorer;

use super::Shell;
use crate::project::Project;

impl Shell {
    /// Make `root` the project. A file is opened in the editor instead, with its repository as the project.
    pub(super) fn open_project(&mut self, root: &Path) {
        let root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
        if !root.is_dir() {
            self.problem = Some(format!("{} is not a folder", root.display()));
            return;
        }
        let project = Project::at(&root);
        self.state.touch_project(&root.to_string_lossy());
        self.explorer = Some(Explorer::new(root.clone()));
        self.explorer_focus = true;
        self.finder = None;
        self.palette = None;
        self.git_root = None;
        self.index_root = None;
        // A workspace still called by its number takes the project's name.
        let at = self.workspaces.current();
        if self
            .workspaces
            .name(at)
            .is_some_and(|n| n.chars().all(|c| c.is_ascii_digit()))
        {
            let _ = self.workspaces.rename(at, &project.name);
        }
        self.project = Some(project);
        self.problem = None;
        self.state_dirty = true;
        self.sync();
        self.invalidate_active();
    }

    /// Back to no project (the explorer keeps showing where it was).
    pub(super) fn close_project(&mut self) {
        if self.project.take().is_some() {
            self.state.project = None;
            self.state_dirty = true;
        }
    }

    /// The folder new terminals should start in: the focused pane's own folder when it is inside the project, else
    /// the project root, else the focused pane's folder.
    pub(super) fn terminal_start_dir(&self) -> Option<PathBuf> {
        let focused = self.focused_cwd();
        match (&self.project, &focused) {
            (Some(p), Some(f)) if f.starts_with(&p.root) => focused,
            (Some(p), _) => Some(p.root.clone()),
            (None, _) => focused,
        }
    }

    /// What the command line asked for: a folder is a project, a file is opened (and its repository is the project).
    pub(super) fn open_from_argument(&mut self, arg: &Path) {
        let path = if arg.is_absolute() {
            arg.to_path_buf()
        } else {
            std::env::current_dir().map_or_else(|_| arg.to_path_buf(), |d| d.join(arg))
        };
        if path.is_dir() {
            self.open_project(&path);
            // A terminal in the project, like a terminal opened at the project's root in an IDE. When the window only
            // holds its untouched first terminal, that one is replaced.
            let only_default = self.window.tabs.len() == 1
                && self.window.active_tab().pane_ids().len() == 1
                && matches!(
                    self.window
                        .active_tab()
                        .pane(self.window.active_tab().focus)
                        .map(|p| &p.kind),
                    Some(PaneKind::Terminal {
                        cwd: None,
                        shell: None,
                        ..
                    })
                );
            let old = self.window.active_tab().id;
            if let Some(dir) = self.terminal_start_dir() {
                self.window.new_tab(PaneKind::Terminal {
                    cwd: Some(dir),
                    shell: None,
                    args: Vec::new(),
                });
                self.sync();
                self.invalidate_active();
            }
            if only_default {
                self.close_tab(old);
            }
        } else if path.is_file() {
            let root = crate::project::root_of(&path);
            self.open_project(&root);
            self.open_editor_file(&path, None);
        } else {
            self.problem = Some(format!("{} does not exist", arg.display()));
        }
    }

    /// At start: reopen the project that was open when the app closed (if the folder is still there).
    pub(super) fn restore_project(&mut self) {
        if self.project.is_some() {
            return;
        }
        let Some(dir) = self
            .state
            .project
            .clone()
            .map(PathBuf::from)
            .filter(|d| d.is_dir())
        else {
            return;
        };
        self.project = Some(Project::at(&dir));
    }

    /// The project name for the window title.
    pub(super) fn project_name(&self) -> Option<&str> {
        self.project.as_ref().map(|p| p.name.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opening_a_project_points_the_explorer_and_remembers_it() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("Cargo.toml"), "").unwrap();
        let mut s = super::super::tests::shell();
        s.open_project(d.path());
        let p = s.project.clone().unwrap();
        assert_eq!(p.kinds, ["Rust"]);
        assert_eq!(
            s.explorer.as_ref().unwrap().root(),
            std::fs::canonicalize(d.path()).unwrap()
        );
        assert_eq!(
            s.state.project.as_deref(),
            Some(p.root.to_string_lossy().as_ref())
        );
        assert_eq!(s.state.recent_projects[0], p.root.to_string_lossy());
        assert_eq!(s.project_name(), Some(p.name.as_str()));
        // Terminals start in the project unless the focused pane is already inside it.
        assert_eq!(
            s.terminal_start_dir()
                .as_deref()
                .map(|d| d.starts_with(&p.root) || s.focused_cwd().is_some()),
            Some(true)
        );
        s.close_project();
        assert!(s.project.is_none() && s.state.project.is_none());
        assert_eq!(
            s.state.recent_projects.len(),
            1,
            "closing keeps the history"
        );
        // A folder that is gone is refused with a message.
        s.open_project(&d.path().join("missing"));
        assert!(s.problem.as_deref().unwrap().contains("not a folder"));
    }

    #[test]
    fn a_file_argument_opens_the_file_with_its_repository_as_the_project() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join(".git")).unwrap();
        std::fs::create_dir_all(d.path().join("src")).unwrap();
        std::fs::write(d.path().join("src/main.rs"), "fn main() {}\n").unwrap();
        let mut s = super::super::tests::shell();
        s.open_from_argument(&d.path().join("src/main.rs"));
        assert_eq!(
            s.project.as_ref().unwrap().root,
            std::fs::canonicalize(d.path()).unwrap()
        );
        assert!(s.window.tabs.iter().any(|t| t.pane_ids().iter().any(|p| {
            t.pane(*p)
                .and_then(|pn| super::super::editor_pane::path_of(&pn.kind))
                .is_some()
        })));
        s.open_from_argument(Path::new("/definitely/not/here"));
        assert!(s.problem.as_deref().unwrap().contains("does not exist"));
    }

    #[test]
    fn a_folder_argument_replaces_the_untouched_first_terminal_with_one_in_the_project() {
        let d = tempfile::tempdir().unwrap();
        let mut s = super::super::tests::shell();
        assert_eq!(s.window.tabs.len(), 1);
        s.open_from_argument(d.path());
        assert_eq!(
            s.window.tabs.len(),
            1,
            "the default terminal was replaced, not kept beside"
        );
        let root = std::fs::canonicalize(d.path()).unwrap();
        let tab = s.window.active_tab();
        match tab.pane(tab.focus).map(|p| &p.kind) {
            Some(PaneKind::Terminal { cwd, .. }) => {
                assert_eq!(cwd.as_deref(), Some(root.as_path()))
            }
            other => panic!("a terminal was expected, got {other:?}"),
        }
        // With work already open, a second tab is added instead and nothing is closed.
        let e = tempfile::tempdir().unwrap();
        s.open_from_argument(e.path());
        assert_eq!(s.window.tabs.len(), 2);
    }

    #[test]
    fn the_last_project_comes_back_at_start() {
        let d = tempfile::tempdir().unwrap();
        let mut s = super::super::tests::shell();
        s.state.project = Some(d.path().to_string_lossy().into_owned());
        s.restore_project();
        assert_eq!(s.project.as_ref().unwrap().root, d.path());
        let mut t = super::super::tests::shell();
        t.state.project = Some("/gone/forever".into());
        t.restore_project();
        assert!(t.project.is_none());
    }

    #[test]
    fn the_pickers_list_projects_and_commands_and_start_them() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("Cargo.toml"), "").unwrap();
        let mut s = super::super::tests::shell();
        s.open_project(d.path());
        s.open_run_picker();
        let f = s.finder.as_ref().unwrap();
        assert!(
            f.items.iter().any(|i| i.path == "cargo run"),
            "{:?}",
            f.items
        );
        // Enter starts the selected command in a pane below.
        let panes = s.window.active_tab().pane_ids().len();
        let _ = s.finder_open(None, false);
        assert_eq!(s.window.active_tab().pane_ids().len(), panes + 1);
        // Nothing to run says why.
        let e = tempfile::tempdir().unwrap();
        let mut t = super::super::tests::shell();
        t.open_project(e.path());
        t.open_run_picker();
        assert!(t.finder.is_none() && t.problem.as_deref().unwrap().contains("nothing to run"));
        // The project picker lists the recent ones first and opens the chosen one.
        let mut u = super::super::tests::shell();
        u.state.recent_projects = vec![d.path().to_string_lossy().into_owned(), "/gone".into()];
        u.open_project_picker();
        let f = u.finder.as_ref().unwrap();
        assert_eq!(f.items[0].path, d.path().to_string_lossy());
        assert!(
            !f.items.iter().any(|i| i.path == "/gone"),
            "folders that are gone are left out"
        );
        let _ = u.finder_open(None, false);
        assert_eq!(
            u.project.as_ref().unwrap().root,
            std::fs::canonicalize(d.path()).unwrap()
        );
    }
}
