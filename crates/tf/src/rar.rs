//! RAR archives for `tf cat`, through the user's own tool (`7zz` or `7z`, else `unrar`).
//!
//! RAR is a proprietary format: the only free reader with a licence we can ship (`unrar`) is not open source, so the
//! archive is read by a tool the user installed, in its own process, with a time limit and output caps. Nothing is
//! extracted to disk; an entry is streamed to standard output and cut at 8 MiB.

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use mahzenterm_viewer::archive::Entry;

const TIMEOUT: Duration = Duration::from_secs(30);
const MAX_LISTING: usize = 8 * 1024 * 1024;
/// Most entries listed.
const MAX_ENTRIES: usize = 5_000;
/// Most bytes of one entry shown.
pub const MAX_PREVIEW: usize = 8 * 1024 * 1024;

const INSTALL_HINT: &str = "install 7-Zip or unrar: Debian/Ubuntu `sudo apt install 7zip` (or `p7zip-full`, or `unrar`), Fedora `sudo dnf install p7zip-plugins`, macOS `brew install sevenzip`";

/// Whether the file name says RAR.
pub fn is_rar(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("rar"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tool {
    SevenZip,
    Unrar,
}

/// The tools that may read RAR, best first. `7za` and `7zr` are left out: those stand-alone builds do not know RAR.
const TOOLS: [(Tool, &str); 3] = [
    (Tool::SevenZip, "7zz"),
    (Tool::SevenZip, "7z"),
    (Tool::Unrar, "unrar"),
];

fn installed() -> Vec<(Tool, &'static str)> {
    TOOLS
        .into_iter()
        .filter(|(_, name)| {
            Command::new(name)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok()
        })
        .collect()
}

fn run(program: &str, args: &[&str], cap: usize) -> Result<(Vec<u8>, bool), String> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("cannot start {program}: {e}"))?;
    let mut out = child.stdout.take();
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(o) = out.as_mut() {
            let _ = o.take(cap as u64 + 1).read_to_end(&mut buf);
        }
        let cut = buf.len() > cap;
        buf.truncate(cap);
        (buf, cut)
    });
    let end = Instant::now() + TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() >= end => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{program} took longer than 30 seconds"));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(e) => return Err(format!("{program}: {e}")),
        }
        // The reader hit the cap: stop the tool, there is nothing more to keep.
        if reader.is_finished() {
            let _ = child.kill();
            let _ = child.wait();
            break;
        }
    }
    reader
        .join()
        .map_err(|_| "the reader thread failed".to_owned())
}

/// `7z l -slt` output: blocks of `Key = value` lines after a `----------` line.
pub fn parse_7z(text: &str) -> Vec<Entry> {
    let mut out = Vec::new();
    let Some((_, body)) = text.split_once("\n----------") else {
        return out;
    };
    for block in body.split("\n\n") {
        let (mut name, mut size, mut packed) = (None::<String>, 0u64, None::<u64>);
        let (mut dir, mut enc) = (false, false);
        for line in block.lines() {
            let Some((k, v)) = line.split_once(" = ") else {
                continue;
            };
            match k.trim() {
                "Path" => name = Some(v.to_owned()),
                "Size" => size = v.trim().parse().unwrap_or(0),
                "Packed Size" => packed = v.trim().parse().ok(),
                "Folder" => dir |= v.trim() == "+",
                "Attributes" => dir |= v.trim_start().starts_with('D'),
                "Encrypted" => enc = v.trim() == "+",
                _ => {}
            }
        }
        if let Some(name) = name.filter(|n| !n.is_empty()) {
            if out.len() < MAX_ENTRIES {
                out.push(Entry {
                    name: clean(&name),
                    size,
                    packed,
                    is_dir: dir,
                    encrypted: enc,
                });
            }
        }
    }
    out
}

/// `unrar lt` output: blocks of `Name: ...`, `Type: File|Directory`, `Size: ...`.
pub fn parse_unrar(text: &str) -> Vec<Entry> {
    let mut out = Vec::new();
    for block in text.split("\n\n") {
        let (mut name, mut size, mut packed) = (None::<String>, 0u64, None::<u64>);
        let (mut dir, mut enc) = (false, false);
        for line in block.lines() {
            let Some((k, v)) = line.trim().split_once(": ") else {
                continue;
            };
            match k.trim() {
                "Name" => name = Some(v.to_owned()),
                "Type" => dir = v.trim().eq_ignore_ascii_case("Directory"),
                "Size" => size = v.trim().parse().unwrap_or(0),
                "Packed size" => packed = v.trim().parse().ok(),
                "Flags" => enc = v.contains("encrypted"),
                _ => {}
            }
        }
        if let Some(name) = name.filter(|n| !n.is_empty()) {
            if out.len() < MAX_ENTRIES {
                out.push(Entry {
                    name: clean(&name),
                    size,
                    packed,
                    is_dir: dir,
                    encrypted: enc,
                });
            }
        }
    }
    out
}

/// Names come from the archive: control characters never reach the terminal.
fn clean(name: &str) -> String {
    name.chars().filter(|c| !c.is_control()).collect()
}

/// List the archive.
pub fn list(path: &Path) -> Result<(Vec<Entry>, bool), String> {
    // A tool that cannot read this archive (a build without the RAR codec) is skipped for the next one.
    let mut last = format!("no tool found to read RAR files; {INSTALL_HINT}");
    for (tool, name) in installed() {
        match list_via(tool, name, path) {
            Ok(v) => return Ok(v),
            Err(e) => last = e,
        }
    }
    Err(last)
}

fn list_via(tool: Tool, name: &str, path: &Path) -> Result<(Vec<Entry>, bool), String> {
    let file = path.to_string_lossy();
    let (raw, cut) = match tool {
        Tool::SevenZip => run(name, &["l", "-slt", "-p-", "-bd", "--", &file], MAX_LISTING)?,
        Tool::Unrar => run(name, &["lt", "-p-", "--", &file], MAX_LISTING)?,
    };
    let text = String::from_utf8_lossy(&raw);
    let entries = match tool {
        Tool::SevenZip => parse_7z(&text),
        Tool::Unrar => parse_unrar(&text),
    };
    if entries.is_empty() {
        return Err("not a RAR archive this tool can read (or it is empty or encrypted)".into());
    }
    let truncated = cut || entries.len() >= MAX_ENTRIES;
    Ok((entries, truncated))
}

/// One entry's bytes (at most [`MAX_PREVIEW`]).
pub fn read_entry(path: &Path, entry: &str) -> Result<Vec<u8>, String> {
    let mut last = format!("no tool found to read RAR files; {INSTALL_HINT}");
    for (tool, name) in installed() {
        match read_entry_checked(path, entry, || Ok((tool, name))) {
            Ok(v) => return Ok(v),
            Err(e) => last = e,
        }
    }
    Err(last)
}

fn read_entry_checked(
    path: &Path,
    entry: &str,
    tool: impl FnOnce() -> Result<(Tool, &'static str), String>,
) -> Result<Vec<u8>, String> {
    // A name that starts with `-` or holds a line break could pass as an option to the tool.
    if entry.is_empty() || entry.starts_with('-') || entry.contains(['\n', '\r', '\0']) {
        return Err("that entry name cannot be read safely".into());
    }
    let (tool, name) = tool()?;
    let file = path.to_string_lossy();
    let (data, _) = match tool {
        Tool::SevenZip => run(
            name,
            &["x", "-so", "-p-", "-bd", "-y", "--", &file, entry],
            MAX_PREVIEW,
        )?,
        Tool::Unrar => run(
            name,
            &["p", "-inul", "-p-", "--", &file, entry],
            MAX_PREVIEW,
        )?,
    };
    if data.is_empty() {
        return Err(format!(
            "{entry}: not found in the archive, empty, or encrypted"
        ));
    }
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEVENZ: &str = "\n7-Zip 23.01\n\nListing archive: a.rar\n\n--\nPath = a.rar\nType = Rar5\nPhysical Size = 900\n\n----------\nPath = docs\nFolder = +\nSize = 0\nAttributes = D drwxr-xr-x\n\nPath = docs/readme.txt\nFolder = -\nSize = 1234\nPacked Size = 500\nEncrypted = -\nAttributes = A -rw-r--r--\n\nPath = secret.bin\nSize = 10\nEncrypted = +\n\nPath = evil\x1b[2J.txt\nSize = 1\n";

    #[test]
    fn seven_zip_listings_are_parsed() {
        let e = parse_7z(SEVENZ);
        assert_eq!(e.len(), 4);
        assert!(e[0].is_dir && e[0].name == "docs");
        assert_eq!(
            (e[1].size, e[1].packed, e[1].is_dir),
            (1234, Some(500), false)
        );
        assert!(e[2].encrypted);
        assert!(
            !e[3].name.contains('\x1b'),
            "escape sequences in names are dropped"
        );
        assert!(parse_7z("nothing useful").is_empty());
    }

    #[test]
    fn unrar_listings_are_parsed() {
        let text = "Archive: a.rar\n\n        Name: dir\n        Type: Directory\n        Size: 0\n\n        Name: dir/a.txt\n        Type: File\n        Size: 42\n Packed size: 20\n       Flags: encrypted\n";
        let e = parse_unrar(text);
        assert_eq!(e.len(), 2);
        assert!(e[0].is_dir);
        assert_eq!(
            (e[1].name.as_str(), e[1].size, e[1].encrypted),
            ("dir/a.txt", 42, true)
        );
    }

    #[test]
    fn names_that_look_like_options_are_refused() {
        let p = Path::new("x.rar");
        assert!(read_entry(p, "-so").is_err());
        assert!(read_entry(p, "a\nb").is_err());
        assert!(read_entry(p, "").is_err());
        assert!(is_rar(Path::new("A.RAR")) && !is_rar(Path::new("a.rar.txt")));
    }

    /// A real RAR5 archive written by hand: signature, main header, one stored file, end header.
    fn rar5(name: &str, data: &[u8]) -> Vec<u8> {
        fn vint(mut n: u64) -> Vec<u8> {
            let mut out = Vec::new();
            loop {
                let b = (n & 0x7f) as u8;
                n >>= 7;
                out.push(if n > 0 { b | 0x80 } else { b });
                if n == 0 {
                    return out;
                }
            }
        }
        fn crc32(bytes: &[u8]) -> u32 {
            let mut crc = !0u32;
            for &b in bytes {
                crc ^= u32::from(b);
                for _ in 0..8 {
                    crc = if crc & 1 != 0 {
                        (crc >> 1) ^ 0xedb8_8320
                    } else {
                        crc >> 1
                    };
                }
            }
            !crc
        }
        fn block(body: &[u8]) -> Vec<u8> {
            let size = vint(body.len() as u64);
            let mut covered = size.clone();
            covered.extend_from_slice(body);
            let mut out = crc32(&covered).to_le_bytes().to_vec();
            out.extend_from_slice(&covered);
            out
        }
        let mut file = vint(2);
        file.extend(vint(0x0002)); // a data area follows
        file.extend(vint(data.len() as u64));
        file.extend(vint(0x0004)); // the data CRC is present
        file.extend(vint(data.len() as u64));
        file.extend(vint(0x20));
        file.extend_from_slice(&crc32(data).to_le_bytes());
        file.extend(vint(0)); // stored
        file.extend(vint(1)); // made on Unix
        file.extend(vint(name.len() as u64));
        file.extend_from_slice(name.as_bytes());
        let mut out = b"Rar!\x1a\x07\x01\x00".to_vec();
        out.extend(block(&[vint(1), vint(0), vint(0)].concat()));
        out.extend(block(&file));
        out.extend_from_slice(data);
        out.extend(block(&[vint(5), vint(0), vint(0)].concat()));
        out
    }

    #[test]
    fn a_real_rar_archive_is_listed_and_read_by_every_installed_tool() {
        let dir = std::env::temp_dir().join(format!("tf-rar-real-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("real.rar");
        std::fs::write(&path, rar5("docs/hello.txt", b"hello rar\n")).unwrap();
        let mut tried = 0;
        for (tool, name) in TOOLS {
            if Command::new(name)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_err()
            {
                continue;
            }
            tried += 1;
            let (entries, cut) =
                list_via(tool, name, &path).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(!cut, "{name}");
            let e = entries
                .iter()
                .find(|e| e.name.ends_with("hello.txt"))
                .unwrap_or_else(|| panic!("{name}: {entries:?}"));
            assert_eq!(
                (e.size, e.is_dir, e.encrypted),
                (10, false, false),
                "{name}"
            );
            let data = read_entry_checked(&path, &e.name, || Ok((tool, name)))
                .unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(data, b"hello rar\n", "{name}");
        }
        // The text the user sees.
        if tried > 0 {
            let (entries, cut) = list(&path).unwrap();
            let text = mahzenterm_viewer::archive::render_entries(
                "rar",
                &entries,
                cut,
                None,
                &mahzenterm_viewer::Options {
                    width: 80,
                    color: false,
                    line_numbers: false,
                },
            );
            assert!(
                text.starts_with("rar: 1 files, 10 B unpacked") && text.contains("hello.txt"),
                "{text}"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_tool_lists_a_real_archive_and_streams_an_entry() {
        // 7-Zip lists every archive format the same way, so a zip exercises the real command line and output.
        if !installed().iter().any(|(t, _)| *t == Tool::SevenZip) {
            return; // no 7-Zip here
        }
        let dir = std::env::temp_dir().join(format!("tf-rar-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let zip = dir.join("t.zip");
        std::fs::write(dir.join("hello.txt"), "hello rar\n").unwrap();
        let made = Command::new("7z")
            .args(["a", "-bd"])
            .arg(&zip)
            .arg(dir.join("hello.txt"))
            .stdout(Stdio::null())
            .status();
        if !made.is_ok_and(|s| s.success()) {
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
        let (entries, cut) = list(&zip).unwrap();
        assert!(
            !cut && entries
                .iter()
                .any(|e| e.name.ends_with("hello.txt") && e.size == 10)
        );
        let name = entries
            .iter()
            .find(|e| e.name.ends_with("hello.txt"))
            .unwrap()
            .name
            .clone();
        assert_eq!(read_entry(&zip, &name).unwrap(), b"hello rar\n");
        assert!(read_entry(&zip, "missing.txt").is_err());
        std::fs::write(dir.join("bad.rar"), "not an archive").unwrap();
        assert!(list(&dir.join("bad.rar")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
