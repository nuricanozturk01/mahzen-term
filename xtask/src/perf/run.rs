//! Launching the terminal in a clean environment and running the scenarios.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};

use super::x::{self, Nested, Screen};
use super::{median, proc, quantile, scenario};

/// Kernel clock ticks per second (`USER_HZ`, 100 on every mainstream Linux build).
const HZ: f64 = 100.0;
const TIMEOUT: Duration = Duration::from_secs(20);
const SCENARIOS: [&str; 8] = [
    "startup",
    "keys",
    "interrupt",
    "idle",
    "spinner",
    "flood",
    "cat",
    "tabs",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Terminal {
    Mahzen,
    Alacritty,
    Kitty,
    Ghostty,
    Xterm,
}

impl Terminal {
    fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "mahzenterm" => Self::Mahzen,
            "alacritty" => Self::Alacritty,
            "kitty" => Self::Kitty,
            "ghostty" => Self::Ghostty,
            "xterm" => Self::Xterm,
            _ => return None,
        })
    }
}

#[derive(Debug)]
pub struct Options {
    pub terminal: Terminal,
    pub binary: PathBuf,
    pub runs: usize,
    pub scenarios: Vec<String>,
    /// Measure on the current `DISPLAY` instead of a private Xephyr (it will receive synthetic keys).
    pub real_display: bool,
}

impl Options {
    /// Parse the arguments after `perf`.
    pub fn parse(args: &[String], root: &Path) -> Result<Self> {
        let mut o = Self {
            terminal: Terminal::Mahzen,
            binary: root.join("target/release/mahzenterm"),
            runs: 3,
            scenarios: SCENARIOS.map(str::to_owned).to_vec(),
            real_display: false,
        };
        let mut it = args.iter();
        while let Some(arg) = it.next() {
            let mut value = || it.next().with_context(|| format!("{arg} needs a value"));
            match arg.as_str() {
                "--term" => {
                    let name = value()?;
                    o.terminal = Terminal::parse(name)
                        .with_context(|| format!("unknown terminal `{name}`"))?;
                    if o.terminal != Terminal::Mahzen {
                        o.binary = PathBuf::from(name);
                    }
                }
                // Absolute, because the terminal starts in a temporary directory.
                "--bin" => {
                    let path = value()?;
                    o.binary = fs::canonicalize(path).with_context(|| format!("--bin {path}"))?;
                }
                "--runs" => o.runs = value()?.parse::<usize>().context("--runs")?.max(1),
                "--only" => {
                    o.scenarios = value()?.split(',').map(str::to_owned).collect();
                    if let Some(bad) = o
                        .scenarios
                        .iter()
                        .find(|s| !SCENARIOS.contains(&s.as_str()))
                    {
                        bail!("unknown scenario `{bad}`; known: {}", SCENARIOS.join(", "));
                    }
                }
                "--real-display" => o.real_display = true,
                other => bail!("unknown option `{other}`"),
            }
        }
        Ok(o)
    }
}

/// A running terminal with its own empty home, config and state. Killed on drop.
struct Instance {
    child: Child,
    started: Instant,
    _home: Dir,
}

impl Drop for Instance {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A temporary directory, removed on drop.
struct Dir(PathBuf);

impl Dir {
    fn new(tag: &str) -> Result<Self> {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("mzperf-{}-{tag}-{n}", std::process::id()));
        fs::create_dir_all(&path)?;
        Ok(Self(path))
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn launch(o: &Options, display: &str, script: &str) -> Result<Instance> {
    let home = Dir::new("home")?;
    let path = home.0.join("scenario.sh");
    fs::write(&path, format!("#!/usr/bin/env bash\n{script}"))?;
    // Through `chmod`, so this crate needs no OS-specific code.
    if !Command::new("chmod")
        .arg("+x")
        .arg(&path)
        .status()?
        .success()
    {
        bail!("chmod failed");
    }
    let config = home.0.join("config/mahzenterm");
    fs::create_dir_all(&config)?;
    let shell = path.to_str().context("temporary path is not UTF-8")?;
    fs::write(
        config.join("config.toml"),
        format!("[terminal]\nshell = \"{shell}\"\n"),
    )?;
    let mut cmd = Command::new(&o.binary);
    match o.terminal {
        Terminal::Mahzen => {}
        Terminal::Alacritty => {
            cmd.args(["-o", "window.startup_mode=\"Maximized\"", "-e", shell]);
        }
        Terminal::Kitty => {
            cmd.args(["--start-as=maximized", shell]);
        }
        Terminal::Ghostty => {
            cmd.args(["--maximize=true", "-e", shell]);
        }
        Terminal::Xterm => {
            cmd.args(["-maximized", "-e", shell]);
        }
    }
    cmd.env("DISPLAY", display)
        .env_remove("WAYLAND_DISPLAY")
        .env("HOME", &home.0)
        .env("XDG_CONFIG_HOME", home.0.join("config"))
        .env("XDG_CACHE_HOME", home.0.join("cache"))
        .env("XDG_DATA_HOME", home.0.join("data"))
        .current_dir(&home.0)
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let started = Instant::now();
    let child = cmd
        .spawn()
        .with_context(|| format!("cannot start {}", o.binary.display()))?;
    Ok(Instance {
        child,
        started,
        _home: home,
    })
}

/// Metric name to one value per run.
type Results = BTreeMap<String, Vec<f64>>;

fn push(r: &mut Results, name: &str, value: f64) {
    r.entry(name.to_owned()).or_default().push(value);
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

/// Press a key repeatedly and time each colour change.
fn key_latencies(screen: &Screen, count: usize) -> Result<Vec<f64>> {
    let mut samples = Vec::with_capacity(count);
    for i in 0..count {
        let want = if i % 2 == 0 {
            scenario::GREEN
        } else {
            scenario::MAGENTA
        };
        let sent = Instant::now();
        screen.chord(&[x::KEY_X])?;
        let seen = screen.wait_for(want, TIMEOUT)?;
        samples.push(ms(seen.duration_since(sent)));
        // Not a multiple of the frame time, so keys land at different points of the refresh cycle.
        std::thread::sleep(Duration::from_millis(37));
    }
    Ok(samples)
}

/// CPU use of one thread or the process over `window`, in percent of one core.
fn sample_cpu(r: &mut Results, prefix: &str, pid: u32, window: Duration) -> Result<()> {
    let before = proc::process_ticks(pid).context("the terminal exited")?;
    let threads_before = proc::threads(pid);
    let start = Instant::now();
    std::thread::sleep(window);
    let secs = start.elapsed().as_secs_f64();
    let after = proc::process_ticks(pid).context("the terminal exited")?;
    let percent = |ticks: u64| ticks as f64 / HZ / secs * 100.0;
    push(
        r,
        &format!("{prefix} CPU %"),
        percent(after.saturating_sub(before)),
    );
    let threads = proc::threads(pid);
    push(r, &format!("{prefix} threads"), threads.len() as f64);
    let mut by_name: BTreeMap<String, u64> = BTreeMap::new();
    for (tid, (name, ticks)) in threads {
        let old = threads_before.get(&tid).map_or(0, |(_, t)| *t);
        *by_name.entry(name).or_default() += ticks.saturating_sub(old);
    }
    for (name, ticks) in by_name {
        if percent(ticks) >= 2.0 {
            push(r, &format!("{prefix} thread {name} %"), percent(ticks));
        }
    }
    let (pss, rss) = proc::memory_mib(pid).context("no memory figures")?;
    push(r, &format!("{prefix} PSS MiB"), pss);
    push(r, &format!("{prefix} RSS MiB"), rss);
    Ok(())
}

/// 16 MiB of ordinary text.
fn cat_file(dir: &Path) -> Result<PathBuf> {
    let path = dir.join("cat.txt");
    let mut out = std::io::BufWriter::new(fs::File::create(&path)?);
    let mut written = 0usize;
    let mut i = 0usize;
    while written < 16 * 1024 * 1024 {
        let line = format!(
            "{i:08} the quick brown fox jumps over the lazy dog; pack my box with five dozen jugs\n"
        );
        out.write_all(line.as_bytes())?;
        written += line.len();
        i += 1;
    }
    out.flush()?;
    Ok(path)
}

fn one_run(name: &str, o: &Options, display: &str, r: &mut Results) -> Result<()> {
    let screen = Screen::open(display)?;
    let settle = Duration::from_secs(3);
    let window = Duration::from_secs(10);
    match name {
        "startup" => {
            let term = launch(o, display, &scenario::first_frame())?;
            let seen = screen.wait_for(scenario::MAGENTA, TIMEOUT)?;
            push(
                r,
                "startup: first frame ms",
                ms(seen.duration_since(term.started)),
            );
        }
        "keys" => {
            for (label, script) in [
                ("keys idle", scenario::echo()),
                ("keys during output", scenario::echo_under_flood()),
            ] {
                let _term = launch(o, display, &script)?;
                screen.wait_for(scenario::MAGENTA, TIMEOUT)?;
                std::thread::sleep(Duration::from_millis(500));
                let samples = key_latencies(&screen, 100)?;
                for (q, tag) in [(0.5, "p50"), (0.95, "p95")] {
                    let v = quantile(&samples, q).context("no samples")?;
                    push(r, &format!("{label}: key to screen {tag} ms"), v);
                }
            }
        }
        "interrupt" => {
            let _term = launch(o, display, &scenario::interrupt())?;
            std::thread::sleep(settle);
            let sent = Instant::now();
            screen.chord(&[x::KEY_CONTROL, x::KEY_C])?;
            let seen = screen.wait_for(scenario::MAGENTA, TIMEOUT)?;
            push(
                r,
                "interrupt: Ctrl+C to quiet ms",
                ms(seen.duration_since(sent)),
            );
        }
        "idle" | "spinner" | "flood" => {
            let script = match name {
                "idle" => scenario::idle(),
                "spinner" => scenario::spinner(),
                _ => scenario::flood(),
            };
            let term = launch(o, display, &script)?;
            std::thread::sleep(settle);
            sample_cpu(r, name, term.child.id(), window)?;
        }
        "cat" => {
            let dir = Dir::new("cat")?;
            let file = cat_file(&dir.0)?;
            let result = dir.0.join("ns");
            let script = scenario::cat(&file.display().to_string(), &result.display().to_string());
            let _term = launch(o, display, &script)?;
            let deadline = Instant::now() + TIMEOUT;
            while !result.exists() {
                if Instant::now() > deadline {
                    bail!("cat never finished");
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            let ns: f64 = fs::read_to_string(&result)?.trim().parse()?;
            push(r, "cat 16 MiB ms", ns / 1e6);
        }
        "tabs" => {
            if o.terminal != Terminal::Mahzen {
                return Ok(());
            }
            let term = launch(o, display, &scenario::history())?;
            std::thread::sleep(settle);
            for _ in 0..9 {
                screen.chord(&[x::KEY_CONTROL, x::KEY_SHIFT, x::KEY_T])?;
                std::thread::sleep(Duration::from_millis(700));
            }
            std::thread::sleep(settle);
            sample_cpu(r, "10 tabs", term.child.id(), Duration::from_secs(5))?;
        }
        other => bail!("unknown scenario `{other}`"),
    }
    Ok(())
}

fn run(o: &Options) -> Result<bool> {
    if !Path::new("/proc/self/stat").exists() {
        bail!("perf needs Linux (/proc and X11)");
    }
    if o.terminal == Terminal::Mahzen && !o.binary.exists() {
        bail!(
            "{} not found: cargo build --release -p mahzenterm",
            o.binary.display()
        );
    }
    let host = std::env::var("DISPLAY").context("DISPLAY is not set")?;
    let nested = if o.real_display {
        None
    } else {
        Some(Nested::start(&host)?)
    };
    let display = nested
        .as_ref()
        .map_or(host.as_str(), |n| n.display.as_str());
    let mut results = Results::new();
    let mut ok = true;
    for name in &o.scenarios {
        for i in 1..=o.runs {
            eprintln!("perf: {name} {i}/{}", o.runs);
            if let Err(e) = one_run(name, o, display, &mut results) {
                eprintln!("perf: {name} failed: {e:#}");
                ok = false;
            }
            // Let the closed window disappear before the next one is probed.
            std::thread::sleep(Duration::from_millis(500));
        }
    }
    println!(
        "{:?}, {} run(s), median, {}",
        o.terminal,
        o.runs,
        if o.real_display {
            "real display"
        } else {
            "Xephyr 1920x1080"
        }
    );
    println!("| metric | median | runs |\n|---|---|---|");
    for (name, values) in &results {
        let runs: Vec<String> = values.iter().map(|v| format!("{v:.1}")).collect();
        println!(
            "| {name} | {:.1} | {} |",
            median(values).unwrap_or(f64::NAN),
            runs.join(" ")
        );
    }
    Ok(ok)
}

/// Entry point of `cargo run -p xtask -- perf [options]`.
pub fn main(args: &[String], root: &Path) -> ExitCode {
    match Options::parse(args, root).and_then(|o| run(&o)) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("xtask perf: {e:#}");
            ExitCode::FAILURE
        }
    }
}
