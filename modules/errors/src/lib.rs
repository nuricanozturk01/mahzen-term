//! Errors: compiler errors, stack traces and failed tests found in the output of every pane, with the file and line
//! they point at. The app supplies the lines; scanning is pure and treats them as untrusted text.

use mahzenterm_core::command::CommandSpec;
use mahzenterm_core::module::{Capability, Module, ModuleManifest};
use mahzenterm_ui_kit::listpanel::ListRow;
use mahzenterm_ui_kit::{InfoCard, InfoRow, InfoTone};

/// An error found in some output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    /// Index of the first line in what was scanned.
    pub line: usize,
    pub title: String,
    /// The error with the lines that belong to it.
    pub block: String,
    /// `(path, line, column)` it points at.
    pub location: Option<(String, u32, u32)>,
}

/// Most lines taken into one block.
const BLOCK: usize = 14;

fn starts_error(line: &str) -> bool {
    let l = line.trim_start();
    // A stack frame or a source quote belongs to the error above it.
    if l.starts_with("at ") || l.starts_with('|') {
        return false;
    }
    let lower = l.to_ascii_lowercase();
    lower.starts_with("error:")
        || lower.starts_with("error[")
        || lower.starts_with("fatal:")
        || lower.starts_with("fatal error")
        || l.starts_with("ERROR")
        || l.starts_with("Traceback (most recent call last)")
        || l.starts_with("npm ERR!")
        || l.starts_with("FAILED")
        || l.starts_with("--- FAIL")
        || l.starts_with("Caused by:")
        || l.starts_with("Uncaught ")
        || l.contains("panicked at")
        || l.contains(": error:")
        || l.contains(": error TS")
        || l.contains(" - error TS")
        || l.contains(" ERROR ")
        || l.split([' ', ':'])
            .next()
            .is_some_and(|w| (w.ends_with("Error") || w.ends_with("Exception")) && w.len() > 5)
        || l.starts_with("Exception in thread")
}

/// `src/a.rs:3:9`, `File "x.py", line 4`, `(Main.java:12)`, `a.ts(3,9)`.
pub fn location(line: &str) -> Option<(String, u32, u32)> {
    if let Some(rest) = line.trim_start().strip_prefix("File \"") {
        let (path, rest) = rest.split_once("\", line ")?;
        let n: String = rest.chars().take_while(char::is_ascii_digit).collect();
        return Some((path.to_owned(), n.parse().ok()?, 1));
    }
    for word in line.split(|c: char| c.is_whitespace() || "\"'<>[]".contains(c)) {
        let word = word
            .trim_start_matches('(')
            .trim_end_matches([':', ',', '.', ')']);
        let word = word.rsplit_once('(').map_or(word, |(a, b)| {
            if b.contains(':') && b.contains('.') {
                b
            } else {
                a
            }
        });
        let mut parts = word.split(':');
        let (Some(path), Some(number)) = (parts.next(), parts.next()) else {
            continue;
        };
        let Some((_, ext)) = path.rsplit_once('.') else {
            continue;
        };
        if ext.is_empty()
            || ext.len() > 5
            || !ext.chars().all(|c| c.is_ascii_alphabetic())
            || path.starts_with("//")
        {
            continue;
        }
        if let Ok(n) = number.parse() {
            let col = parts.next().and_then(|c| c.parse().ok()).unwrap_or(1);
            return Some((path.to_owned(), n, col));
        }
    }
    None
}

/// Errors in `lines`, oldest first. Lines of one error are not reported again.
pub fn scan(lines: &[&str]) -> Vec<Finding> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        if !starts_error(lines[i]) {
            i += 1;
            continue;
        }
        let traceback = lines[i].trim_start().starts_with("Traceback");
        let mut end = i + 1;
        while end < lines.len() && end - i < BLOCK {
            let l = lines[end];
            let indented = l.starts_with([' ', '\t']);
            if l.trim().is_empty() || (!indented && starts_error(l) && !traceback) {
                break;
            }
            end += 1;
            // A Python traceback ends with the first line that is not indented: the exception itself.
            if traceback && !indented {
                break;
            }
        }
        let block = &lines[i..end];
        let title = if traceback {
            block.last().copied().unwrap_or(lines[i])
        } else {
            lines[i]
        };
        // Python names the failing frame last, others first.
        let found = if traceback {
            block.iter().rev().find_map(|l| location(l))
        } else {
            block.iter().find_map(|l| location(l))
        };
        out.push(Finding {
            line: i,
            title: title
                .trim()
                .chars()
                .filter(|c| !c.is_control())
                .take(200)
                .collect(),
            block: block.join("\n"),
            location: found,
        });
        i = end;
    }
    out
}

/// One error and where it appeared (`tab 2`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub place: String,
    pub finding: Finding,
}

fn short_location(f: &Finding) -> String {
    f.location.as_ref().map_or_else(String::new, |(p, l, _)| {
        let name = p.rsplit(['/', '\\']).next().unwrap_or(p);
        format!("{name}:{l}")
    })
}

/// `entries` newest first.
pub fn card(entries: &[Entry]) -> InfoCard {
    InfoCard {
        title: "Errors".into(),
        badge: format!("{}", entries.len()),
        rows: entries
            .iter()
            .take(mahzenterm_ui_kit::infocard::MAX_ROWS)
            .map(|e| {
                let at = short_location(&e.finding);
                let title: String = e.finding.title.chars().take(24).collect();
                InfoRow::new(
                    title,
                    if at.is_empty() { e.place.clone() } else { at },
                    InfoTone::Bad,
                )
            })
            .collect(),
        empty: "no errors in any pane".into(),
    }
}

pub fn rows(entries: &[Entry]) -> Vec<ListRow> {
    entries
        .iter()
        .map(|e| ListRow {
            tone: InfoTone::Bad,
            cells: vec![
                (e.finding.title.chars().take(52).collect(), 7),
                (short_location(&e.finding), 3),
                (e.place.clone(), 2),
            ],
        })
        .collect()
}

/// Command ids of this module.
pub mod id {
    pub const TOGGLE: &str = "errors.toggle";
    pub const PANEL: &str = "errors.panel";
}

/// Module registration.
pub struct ErrorsModule;

impl Module for ErrorsModule {
    fn manifest(&self) -> ModuleManifest {
        ModuleManifest {
            id: "errors",
            name: "Errors",
            version: env!("CARGO_PKG_VERSION"),
            capabilities: vec![Capability::ProcessSpawn],
        }
    }

    fn commands(&self) -> Vec<CommandSpec> {
        vec![
            CommandSpec::new(id::TOGGLE, "Widgets: Errors", "Widgets"),
            CommandSpec::new(id::PANEL, "Errors: Found in All Panes", "Errors").key("Ctrl+Alt+I"),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(s: &str) -> Vec<&str> {
        s.lines().collect()
    }

    #[test]
    fn rust_python_java_and_typescript_errors_are_found_once_with_their_place() {
        let rust = scan(&lines(
            "ok\nerror[E0308]: mismatched types\n  --> src/a.rs:3:9\n   |\n\ndone",
        ));
        assert_eq!(rust.len(), 1);
        assert_eq!(rust[0].location, Some(("src/a.rs".into(), 3, 9)));
        let py = scan(&lines("Traceback (most recent call last):\n  File \"a.py\", line 1, in <module>\n  File \"b.py\", line 7, in f\nValueError: bad\n$ "));
        assert_eq!(py.len(), 1);
        assert_eq!(py[0].title, "ValueError: bad");
        assert_eq!(py[0].location, Some(("b.py".into(), 7, 1)));
        let java = scan(&lines(
            "java.lang.NullPointerException: x\n\tat a.b.C.d(C.java:12)\n\tat a.b.C.e(C.java:20)",
        ));
        assert_eq!(java.len(), 1);
        assert_eq!(java[0].location, Some(("C.java".into(), 12, 1)));
        let ts = scan(&lines(
            "src/x.ts:4:2 - error TS2322: nope\nsrc/m.c:1:2: error: x",
        ));
        assert_eq!(
            ts.last().and_then(|f| f.location.clone()),
            Some(("src/m.c".into(), 1, 2))
        );
    }

    #[test]
    fn the_pretty_typescript_form_is_found() {
        let found = scan(&lines(
            "src/cart.ts:14:7 - error TS2322: Type 'a' is not assignable.",
        ));
        assert_eq!(found[0].location, Some(("src/cart.ts".into(), 14, 7)));
    }

    #[test]
    fn ordinary_output_and_urls_are_not_errors() {
        assert!(scan(&lines(
            "Compiling error-chain v1\n0 errors, 0 warnings\nsee https://x.io:443/a"
        ))
        .is_empty());
        assert_eq!(location("http://localhost:8080/x"), None);
    }

    #[test]
    fn module_is_valid() {
        mahzenterm_core::module::validate(&ErrorsModule).unwrap();
    }
}
