//! Persisted UI state (`state.toml`): chosen theme, recent commands and the workspace layout.
//!
//! Reading happens once at startup. Writing is handed to a background thread (never blocks the UI thread), is
//! coalesced (only the latest state is written) and atomic (temp file plus rename), so a crash cannot leave a half file.

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread::JoinHandle;

use mahzenterm_core::workspace::{Window, Workspaces};
use serde::{Deserialize, Serialize};

/// State file schema version.
pub const VERSION: u32 = 1;

/// How many recently opened projects are remembered.
const MAX_RECENT_PROJECTS: usize = 15;

/// How many recently used commands are remembered.
pub const MAX_RECENT: usize = 8;

/// Everything worth restoring on the next start.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub version: u32,
    /// Theme chosen in the palette; wins over the config file's theme until the config theme changes.
    pub theme: Option<String>,
    /// Font size chosen with the zoom commands.
    pub font_size: Option<f32>,
    /// Most recent command ids first.
    pub recent: Vec<String>,
    /// Projects opened lately, newest first (folders).
    pub recent_projects: Vec<String>,
    /// The project that was open when the app closed.
    pub project: Option<String>,
    /// Tabs and splits, with each pane's last known directory.
    pub window: Option<Window>,
    /// The other workspaces (the shown one is `window`). Absent with a single workspace, so older builds still read the file.
    pub workspaces: Option<Workspaces>,
    /// AI usage card: shown or hidden, and where the user dragged it (window pixels).
    pub usage_visible: Option<bool>,
    pub usage_pos: Option<[f32; 2]>,
    /// Card size multiplier chosen by resizing.
    pub usage_scale: Option<f32>,
    /// AI sessions card: shown or hidden, position and size.
    pub sessions_visible: Option<bool>,
    pub sessions_pos: Option<[f32; 2]>,
    pub sessions_scale: Option<f32>,
    /// Info-card widgets (kubernetes, docker, git): shown or hidden, position and size, by widget key.
    pub widgets: std::collections::BTreeMap<String, WidgetState>,
    /// Active profile id (config switcher).
    pub profile: Option<String>,
}

/// Placement of one info-card widget.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WidgetState {
    pub visible: bool,
    pub pos: Option<[f32; 2]>,
    pub scale: f32,
}

impl Default for WidgetState {
    fn default() -> Self {
        Self {
            visible: false,
            pos: None,
            scale: 1.0,
        }
    }
}

impl State {
    /// Remember a project folder as the most recent one.
    pub fn touch_project(&mut self, root: &str) {
        self.recent_projects.retain(|r| r != root);
        self.recent_projects.insert(0, root.to_owned());
        self.recent_projects.truncate(MAX_RECENT_PROJECTS);
        self.project = Some(root.to_owned());
    }

    /// Remember a command as most recent.
    pub fn touch_recent(&mut self, id: &str) {
        self.recent.retain(|r| r != id);
        self.recent.insert(0, id.to_owned());
        self.recent.truncate(MAX_RECENT);
    }

    /// Serialize to TOML text.
    pub fn to_text(&self) -> Result<String, String> {
        toml::to_string_pretty(self).map_err(|e| e.to_string())
    }
}

/// Load the state file. A missing file is a normal first start; a corrupt one yields defaults plus a message
/// that tells the user what happened (the corrupt file is left in place until the next save replaces it).
pub fn load(path: &Path) -> (State, Option<String>) {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (State::default(), None),
        Err(e) => {
            return (
                State::default(),
                Some(format!("{}: cannot read state: {e}", path.display())),
            )
        }
    };
    match toml::from_str::<State>(&text) {
        Ok(mut s) => {
            if s.version > VERSION {
                return (
                    State::default(),
                    Some(format!(
                        "{}: state version {} is newer than this build ({VERSION}); starting fresh",
                        path.display(),
                        s.version
                    )),
                );
            }
            let mut problem = None;
            if let Some(w) = &s.window {
                let checked = if s.workspaces.is_some() {
                    w.validate_structure()
                } else {
                    w.validate()
                };
                if let Err(why) = checked {
                    problem = Some(format!(
                        "{}: saved layout ignored ({why}); starting with a single tab",
                        path.display()
                    ));
                    s.window = None;
                }
            }
            (s, problem)
        }
        Err(e) => (
            State::default(),
            Some(format!(
                "{}: {} - state ignored and will be rewritten",
                path.display(),
                e.message()
            )),
        ),
    }
}

/// Background writer. Dropping it flushes pending writes.
pub struct Writer {
    tx: Option<mpsc::Sender<String>>,
    handle: Option<JoinHandle<()>>,
}

fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp: PathBuf = path.with_extension("toml.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

impl Writer {
    /// Start the writer thread for `path`.
    pub fn spawn(path: PathBuf) -> Self {
        let (tx, rx) = mpsc::channel::<String>();
        let handle = std::thread::Builder::new()
            .name("mahzenterm-state".into())
            .spawn(move || {
                while let Ok(mut latest) = rx.recv() {
                    // Coalesce: only the newest snapshot matters.
                    while let Ok(newer) = rx.try_recv() {
                        latest = newer;
                    }
                    if let Err(e) = write_atomic(&path, &latest) {
                        tracing::warn!(error = %e, path = %path.display(), "could not save state");
                    }
                }
            })
            .ok();
        Self {
            tx: handle.as_ref().map(|_| tx),
            handle,
        }
    }

    /// Queue `text` for writing; returns immediately.
    pub fn save(&self, text: String) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(text);
        }
    }

    /// Write everything queued and stop the thread.
    pub fn flush(&mut self) {
        self.tx = None;
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        self.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mahzenterm_core::workspace::{Axis, PaneKind};

    #[test]
    fn recent_projects_are_unique_newest_first_capped_and_the_last_is_remembered() {
        let mut st = State::default();
        for i in 0..20 {
            st.touch_project(&format!("/p/{i}"));
        }
        st.touch_project("/p/5");
        assert_eq!(st.recent_projects.len(), MAX_RECENT_PROJECTS);
        assert_eq!(st.recent_projects[0], "/p/5");
        assert_eq!(
            st.recent_projects.iter().filter(|p| *p == "/p/5").count(),
            1
        );
        assert_eq!(st.project.as_deref(), Some("/p/5"));
        let text = toml::to_string(&st).unwrap();
        assert!(text.contains("recent_projects"));
    }

    #[test]
    fn recent_commands_are_unique_newest_first_and_capped() {
        let mut s = State::default();
        for i in 0..12 {
            s.touch_recent(&format!("a.cmd{i}"));
        }
        s.touch_recent("a.cmd5");
        assert_eq!(s.recent.len(), MAX_RECENT);
        assert_eq!(s.recent[0], "a.cmd5");
        assert_eq!(s.recent.iter().filter(|r| *r == "a.cmd5").count(), 1);
    }

    #[test]
    fn round_trips_through_a_file_with_layout() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub/state.toml");
        let mut w = Window::new();
        let id = w.active_tab().focus;
        w.active_tab_mut()
            .split(id, Axis::Horizontal, PaneKind::terminal())
            .unwrap();
        let s = State {
            version: VERSION,
            theme: Some("nord".into()),
            font_size: Some(17.0),
            recent: vec!["tab.new".into()],
            recent_projects: vec!["/work/app".into()],
            project: Some("/work/app".into()),
            window: Some(w),
            workspaces: None,
            usage_visible: Some(true),
            usage_pos: Some([120.0, 80.0]),
            usage_scale: Some(1.4),
            sessions_visible: Some(true),
            sessions_pos: Some([10.0, 20.0]),
            sessions_scale: Some(0.8),
            widgets: [(
                "docker".to_owned(),
                WidgetState {
                    visible: true,
                    pos: Some([5.0, 6.0]),
                    scale: 1.2,
                },
            )]
            .into(),
            profile: Some("work".into()),
        };
        let mut writer = Writer::spawn(path.clone());
        writer.save(s.to_text().unwrap());
        writer.flush();
        let (back, problem) = load(&path);
        assert_eq!(problem, None);
        assert_eq!(back, s);
        assert!(
            !path.with_extension("toml.tmp").exists(),
            "temp file is renamed away"
        );
    }

    #[test]
    fn workspaces_round_trip_through_the_state_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.toml");
        let mut shown = Window::new();
        let mut ws = Workspaces::new();
        shown.new_tab(PaneKind::terminal());
        ws.create(&mut shown, Some("api"));
        ws.create(&mut shown, None);
        let s = State {
            version: VERSION,
            window: Some(shown.clone()),
            workspaces: Some(ws.clone()),
            ..State::default()
        };
        let mut writer = Writer::spawn(path.clone());
        writer.save(s.to_text().expect("workspaces serialize to TOML"));
        writer.flush();
        let (back, problem) = load(&path);
        assert_eq!(problem, None);
        assert_eq!(back, s);
        assert!(back.workspaces.unwrap().validate(&shown).is_ok());
    }

    #[test]
    fn missing_file_is_a_normal_first_start() {
        let (s, problem) = load(Path::new("/definitely/missing/state.toml"));
        assert_eq!(s, State::default());
        assert_eq!(problem, None);
    }

    #[test]
    fn corrupt_file_falls_back_with_an_explanation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.toml");
        std::fs::write(&path, "theme = [oops").unwrap();
        let (s, problem) = load(&path);
        assert_eq!(s, State::default());
        assert!(problem.unwrap().contains("rewritten"));
    }

    #[test]
    fn invalid_layout_is_dropped_but_the_rest_survives() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.toml");
        let mut w = Window::new();
        w.tabs.clear();
        let s = State {
            version: VERSION,
            theme: Some("dracula".into()),
            window: Some(w),
            ..State::default()
        };
        std::fs::write(&path, toml::to_string(&s).unwrap()).unwrap();
        let (back, problem) = load(&path);
        assert!(problem.unwrap().contains("layout ignored"));
        assert_eq!(back.window, None);
        assert_eq!(back.theme.as_deref(), Some("dracula"));
    }

    #[test]
    fn newer_state_version_is_not_misread() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.toml");
        std::fs::write(
            &path,
            format!("version = {}\ntheme = \"nord\"\n", VERSION + 1),
        )
        .unwrap();
        let (s, problem) = load(&path);
        assert_eq!(s, State::default());
        assert!(problem.unwrap().contains("newer"));
    }

    #[test]
    fn writer_coalesces_to_the_latest_state() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.toml");
        let mut writer = Writer::spawn(path.clone());
        for i in 0..50 {
            writer.save(format!("theme = \"t{i}\"\n"));
        }
        writer.flush();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "theme = \"t49\"\n");
    }
}
