//! Bookmarks and address suggestions for `tf web`. The bookmark file is the text browser's
//! (`<config dir>/browser-bookmarks.txt`, one address per line), so both browsers share it.

use std::path::{Path, PathBuf};

use url::Url;

/// Most bookmarks kept.
pub const MAX: usize = 500;

pub fn file() -> Option<PathBuf> {
    mahzenterm_platform::config_dir().map(|d| d.join("browser-bookmarks.txt"))
}

/// The saved addresses (web addresses only).
pub fn load(path: &Path) -> Vec<String> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| Url::parse(l.trim()).ok())
        .filter(|u| matches!(u.scheme(), "http" | "https"))
        .map(|u| u.to_string())
        .take(MAX)
        .collect()
}

/// Add an address. `Ok(true)` when it was new.
pub fn add(path: &Path, address: &str) -> Result<bool, String> {
    let url = Url::parse(address).map_err(|_| "this page has no address to save".to_owned())?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err("only web addresses are saved".into());
    }
    let mut list = load(path);
    if list.iter().any(|u| u == url.as_str()) {
        return Ok(false);
    }
    if list.len() >= MAX {
        return Err(format!(
            "{MAX} bookmarks is the limit; edit {} to remove some",
            path.display()
        ));
    }
    list.push(url.to_string());
    let text: String = list.iter().map(|u| format!("{u}\n")).collect();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("cannot save to {}: {e}", path.display()))?;
    }
    std::fs::write(path, text).map_err(|e| format!("cannot save to {}: {e}", path.display()))?;
    Ok(true)
}

/// Addresses that contain every word typed (any case), bookmarks first, then pages seen this session (newest first).
/// Nothing matches an empty entry: suggestions appear once something is typed.
pub fn suggestions(typed: &str, bookmarks: &[String], history: &[String]) -> Vec<String> {
    let words: Vec<String> = typed.split_whitespace().map(str::to_lowercase).collect();
    if words.is_empty() {
        return Vec::new();
    }
    let mut out: Vec<String> = Vec::new();
    for u in bookmarks.iter().chain(history.iter().rev()) {
        let l = u.to_lowercase();
        if words.iter().all(|w| l.contains(w)) && !out.contains(u) {
            out.push(u.clone());
            if out.len() >= 8 {
                break;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bookmarks_are_added_once_and_only_for_the_web() {
        let dir = std::env::temp_dir().join(format!("tf-bm-web-{}", std::process::id()));
        let f = dir.join("sub/b.txt");
        assert_eq!(add(&f, "https://a.b/x"), Ok(true));
        assert_eq!(add(&f, "https://a.b/x"), Ok(false));
        assert!(add(&f, "file:///etc/passwd").is_err());
        assert!(add(&f, "not an address").is_err());
        assert_eq!(load(&f), ["https://a.b/x"]);
        std::fs::write(&f, "https://a.b/x\njavascript:1\nhttp://c.d/\n").unwrap();
        assert_eq!(load(&f), ["https://a.b/x", "http://c.d/"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn suggestions_need_every_word_and_put_bookmarks_first() {
        let b = vec![
            "https://github.com/rust-lang".to_owned(),
            "https://example.org/".to_owned(),
        ];
        let h = vec![
            "https://docs.rs/serde".to_owned(),
            "https://github.com/rust-lang".to_owned(),
            "https://github.com/x".to_owned(),
        ];
        assert_eq!(
            suggestions("GitHub", &b, &h),
            ["https://github.com/rust-lang", "https://github.com/x"]
        );
        assert_eq!(
            suggestions("github rust", &b, &h),
            ["https://github.com/rust-lang"]
        );
        assert!(suggestions("", &b, &h).is_empty());
        assert!(suggestions("nomatch", &b, &h).is_empty());
    }
}
