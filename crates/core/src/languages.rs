//! Language packs: a language described by one small TOML file (`<config>/languages/*.toml`), so adding a language,
//! its file extensions, its language server and how to install it needs no code.
//!
//! ```toml
//! id = "gleam"
//! name = "Gleam"
//! extensions = ["gleam"]
//! line_comment = "//"
//! [server]
//! command = "gleam"
//! args = ["lsp"]
//! [install]
//! brew = "brew install gleam"
//! ```
//!
//! Pack files are untrusted input: sizes, counts and characters are limited, and an install line is only ever
//! *shown* to the user, who confirms before anything runs. Built-in languages keep priority: a pack cannot take over
//! an extension that is already known.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{OnceLock, RwLock};

use serde::Deserialize;

/// Most packs read, most extensions per pack, longest file read (bytes).
const MAX_PACKS: usize = 64;
const MAX_EXTENSIONS: usize = 16;
const MAX_FILE_BYTES: u64 = 16 * 1024;

/// A language pack as written in a file.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct PackFile {
    id: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    extensions: Vec<String>,
    #[serde(default)]
    line_comment: Option<String>,
    #[serde(default)]
    server: Option<ServerFile>,
    /// Package manager program to the full command line (`brew = "brew install gleam"`).
    #[serde(default)]
    install: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct ServerFile {
    command: String,
    #[serde(default)]
    args: Vec<String>,
}

/// A checked language pack. Strings are leaked once at load (a few packs, loaded once) so the rest of the program
/// can keep using `&'static str` language names.
#[derive(Debug, Clone, Copy)]
pub struct Pack {
    pub id: &'static str,
    pub name: &'static str,
    pub line_comment: Option<&'static str>,
    pub server: Option<(&'static str, &'static [&'static str])>,
    /// `(package manager program, command line)`, best first.
    pub installs: &'static [(&'static str, &'static str)],
}

#[derive(Default)]
struct Registry {
    /// What went wrong when the packs were last read, for the UI to show.
    problems: Vec<String>,
    packs: Vec<Pack>,
    extensions: BTreeMap<String, &'static str>,
}

fn registry() -> &'static RwLock<Registry> {
    static R: OnceLock<RwLock<Registry>> = OnceLock::new();
    R.get_or_init(|| RwLock::new(Registry::default()))
}

fn leak(s: &str) -> &'static str {
    Box::leak(s.to_owned().into_boxed_str())
}

fn plain(s: &str, max: usize) -> bool {
    !s.is_empty()
        && s.len() <= max
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '+' | '-'))
}

/// Characters an install line may hold: plain words only, so what is shown is exactly what would run.
fn plain_line(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 200
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || " -_./@:=".contains(c))
}

fn check(file: PackFile) -> Result<Pack, String> {
    if !plain(&file.id, 32) {
        return Err(format!(
            "id `{}`: use 1 to 32 characters from a-z, 0-9, _ + -",
            file.id
        ));
    }
    if file.extensions.len() > MAX_EXTENSIONS {
        return Err(format!(
            "{}: more than {MAX_EXTENSIONS} extensions",
            file.id
        ));
    }
    for e in &file.extensions {
        if !plain(e, 16) {
            return Err(format!(
                "{}: extension `{e}` must be written without a dot (a-z, 0-9, _ + -)",
                file.id
            ));
        }
    }
    if let Some(c) = &file.line_comment {
        if c.is_empty() || c.len() > 4 || c.chars().any(|c| c.is_control() || c.is_whitespace()) {
            return Err(format!(
                "{}: line_comment must be 1 to 4 visible characters",
                file.id
            ));
        }
    }
    let server = match &file.server {
        Some(s) => {
            let usable = !s.command.is_empty()
                && !s.command.starts_with('-')
                && !s.command.chars().any(char::is_control)
                && s.args.len() <= 16
                && s.args
                    .iter()
                    .all(|a| a.len() <= 200 && !a.chars().any(char::is_control));
            if !usable {
                return Err(format!("{}: the server command cannot be used", file.id));
            }
            let args: Vec<&'static str> = s.args.iter().map(|a| leak(a)).collect();
            Some((leak(&s.command), &*Box::leak(args.into_boxed_slice())))
        }
        None => None,
    };
    let mut installs = Vec::new();
    for (manager, line) in &file.install {
        if !plain(manager, 24) || !plain_line(line) {
            return Err(format!(
                "{}: install.{manager} must be plain words (letters, digits and - _ . / @ : =)",
                file.id
            ));
        }
        installs.push((leak(manager), leak(line)));
    }
    Ok(Pack {
        id: leak(&file.id),
        name: leak(file.name.as_deref().unwrap_or(&file.id)),
        line_comment: file.line_comment.as_deref().map(leak),
        server,
        installs: Box::leak(installs.into_boxed_slice()),
    })
}

/// Read one pack from TOML text and register it. Extensions that a built-in language already owns are skipped
/// (the returned note says so); an id that is already registered is refused.
pub fn register_text(text: &str) -> Result<Vec<String>, String> {
    let file: PackFile = toml::from_str(text).map_err(|e| e.message().to_owned())?;
    let exts = file.extensions.clone();
    let pack = check(file)?;
    let mut notes = Vec::new();
    let mut reg = registry()
        .write()
        .map_err(|_| "language registry is broken".to_owned())?;
    if reg.packs.len() >= MAX_PACKS {
        return Err(format!("more than {MAX_PACKS} language packs"));
    }
    if reg.packs.iter().any(|p| p.id == pack.id) {
        return Err(format!("language `{}` is defined twice", pack.id));
    }
    for e in exts {
        if crate::syntax::builtin_language_for_extension(&e).is_some() {
            notes.push(format!(
                "{}: .{e} belongs to a built-in language and stays with it",
                pack.id
            ));
        } else {
            match reg.extensions.entry(e.clone()) {
                std::collections::btree_map::Entry::Occupied(_) => {
                    notes.push(format!(
                        "{}: .{e} is already taken by another pack",
                        pack.id
                    ));
                }
                std::collections::btree_map::Entry::Vacant(v) => {
                    v.insert(pack.id);
                }
            }
        }
    }
    reg.packs.push(pack);
    Ok(notes)
}

/// Read every `*.toml` in `dir` (sorted, so the result does not depend on the file system). Returns how many packs
/// were loaded and what went wrong, one line per problem.
pub fn load_dir(dir: &Path) -> (usize, Vec<String>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return (0, Vec::new());
    };
    let mut files: Vec<_> = rd
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "toml"))
        .collect();
    files.sort();
    let (mut loaded, mut problems) = (0, Vec::new());
    for path in files {
        let shown = path.display();
        match std::fs::metadata(&path) {
            Ok(m) if m.len() > MAX_FILE_BYTES => {
                problems.push(format!(
                    "{shown}: larger than {MAX_FILE_BYTES} bytes, skipped"
                ));
                continue;
            }
            Err(e) => {
                problems.push(format!("{shown}: {e}"));
                continue;
            }
            Ok(_) => {}
        }
        match std::fs::read_to_string(&path)
            .map_err(|e| e.to_string())
            .and_then(|t| register_text(&t))
        {
            Ok(notes) => {
                loaded += 1;
                problems.extend(notes.into_iter().map(|n| format!("{shown}: {n}")));
            }
            Err(e) => problems.push(format!("{shown}: {e}")),
        }
    }
    if let Ok(mut reg) = registry().write() {
        reg.problems.clone_from(&problems);
    }
    (loaded, problems)
}

/// Problems found when the packs were read (empty when all were fine).
pub fn load_problems() -> Vec<String> {
    registry()
        .read()
        .map(|r| r.problems.clone())
        .unwrap_or_default()
}

/// The language a pack gives to a file extension (lowercase, no dot).
pub fn extension_language(ext: &str) -> Option<&'static str> {
    registry().read().ok()?.extensions.get(ext).copied()
}

/// The ids of all loaded packs, in the order they were read.
pub fn pack_ids() -> Vec<&'static str> {
    registry()
        .read()
        .map(|r| r.packs.iter().map(|p| p.id).collect())
        .unwrap_or_default()
}

/// The pack with this language id.
pub fn pack(id: &str) -> Option<Pack> {
    registry()
        .read()
        .ok()?
        .packs
        .iter()
        .find(|p| p.id == id)
        .copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    // The registry is process-wide: each test uses ids of its own.
    #[test]
    fn a_pack_adds_a_language_with_extension_server_and_install() {
        let notes = register_text(
            r#"
id = "testgleam"
name = "Gleam"
extensions = ["tgleam"]
line_comment = "//"
[server]
command = "gleam"
args = ["lsp"]
[install]
brew = "brew install gleam"
"#,
        )
        .unwrap();
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(extension_language("tgleam"), Some("testgleam"));
        let p = pack("testgleam").unwrap();
        assert_eq!(p.name, "Gleam");
        assert_eq!(p.server, Some(("gleam", &["lsp"][..])));
        assert_eq!(p.installs, &[("brew", "brew install gleam")]);
        assert_eq!(
            crate::syntax::language_for_path(Path::new("src/main.tgleam")),
            Some("testgleam")
        );
    }

    #[test]
    fn built_in_languages_keep_their_extensions_and_ids_are_unique() {
        let notes =
            register_text("id = \"testrusty\"\nextensions = [\"rs\", \"trusty\"]\n").unwrap();
        assert!(
            notes
                .iter()
                .any(|n| n.contains(".rs belongs to a built-in")),
            "{notes:?}"
        );
        assert_eq!(crate::syntax::language_for_extension("rs"), Some("rust"));
        assert_eq!(extension_language("trusty"), Some("testrusty"));
        assert!(register_text("id = \"testrusty\"\n")
            .unwrap_err()
            .contains("twice"));
    }

    #[test]
    fn hostile_or_broken_packs_are_refused_with_a_reason() {
        for (text, needle) in [
            ("id = \"Bad Id\"\n", "id"),
            ("id = \"ok1\"\nextensions = [\".go\"]\n", "without a dot"),
            (
                "id = \"ok2\"\n[server]\ncommand = \"--evil\"\n",
                "cannot be used",
            ),
            (
                "id = \"ok3\"\n[server]\ncommand = \"a\\u0007b\"\n",
                "cannot be used",
            ),
            (
                "id = \"ok4\"\n[install]\nbrew = \"brew install x; rm -rf ~\"\n",
                "plain words",
            ),
            ("id = \"ok5\"\nsurprise = 1\n", "unknown field"),
            ("id = \"ok6\"\nline_comment = \"a b\"\n", "line_comment"),
            ("not toml at all [", ""),
        ] {
            let err = register_text(text).unwrap_err();
            assert!(err.contains(needle), "{text:?} -> {err}");
        }
        assert!(
            pack("ok1").is_none() && pack("ok4").is_none(),
            "nothing half-registered"
        );
    }

    #[test]
    fn a_folder_of_packs_reports_each_problem_and_skips_big_files() {
        let dir = std::env::temp_dir().join(format!("mahzenterm-packs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("a.toml"),
            "id = \"testdirone\"\nextensions = [\"tdirone\"]\n",
        )
        .unwrap();
        std::fs::write(dir.join("b.toml"), "id = \"BAD\"\n").unwrap();
        std::fs::write(dir.join("c.toml"), "x".repeat(20_000)).unwrap();
        std::fs::write(dir.join("notes.txt"), "ignored").unwrap();
        let (loaded, problems) = load_dir(&dir);
        assert_eq!(loaded, 1);
        assert_eq!(problems.len(), 2, "{problems:?}");
        assert!(problems.iter().any(|p| p.contains("b.toml")));
        assert!(problems.iter().any(|p| p.contains("larger than")));
        assert_eq!(extension_language("tdirone"), Some("testdirone"));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(load_dir(Path::new("/definitely/missing")), (0, Vec::new()));
    }
}
