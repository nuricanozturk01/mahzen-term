//! OS abstraction: PTY, shell detection, directories, clipboard.

#[cfg(target_os = "macos")]
mod alloc;
pub mod console;
pub mod net;
pub mod notify;
pub mod proc;
pub mod sysstats;
pub mod trash;
pub mod watch;
pub mod window;
pub use sysstats::{shell_command, Sampler, Stats};

use thiserror::Error;

/// Error returned when no graphical session can be reached.
#[derive(Debug, Error, PartialEq, Eq)]
#[error("no graphical display found: set DISPLAY or WAYLAND_DISPLAY (are you on SSH or a headless machine?)")]
pub struct NoDisplay;

/// Check that a graphical session is available, reading variables through `env`.
/// Only Linux/BSD need an explicit check; macOS and Windows always have a window server.
pub fn check_display_with(env: impl Fn(&str) -> Option<String>) -> Result<(), NoDisplay> {
    if cfg!(any(
        target_os = "linux",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd"
    )) {
        let set = |k: &str| env(k).is_some_and(|v| !v.is_empty());
        if !(set("DISPLAY") || set("WAYLAND_DISPLAY") || set("WAYLAND_SOCKET")) {
            return Err(NoDisplay);
        }
    }
    Ok(())
}

/// Check the real process environment.
pub fn check_display() -> Result<(), NoDisplay> {
    check_display_with(|k| std::env::var(k).ok())
}

/// Pick the user's default shell. `env` reads variables, `exists` tests whether an
/// executable name or path is available.
pub fn default_shell_with(
    env: impl Fn(&str) -> Option<String>,
    exists: impl Fn(&str) -> bool,
) -> String {
    if cfg!(windows) {
        for cand in ["pwsh.exe", "powershell.exe"] {
            if exists(cand) {
                return cand.to_string();
            }
        }
        return env("COMSPEC").unwrap_or_else(|| "cmd.exe".to_string());
    }
    match env("SHELL") {
        Some(s) if !s.is_empty() => s,
        _ => "/bin/sh".to_string(),
    }
}

/// Default shell for the current machine.
pub fn default_shell() -> String {
    default_shell_with(
        |k| std::env::var(k).ok(),
        |name| {
            std::env::var_os("PATH")
                .is_some_and(|paths| std::env::split_paths(&paths).any(|d| d.join(name).is_file()))
        },
    )
}

/// Shells that take `-l` to start as a login shell.
const LOGIN_SHELLS: &[&str] = &["zsh", "bash", "fish", "ksh", "sh"];

/// Arguments that make `shell` start the way terminals on this system start it. On macOS that is as a login shell: a
/// program started from Finder has almost no environment, and `~/.zprofile` and `/etc/zprofile` (Homebrew, `path_helper`)
/// are where the user's `PATH` comes from. Elsewhere the session already has it.
pub fn login_shell_args(shell: &str) -> Vec<String> {
    login_shell_args_for(shell, is_macos())
}

fn login_shell_args_for(shell: &str, macos: bool) -> Vec<String> {
    let name = shell.rsplit('/').next().unwrap_or(shell);
    if macos && LOGIN_SHELLS.contains(&name) {
        vec!["-l".to_owned()]
    } else {
        Vec::new()
    }
}

/// The locale to give programs when the environment names none, as happens to an application started from Finder.
/// Without one, shells treat every byte as a character and misplace the cursor after a prompt with `❯` or `ş` in it.
/// `None` when the user has a locale, whatever it is, and on Windows.
pub fn missing_locale() -> Option<String> {
    let has = |k: &str| std::env::var_os(k).is_some_and(|v| !v.is_empty());
    if cfg!(windows) || ["LC_ALL", "LC_CTYPE", "LANG"].into_iter().any(has) {
        return None;
    }
    static LOCALE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    Some(
        LOCALE
            .get_or_init(|| {
                locale_for(system_region().as_deref(), |name| {
                    std::path::Path::new("/usr/share/locale")
                        .join(name)
                        .is_dir()
                })
            })
            .clone(),
    )
}

/// The region chosen in the system settings (`tr_TR`), where the system has one.
fn system_region() -> Option<String> {
    if !is_macos() {
        return None;
    }
    let out = std::process::Command::new("/usr/bin/defaults")
        .args(["read", "-g", "AppleLocale"])
        .stdin(std::process::Stdio::null())
        .output()
        .ok()?;
    String::from_utf8(out.stdout).ok()
}

/// The UTF-8 locale of `region` (`tr_TR`, maybe with an `@calendar` or script part) when it is installed, else one that
/// is there on every system of its kind.
fn locale_for(region: Option<&str>, installed: impl Fn(&str) -> bool) -> String {
    let fallback = if is_macos() { "en_US.UTF-8" } else { "C.UTF-8" };
    region
        .map(|r| r.split('@').next().unwrap_or(r).trim())
        .filter(|r| !r.is_empty() && r.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        .map(|r| format!("{r}.UTF-8"))
        .filter(|name| installed(name))
        .unwrap_or_else(|| fallback.to_owned())
}

/// True on macOS, where applications are used with the Command key.
pub const fn is_macos() -> bool {
    cfg!(target_os = "macos")
}

/// The user's home directory, if known.
pub fn home_dir() -> Option<std::path::PathBuf> {
    let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(var).map(Into::into)
}

/// Where a terminal with no folder of its own starts: the folder the app was started in ("Open in Terminal",
/// `mahzenterm` typed in a shell), else home. Launchers that start apps in a system folder (`/`, the program's own
/// folder, the Windows directory) do not count as a choice.
pub fn launch_dir() -> Option<std::path::PathBuf> {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(std::path::Path::to_path_buf));
    let system = std::env::var_os("SystemRoot").map(std::path::PathBuf::from);
    pick_launch_dir(
        std::env::current_dir().ok(),
        exe_dir.as_deref(),
        system.as_deref(),
    )
    .or_else(home_dir)
}

fn pick_launch_dir(
    current: Option<std::path::PathBuf>,
    exe_dir: Option<&std::path::Path>,
    system: Option<&std::path::Path>,
) -> Option<std::path::PathBuf> {
    current.filter(|d| {
        d.parent().is_some()
            && Some(d.as_path()) != exe_dir
            && !system.is_some_and(|s| d.starts_with(s))
    })
}

/// Set the application id (X11 `WM_CLASS`, Wayland `app_id`) on iced window settings, so that task bars group the
/// windows and match them to `mahzenterm.desktop`. A macro because only the Linux build of iced has the field, and
/// this crate does not depend on iced.
#[cfg(target_os = "linux")]
#[macro_export]
macro_rules! set_application_id {
    ($settings:expr, $id:expr) => {
        $settings.platform_specific.application_id = String::from($id)
    };
}

/// No application id outside Linux.
#[cfg(not(target_os = "linux"))]
#[macro_export]
macro_rules! set_application_id {
    ($settings:expr, $id:expr) => {
        let _ = (&mut $settings, $id);
    };
}

/// Write a file only its owner can read (a history of commands, for example), through a temporary file.
pub fn write_private(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    let mut open = std::fs::OpenOptions::new();
    open.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        open.mode(0o600);
    }
    open.open(&tmp)?.write_all(bytes)?;
    std::fs::rename(&tmp, path)
}

/// This machine's host name (empty when it cannot be read).
pub fn hostname() -> String {
    sysinfo::System::host_name().unwrap_or_default()
}

/// Directory for user configuration (`<dir>/config.toml`, `<dir>/state.toml`), reading variables through `env`.
/// Linux/BSD: `$XDG_CONFIG_HOME/mahzenterm` or `~/.config/mahzenterm`; macOS: `~/Library/Application Support/mahzenterm`;
/// Windows: `%APPDATA%\mahzenterm`.
pub fn config_dir_with(env: impl Fn(&str) -> Option<String>) -> Option<std::path::PathBuf> {
    use std::path::PathBuf;
    let nonempty = |k: &str| env(k).filter(|v| !v.is_empty());
    let base = if cfg!(windows) {
        PathBuf::from(nonempty("APPDATA")?)
    } else if cfg!(target_os = "macos") {
        PathBuf::from(nonempty("HOME")?).join("Library/Application Support")
    } else if let Some(x) = nonempty("XDG_CONFIG_HOME") {
        PathBuf::from(x)
    } else {
        PathBuf::from(nonempty("HOME")?).join(".config")
    };
    Some(base.join("mahzenterm"))
}

/// User configuration directory for the current machine.
pub fn config_dir() -> Option<std::path::PathBuf> {
    config_dir_with(|k| std::env::var(k).ok())
}

/// Directory for disposable data (language-server workspaces, logs), reading variables through `env`.
/// Linux/BSD: `$XDG_CACHE_HOME/mahzenterm` or `~/.cache/mahzenterm`; macOS: `~/Library/Caches/mahzenterm`;
/// Windows: `%LOCALAPPDATA%\mahzenterm`.
pub fn cache_dir_with(env: impl Fn(&str) -> Option<String>) -> Option<std::path::PathBuf> {
    use std::path::PathBuf;
    let nonempty = |k: &str| env(k).filter(|v| !v.is_empty());
    let base = if cfg!(windows) {
        PathBuf::from(nonempty("LOCALAPPDATA")?)
    } else if cfg!(target_os = "macos") {
        PathBuf::from(nonempty("HOME")?).join("Library/Caches")
    } else if let Some(x) = nonempty("XDG_CACHE_HOME") {
        PathBuf::from(x)
    } else {
        PathBuf::from(nonempty("HOME")?).join(".cache")
    };
    Some(base.join("mahzenterm"))
}

/// Cache directory for the current machine.
pub fn cache_dir() -> Option<std::path::PathBuf> {
    cache_dir_with(|k| std::env::var(k).ok())
}

/// Directory for data the program downloads and keeps (tools it installed for the user), reading variables through
/// `env`. Linux/BSD: `$XDG_DATA_HOME/mahzenterm` or `~/.local/share/mahzenterm`; macOS: `~/Library/Application
/// Support/mahzenterm`; Windows: `%LOCALAPPDATA%\mahzenterm`.
pub fn data_dir_with(env: impl Fn(&str) -> Option<String>) -> Option<std::path::PathBuf> {
    use std::path::PathBuf;
    let nonempty = |k: &str| env(k).filter(|v| !v.is_empty());
    let base = if cfg!(windows) {
        PathBuf::from(nonempty("LOCALAPPDATA")?)
    } else if cfg!(target_os = "macos") {
        PathBuf::from(nonempty("HOME")?).join("Library/Application Support")
    } else if let Some(x) = nonempty("XDG_DATA_HOME") {
        PathBuf::from(x)
    } else {
        PathBuf::from(nonempty("HOME")?).join(".local/share")
    };
    Some(base.join("mahzenterm"))
}

/// Data directory for the current machine.
pub fn data_dir() -> Option<std::path::PathBuf> {
    data_dir_with(|k| std::env::var(k).ok())
}

/// `path` with the `bin` folder of every tool MahzenTerm installed (`<data>/tools/<name>/bin`) added at the end.
/// Pure over the given data folder, so it can be tested; programs found there need no change to the user's `PATH`.
pub fn path_with_managed_tools(
    path: Option<&std::ffi::OsStr>,
    data: Option<&std::path::Path>,
) -> std::ffi::OsString {
    let mut dirs: Vec<std::path::PathBuf> = path
        .map(|p| std::env::split_paths(p).collect())
        .unwrap_or_default();
    if let Some(tools) = data.map(|d| d.join("tools")) {
        let mut found: Vec<_> = std::fs::read_dir(tools)
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .map(|e| e.path().join("bin"))
            .filter(|b| b.is_dir())
            .collect();
        found.sort();
        for b in found {
            if !dirs.contains(&b) {
                dirs.push(b);
            }
        }
    }
    std::env::join_paths(dirs).unwrap_or_default()
}

/// `PATH` as programs the user installed through MahzenTerm should see it.
pub fn path_with_installed_tools() -> std::ffi::OsString {
    path_with_managed_tools(std::env::var_os("PATH").as_deref(), data_dir().as_deref())
}

/// Current working directory of another process, when the OS lets us read it.
/// Linux reads `/proc/<pid>/cwd`, macOS asks the kernel; on Windows it is `None` (callers fall back to the default).
pub fn process_cwd(pid: u32) -> Option<std::path::PathBuf> {
    #[cfg(target_os = "linux")]
    {
        std::fs::read_link(format!("/proc/{pid}/cwd")).ok()
    }
    #[cfg(target_os = "macos")]
    {
        use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
        let pid = Pid::from_u32(pid);
        let mut system = System::new().ok()?;
        system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[pid]),
            false,
            ProcessRefreshKind::nothing().with_cwd(UpdateKind::Always),
        );
        let cwd = system.process(pid)?.cwd()?;
        (!cwd.as_os_str().is_empty()).then(|| cwd.to_path_buf())
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = pid;
        None
    }
}

/// Why a URL was not opened.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum OpenError {
    #[error("only http, https, ftp and mailto links can be opened")]
    Scheme,
    #[error("the link contains spaces or control characters")]
    Malformed,
    #[error("no program could open the link: {0}")]
    Launch(String),
}

/// Check that `url` is a single-line link with a safe scheme.
pub fn check_url(url: &str) -> Result<(), OpenError> {
    let lower = url.to_ascii_lowercase();
    if !["https://", "http://", "ftp://", "mailto:"]
        .iter()
        .any(|s| lower.starts_with(s))
    {
        return Err(OpenError::Scheme);
    }
    if url.chars().any(|c| c.is_control() || c.is_whitespace()) || url.len() > 2048 {
        return Err(OpenError::Malformed);
    }
    Ok(())
}

/// Open `url` in the user's default program. The link is validated and passed as one argument, never
/// through a shell.
pub fn open_url(url: &str) -> Result<(), OpenError> {
    check_url(url)?;
    let mut cmd = if cfg!(target_os = "macos") {
        std::process::Command::new("open")
    } else if cfg!(windows) {
        let mut c = std::process::Command::new("rundll32");
        c.arg("url.dll,FileProtocolHandler");
        c
    } else {
        std::process::Command::new("xdg-open")
    };
    cmd.arg(url)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|mut child| {
            // Reap the launcher in the background so it never lingers as a zombie.
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        })
        .map_err(|e| OpenError::Launch(e.to_string()))
}

/// `path` as one word of a shell command line, for typing into a terminal. `None` when it cannot be typed safely:
/// a control character (a newline, say) in a file name would act as a key press.
pub fn quote_path(path: &std::path::Path) -> Option<String> {
    let text = path.to_str()?;
    if text.chars().any(char::is_control) {
        return None;
    }
    #[cfg(windows)]
    {
        Some(format!("\"{text}\""))
    }
    #[cfg(not(windows))]
    {
        Some(format!("'{}'", text.replace('\'', "'\\''")))
    }
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    #[test]
    fn dropped_paths_are_quoted_for_the_shell() {
        let quote = |p: &str| super::quote_path(std::path::Path::new(p));
        assert_eq!(
            quote("/a/my video.mp4").as_deref(),
            Some("'/a/my video.mp4'")
        );
        assert_eq!(quote("/a/it's.png").as_deref(), Some("'/a/it'\\''s.png'"));
        assert_eq!(quote("/a/x\nrm -rf ~"), None);
    }

    #[test]
    fn the_launch_folder_counts_unless_a_launcher_picked_a_system_one() {
        use std::path::{Path, PathBuf};
        let pick = |d: &str| {
            super::pick_launch_dir(
                Some(PathBuf::from(d)),
                Some(Path::new("/opt/app")),
                Some(Path::new("/windows")),
            )
        };
        assert_eq!(pick("/work/repo"), Some(PathBuf::from("/work/repo")));
        assert_eq!(pick("/"), None);
        assert_eq!(pick("/opt/app"), None);
        assert_eq!(pick("/windows/system32"), None);
    }

    #[test]
    fn the_cache_dir_follows_the_platform_rules_and_needs_a_home() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |k: &str| {
                pairs
                    .iter()
                    .find(|(n, _)| *n == k)
                    .map(|(_, v)| (*v).to_owned())
            }
        };
        assert_eq!(cache_dir_with(env(&[])), None);
        if cfg!(windows) {
            assert!(cache_dir_with(env(&[("LOCALAPPDATA", "C:\\L")])).is_some());
        } else if cfg!(target_os = "macos") {
            let d = cache_dir_with(env(&[("HOME", "/Users/a")])).unwrap();
            assert!(d.ends_with("Library/Caches/mahzenterm"));
        } else {
            let d = cache_dir_with(env(&[("HOME", "/home/a"), ("XDG_CACHE_HOME", "/x")])).unwrap();
            assert_eq!(d, std::path::PathBuf::from("/x/mahzenterm"));
            let d = cache_dir_with(env(&[("HOME", "/home/a")])).unwrap();
            assert_eq!(d, std::path::PathBuf::from("/home/a/.cache/mahzenterm"));
        }
    }

    use super::*;

    #[test]
    fn urls_are_checked_before_opening() {
        assert!(check_url("https://example.com/a?b=c").is_ok());
        assert_eq!(check_url("file:///etc/passwd"), Err(OpenError::Scheme));
        assert_eq!(check_url("javascript:alert(1)"), Err(OpenError::Scheme));
        assert_eq!(check_url("https://a b"), Err(OpenError::Malformed));
        assert_eq!(check_url("https://a\n--flag"), Err(OpenError::Malformed));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_config_dir_prefers_xdg_then_home() {
        let xdg = |k: &str| (k == "XDG_CONFIG_HOME").then(|| "/x".to_string());
        assert_eq!(config_dir_with(xdg), Some("/x/mahzenterm".into()));
        let home = |k: &str| (k == "HOME").then(|| "/h".to_string());
        assert_eq!(config_dir_with(home), Some("/h/.config/mahzenterm".into()));
        assert_eq!(config_dir_with(|_| None), None);
    }

    #[test]
    fn shells_start_as_login_shells_on_macos_only() {
        assert_eq!(login_shell_args_for("/bin/zsh", true), ["-l"]);
        assert_eq!(login_shell_args_for("/opt/homebrew/bin/fish", true), ["-l"]);
        assert!(login_shell_args_for("/usr/bin/htop", true).is_empty());
        assert!(login_shell_args_for("/bin/zsh", false).is_empty());
    }

    #[test]
    fn the_locale_follows_the_region_when_it_is_installed() {
        let some = |n: &str| n == "tr_TR.UTF-8";
        assert_eq!(locale_for(Some("tr_TR\n"), some), "tr_TR.UTF-8");
        assert_eq!(locale_for(Some("tr_TR@calendar=x"), some), "tr_TR.UTF-8");
        let fallback = locale_for(None, some);
        assert!(fallback.ends_with(".UTF-8"));
        assert_eq!(locale_for(Some("en_TR"), some), fallback);
        assert_eq!(locale_for(Some("../x"), |_| true), fallback);
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn own_cwd_is_readable() {
        let ours = std::env::current_dir().unwrap();
        assert_eq!(process_cwd(std::process::id()), Some(ours));
        assert_eq!(process_cwd(u32::MAX), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_without_display_vars_fails() {
        assert_eq!(check_display_with(|_| None), Err(NoDisplay));
        assert_eq!(check_display_with(|_| Some(String::new())), Err(NoDisplay));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_with_x11_or_wayland_passes() {
        assert!(check_display_with(|k| (k == "DISPLAY").then(|| ":0".into())).is_ok());
        assert!(
            check_display_with(|k| (k == "WAYLAND_DISPLAY").then(|| "wayland-0".into())).is_ok()
        );
    }

    #[cfg(unix)]
    #[test]
    fn unix_shell_uses_env_or_falls_back() {
        assert_eq!(
            default_shell_with(|_| Some("/bin/zsh".into()), |_| false),
            "/bin/zsh"
        );
        assert_eq!(default_shell_with(|_| None, |_| false), "/bin/sh");
        assert_eq!(
            default_shell_with(|_| Some(String::new()), |_| false),
            "/bin/sh"
        );
    }
}

/// A flag that turns true when the process is asked to end: SIGTERM, SIGHUP (the terminal closed) and SIGINT on Unix.
/// Programs that own child processes or temporary files poll it and shut down in order, instead of dying with
/// their children still running.
pub fn termination_flag() -> std::sync::Arc<std::sync::atomic::AtomicBool> {
    let flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    #[cfg(unix)]
    for sig in [
        signal_hook::consts::SIGTERM,
        signal_hook::consts::SIGHUP,
        signal_hook::consts::SIGINT,
    ] {
        // A failure only means the default (immediate) behaviour stays.
        let _ = signal_hook::flag::register(sig, std::sync::Arc::clone(&flag));
    }
    flag
}

#[cfg(all(test, unix))]
mod termination_tests {
    #[test]
    fn a_hangup_sets_the_flag_instead_of_ending_the_process() {
        let flag = super::termination_flag();
        assert!(!flag.load(std::sync::atomic::Ordering::SeqCst));
        signal_hook::low_level::raise(signal_hook::consts::SIGHUP).unwrap();
        let end = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while !flag.load(std::sync::atomic::Ordering::SeqCst) && std::time::Instant::now() < end {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(flag.load(std::sync::atomic::Ordering::SeqCst));
    }
}

/// Create a folder only the current user can enter (mode 0700 on Unix; the default elsewhere, where profiles are
/// already per user). Fails when it exists, so nobody else's folder is ever reused.
pub fn create_private_dir(path: &std::path::Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)
}

#[cfg(all(test, unix))]
mod private_dir_tests {
    #[test]
    fn the_folder_is_private_and_never_reused() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("mz-private-{}", std::process::id()));
        super::create_private_dir(&dir).unwrap();
        let mode = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
        assert!(
            super::create_private_dir(&dir).is_err(),
            "an existing folder is not reused"
        );
        std::fs::remove_dir(&dir).unwrap();
    }
}

/// Make a folder only the current user can enter, creating it when missing (mode 0700 on Unix). For data that stays,
/// such as a browser profile with cookies.
pub fn ensure_private_dir(path: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Give memory that was freed back to the system. glibc keeps freed small blocks for reuse, so without this a large
/// release (packed scrollback) does not lower the process's footprint. Does nothing elsewhere. Takes a moment: not for
/// the UI thread.
#[allow(unsafe_code)]
pub fn release_free_memory() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        // SAFETY: `malloc_trim` takes no pointers, is thread-safe and only releases memory the allocator holds free.
        unsafe {
            libc::malloc_trim(0);
        }
    }
}

/// Ask the system to kill a child process when this one dies, whatever the way (even `kill -9`). Call before
/// spawning. Linux and Windows (where this process and all its children go into a job that ends with it); elsewhere
/// it does nothing and the child is stopped by its owner's normal shutdown.
#[allow(unsafe_code)]
pub fn die_with_parent(command: &mut std::process::Command) {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: the closure runs in the child between fork and exec and only calls `prctl` and `getppid`, which
        // are async-signal-safe and touch no memory shared with the parent.
        unsafe {
            command.pre_exec(|| {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
                // The parent may have died before the call above took effect: then end at once.
                if libc::getppid() == 1 {
                    libc::_exit(1);
                }
                Ok(())
            });
        }
    }
    #[cfg(windows)]
    end_children_with_this_process();
    #[cfg(not(target_os = "linux"))]
    let _ = command;
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn end_children_with_this_process() {
    use windows_sys::Win32::System::JobObjects::*;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        // SAFETY: null attributes and name are allowed; `info` is a valid, fully initialised structure of the size
        // passed. The job handle is never closed on purpose: the system closes it when this process ends.
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                return;
            }
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            if SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                std::ptr::from_ref(&info).cast(),
                std::mem::size_of_val(&info) as u32,
            ) != 0
            {
                AssignProcessToJobObject(job, GetCurrentProcess());
            }
        }
    });
}

#[cfg(all(test, unix))]
mod ensure_dir_tests {
    #[test]
    fn an_existing_folder_is_made_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("mz-ensure-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o777)).unwrap();
        super::ensure_private_dir(&dir).unwrap();
        assert_eq!(
            std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
        std::fs::remove_dir(&dir).unwrap();
    }
}

/// Folders where command line tools usually live but a program started from the desktop (Finder, a launcher) does not
/// look: it gets a bare `PATH` (`/usr/bin:/bin`), so Homebrew's `ffmpeg` or `pdftoppm` seem to be missing.
const TOOL_DIRS: &[&str] = &[
    "/opt/homebrew/bin",
    "/opt/homebrew/sbin",
    "/usr/local/bin",
    "/usr/local/sbin",
    "/opt/local/bin",
    "/snap/bin",
];

/// `path` with the usual tool folders added at the end (only those that exist and are not there yet). Pure: the folders
/// are checked through `exists`, `home` gives `~/.cargo/bin` and `~/.local/bin`.
pub fn path_with_tool_dirs(
    path: Option<&std::ffi::OsStr>,
    home: Option<&std::path::Path>,
    exists: impl Fn(&std::path::Path) -> bool,
) -> std::ffi::OsString {
    let mut dirs: Vec<std::path::PathBuf> = path
        .map(|p| std::env::split_paths(p).collect())
        .unwrap_or_default();
    let extra = TOOL_DIRS.iter().map(std::path::PathBuf::from).chain(
        home.into_iter()
            .flat_map(|h| [h.join(".cargo/bin"), h.join(".local/bin")]),
    );
    for d in extra {
        if !dirs.contains(&d) && exists(&d) {
            dirs.push(d);
        }
    }
    std::env::join_paths(dirs).unwrap_or_default()
}

/// Add the usual tool folders to this process's `PATH`, so everything it starts (terminals, `tf`, ffmpeg, poppler)
/// finds what the user installed. Call once at the start, before other threads run.
pub fn add_tool_dirs_to_path() {
    let new = path_with_tool_dirs(
        std::env::var_os("PATH").as_deref(),
        home_dir().as_deref(),
        |d| d.is_dir(),
    );
    if !new.is_empty() {
        std::env::set_var("PATH", new);
    }
}

#[cfg(test)]
mod path_tests {
    #[test]
    fn installed_tools_are_found_through_their_bin_folders() {
        let d = std::env::temp_dir().join(format!("mz-tools-{}", std::process::id()));
        std::fs::create_dir_all(d.join("tools/jdtls/bin")).unwrap();
        std::fs::create_dir_all(d.join("tools/empty")).unwrap();
        let out = super::path_with_managed_tools(Some(std::ffi::OsStr::new("/usr/bin")), Some(&d));
        let dirs: Vec<_> = std::env::split_paths(&out).collect();
        assert_eq!(
            dirs,
            [
                Path::new("/usr/bin").to_path_buf(),
                d.join("tools/jdtls/bin")
            ]
        );
        assert_eq!(
            super::path_with_managed_tools(None, Some(Path::new("/definitely/missing"))),
            std::ffi::OsString::new()
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    use std::path::Path;

    #[test]
    fn tool_folders_are_added_once_and_only_when_they_exist() {
        let exists = |d: &Path| {
            d == Path::new("/opt/homebrew/bin")
                || d == Path::new("/usr/local/bin")
                || d == Path::new("/home/me/.cargo/bin")
        };
        // The input PATH is built with the platform's own separator (`:` on Unix, `;` on Windows).
        let given = std::env::join_paths(["/usr/bin", "/bin", "/usr/local/bin"]).unwrap();
        let out = super::path_with_tool_dirs(Some(&given), Some(Path::new("/home/me")), exists);
        let dirs: Vec<_> = std::env::split_paths(&out).collect();
        assert_eq!(
            dirs,
            [
                Path::new("/usr/bin"),
                Path::new("/bin"),
                Path::new("/usr/local/bin"),
                Path::new("/opt/homebrew/bin"),
                Path::new("/home/me/.cargo/bin")
            ],
            "existing ones appended in order, nothing twice, missing ones left out"
        );
        // An empty PATH still gets the ones that exist.
        let from_nothing = super::path_with_tool_dirs(None, None, exists);
        assert_eq!(std::env::split_paths(&from_nothing).count(), 2);
    }
}
