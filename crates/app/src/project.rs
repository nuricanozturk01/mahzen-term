//! Projects: a folder is a project when it holds a recognisable marker (`Cargo.toml`, `package.json`, `.git` ...).
//! This module only looks at files: which kind of project a folder is, which projects live under a folder, and which
//! commands "Run" can offer. Pure and tested; the shell decides what to do with the answers.

use std::path::{Path, PathBuf};

/// A folder the user works in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    pub root: PathBuf,
    pub name: String,
    /// Kinds found from the markers, e.g. `["Rust", "Git"]`.
    pub kinds: Vec<&'static str>,
}

/// File names that make a folder a project, and what they say about it.
const MARKERS: &[(&str, &str)] = &[
    ("Cargo.toml", "Rust"),
    ("package.json", "Node"),
    ("deno.json", "Deno"),
    ("go.mod", "Go"),
    ("pom.xml", "Maven"),
    ("build.gradle", "Gradle"),
    ("build.gradle.kts", "Gradle"),
    ("pyproject.toml", "Python"),
    ("requirements.txt", "Python"),
    ("setup.py", "Python"),
    ("Pipfile", "Python"),
    ("Gemfile", "Ruby"),
    ("composer.json", "PHP"),
    ("pubspec.yaml", "Dart"),
    ("Package.swift", "Swift"),
    ("mix.exs", "Elixir"),
    ("CMakeLists.txt", "CMake"),
    ("Makefile", "Make"),
    ("build.zig", "Zig"),
    ("main.tf", "Terraform"),
    (".git", "Git"),
];

impl Project {
    /// Describe the folder `root` (it need not hold any marker).
    pub fn at(root: &Path) -> Self {
        let mut kinds: Vec<&'static str> = Vec::new();
        for (file, kind) in MARKERS {
            if root.join(file).exists() && !kinds.contains(kind) {
                kinds.push(kind);
            }
        }
        // A .NET solution or project has a name, not a fixed file.
        if std::fs::read_dir(root).is_ok_and(|d| {
            d.flatten().any(|e| {
                e.path()
                    .extension()
                    .is_some_and(|x| x == "sln" || x == "csproj" || x == "fsproj")
            })
        }) {
            kinds.push(".NET");
        }
        let name = root.file_name().map_or_else(
            || root.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        Self {
            root: root.to_path_buf(),
            name,
            kinds,
        }
    }

    /// Whether the folder has any marker.
    pub fn is_project(&self) -> bool {
        !self.kinds.is_empty()
    }

    /// `Rust, Git`.
    pub fn kinds_label(&self) -> String {
        self.kinds.join(", ")
    }
}

/// The project folder holding `file` or `dir`: the nearest ancestor with a language marker, else with a `.git`, else
/// the folder itself.
pub fn root_of(path: &Path) -> PathBuf {
    let start = if path.is_dir() {
        Some(path)
    } else {
        path.parent()
    };
    let Some(start) = start else {
        return path.to_path_buf();
    };
    let lang_marker = |d: &Path| {
        MARKERS
            .iter()
            .any(|(f, _)| *f != ".git" && *f != "Makefile" && d.join(f).exists())
    };
    // The outermost folder with a language marker below the nearest `.git` would split a workspace into crates; the
    // repository root is what people mean, so a `.git` ancestor wins, then the nearest marker.
    start
        .ancestors()
        .find(|a| a.join(".git").exists())
        .or_else(|| start.ancestors().find(|a| lang_marker(a)))
        .unwrap_or(start)
        .to_path_buf()
}

/// Folders below `base` that look like projects (at most `limit`, at most `depth` levels down). Hidden folders and
/// dependency or build folders are not entered; a project's own subfolders are not searched.
pub fn scan(base: &Path, depth: usize, limit: usize) -> Vec<PathBuf> {
    const SKIP: &[&str] = &[
        "node_modules",
        "target",
        "vendor",
        "build",
        "dist",
        "venv",
        ".venv",
        "__pycache__",
        "Library",
        "AppData",
        "Applications",
        "snap",
    ];
    let mut out = Vec::new();
    let mut stack = vec![(base.to_path_buf(), 0usize)];
    while let Some((dir, level)) = stack.pop() {
        if out.len() >= limit {
            break;
        }
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut subs = Vec::new();
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.')
                || SKIP.contains(&name.as_str())
                || !e.file_type().is_ok_and(|t| t.is_dir())
            {
                continue;
            }
            subs.push(e.path());
        }
        subs.sort();
        for sub in subs.into_iter().rev() {
            if Project::at(&sub).is_project() {
                out.push(sub);
            } else if level + 1 < depth {
                stack.push((sub, level + 1));
            }
        }
    }
    out.sort();
    out.truncate(limit);
    out
}

/// One thing "Run" can start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunCommand {
    pub title: String,
    pub program: String,
    pub args: Vec<String>,
    pub cwd: PathBuf,
}

impl RunCommand {
    fn new(title: &str, program: &str, args: &[&str], cwd: &Path) -> Self {
        Self {
            title: title.to_owned(),
            program: program.to_owned(),
            args: args.iter().map(|a| (*a).to_owned()).collect(),
            cwd: cwd.to_path_buf(),
        }
    }

    /// The command as typed in a shell.
    pub fn line(&self) -> String {
        std::iter::once(self.program.as_str())
            .chain(self.args.iter().map(String::as_str))
            .map(shell_quote)
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// Quote one word for a POSIX shell, only when needed.
pub fn shell_quote(word: &str) -> String {
    if !word.is_empty()
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./=:@%+,".contains(c))
    {
        word.to_owned()
    } else {
        format!("'{}'", word.replace('\'', "'\\''"))
    }
}

/// `script` names of a `package.json`, in file order (a small hand reader: the format is plain JSON).
fn npm_scripts(root: &Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(root.join("package.json")) else {
        return Vec::new();
    };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else {
        return Vec::new();
    };
    v.get("scripts")
        .and_then(|s| s.as_object())
        .map(|o| o.keys().cloned().collect())
        .unwrap_or_default()
}

/// Makefile targets (`name:` at the start of a line, not special, not patterns).
fn make_targets(root: &Path) -> Vec<String> {
    let text = ["Makefile", "makefile", "GNUmakefile"]
        .iter()
        .find_map(|n| std::fs::read_to_string(root.join(n)).ok())
        .unwrap_or_default();
    let mut out: Vec<String> = Vec::new();
    for l in text.lines() {
        let Some((t, rest)) = l.split_once(':') else {
            continue;
        };
        let ok = !t.is_empty()
            && !t.starts_with(['.', '\t', ' ', '#', '$'])
            && t.chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_".contains(c))
            && !rest.starts_with('=');
        if ok && !out.iter().any(|x| x == t) {
            out.push(t.to_owned());
        }
    }
    out
}

/// What "Run" offers for the project at `root`, with `file` (the file being edited) first when it can run by itself.
pub fn run_commands(root: &Path, file: Option<&Path>) -> Vec<RunCommand> {
    let mut out: Vec<RunCommand> = Vec::new();
    let has = |f: &str| root.join(f).exists();
    // The current file.
    if let Some(f) = file.filter(|f| f.is_file()) {
        let name = f
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let rel = f
            .strip_prefix(root)
            .unwrap_or(f)
            .to_string_lossy()
            .into_owned();
        let ext = f
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let cwd = root;
        let one = |out: &mut Vec<RunCommand>, program: &str, args: Vec<&str>| {
            out.push(RunCommand::new(
                &format!("{program} {name}"),
                program,
                &args,
                cwd,
            ));
        };
        match ext.as_str() {
            "py" => one(
                &mut out,
                if cfg!(windows) { "python" } else { "python3" },
                vec![&rel],
            ),
            "js" | "mjs" | "cjs" => one(&mut out, "node", vec![&rel]),
            "ts" | "tsx" | "mts" => {
                if has("deno.json") {
                    out.push(RunCommand::new(
                        &format!("deno run {name}"),
                        "deno",
                        &["run", "-A", &rel],
                        cwd,
                    ));
                } else {
                    out.push(RunCommand::new(
                        &format!("tsx {name}"),
                        "npx",
                        &["tsx", &rel],
                        cwd,
                    ));
                }
            }
            "go" => out.push(RunCommand::new(
                &format!("go run {name}"),
                "go",
                &["run", &rel],
                cwd,
            )),
            "rb" => one(&mut out, "ruby", vec![&rel]),
            "php" => one(&mut out, "php", vec![&rel]),
            "pl" => one(&mut out, "perl", vec![&rel]),
            "lua" => one(&mut out, "lua", vec![&rel]),
            "sh" | "bash" => out.push(RunCommand::new(
                &format!("bash {name}"),
                "bash",
                &[&rel],
                cwd,
            )),
            "ps1" => out.push(RunCommand::new(
                &format!("pwsh {name}"),
                "pwsh",
                &["-File", &rel],
                cwd,
            )),
            "dart" => out.push(RunCommand::new(
                &format!("dart run {name}"),
                "dart",
                &["run", &rel],
                cwd,
            )),
            "jl" => one(&mut out, "julia", vec![&rel]),
            "r" => out.push(RunCommand::new(
                &format!("Rscript {name}"),
                "Rscript",
                &[&rel],
                cwd,
            )),
            "exs" => out.push(RunCommand::new(
                &format!("elixir {name}"),
                "elixir",
                &[&rel],
                cwd,
            )),
            "java" => out.push(RunCommand::new(
                &format!("java {name}"),
                "java",
                &[&rel],
                cwd,
            )),
            _ => {}
        }
    }
    let file_entries = out.len();
    if has("Cargo.toml") {
        out.push(RunCommand::new("cargo run", "cargo", &["run"], root));
        out.push(RunCommand::new("cargo test", "cargo", &["test"], root));
        out.push(RunCommand::new("cargo build", "cargo", &["build"], root));
        out.push(RunCommand::new(
            "cargo clippy",
            "cargo",
            &["clippy", "--all-targets"],
            root,
        ));
    }
    if has("package.json") {
        let runner = if has("pnpm-lock.yaml") {
            "pnpm"
        } else if has("yarn.lock") {
            "yarn"
        } else if has("bun.lockb") || has("bun.lock") {
            "bun"
        } else {
            "npm"
        };
        let mut scripts = npm_scripts(root);
        // The usual entry points first.
        scripts.sort_by_key(|s| match s.as_str() {
            "dev" => 0,
            "start" => 1,
            "serve" => 2,
            "test" => 3,
            "build" => 4,
            "lint" => 5,
            _ => 9,
        });
        for s in scripts.iter().take(8) {
            out.push(RunCommand::new(
                &format!("{runner} run {s}"),
                runner,
                &["run", s],
                root,
            ));
        }
    }
    if has("go.mod") {
        out.push(RunCommand::new("go run .", "go", &["run", "."], root));
        out.push(RunCommand::new(
            "go test ./...",
            "go",
            &["test", "./..."],
            root,
        ));
        out.push(RunCommand::new(
            "go build ./...",
            "go",
            &["build", "./..."],
            root,
        ));
    }
    if has("pom.xml") {
        out.push(RunCommand::new("mvn test", "mvn", &["test"], root));
        out.push(RunCommand::new("mvn package", "mvn", &["package"], root));
    }
    if has("build.gradle") || has("build.gradle.kts") {
        let g = if has("gradlew") {
            "./gradlew"
        } else {
            "gradle"
        };
        out.push(RunCommand::new("gradle run", g, &["run"], root));
        out.push(RunCommand::new("gradle test", g, &["test"], root));
        out.push(RunCommand::new("gradle build", g, &["build"], root));
    }
    if has("pyproject.toml") || has("requirements.txt") || has("setup.py") || has("pytest.ini") {
        if root.join("tests").is_dir() || has("pytest.ini") || root.join("test").is_dir() {
            out.push(RunCommand::new("pytest", "pytest", &[], root));
        }
        if has("manage.py") {
            out.push(RunCommand::new(
                "manage.py runserver",
                if cfg!(windows) { "python" } else { "python3" },
                &["manage.py", "runserver"],
                root,
            ));
        }
    }
    if has("Gemfile") {
        out.push(RunCommand::new(
            "bundle exec rake",
            "bundle",
            &["exec", "rake"],
            root,
        ));
    }
    if has("composer.json") {
        out.push(RunCommand::new(
            "composer test",
            "composer",
            &["test"],
            root,
        ));
    }
    if has("pubspec.yaml") {
        out.push(RunCommand::new("dart run", "dart", &["run"], root));
        out.push(RunCommand::new("dart test", "dart", &["test"], root));
    }
    if has("Package.swift") {
        out.push(RunCommand::new("swift run", "swift", &["run"], root));
        out.push(RunCommand::new("swift test", "swift", &["test"], root));
    }
    if has("mix.exs") {
        out.push(RunCommand::new("mix test", "mix", &["test"], root));
    }
    if has("build.zig") {
        out.push(RunCommand::new(
            "zig build run",
            "zig",
            &["build", "run"],
            root,
        ));
        out.push(RunCommand::new(
            "zig build test",
            "zig",
            &["build", "test"],
            root,
        ));
    }
    for t in make_targets(root).into_iter().take(8) {
        out.push(RunCommand::new(&format!("make {t}"), "make", &[&t], root));
    }
    if has("deno.json") {
        out.push(RunCommand::new("deno task", "deno", &["task"], root));
    }
    framework_commands(root, &mut out, file_entries);
    // No two entries with the same title.
    let mut seen = std::collections::HashSet::new();
    out.retain(|c| seen.insert(c.title.clone()));
    out
}

/// The start of a text file (at most 64 KiB), lowercased; empty when it cannot be read.
fn head_lower(path: &Path) -> String {
    use std::io::Read;
    let mut buf = Vec::new();
    if let Ok(f) = std::fs::File::open(path) {
        let _ = f.take(64 * 1024).read_to_end(&mut buf);
    }
    String::from_utf8_lossy(&buf).to_lowercase()
}

/// Commands that belong to a framework, found by what the project files mention. Put in front of the generic ones
/// (a Spring project wants `spring-boot:run` before `mvn test`).
fn framework_commands(root: &Path, out: &mut Vec<RunCommand>, file_entries: usize) {
    let has = |f: &str| root.join(f).exists();
    let mut first: Vec<RunCommand> = Vec::new();
    let mut add = |title: &str, program: &str, args: &[&str]| {
        first.push(RunCommand::new(title, program, args, root));
    };
    // Spring Boot (Maven or Gradle), with the project's own wrapper when it has one.
    if has("pom.xml") && head_lower(&root.join("pom.xml")).contains("spring-boot") {
        let mvn = if has("mvnw") && !cfg!(windows) {
            "./mvnw"
        } else {
            "mvn"
        };
        add("spring-boot:run", mvn, &["spring-boot:run"]);
    }
    for gradle_file in ["build.gradle", "build.gradle.kts"] {
        if has(gradle_file) {
            let text = head_lower(&root.join(gradle_file));
            let g = if has("gradlew") && !cfg!(windows) {
                "./gradlew"
            } else {
                "gradle"
            };
            if text.contains("org.springframework.boot") {
                add("gradle bootRun", g, &["bootRun"]);
            }
            if text.contains("com.android.") {
                add("gradle assembleDebug", g, &["assembleDebug"]);
            }
        }
    }
    // Django, Flask (FastAPI needs the module name, which cannot be guessed).
    if has("manage.py") {
        let py = if cfg!(windows) { "python" } else { "python3" };
        add("manage.py test", py, &["manage.py", "test"]);
        add("manage.py migrate", py, &["manage.py", "migrate"]);
    }
    let py_deps = ["requirements.txt", "pyproject.toml"]
        .iter()
        .map(|f| head_lower(&root.join(f)))
        .collect::<String>();
    if py_deps.contains("flask") && !has("manage.py") {
        add("flask run", "flask", &["run"]);
    }
    // Rails, Laravel, .NET, Flutter, Docker Compose.
    if has("bin/rails") {
        add("rails server", "bin/rails", &["server"]);
        add("rails test", "bin/rails", &["test"]);
    }
    if has("artisan") {
        add("php artisan serve", "php", &["artisan", "serve"]);
        add("php artisan test", "php", &["artisan", "test"]);
    }
    let dotnet = std::fs::read_dir(root)
        .map(|rd| {
            rd.filter_map(Result::ok).any(|e| {
                let n = e.file_name().to_string_lossy().to_lowercase();
                n.ends_with(".csproj") || n.ends_with(".sln") || n.ends_with(".fsproj")
            })
        })
        .unwrap_or(false);
    if dotnet {
        add("dotnet run", "dotnet", &["run"]);
        add("dotnet test", "dotnet", &["test"]);
        add("dotnet build", "dotnet", &["build"]);
    }
    if has("pubspec.yaml") && head_lower(&root.join("pubspec.yaml")).contains("flutter:") {
        add("flutter run", "flutter", &["run"]);
        add("flutter test", "flutter", &["test"]);
    }
    for compose in [
        "compose.yaml",
        "compose.yml",
        "docker-compose.yml",
        "docker-compose.yaml",
    ] {
        if has(compose) {
            add("docker compose up", "docker", &["compose", "up"]);
            add("docker compose down", "docker", &["compose", "down"]);
            break;
        }
    }
    // Framework entries go before the generic ones, but after the file being edited.
    for (i, c) in first.into_iter().enumerate() {
        out.insert(file_entries + i, c);
    }
}

/// The program and arguments that run `cmd` in a terminal pane and keep the pane open until Enter, so the output can
/// still be read when the command is done.
pub fn in_terminal(cmd: &RunCommand) -> (String, Vec<String>) {
    if cfg!(windows) {
        let line = std::iter::once(cmd.program.clone())
            .chain(cmd.args.iter().cloned())
            .collect::<Vec<_>>()
            .join(" ");
        return (
            "cmd".to_owned(),
            vec![
                "/C".into(),
                format!("{line} & echo. & echo [finished] & pause"),
            ],
        );
    }
    let script = format!(
        "{}; code=$?; echo; echo \"[exit $code] press Enter to close\"; read _",
        cmd.line()
    );
    ("/bin/sh".to_owned(), vec!["-c".into(), script])
}

#[cfg(test)]
mod tests {
    #[test]
    fn frameworks_are_recognised_by_what_the_project_files_say_and_come_first() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        std::fs::write(
            r.join("pom.xml"),
            "<project><parent>spring-boot-starter-parent</parent></project>",
        )
        .unwrap();
        std::fs::write(r.join("mvnw"), "").unwrap();
        std::fs::write(r.join("manage.py"), "").unwrap();
        std::fs::write(r.join("artisan"), "").unwrap();
        std::fs::write(r.join("App.csproj"), "").unwrap();
        std::fs::write(r.join("compose.yaml"), "services: {}\n").unwrap();
        std::fs::write(
            r.join("pubspec.yaml"),
            "dependencies:\n  flutter:\n    sdk: flutter\n",
        )
        .unwrap();
        let cmds = run_commands(r, None);
        let titles: Vec<&str> = cmds.iter().map(|c| c.title.as_str()).collect();
        for t in [
            "spring-boot:run",
            "manage.py test",
            "php artisan serve",
            "dotnet run",
            "docker compose up",
            "flutter run",
            "mvn test",
        ] {
            assert!(titles.contains(&t), "{t} missing in {titles:?}");
        }
        let spring = cmds
            .iter()
            .position(|c| c.title == "spring-boot:run")
            .unwrap();
        let generic = cmds.iter().position(|c| c.title == "mvn test").unwrap();
        assert!(
            spring < generic,
            "the framework command comes before the generic one"
        );
        if !cfg!(windows) {
            assert_eq!(
                cmds[spring].program, "./mvnw",
                "the project's own wrapper is used"
            );
        }
        // A plain Maven project has no Spring command, and a missing file reads as empty.
        let plain = tempfile::tempdir().unwrap();
        std::fs::write(plain.path().join("pom.xml"), "<project/>").unwrap();
        assert!(!run_commands(plain.path(), None)
            .iter()
            .any(|c| c.title == "spring-boot:run"));
    }

    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("mz-proj-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn markers_tell_the_kind_of_project() {
        let d = tmp("kinds");
        std::fs::write(d.join("Cargo.toml"), "").unwrap();
        std::fs::write(d.join("package.json"), "{}").unwrap();
        std::fs::create_dir(d.join(".git")).unwrap();
        std::fs::write(d.join("App.csproj"), "").unwrap();
        let p = Project::at(&d);
        assert_eq!(p.kinds, ["Rust", "Node", "Git", ".NET"]);
        assert!(p.is_project());
        assert_eq!(p.kinds_label(), "Rust, Node, Git, .NET");
        assert_eq!(p.name, d.file_name().unwrap().to_string_lossy());
        let empty = tmp("empty");
        assert!(!Project::at(&empty).is_project());
        std::fs::remove_dir_all(&d).unwrap();
        std::fs::remove_dir_all(&empty).unwrap();
    }

    #[test]
    fn the_root_is_the_repository_else_the_nearest_marker() {
        let d = tmp("root");
        std::fs::create_dir_all(d.join("repo/.git")).unwrap();
        std::fs::create_dir_all(d.join("repo/crates/a/src")).unwrap();
        std::fs::write(d.join("repo/crates/a/Cargo.toml"), "").unwrap();
        std::fs::write(d.join("repo/crates/a/src/lib.rs"), "").unwrap();
        // The repository root wins over the crate inside it.
        assert_eq!(root_of(&d.join("repo/crates/a/src/lib.rs")), d.join("repo"));
        std::fs::create_dir_all(d.join("loose/src")).unwrap();
        std::fs::write(d.join("loose/package.json"), "{}").unwrap();
        assert_eq!(root_of(&d.join("loose/src/x.ts")), d.join("loose"));
        // No marker at all: the folder of the file.
        std::fs::create_dir_all(d.join("plain")).unwrap();
        assert_eq!(root_of(&d.join("plain")), d.join("plain"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn scanning_finds_projects_without_entering_them_or_dependency_folders() {
        let d = tmp("scan");
        for p in [
            "a/proj1",
            "a/b/proj2",
            "work/proj3",
            "node_modules/x",
            ".hidden/y",
            "proj4",
        ] {
            std::fs::create_dir_all(d.join(p)).unwrap();
        }
        for p in [
            "a/proj1",
            "a/b/proj2",
            "work/proj3",
            "node_modules/x",
            ".hidden/y",
            "proj4",
        ] {
            std::fs::write(d.join(p).join("package.json"), "{}").unwrap();
        }
        // A project's own subfolders are not searched.
        std::fs::create_dir_all(d.join("proj4/inner")).unwrap();
        std::fs::write(d.join("proj4/inner/Cargo.toml"), "").unwrap();
        let found = scan(&d, 3, 100);
        let names: Vec<String> = found
            .iter()
            // Windows writes `a\\b`: compare with one separator.
            .map(|p| {
                p.strip_prefix(&d)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect();
        assert_eq!(names, ["a/b/proj2", "a/proj1", "proj4", "work/proj3"]);
        assert_eq!(scan(&d, 1, 100).len(), 1, "depth 1 sees only proj4");
        assert_eq!(scan(&d, 3, 2).len(), 2, "the limit holds");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn run_offers_what_the_project_and_the_file_can_do() {
        let d = tmp("run");
        std::fs::write(d.join("Cargo.toml"), "").unwrap();
        std::fs::write(
            d.join("package.json"),
            r#"{"scripts":{"lint":"x","build":"x","dev":"vite","weird":"y"}}"#,
        )
        .unwrap();
        std::fs::write(d.join("pnpm-lock.yaml"), "").unwrap();
        std::fs::write(
            d.join("Makefile"),
            ".PHONY: all\nall: build\nbuild:\n\tcc\nVAR := 1\ntest-all:\n\tx\n%.o: %.c\n",
        )
        .unwrap();
        std::fs::write(d.join("tool.py"), "").unwrap();
        let cmds = run_commands(&d, Some(&d.join("tool.py")));
        let titles: Vec<&str> = cmds.iter().map(|c| c.title.as_str()).collect();
        let python = if cfg!(windows) { "python" } else { "python3" };
        assert_eq!(
            titles[0],
            format!("{python} tool.py"),
            "the open file first"
        );
        assert!(titles.contains(&"cargo run") && titles.contains(&"cargo test"));
        assert!(titles.contains(&"pnpm run dev") && titles.contains(&"pnpm run build"));
        let dev = titles.iter().position(|t| *t == "pnpm run dev").unwrap();
        let lint = titles.iter().position(|t| *t == "pnpm run lint").unwrap();
        assert!(dev < lint, "dev before lint");
        assert!(
            titles.contains(&"make all")
                && titles.contains(&"make build")
                && titles.contains(&"make test-all")
        );
        assert!(!titles
            .iter()
            .any(|t| t.contains("%") || t.contains("VAR") || t.contains(".PHONY")));
        // No duplicates, and an empty folder offers nothing.
        let mut sorted = titles.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), titles.len());
        assert!(run_commands(&tmp("none"), None).is_empty());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn commands_are_quoted_for_the_shell_and_wrapped_so_the_output_stays() {
        let c = RunCommand::new(
            "t",
            "echo",
            &["a b", "it's", "plain-arg", ""],
            Path::new("."),
        );
        assert_eq!(c.line(), "echo 'a b' 'it'\\''s' plain-arg ''");
        assert_eq!(shell_quote("x;rm -rf /"), "'x;rm -rf /'");
        let (program, args) = in_terminal(&c);
        if !cfg!(windows) {
            assert_eq!(program, "/bin/sh");
            assert!(args[1].starts_with("echo 'a b'") && args[1].contains("press Enter to close"));
        }
    }
}
