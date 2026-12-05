//! The Ports (Ctrl+Alt+N) and Jobs (Ctrl+Alt+M) panels: the shell reads sockets and processes off the UI thread and
//! carries out what the modules ask for.

use std::time::{SystemTime, UNIX_EPOCH};

use iced::keyboard::{key::Named, Key as IcedKey, Modifiers};
use iced::{Element, Task};
use mahzenterm_core::workspace::PaneKind;
use mahzenterm_jobs as jobs;
use mahzenterm_platform::net;
use mahzenterm_ports as ports;

use super::widgets::Widget;
use super::{Message, PaneKey, Shell};

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Every listening server this user can see. Blocks.
pub(super) fn servers() -> Result<Vec<ports::Server>, String> {
    let listeners = net::listeners()?;
    let table = net::processes();
    Ok(listeners
        .into_iter()
        .map(|l| {
            let info = table.get(&l.pid).cloned().unwrap_or_default();
            ports::Server {
                port: l.port,
                pid: l.pid,
                program: ports::label(&info.name, &info.cmd),
                folder: mahzenterm_platform::process_cwd(l.pid).filter(|d| d.parent().is_some()),
                exposed: l.exposed,
            }
        })
        .collect())
}

/// Stop the owner of a port, after looking again: a pid may have been reused since the list was drawn. Blocks.
fn stop(pid: u32, port: u16) -> Result<String, String> {
    if pid == std::process::id() {
        return Err("that port belongs to MahzenTerm itself".into());
    }
    if !net::listeners()?
        .iter()
        .any(|l| l.pid == pid && l.port == port)
    {
        return Err(format!(
            "nothing to stop: pid {pid} no longer holds :{port}"
        ));
    }
    net::terminate(pid)?;
    // Give it a moment to close its socket before the list is read again.
    std::thread::sleep(std::time::Duration::from_millis(400));
    Ok(format!("asked pid {pid} to stop"))
}

/// The foreground program of each `(pane, shell pid, place)`. Blocks.
fn running(panes: Vec<(PaneKey, u32, String)>) -> Vec<jobs::Running> {
    let table = net::processes();
    panes
        .into_iter()
        .filter_map(|(pane, shell, place)| {
            let pid = net::foreground_pid(shell, &table)?;
            let info = table.get(&pid)?;
            Some(jobs::Running {
                pane,
                pid,
                program: ports::label(&info.name, &info.cmd),
                place,
                started: info.started,
            })
        })
        .collect()
}

impl Shell {
    pub(super) fn open_ports_panel(&mut self) -> Task<Message> {
        self.palette = None;
        self.ports_panel = Some(ports::Panel::default());
        Self::ports_reload()
    }

    fn ports_reload() -> Task<Message> {
        crate::offload::task(servers, Message::PortsList)
    }

    pub(super) fn on_ports_list(&mut self, r: Result<Vec<ports::Server>, String>) {
        if let Some(p) = self.ports_panel.as_mut() {
            p.set(r);
        }
    }

    pub(super) fn on_ports_stopped(&mut self, r: Result<String, String>) -> Task<Message> {
        self.widget_refresh_now(Widget::Ports);
        let Some(p) = self.ports_panel.as_mut() else {
            return Task::none();
        };
        p.notice = Some(match r {
            Ok(m) => (m, false),
            Err(e) => (e, true),
        });
        Self::ports_reload()
    }

    pub(super) fn ports_key(
        &mut self,
        key: &IcedKey,
        modifiers: Modifiers,
        text: Option<&str>,
    ) -> Task<Message> {
        let k = match key {
            IcedKey::Named(Named::ArrowUp) => ports::Key::Up,
            IcedKey::Named(Named::ArrowDown) => ports::Key::Down,
            IcedKey::Named(Named::Enter) => ports::Key::Enter,
            IcedKey::Named(Named::Escape) => ports::Key::Escape,
            _ => match text.filter(|_| !modifiers.control() && !modifiers.alt()) {
                Some(t) => ports::Key::Text(t.to_owned()),
                None => return Task::none(),
            },
        };
        let Some(p) = self.ports_panel.as_mut() else {
            return Task::none();
        };
        match p.key(k) {
            ports::Outcome::None => Task::none(),
            ports::Outcome::Close => {
                self.ports_panel = None;
                Task::none()
            }
            ports::Outcome::Do(a) => self.ports_action(a),
        }
    }

    fn ports_action(&mut self, action: ports::Action) -> Task<Message> {
        match action {
            ports::Action::Refresh => Self::ports_reload(),
            ports::Action::Stop { pid, port } => {
                crate::offload::task(move || stop(pid, port), Message::PortsStopped)
            }
            ports::Action::Copy(url) => {
                if let Some(p) = self.ports_panel.as_mut() {
                    p.notice = Some((format!("copied {url}"), false));
                }
                iced::clipboard::write(url)
            }
            ports::Action::Open(url) => {
                self.ports_panel = None;
                self.split_with(PaneKind::Terminal {
                    cwd: None,
                    shell: Some(super::dock::tf_program()),
                    args: vec!["web".into(), url],
                });
                Task::none()
            }
            ports::Action::Terminal(dir) => {
                self.ports_panel = None;
                self.window.new_tab(PaneKind::Terminal {
                    cwd: Some(dir),
                    shell: None,
                    args: Vec::new(),
                });
                self.sync();
                Task::none()
            }
        }
    }

    /// Where a pane is, for people: `tab 2`, or `api · tab 1` in another workspace.
    pub(super) fn pane_place(&self, key: PaneKey) -> String {
        let Some(ws) = self.workspaces.locate_tab(&self.window, key.0) else {
            return String::new();
        };
        let window = self.workspaces.parked(ws).unwrap_or(&self.window);
        let tab = window.tabs.iter().position(|t| t.id == key.0).unwrap_or(0) + 1;
        if ws == self.workspaces.current() {
            format!("tab {tab}")
        } else {
            let name = self.workspaces.name(ws).unwrap_or_default();
            format!("{name} \u{b7} tab {tab}")
        }
    }

    /// Look at what every pane runs, off the UI thread.
    pub(super) fn jobs_query(&self) -> Task<Message> {
        let panes: Vec<(PaneKey, u32, String)> = self
            .runtimes
            .iter()
            .filter_map(|(k, rt)| Some((*k, rt.session()?.pid()?, self.pane_place(*k))))
            .collect();
        crate::offload::task(move || running(panes), Message::JobsList)
    }

    pub(super) fn open_jobs_panel(&mut self) -> Task<Message> {
        self.palette = None;
        self.jobs_panel = Some(0);
        self.jobs_query()
    }

    pub(super) fn on_jobs_list(&mut self, list: Vec<jobs::Running>) -> Task<Message> {
        let runtimes = &self.runtimes;
        self.jobs.observe(list, now(), |pane| {
            runtimes.get(&pane)?.session()?.last_exit()
        });
        if self.widget_wanted(Widget::Jobs) {
            let card = self.jobs.card(now());
            return self.on_widget_data(Widget::Jobs, card);
        }
        self.widget_loading.remove(&Widget::Jobs);
        Task::none()
    }

    pub(super) fn jobs_key(&mut self, key: &IcedKey) -> Task<Message> {
        let Some(selected) = self.jobs_panel else {
            return Task::none();
        };
        let n = self.jobs.len().max(1);
        match key {
            IcedKey::Named(Named::Escape) => self.jobs_panel = None,
            IcedKey::Character(c) if c.as_str() == "q" => self.jobs_panel = None,
            IcedKey::Character(c) if c.as_str() == "r" => return self.jobs_query(),
            IcedKey::Named(Named::ArrowUp) => self.jobs_panel = Some((selected + n - 1) % n),
            IcedKey::Named(Named::ArrowDown) => self.jobs_panel = Some((selected + 1) % n),
            IcedKey::Named(Named::Enter) => {
                if let Some(pane) = self.jobs.pane_at(selected) {
                    self.jobs_panel = None;
                    return self.go_to_pane(pane);
                }
            }
            _ => {}
        }
        Task::none()
    }

    /// Show a pane wherever it is: its workspace first, then its tab.
    pub(super) fn go_to_pane(&mut self, key: PaneKey) -> Task<Message> {
        let Some(ws) = self.workspaces.locate_tab(&self.window, key.0) else {
            self.problem = Some("that pane has been closed".into());
            return Task::none();
        };
        let task = self.workspace_goto(ws);
        self.focus_pane_key(key);
        task
    }

    pub(super) fn tools_view(&self) -> Option<Element<'_, Message>> {
        let list = match (&self.ports_panel, self.jobs_panel) {
            (Some(p), _) => p.list(),
            (None, Some(selected)) => self.jobs.list(selected, now()),
            (None, None) => return None,
        };
        Some(mahzenterm_ui_kit::listpanel::view(
            list,
            self.tokens,
            Message::ToolsClose,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enter_on_a_job_goes_to_its_pane_in_another_workspace() {
        let mut s = super::super::tests::shell();
        let target = s.focused_key();
        let _ = s.run_command("workspace.new");
        let _ = s.run_command(jobs::id::PANEL);
        let _ = s.on_jobs_list(vec![jobs::Running {
            pane: target,
            pid: 7,
            program: "cargo".into(),
            place: s.pane_place(target),
            started: 0,
        }]);
        assert!(s.pane_place(target).ends_with("tab 1"));
        let _ = s.jobs_key(&IcedKey::Named(Named::Enter));
        assert!(s.jobs_panel.is_none());
        assert_eq!(s.workspaces.current(), 0);
        assert_eq!(s.focused_key(), target);
    }

    #[test]
    fn open_runs_the_browser_beside_and_a_stale_stop_is_refused() {
        let mut s = super::super::tests::shell();
        s.ports_panel = Some(ports::Panel::default());
        let panes = s.window.active_tab().pane_ids().len();
        let _ = s.ports_action(ports::Action::Open("http://localhost:3000".into()));
        assert_eq!(s.window.active_tab().pane_ids().len(), panes + 1);
        assert!(stop(std::process::id(), 1).is_err());
        assert!(stop(u32::MAX - 1, 1).is_err());
    }
}
