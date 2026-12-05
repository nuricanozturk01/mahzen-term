//! Listening TCP ports, the process table with start times, and which program a shell is running in the foreground.

use std::collections::BTreeMap;

use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

/// A TCP port a process listens on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Listener {
    pub port: u16,
    pub pid: u32,
    /// Reachable from other machines (not bound to a loopback address only).
    pub exposed: bool,
}

/// One process.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProcInfo {
    pub parent: Option<u32>,
    pub name: String,
    pub cmd: Vec<String>,
    /// Start time in seconds since the Unix epoch.
    pub started: u64,
}

/// Every process by pid; empty when the OS does not allow reading them.
pub fn processes() -> BTreeMap<u32, ProcInfo> {
    let Ok(mut sys) = System::new() else {
        return BTreeMap::new();
    };
    sys.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing().with_cmd(UpdateKind::OnlyIfNotSet),
    );
    sys.processes()
        .iter()
        // Linux lists threads too; they are not programs of their own.
        .filter(|(_, p)| p.thread_kind().is_none())
        .map(|(pid, p)| {
            let info = ProcInfo {
                parent: p.parent().map(sysinfo::Pid::as_u32),
                name: p.name().to_string_lossy().into_owned(),
                cmd: p
                    .cmd()
                    .iter()
                    .take(8)
                    .map(|c| c.to_string_lossy().into_owned())
                    .collect(),
                started: p.start_time(),
            };
            (pid.as_u32(), info)
        })
        .collect()
}

/// Ask a process to end (`SIGTERM`; on Windows it is ended).
pub fn terminate(pid: u32) -> Result<(), String> {
    let Ok(mut sys) = System::new() else {
        return Err("cannot read the process table".into());
    };
    let target = sysinfo::Pid::from_u32(pid);
    sys.refresh_processes(ProcessesToUpdate::Some(&[target]), true);
    let Some(p) = sys.process(target) else {
        return Err("that process has already ended".into());
    };
    let sent = p
        .kill_with(sysinfo::Signal::Term)
        .unwrap_or_else(|| p.kill());
    if sent {
        Ok(())
    } else {
        Err("not allowed to stop that process".into())
    }
}

/// The pid of the program a shell is running in the foreground; `None` while it waits at its prompt.
///
/// Linux and macOS ask the terminal which process group is in front; elsewhere the newest child counts.
pub fn foreground_pid(shell: u32, table: &BTreeMap<u32, ProcInfo>) -> Option<u32> {
    let newest_child = |of: u32| {
        table
            .iter()
            .filter(|(_, p)| p.parent == Some(of))
            .max_by_key(|(pid, p)| (p.started, **pid))
            .map(|(pid, _)| *pid)
    };
    let front = if cfg!(target_os = "linux") {
        std::fs::read_to_string(format!("/proc/{shell}/stat"))
            .ok()
            .and_then(|s| parse_stat_groups(&s))
    } else if cfg!(target_os = "macos") {
        output("ps", &["-o", "pgid=,tpgid=", "-p", &shell.to_string()]).and_then(|s| {
            let mut n = s.split_whitespace().map(str::parse::<i64>);
            Some((n.next()?.ok()?, n.next()?.ok()?))
        })
    } else {
        return newest_child(shell);
    };
    let (own, front) = front?;
    if front <= 0 || front == own {
        return None;
    }
    let leader = u32::try_from(front).ok()?;
    if table.contains_key(&leader) {
        Some(leader)
    } else {
        newest_child(shell)
    }
}

/// The foreground program of a shell as `(pid, command line)`, reading only what is needed (Linux). `None` at the
/// prompt and on systems without `/proc`.
pub fn foreground_command(shell: u32) -> Option<(u32, Vec<String>)> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let stat = std::fs::read_to_string(format!("/proc/{shell}/stat")).ok()?;
    let (own, front) = parse_stat_groups(&stat)?;
    if front <= 0 || front == own {
        return None;
    }
    let pid = u32::try_from(front).ok()?;
    let raw = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    let cmd = raw
        .split(|b| *b == 0)
        .filter(|w| !w.is_empty())
        .take(8)
        .map(|w| String::from_utf8_lossy(w).into_owned())
        .collect();
    Some((pid, cmd))
}

/// `(process group, foreground group of its terminal)` from `/proc/<pid>/stat`.
fn parse_stat_groups(stat: &str) -> Option<(i64, i64)> {
    // The name is in parentheses and may itself hold spaces or parentheses.
    let rest = &stat[stat.rfind(')')? + 1..];
    let f: Vec<&str> = rest.split_whitespace().collect();
    Some((f.get(2)?.parse().ok()?, f.get(5)?.parse().ok()?))
}

fn output(program: &str, args: &[&str]) -> Option<String> {
    let out = std::process::Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .output()
        .ok()?;
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Listening TCP ports with their owners. Only processes this user may inspect are listed. Blocks: call off the UI
/// thread.
pub fn listeners() -> Result<Vec<Listener>, String> {
    let found = if cfg!(target_os = "linux") {
        linux_listeners()
    } else if cfg!(windows) {
        parse_netstat(&output("netstat", &["-ano"]).ok_or("cannot run netstat")?)
    } else {
        parse_lsof(
            &output("lsof", &["-nP", "-iTCP", "-sTCP:LISTEN", "-Fpn"]).ok_or("cannot run lsof")?,
        )
    };
    Ok(merge(found))
}

/// One entry per port and process (IPv4 and IPv6 sockets of one server are one server), sorted by port.
fn merge(found: Vec<Listener>) -> Vec<Listener> {
    let mut by: BTreeMap<(u16, u32), bool> = BTreeMap::new();
    for l in found {
        *by.entry((l.port, l.pid)).or_default() |= l.exposed;
    }
    by.into_iter()
        .map(|((port, pid), exposed)| Listener { port, pid, exposed })
        .collect()
}

fn linux_listeners() -> Vec<Listener> {
    let mut sockets: BTreeMap<u64, (u16, bool)> = BTreeMap::new();
    for file in ["/proc/net/tcp", "/proc/net/tcp6"] {
        if let Ok(text) = std::fs::read_to_string(file) {
            sockets.extend(parse_proc_net(&text));
        }
    }
    let mut found = Vec::new();
    let Ok(procs) = std::fs::read_dir("/proc") else {
        return found;
    };
    for entry in procs.flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(|n| n.parse().ok()) else {
            continue;
        };
        let Ok(fds) = std::fs::read_dir(entry.path().join("fd")) else {
            continue;
        };
        for fd in fds.flatten() {
            let Ok(link) = std::fs::read_link(fd.path()) else {
                continue;
            };
            let inode = link
                .to_str()
                .and_then(|l| l.strip_prefix("socket:["))
                .and_then(|l| l.strip_suffix(']'))
                .and_then(|l| l.parse::<u64>().ok());
            if let Some(&(port, exposed)) = inode.and_then(|i| sockets.get(&i)) {
                found.push(Listener { port, pid, exposed });
            }
        }
    }
    found
}

/// Listening sockets of a `/proc/net/tcp{,6}` table: `(inode, (port, exposed))`.
fn parse_proc_net(text: &str) -> Vec<(u64, (u16, bool))> {
    text.lines()
        .skip(1)
        .filter_map(|line| {
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.get(3) != Some(&"0A") {
                return None;
            }
            let (addr, port) = f.get(1)?.split_once(':')?;
            let port = u16::from_str_radix(port, 16).ok()?;
            // Addresses are 32-bit words in host (little-endian) order.
            let loopback = (addr.len() == 8 && addr.ends_with("7F"))
                || addr == "00000000000000000000000001000000"
                || (addr.starts_with("0000000000000000FFFF0000") && addr.ends_with("7F"));
            Some((f.get(9)?.parse().ok()?, (port, !loopback)))
        })
        .collect()
}

fn is_loopback(host: &str) -> bool {
    host.starts_with("127.") || host == "[::1]" || host == "localhost"
}

fn host_port(address: &str, pid: u32) -> Option<Listener> {
    let (host, port) = address.rsplit_once(':')?;
    Some(Listener {
        port: port.parse().ok()?,
        pid,
        exposed: !is_loopback(host),
    })
}

/// `lsof -Fpn`: a `p<pid>` line, then `n<address>` lines of that process.
fn parse_lsof(text: &str) -> Vec<Listener> {
    let mut pid = None;
    let mut out = Vec::new();
    for line in text.lines() {
        if let Some(p) = line.strip_prefix('p') {
            pid = p.parse().ok();
        } else if let (Some(n), Some(pid)) = (line.strip_prefix('n'), pid) {
            out.extend(host_port(n, pid));
        }
    }
    out
}

/// Windows `netstat -ano`. A listener is a TCP row with no peer (the state word is not relied on).
fn parse_netstat(text: &str) -> Vec<Listener> {
    text.lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.len() != 5 || f[0] != "TCP" || !(f[2] == "0.0.0.0:0" || f[2] == "[::]:0") {
                return None;
            }
            host_port(f[1], f[4].parse().ok()?)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proc_net_keeps_listening_sockets_and_knows_loopback() {
        let text = "  sl  local_address rem_address   st tx rx tr tm retr uid timeout inode\n\
           0: 0100007F:0BB8 00000000:0000 0A 0:0 00:0 0 1000 0 111 1\n\
           1: 00000000:1F90 00000000:0000 0A 0:0 00:0 0 1000 0 222 1\n\
           2: 0100007F:9999 0100007F:0BB8 01 0:0 00:0 0 1000 0 333 1\n\
           3: 00000000000000000000000001000000:1435 00000000000000000000000000000000:0000 0A 0:0 00:0 0 1000 0 444 1\n";
        assert_eq!(
            parse_proc_net(text),
            [
                (111, (3000, false)),
                (222, (8080, true)),
                (444, (5173, false))
            ]
        );
    }

    #[test]
    fn lsof_and_netstat_are_read() {
        let l = parse_lsof("p42\nf7\nn127.0.0.1:3000\nn*:8080\np43\nn[::1]:5000\n");
        assert_eq!(
            merge(l),
            [
                Listener {
                    port: 3000,
                    pid: 42,
                    exposed: false
                },
                Listener {
                    port: 5000,
                    pid: 43,
                    exposed: false
                },
                Listener {
                    port: 8080,
                    pid: 42,
                    exposed: true
                },
            ]
        );
        let n = parse_netstat(
            "  TCP    0.0.0.0:135    0.0.0.0:0    LISTENING    1020\n  TCP    127.0.0.1:9    127.0.0.1:50    ESTABLISHED    7\n  TCP    [::]:135    [::]:0    ABH\u{d6}REN    1020\n",
        );
        assert_eq!(
            merge(n),
            [Listener {
                port: 135,
                pid: 1020,
                exposed: true
            }]
        );
    }

    #[test]
    fn stat_groups_survive_odd_names() {
        assert_eq!(
            parse_stat_groups("12 (a ) b) S 1 12 12 34816 99 4194304"),
            Some((12, 99))
        );
        assert_eq!(parse_stat_groups("garbage"), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_real_listener_of_this_process_is_found() {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = server.local_addr().unwrap().port();
        let mine = Listener {
            port,
            pid: std::process::id(),
            exposed: false,
        };
        assert!(listeners().unwrap().contains(&mine));
        assert!(processes().contains_key(&std::process::id()));
    }
}
