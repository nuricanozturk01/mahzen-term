//! `tf`: the MahzenTerm command line helper. `tf cat <file>...` shows files rendered for the terminal.

pub(crate) mod browse;
mod img;
mod parquet_view;
mod pdf;
mod play;
mod rar;
mod sql;
mod tools;
mod web;

use std::io::{IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use mahzenterm_viewer::{render, Options};

const USAGE: &str = "\
tf - MahzenTerm helper

usage:
  tf cat [--plain] [--width N] [--no-numbers] <file>...   show files rendered (markdown, code, CSV, Word, Excel,
                                                           PowerPoint, OpenDocument, PDF text)
  tf cat -                                                 read standard input as plain text
  tf view [options] <file>...                              like cat, in a pager ($PAGER, default `less -R`)
  tf img [--width COLS] [--wait] <file>...                 show images (PNG, JPEG, GIF, WebP, BMP, TIFF, ICO, TGA, PNM, QOI);
                                                           --wait keeps a pane open until Enter
  tf hex [--offset N] [--length N] <file>                  hex dump, and what kind of file it is (ELF, PE, PNG ...)
  tf log [--level L] [--tail N] <file>                     coloured log with a count per level (JSON lines too)
  tf lint <file.toml|file.json>...                         where the first syntax error is
  tf play [--start S] [--width COLS] [--no-audio] [--yes] <file|link>   play video and audio (space pause, arrows seek, f fullscreen, q quit)
  tf parquet <file.parquet> [--limit N]                    schema and the first rows of a Parquet file
  tf sql <db> [table] [--limit N]                          browse a SQLite database (read-only)
  tf cat <archive> [--entry PATH]                          list a zip/tar/tar.gz/7z/rar, or show one file inside it
                                                           (rar needs 7-Zip or unrar installed)
  tf browse [--allow-local] [--dump] [--width N] [address|words]   text browser: links by number, back/forward, find,
                                                           bookmarks; pictures inline, videos in `tf play`, no scripts
  tf web [--yes] [--private] [--fallback] [address|words]  a real browser (Chrome renders HTML, CSS and JavaScript; mouse and keyboard
                                                           work; asks before it starts; needs Chrome, Chromium, Edge or Brave)
  tf pdf [--page N] [--dpi D] [--text] <file.pdf>          look at a PDF page by page (Enter next, p previous, number, q quit)
  tf --version | --help

Colour is used only when writing to a terminal; --plain forces plain text.";

/// Files larger than this are cut, so a stray `tf cat huge.log` does not flood the terminal.
const MAX_BYTES: u64 = 8 * 1024 * 1024;

struct Args {
    plain: bool,
    width: Option<usize>,
    numbers: bool,
    /// Show this file inside an archive instead of the archive's listing.
    entry: Option<String>,
    files: Vec<PathBuf>,
}

fn parse(args: &[String]) -> Result<Args, String> {
    let mut out = Args {
        plain: false,
        width: None,
        numbers: true,
        entry: None,
        files: Vec::new(),
    };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--plain" => out.plain = true,
            "--no-numbers" => out.numbers = false,
            "--entry" => {
                out.entry = Some(
                    it.next()
                        .ok_or("--entry needs the path of a file inside the archive")?
                        .clone(),
                )
            }
            "--width" => {
                let v = it.next().ok_or("--width needs a number")?;
                out.width = Some(
                    v.parse::<usize>()
                        .ok()
                        .filter(|w| (10..=500).contains(w))
                        .ok_or("--width must be a number from 10 to 500")?,
                );
            }
            f if f.starts_with("--") => return Err(format!("unknown option {f}")),
            f => out.files.push(PathBuf::from(f)),
        }
    }
    if out.files.is_empty() {
        return Err("cat needs at least one file".into());
    }
    Ok(out)
}

pub(crate) fn read(path: &Path) -> Result<Vec<u8>, String> {
    if path == Path::new("-") {
        let mut buf = Vec::new();
        std::io::stdin()
            .take(MAX_BYTES)
            .read_to_end(&mut buf)
            .map_err(|e| format!("cannot read standard input: {e}"))?;
        return Ok(buf);
    }
    let meta = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if meta.is_dir() {
        return Err(format!("{}: is a directory", path.display()));
    }
    let mut buf = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(MAX_BYTES).read_to_end(&mut buf))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(buf)
}

/// Show `text` in the user's pager; without one, print it and wait for Enter so a pane does not vanish.
fn page(text: &str) -> Result<(), String> {
    let pager = std::env::var("PAGER")
        .ok()
        .filter(|p| !p.trim().is_empty())
        .unwrap_or_else(|| "less -R".to_owned());
    let mut parts = pager.split_whitespace();
    let program = parts.next().unwrap_or("less");
    let spawned = std::process::Command::new(program)
        .args(parts)
        .stdin(std::process::Stdio::piped())
        .spawn();
    match spawned {
        Ok(mut child) => {
            if let Some(mut stdin) = child.stdin.take() {
                // A pager that quits early closes the pipe: that is fine.
                let _ = stdin.write_all(text.as_bytes());
            }
            child.wait().map(|_| ()).map_err(|e| e.to_string())
        }
        Err(_) => {
            print!("{text}");
            println!("\n-- press Enter to close --");
            let mut line = String::new();
            let _ = std::io::stdin().read_line(&mut line);
            Ok(())
        }
    }
}

fn cat(args: &[String], paged: bool) -> Result<(), String> {
    let a = parse(args)?;
    let tty = std::io::stdout().is_terminal();
    let width = a.width.unwrap_or_else(|| {
        terminal_size::terminal_size().map_or(100, |(w, _)| usize::from(w.0).clamp(20, 200))
    });
    let opts = Options {
        width,
        color: tty && !a.plain,
        line_numbers: a.numbers,
    };
    let mut collected = String::new();
    let mut out = std::io::stdout().lock();
    let many = a.files.len() > 1;
    for f in &a.files {
        // PDF is read by poppler (see pdf.rs); everything else is read here.
        let is_pdf = pdf::is_pdf(f);
        let is_parquet = f
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("parquet"));
        let is_rar = rar::is_rar(f);
        let bytes = if is_pdf || is_parquet || is_rar {
            Vec::new()
        } else {
            read(f)?
        };
        if many {
            let header = format!("==> {} <==\n", f.display());
            if paged && tty {
                collected.push_str(&header);
            } else {
                write!(out, "{header}").map_err(|e| e.to_string())?;
            }
        }
        // `-` (standard input) has no extension: show it as plain text.
        let name = if f == Path::new("-") {
            Path::new("stdin.txt")
        } else {
            f.as_path()
        };
        let text = if is_rar {
            rar_text(f, a.entry.as_deref(), &opts)?
        } else if is_pdf {
            pdf::text(f)?
        } else if is_parquet {
            parquet_view::render(f, 50, &opts)?
        } else if let Some(entry) = a.entry.as_deref() {
            // A file inside an archive: unpack it in memory (never to disk) and render it by its own name.
            let format = mahzenterm_viewer::archive::format_of(f).ok_or_else(|| {
                format!(
                    "{}: --entry needs a zip, tar or tar.gz archive",
                    f.display()
                )
            })?;
            let inner = mahzenterm_viewer::archive::read_entry(&bytes, format, entry)?;
            render(Path::new(entry), &inner, &opts)
        } else {
            render(name, &bytes, &opts)
        };
        if paged && tty {
            collected.push_str(&text);
            continue;
        }
        if out.write_all(text.as_bytes()).is_err() {
            return Ok(()); // closed pipe (`| head`): not an error
        }
    }
    drop(out);
    if paged && tty {
        return page(&collected);
    }
    Ok(())
}

/// A RAR archive: its listing, or one entry rendered by its own name.
fn rar_text(path: &Path, entry: Option<&str>, opts: &Options) -> Result<String, String> {
    match entry {
        Some(e) => {
            let data = rar::read_entry(path, e)?;
            Ok(render(Path::new(e), &data, opts))
        }
        None => {
            let (entries, cut) = rar::list(path)?;
            Ok(mahzenterm_viewer::archive::render_entries(
                "rar", &entries, cut, None, opts,
            ))
        }
    }
}

/// `tf img`: draw each image in the terminal (Kitty graphics), with its name and size below.
fn show_images(args: &[String]) -> Result<(), String> {
    let mut cols: Option<u32> = None;
    let mut wait = false;
    let mut files = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--width" => {
                let v = it.next().ok_or("--width needs a number of columns")?;
                cols = Some(
                    v.parse::<u32>()
                        .ok()
                        .filter(|c| (1..=1000).contains(c))
                        .ok_or("--width must be a number from 1 to 1000")?,
                );
            }
            "--wait" => wait = true,
            f if f.starts_with("--") => return Err(format!("unknown option {f}")),
            f => files.push(PathBuf::from(f)),
        }
    }
    if files.is_empty() {
        return Err("img needs at least one image file".into());
    }
    if !std::io::stdout().is_terminal() {
        return Err("img draws into a terminal; standard output is not one".into());
    }
    let mut out = std::io::stdout().lock();
    let mut failed = 0;
    for f in &files {
        let name = f.display().to_string();
        let shown = read(f)
            .and_then(|bytes| img::load(&bytes, &name))
            .and_then(|l| {
                // Without --width the picture is fitted to the pane, so a tall one is not cut off at the top.
                let fit = cols.or_else(|| img::fit_cols(l.width, l.height, 3));
                let mut seq = img::kitty_sequences(&l.png, fit);
                seq.extend_from_slice(
                    format!("\n{}\n", img::caption(f, l.width, l.height)).as_bytes(),
                );
                out.write_all(&seq)
                    .and_then(|()| out.flush())
                    .map_err(|e| e.to_string())
            });
        if let Err(e) = shown {
            failed += 1;
            eprintln!("tf: {e}");
        }
    }
    if wait {
        // A pane closes when its program ends: keep the picture (or the error) on screen.
        let _ = writeln!(out, "-- press Enter to close --");
        let _ = out.flush();
        let mut line = String::new();
        let _ = std::io::stdin().read_line(&mut line);
    }
    if failed == files.len() {
        Err(format!("none of the {failed} file(s) could be shown"))
    } else {
        Ok(())
    }
}

/// `tf pdf`: show a PDF page by page, as images (or its text with `--text`).
fn show_pdf(args: &[String]) -> Result<(), String> {
    let (mut page, mut dpi, mut text_only) = (1u32, pdf::DEFAULT_DPI, false);
    let mut file: Option<PathBuf> = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--page" => {
                page = it
                    .next()
                    .and_then(|v| v.parse::<u32>().ok())
                    .filter(|p| *p > 0)
                    .ok_or("--page needs a page number (1 or more)")?;
            }
            "--dpi" => {
                dpi = it
                    .next()
                    .and_then(|v| v.parse::<u32>().ok())
                    .filter(|d| (40..=300).contains(d))
                    .ok_or("--dpi must be a number from 40 to 300")?;
            }
            "--text" => text_only = true,
            f if f.starts_with("--") => return Err(format!("unknown option {f}")),
            f if file.is_none() => file = Some(PathBuf::from(f)),
            _ => return Err("pdf takes one file".into()),
        }
    }
    let file = file.ok_or("pdf needs a PDF file")?;
    if text_only {
        let text = pdf::text(&file)?;
        let mut out = std::io::stdout().lock();
        return out.write_all(text.as_bytes()).or_else(|e| {
            if e.kind() == std::io::ErrorKind::BrokenPipe {
                Ok(())
            } else {
                Err(e.to_string())
            }
        });
    }
    if !std::io::stdout().is_terminal() {
        return Err("pdf draws into a terminal; use --text to get the text instead".into());
    }
    let total = pdf::page_count(&file)?;
    let interactive = std::io::stdin().is_terminal();
    let mut page = page.clamp(1, total);
    let mut out = std::io::stdout().lock();
    let help = "Enter next \u{b7} p previous \u{b7} number go to page \u{b7} f first \u{b7} l last \u{b7} + - zoom \u{b7} < > ^ v move \u{b7} 0 whole page \u{b7} q quit";
    let mut redraw = true;
    let mut view = pdf::View::default();
    loop {
        if redraw {
            let png = pdf::view_png(&file, page, dpi, view)?;
            let mut seq = img::kitty_sequences(&png, None);
            seq.extend_from_slice(b"\n");
            out.write_all(&seq).map_err(|e| e.to_string())?;
        }
        if !interactive {
            writeln!(out, "page {page}/{total}").map_err(|e| e.to_string())?;
            return Ok(());
        }
        let zoom = if view.zoom > 1 {
            format!("  zoom {}x", view.zoom)
        } else {
            String::new()
        };
        write!(out, "page {page}/{total}{zoom}   {help}\n> ").map_err(|e| e.to_string())?;
        out.flush().map_err(|e| e.to_string())?;
        let mut line = String::new();
        if std::io::stdin()
            .read_line(&mut line)
            .map_or(true, |n| n == 0)
        {
            return Ok(());
        }
        match pdf::parse_command(&line, page, total) {
            pdf::Cmd::Quit => return Ok(()),
            pdf::Cmd::Goto(p) => {
                redraw = p != page;
                if redraw {
                    view.centre();
                }
                page = p;
            }
            c @ (pdf::Cmd::Zoom(_) | pdf::Cmd::Fit | pdf::Cmd::Pan(..)) => redraw = view.apply(c),
            pdf::Cmd::Help => redraw = false,
        }
    }
}

/// Run `tf`. With `--hold` first (the app passes it when it opens a file preview in a pane) an error is shown and
/// waits for Enter: a pane closes when its program ends, and a message that vanishes with it explains nothing.
fn main() -> ExitCode {
    mahzenterm_platform::add_tool_dirs_to_path();
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let hold = args.first().is_some_and(|a| a == "--hold");
    if hold {
        args.remove(0);
    }
    let code = run(&args);
    if hold && code != ExitCode::SUCCESS && std::io::stdin().is_terminal() {
        eprint!("\n-- press Enter to close --");
        let mut line = String::new();
        let _ = std::io::stdin().read_line(&mut line);
    }
    code
}

fn run(args: &[String]) -> ExitCode {
    let args: Vec<String> = args.to_vec();
    match args.first().map(String::as_str) {
        Some("web") => match web::run(&args[1..]) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("tf: {e}");
                ExitCode::FAILURE
            }
        },
        Some("browse") => match browse::run(&args[1..]) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("tf: {e}");
                ExitCode::FAILURE
            }
        },
        Some("play") => match play::run(&args[1..]) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("tf: {e}");
                ExitCode::FAILURE
            }
        },
        Some("parquet") => match tools::parquet_cmd(&args[1..]) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("tf: {e}");
                ExitCode::FAILURE
            }
        },
        Some(cmd @ ("hex" | "log" | "lint" | "sql")) => {
            let r = match cmd {
                "hex" => tools::hex(&args[1..]),
                "log" => tools::log(&args[1..]),
                "lint" => tools::lint(&args[1..]),
                _ => tools::sql_cmd(&args[1..]),
            };
            match r {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("tf: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        Some("pdf") => match show_pdf(&args[1..]) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("tf: {e}");
                ExitCode::FAILURE
            }
        },
        Some("img") => match show_images(&args[1..]) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("tf: {e}");
                ExitCode::FAILURE
            }
        },
        Some(cmd @ ("cat" | "view")) => match cat(&args[1..], cmd == "view") {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("tf: {e}");
                ExitCode::FAILURE
            }
        },
        Some("--version" | "-V") => {
            println!("tf {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Some("--help" | "-h") | None => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        Some(other) => {
            eprintln!("tf: unknown command `{other}`\n\n{USAGE}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn arguments_are_validated() {
        let a = parse(&v(&["--plain", "--width", "50", "a.md", "b.rs"])).expect("valid");
        assert!(a.plain && a.width == Some(50) && a.files.len() == 2);
        assert!(parse(&v(&[])).is_err());
        assert!(parse(&v(&["--width", "5", "x"])).is_err());
        assert!(parse(&v(&["--width"])).is_err());
        assert!(parse(&v(&["--nope", "x"])).is_err());
    }

    #[test]
    fn missing_files_and_directories_are_errors_with_the_path() {
        assert!(read(Path::new("/definitely/not/here"))
            .unwrap_err()
            .contains("/definitely/not/here"));
        // A folder that exists on every system (`/tmp` does not exist on Windows).
        assert!(read(&std::env::temp_dir())
            .unwrap_err()
            .contains("is a directory"));
    }
}
