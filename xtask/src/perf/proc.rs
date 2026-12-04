//! Parsing of the Linux `/proc` files the measurements read.

use std::collections::BTreeMap;
use std::fs;

/// Thread name and CPU ticks (user plus system) from the text of a `stat` file.
///
/// The name is in parentheses and may itself contain spaces or `)`, so it is cut at the last `)`.
pub fn parse_stat(text: &str) -> Option<(String, u64)> {
    let open = text.find('(')?;
    let close = text.rfind(')')?;
    let name = text.get(open + 1..close)?.to_owned();
    // After the name: state is field 3, utime field 14, stime field 15.
    let mut fields = text.get(close + 1..)?.split_whitespace().skip(11);
    let utime: u64 = fields.next()?.parse().ok()?;
    let stime: u64 = fields.next()?.parse().ok()?;
    Some((name, utime + stime))
}

/// The value in KiB of one `Key:   123 kB` line of `smaps_rollup`.
pub fn parse_kib(text: &str, key: &str) -> Option<u64> {
    text.lines()
        .find_map(|l| l.strip_prefix(key)?.strip_prefix(':'))?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

/// CPU ticks of every thread of `pid`, keyed by thread id.
pub fn threads(pid: u32) -> BTreeMap<u32, (String, u64)> {
    let Ok(dir) = fs::read_dir(format!("/proc/{pid}/task")) else {
        return BTreeMap::new();
    };
    dir.flatten()
        .filter_map(|e| {
            let tid: u32 = e.file_name().to_str()?.parse().ok()?;
            let stat = fs::read_to_string(e.path().join("stat")).ok()?;
            Some((tid, parse_stat(&stat)?))
        })
        .collect()
}

/// CPU ticks of the whole process, threads that already ended included.
pub fn process_ticks(pid: u32) -> Option<u64> {
    parse_stat(&fs::read_to_string(format!("/proc/{pid}/stat")).ok()?).map(|(_, t)| t)
}

/// Proportional and resident set size of `pid` in MiB.
pub fn memory_mib(pid: u32) -> Option<(f64, f64)> {
    let text = fs::read_to_string(format!("/proc/{pid}/smaps_rollup")).ok()?;
    let mib = |key| parse_kib(&text, key).map(|k| k as f64 / 1024.0);
    Some((mib("Pss")?, mib("Rss")?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stat_name_may_hold_spaces_and_parentheses() {
        let line = "42 (pty (a) b) S 1 2 3 4 5 6 7 8 9 10 120 30 0 0 20 0 1 0";
        assert_eq!(parse_stat(line), Some(("pty (a) b".to_owned(), 150)));
        assert_eq!(parse_stat("garbage"), None);
    }

    #[test]
    fn smaps_lines_are_matched_by_whole_key() {
        let text = "Rss:    2048 kB\nPss:    1024 kB\nPss_Anon: 12 kB\n";
        assert_eq!(parse_kib(text, "Pss"), Some(1024));
        assert_eq!(parse_kib(text, "Rss"), Some(2048));
        assert_eq!(parse_kib(text, "Swap"), None);
    }
}
