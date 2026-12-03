//! Downloads for `tf web`: the browser itself never saves a file; when a page starts a download the user is asked,
//! and the file is fetched by `curl` ([`crate::browse::net::download`]): https only, public hosts only, size limit,
//! then its SHA-256 is shown.

use std::io::Read;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

/// Largest download accepted.
pub const MAX_SIZE: u64 = 4 * 1024 * 1024 * 1024;

/// A file name made safe: no path parts, no control characters, no leading dots.
pub fn safe_name(suggested: &str) -> String {
    let base = suggested.rsplit(['/', '\\']).next().unwrap_or("");
    let cleaned: String = base
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, ':' | '*' | '?' | '"' | '<' | '>' | '|'))
        .collect();
    let trimmed = cleaned.trim().trim_start_matches('.').trim();
    let name: String = trimmed.chars().take(120).collect();
    if name.is_empty() {
        "download".to_owned()
    } else {
        name
    }
}

/// `name`, or `name (1)`, `name (2)` ... until nothing exists with that name.
pub fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if !first.exists() {
        return first;
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_owned(), format!(".{e}")),
        _ => (name.to_owned(), String::new()),
    };
    (1..10_000)
        .map(|n| dir.join(format!("{stem} ({n}){ext}")))
        .find(|p| !p.exists())
        .unwrap_or_else(|| dir.join(format!("{stem}-{}{ext}", std::process::id())))
}

/// Where downloads go: `$XDG_DOWNLOAD_DIR`, else `~/Downloads`.
pub fn downloads_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_DOWNLOAD_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| mahzenterm_platform::home_dir().map(|h| h.join("Downloads")))
}

/// SHA-256 of a file, as lower-case hex.
pub fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut f = std::fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Human size, `12.3 MB`.
pub fn human(n: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut v = n as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 {
        format!("{n} B")
    } else {
        format!("{v:.1} {}", UNITS[u])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_lose_paths_dots_and_control_characters() {
        assert_eq!(safe_name("report.pdf"), "report.pdf");
        assert_eq!(safe_name("../../etc/passwd"), "passwd");
        assert_eq!(safe_name("C:\\Users\\x\\a.exe"), "a.exe");
        assert_eq!(safe_name(".bashrc"), "bashrc");
        assert_eq!(safe_name("a\u{1b}[31m:b|c.txt"), "a[31mbc.txt");
        assert_eq!(safe_name(""), "download");
        assert_eq!(safe_name("..."), "download");
        assert_eq!(safe_name(&"x".repeat(500)).len(), 120);
    }

    #[test]
    fn an_existing_name_gets_a_number_never_overwritten() {
        let dir = std::env::temp_dir().join(format!("tf-dl-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(unique_path(&dir, "a.txt"), dir.join("a.txt"));
        std::fs::write(dir.join("a.txt"), "1").unwrap();
        assert_eq!(unique_path(&dir, "a.txt"), dir.join("a (1).txt"));
        std::fs::write(dir.join("a (1).txt"), "1").unwrap();
        assert_eq!(unique_path(&dir, "a.txt"), dir.join("a (2).txt"));
        std::fs::write(dir.join("noext"), "1").unwrap();
        assert_eq!(unique_path(&dir, "noext"), dir.join("noext (1)"));
        // A hash of known content.
        std::fs::write(dir.join("h"), "abc").unwrap();
        assert_eq!(
            sha256_file(&dir.join("h")).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn sizes_read_naturally() {
        assert_eq!(
            (human(0), human(1536), human(5 << 20)),
            ("0 B".into(), "1.5 KB".into(), "5.0 MB".into())
        );
    }
}
