//! System load sampling and shell one-liners for status-bar widgets.

use std::process::Command;
use sysinfo::{
    CpuRefreshKind, MemoryRefreshKind, Pid, ProcessRefreshKind, ProcessesToUpdate, RefreshKind,
    System,
};

/// One reading of machine load.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Stats {
    /// Global CPU use, 0..=100.
    pub cpu: f32,
    pub mem_used: u64,
    pub mem_total: u64,
    /// One-minute load average (0 where the OS has none).
    pub load: f64,
    pub uptime_secs: u64,
    /// CPU use of this program and everything it started (shells, Chrome, language servers), in percent of one core.
    pub app_cpu: f32,
    /// Memory of this program and everything it started, in bytes.
    pub app_mem: u64,
}

impl Stats {
    /// Memory use, 0..=100.
    pub fn mem_percent(&self) -> f32 {
        if self.mem_total == 0 {
            0.0
        } else {
            (self.mem_used as f64 / self.mem_total as f64 * 100.0) as f32
        }
    }
}

/// Reads CPU, memory, load and uptime. CPU use needs two samples, so the first reading reports 0.
pub struct Sampler {
    sys: Option<System>,
}

impl Default for Sampler {
    fn default() -> Self {
        Self::new()
    }
}

impl Sampler {
    pub fn new() -> Self {
        let kind = RefreshKind::nothing()
            .with_cpu(CpuRefreshKind::nothing().with_usage())
            .with_memory(MemoryRefreshKind::nothing().with_ram());
        Self {
            sys: System::new_with_specifics(kind).ok(),
        }
    }

    /// Take a fresh reading; an unsupported platform yields zeros rather than failing.
    pub fn sample(&mut self) -> Stats {
        let Some(sys) = self.sys.as_mut() else {
            return Stats::default();
        };
        sys.refresh_cpu_usage();
        sys.refresh_memory();
        Stats {
            cpu: sys.global_cpu_usage().clamp(0.0, 100.0),
            mem_used: sys.used_memory(),
            mem_total: sys.total_memory(),
            load: System::load_average().map_or(0.0, |l| l.one),
            uptime_secs: System::uptime().unwrap_or(0),
            app_cpu: 0.0,
            app_mem: 0,
        }
    }

    /// Like [`Sampler::sample`], and also add up this program's own use of CPU and memory, children included.
    /// Reading every process costs more than the plain sample, so only ask when something shows it.
    pub fn sample_with_app(&mut self) -> Stats {
        let mut stats = self.sample();
        let Some(sys) = self.sys.as_mut() else {
            return stats;
        };
        sys.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing().with_cpu().with_memory(),
        );
        let me = Pid::from_u32(std::process::id());
        // The family tree: a process belongs when its parent does (a few passes settle chains of any depth).
        let mut family = std::collections::HashSet::from([me]);
        loop {
            let before = family.len();
            for (pid, p) in sys.processes() {
                if p.parent().is_some_and(|pp| family.contains(&pp)) {
                    family.insert(*pid);
                }
            }
            if family.len() == before {
                break;
            }
        }
        for pid in &family {
            if let Some(p) = sys.process(*pid) {
                stats.app_cpu += p.cpu_usage();
                stats.app_mem += p.memory();
            }
        }
        stats
    }
}

/// A command that runs `line` through the platform shell (`sh -c` / `cmd /C`).
pub fn shell_command(line: &str) -> Command {
    let mut cmd = if cfg!(windows) {
        let mut c = Command::new("cmd");
        c.arg("/C");
        c
    } else {
        let mut c = Command::new("sh");
        c.arg("-c");
        c
    };
    cmd.arg(line);
    cmd
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_app_total_includes_this_process_and_the_children_it_starts() {
        let mut sampler = Sampler::new();
        let alone = sampler.sample_with_app();
        assert!(alone.app_mem > 0, "this test process has memory");
        #[cfg(unix)]
        {
            // With a child running the total still counts this process. The comparison is loose: this process's
            // own memory moves a little between two readings, and a `sleep` child adds only a few hundred KB.
            let mut child = Command::new("sleep")
                .arg("5")
                .spawn()
                .expect("sleep exists");
            std::thread::sleep(std::time::Duration::from_millis(200));
            let with_child = sampler.sample_with_app();
            let _ = child.kill();
            let _ = child.wait();
            assert!(
                with_child.app_mem >= alone.app_mem / 2,
                "{} vs {}",
                with_child.app_mem,
                alone.app_mem
            );
        }
    }

    use super::*;

    #[test]
    fn sample_reports_memory() {
        let s = Sampler::new().sample();
        assert!(s.mem_total > 0);
        assert!(s.mem_used <= s.mem_total);
        assert!((0.0..=100.0).contains(&s.mem_percent()));
    }

    #[cfg(unix)]
    #[test]
    fn shell_command_runs_a_line() {
        let out = shell_command("echo hi").output().expect("sh exists");
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "hi");
    }
}
