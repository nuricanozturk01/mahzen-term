//! Language servers that need no configuration: for each language the editor knows, the usual servers in order of
//! preference. The first one found on `PATH` is used when the user has not named one; when none is installed the editor
//! says which to install. Nothing is downloaded or installed here.

use std::path::Path;

use crate::Server;

/// One candidate: program, arguments.
type Candidate = (&'static str, &'static [&'static str]);

/// The known servers for a language, best first, and how to get one.
pub struct Known {
    pub candidates: &'static [Candidate],
    pub install: &'static str,
}

/// The languages with a built-in server entry, for the install list.
pub const KNOWN: &[&str] = &[
    "rust",
    "python",
    "javascript",
    "typescript",
    "go",
    "c",
    "cpp",
    "objc",
    "java",
    "kotlin",
    "scala",
    "csharp",
    "ruby",
    "php",
    "lua",
    "shell",
    "yaml",
    "json",
    "css",
    "scss",
    "markup",
    "toml",
    "zig",
    "swift",
    "dart",
    "elixir",
    "haskell",
    "ocaml",
    "terraform",
    "docker",
    "graphql",
    "markdown",
    "sql",
    "cmake",
    "nix",
    "clojure",
];

/// Whether a Java project under `root` uses Lombok: a build file (`pom.xml`, `build.gradle`, `build.gradle.kts`) in the
/// folder or one or two levels below it mentions it. Reads at most 256 KiB per file.
pub fn project_uses_lombok(root: &Path) -> bool {
    fn mentions(file: &Path) -> bool {
        use std::io::Read;
        let mut buf = Vec::new();
        std::fs::File::open(file)
            .and_then(|f| f.take(256 * 1024).read_to_end(&mut buf))
            .is_ok()
            && String::from_utf8_lossy(&buf)
                .to_lowercase()
                .contains("lombok")
    }
    fn walk(dir: &Path, depth: usize) -> bool {
        for name in ["pom.xml", "build.gradle", "build.gradle.kts"] {
            if mentions(&dir.join(name)) {
                return true;
            }
        }
        if depth == 0 {
            return false;
        }
        let Ok(rd) = std::fs::read_dir(dir) else {
            return false;
        };
        rd.filter_map(Result::ok)
            .filter(|e| e.path().is_dir())
            .filter(|e| {
                let n = e.file_name().to_string_lossy().into_owned();
                !n.starts_with('.')
                    && !matches!(n.as_str(), "node_modules" | "target" | "build" | "src")
            })
            .take(40)
            .any(|e| walk(&e.path(), depth - 1))
    }
    walk(root, 2)
}

/// The newest Lombok jar that Maven or Gradle already downloaded under `home` (`~/.m2`, `~/.gradle`).
pub fn find_lombok_jar(home: &Path) -> Option<std::path::PathBuf> {
    fn version_key(v: &str) -> Vec<u64> {
        v.split(|c: char| !c.is_ascii_digit())
            .filter_map(|p| p.parse().ok())
            .collect()
    }
    let mut best: Option<(Vec<u64>, std::path::PathBuf)> = None;
    let mut consider = |version: &str, jar: std::path::PathBuf| {
        let key = version_key(version);
        if jar.is_file() && best.as_ref().is_none_or(|(k, _)| key > *k) {
            best = Some((key, jar));
        }
    };
    // Maven: ~/.m2/repository/org/projectlombok/lombok/<version>/lombok-<version>.jar
    let maven = home.join(".m2/repository/org/projectlombok/lombok");
    for e in std::fs::read_dir(maven).into_iter().flatten().flatten() {
        let v = e.file_name().to_string_lossy().into_owned();
        consider(&v, e.path().join(format!("lombok-{v}.jar")));
    }
    // Gradle: ~/.gradle/caches/modules-2/files-2.1/org.projectlombok/lombok/<version>/<hash>/lombok-<version>.jar
    let gradle = home.join(".gradle/caches/modules-2/files-2.1/org.projectlombok/lombok");
    for v in std::fs::read_dir(gradle).into_iter().flatten().flatten() {
        let version = v.file_name().to_string_lossy().into_owned();
        for h in std::fs::read_dir(v.path()).into_iter().flatten().flatten() {
            consider(&version, h.path().join(format!("lombok-{version}.jar")));
        }
    }
    best.map(|(_, jar)| jar)
}

/// The server of a language pack (`<config>/languages/*.toml`), built once per language: the lists are leaked,
/// so asking again must not allocate again.
fn pack_known(lang: &str) -> Option<Known> {
    use std::collections::BTreeMap;
    use std::sync::{Mutex, OnceLock};
    type Entry = Option<(&'static [Candidate], &'static str)>;
    static CACHE: OnceLock<Mutex<BTreeMap<String, Entry>>> = OnceLock::new();
    let mut cache = CACHE.get_or_init(Default::default).lock().ok()?;
    let entry = cache.entry(lang.to_owned()).or_insert_with(|| {
        let pack = mahzenterm_core::languages::pack(lang)?;
        let (command, args) = pack.server?;
        let list: &'static [Candidate] = Box::leak(vec![(command, args)].into_boxed_slice());
        let hint: &'static str = pack.installs.first().map_or(
            "install its language server (see the language pack)",
            |(_, line)| line,
        );
        Some((list, hint))
    });
    entry.map(|(candidates, install)| Known {
        candidates,
        install,
    })
}

/// The usual language servers for an editor language name (see `mahzenterm_core::syntax`).
pub fn known(lang: &str) -> Option<Known> {
    let (candidates, install): (&'static [Candidate], &'static str) = match lang {
        "rust" => (
            &[("rust-analyzer", &[])],
            "rustup component add rust-analyzer",
        ),
        "python" => (
            &[
                ("pyright-langserver", &["--stdio"]),
                ("basedpyright-langserver", &["--stdio"]),
                ("pylsp", &[]),
            ],
            "npm i -g pyright   (or: pip install python-lsp-server)",
        ),
        "javascript" | "typescript" => (
            &[("typescript-language-server", &["--stdio"])],
            "npm i -g typescript typescript-language-server",
        ),
        "go" => (
            &[("gopls", &[])],
            "go install golang.org/x/tools/gopls@latest",
        ),
        "c" | "cpp" | "objc" => (
            &[("clangd", &[])],
            "install clangd (apt install clangd, brew install llvm)",
        ),
        "java" => (
            // jdtls keeps one workspace per `-data` folder: sharing it between projects corrupts both, so each project
            // gets its own (placeholders are filled in when the server starts).
            &[("jdtls", &["-data", "{cache}/jdtls/{root_hash}"])],
            "install Eclipse JDT LS (brew install jdtls; it needs a JDK 17 or newer)",
        ),
        "kotlin" => (
            &[("kotlin-language-server", &[])],
            "install kotlin-language-server",
        ),
        "scala" => (&[("metals", &[])], "cs install metals   (Coursier)"),
        "csharp" => (
            &[("csharp-ls", &[]), ("OmniSharp", &["-lsp"])],
            "dotnet tool install -g csharp-ls",
        ),
        "ruby" => (
            &[("ruby-lsp", &[]), ("solargraph", &["stdio"])],
            "gem install ruby-lsp",
        ),
        "php" => (
            &[
                ("intelephense", &["--stdio"]),
                ("phpactor", &["language-server"]),
            ],
            "npm i -g intelephense",
        ),
        "lua" => (
            &[("lua-language-server", &[])],
            "install lua-language-server",
        ),
        "shell" => (
            &[("bash-language-server", &["start"])],
            "npm i -g bash-language-server",
        ),
        "yaml" => (
            &[("yaml-language-server", &["--stdio"])],
            "npm i -g yaml-language-server",
        ),
        "json" => (
            &[("vscode-json-language-server", &["--stdio"])],
            "npm i -g vscode-langservers-extracted",
        ),
        "css" | "scss" => (
            &[("vscode-css-language-server", &["--stdio"])],
            "npm i -g vscode-langservers-extracted",
        ),
        "markup" => (
            &[("vscode-html-language-server", &["--stdio"])],
            "npm i -g vscode-langservers-extracted",
        ),
        "toml" => (
            &[("taplo", &["lsp", "stdio"])],
            "cargo install taplo-cli --features lsp",
        ),
        "zig" => (&[("zls", &[])], "install zls"),
        "swift" => (
            &[("sourcekit-lsp", &[])],
            "install the Swift toolchain (sourcekit-lsp ships with it)",
        ),
        "dart" => (&[("dart", &["language-server"])], "install the Dart SDK"),
        "elixir" => (&[("elixir-ls", &[]), ("lexical", &[])], "install elixir-ls"),
        "haskell" => (
            &[("haskell-language-server-wrapper", &["--lsp"])],
            "ghcup install hls",
        ),
        "ocaml" => (&[("ocamllsp", &[])], "opam install ocaml-lsp-server"),
        "terraform" => (&[("terraform-ls", &["serve"])], "install terraform-ls"),
        "docker" => (
            &[("docker-langserver", &["--stdio"])],
            "npm i -g dockerfile-language-server-nodejs",
        ),
        "graphql" => (
            &[("graphql-lsp", &["server", "-m", "stream"])],
            "npm i -g graphql-language-service-cli",
        ),
        "markdown" => (&[("marksman", &["server"])], "install marksman"),
        "sql" => (
            &[("sqls", &[])],
            "go install github.com/sqls-server/sqls@latest",
        ),
        "cmake" => (
            &[("cmake-language-server", &[])],
            "pip install cmake-language-server",
        ),
        "nix" => (
            &[("nil", &[]), ("nixd", &[])],
            "nix profile install nixpkgs#nil",
        ),
        "clojure" => (&[("clojure-lsp", &[])], "install clojure-lsp"),
        _ => return pack_known(lang),
    };
    Some(Known {
        candidates,
        install,
    })
}

/// Ways to install the usual server of `lang`: (package manager program, the whole command line), best first.
/// Only well-known commands; the app shows the command and asks before running it.
pub fn installs(lang: &str) -> &'static [(&'static str, &'static str)] {
    match lang {
        "rust" => &[("rustup", "rustup component add rust-analyzer")],
        "python" => &[
            ("npm", "npm install -g pyright"),
            ("pipx", "pipx install python-lsp-server"),
        ],
        "javascript" | "typescript" => &[(
            "npm",
            "npm install -g typescript typescript-language-server",
        )],
        "go" => &[("go", "go install golang.org/x/tools/gopls@latest")],
        "c" | "cpp" | "objc" => &[
            ("brew", "brew install llvm"),
            ("apt", "sudo apt install -y clangd"),
            ("pacman", "sudo pacman -S --needed clang"),
            ("winget", "winget install LLVM.LLVM"),
        ],
        "java" => &[("brew", "brew install jdtls")],
        "kotlin" => &[("brew", "brew install kotlin-language-server")],
        "scala" => &[("cs", "cs install metals")],
        "csharp" => &[("dotnet", "dotnet tool install -g csharp-ls")],
        "ruby" => &[("gem", "gem install ruby-lsp")],
        "php" => &[("npm", "npm install -g intelephense")],
        "lua" => &[
            ("brew", "brew install lua-language-server"),
            ("pacman", "sudo pacman -S --needed lua-language-server"),
        ],
        "shell" => &[("npm", "npm install -g bash-language-server")],
        "yaml" => &[("npm", "npm install -g yaml-language-server")],
        "json" | "css" | "scss" | "markup" => {
            &[("npm", "npm install -g vscode-langservers-extracted")]
        }
        "toml" => &[("cargo", "cargo install taplo-cli --features lsp --locked")],
        "zig" => &[
            ("brew", "brew install zls"),
            ("pacman", "sudo pacman -S --needed zls"),
        ],
        "elixir" => &[("brew", "brew install elixir-ls")],
        "haskell" => &[("ghcup", "ghcup install hls")],
        "ocaml" => &[("opam", "opam install ocaml-lsp-server")],
        "docker" => &[("npm", "npm install -g dockerfile-language-server-nodejs")],
        "graphql" => &[("npm", "npm install -g graphql-language-service-cli")],
        "sql" => &[("go", "go install github.com/sqls-server/sqls@latest")],
        "cmake" => &[("pipx", "pipx install cmake-language-server")],
        "terraform" => &[("brew", "brew install hashicorp/tap/terraform-ls")],
        "markdown" => &[("brew", "brew install marksman")],
        _ => mahzenterm_core::languages::pack(lang).map_or(&[], |p| p.installs),
    }
}

/// The install command line to offer for `lang`: the first way whose package manager is on `PATH`.
pub fn install_plan(lang: &str, path_var: Option<&std::ffi::OsStr>) -> Option<&'static str> {
    installs(lang).iter().find_map(|(manager, line)| {
        // `sudo apt ...` needs apt; the manager column names the program that must exist.
        on_path(manager, path_var).map(|_| *line)
    })
}

/// Full path of `program` when it is on `PATH` (or is an existing absolute path).
pub fn on_path(program: &str, path_var: Option<&std::ffi::OsStr>) -> Option<std::path::PathBuf> {
    if Path::new(program).is_absolute() {
        return Path::new(program).is_file().then(|| program.into());
    }
    let dirs = std::env::split_paths(path_var?);
    for d in dirs {
        for ext in ["", ".exe", ".cmd", ".bat"] {
            let p = d.join(format!("{program}{ext}"));
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

/// The first installed server for `lang`.
pub fn detect(lang: &str, path_var: Option<&std::ffi::OsStr>) -> Option<Server> {
    known(lang)?.candidates.iter().find_map(|(program, args)| {
        on_path(program, path_var).map(|_| Server {
            command: (*program).to_owned(),
            args: args.iter().map(|a| (*a).to_owned()).collect(),
        })
    })
}

/// What a language server calls the language (`languageId` in `textDocument/didOpen`).
pub fn language_id(lang: &str, path: &Path) -> String {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match (lang, ext.as_str()) {
        ("typescript", "tsx") => "typescriptreact".into(),
        ("javascript", "jsx") => "javascriptreact".into(),
        ("markup", "xml" | "svg") => "xml".into(),
        ("markup", "vue") => "vue".into(),
        ("markup", "svelte") => "svelte".into(),
        ("markup", _) => "html".into(),
        ("shell", _) => "shellscript".into(),
        ("docker", _) => "dockerfile".into(),
        ("make", _) => "makefile".into(),
        ("terraform", _) => "terraform".into(),
        (l, _) => l.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn lombok_is_found_in_the_build_file_and_the_newest_downloaded_jar_is_chosen() {
        let d = std::env::temp_dir().join(format!("mz-lombok-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        // A project whose backend (one level down) uses Lombok; the root build file does not mention it.
        std::fs::create_dir_all(d.join("proj/backend")).unwrap();
        std::fs::write(d.join("proj/pom.xml"), "<project/>").unwrap();
        assert!(!project_uses_lombok(&d.join("proj")));
        std::fs::write(
            d.join("proj/backend/pom.xml"),
            "<dependency><artifactId>lombok</artifactId></dependency>",
        )
        .unwrap();
        assert!(project_uses_lombok(&d.join("proj")));
        std::fs::create_dir_all(d.join("proj/node_modules/x")).unwrap();
        assert!(!project_uses_lombok(&d.join("nothing-here")));
        // Jars: 1.18.9 and 1.18.30 in Maven's folder, 1.18.4 in Gradle's: the highest version wins ("9" < "30").
        for (v, sub) in [("1.18.9", ""), ("1.18.30", ""), ("1.18.4", "h")] {
            let dir = if sub.is_empty() {
                d.join(format!("home/.m2/repository/org/projectlombok/lombok/{v}"))
            } else {
                d.join(format!(
                    "home/.gradle/caches/modules-2/files-2.1/org.projectlombok/lombok/{v}/{sub}"
                ))
            };
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(format!("lombok-{v}.jar")), "").unwrap();
        }
        let jar = find_lombok_jar(&d.join("home")).unwrap();
        assert!(jar.ends_with("lombok-1.18.30.jar"), "{}", jar.display());
        assert_eq!(find_lombok_jar(&d.join("empty-home")), None);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_list_of_known_languages_matches_the_table() {
        for l in KNOWN {
            assert!(known(l).is_some(), "{l} is listed but unknown");
        }
        assert!(KNOWN.len() >= 30, "{}", KNOWN.len());
    }

    #[test]
    fn a_language_pack_brings_its_own_server_and_install_line() {
        mahzenterm_core::languages::register_text(
            "id = \"testlsppack\"\nextensions = [\"tlsppack\"]\n[server]\ncommand = \"packls\"\nargs = [\"--stdio\"]\n[install]\nnpm = \"npm install -g packls\"\n",
        )
        .unwrap();
        let k = known("testlsppack").expect("the pack has a server");
        assert_eq!(k.candidates, &[("packls", &["--stdio"][..])]);
        assert_eq!(k.install, "npm install -g packls");
        assert_eq!(installs("testlsppack"), &[("npm", "npm install -g packls")]);
        assert!(known("testlsppack").is_some(), "asking twice works");
        assert!(known("not-a-language").is_none());
    }

    #[test]
    fn install_commands_are_plain_words_for_known_languages_only() {
        let langs = [
            "rust",
            "python",
            "javascript",
            "typescript",
            "go",
            "c",
            "cpp",
            "java",
            "kotlin",
            "scala",
            "csharp",
            "ruby",
            "php",
            "lua",
            "shell",
            "yaml",
            "json",
            "css",
            "markup",
            "toml",
            "zig",
            "elixir",
            "haskell",
            "ocaml",
            "docker",
            "graphql",
            "sql",
            "cmake",
            "terraform",
            "markdown",
        ];
        for lang in langs {
            let plans = installs(lang);
            assert!(!plans.is_empty(), "{lang} has no install command");
            assert!(
                known(lang).is_some(),
                "{lang} installs a server nobody starts"
            );
            for (manager, line) in plans {
                // The command is shown to the user and run by a shell: no quoting or shell syntax may hide in it.
                assert!(
                    line.chars()
                        .all(|c| c.is_ascii_alphanumeric() || " -_./@:=".contains(c)),
                    "{line}"
                );
                assert!(
                    line.contains(manager) || line.starts_with("sudo "),
                    "{line}"
                );
            }
        }
        assert!(installs("brainfuck").is_empty());
    }

    #[test]
    fn the_install_plan_needs_the_package_manager_to_exist() {
        let dir = std::env::temp_dir().join(format!("mahzenterm-pm-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(install_plan("rust", Some(dir.as_os_str())), None);
        std::fs::write(dir.join("rustup"), "").unwrap();
        assert_eq!(
            install_plan("rust", Some(dir.as_os_str())),
            Some("rustup component add rust-analyzer")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    use super::*;

    const LANGS: &[&str] = &[
        "rust",
        "python",
        "javascript",
        "typescript",
        "go",
        "c",
        "cpp",
        "objc",
        "java",
        "kotlin",
        "scala",
        "csharp",
        "ruby",
        "php",
        "lua",
        "shell",
        "yaml",
        "json",
        "css",
        "scss",
        "markup",
        "toml",
        "zig",
        "swift",
        "dart",
        "elixir",
        "haskell",
        "ocaml",
        "terraform",
        "docker",
        "graphql",
        "markdown",
        "sql",
        "cmake",
        "nix",
        "clojure",
    ];

    #[test]
    fn every_known_language_has_usable_servers_and_an_install_hint() {
        for lang in LANGS {
            let k = known(lang).unwrap_or_else(|| panic!("{lang}"));
            assert!(!k.candidates.is_empty() && !k.install.is_empty(), "{lang}");
            for (program, _) in k.candidates {
                let s = Server {
                    command: (*program).to_owned(),
                    args: vec![],
                };
                assert!(s.usable(), "{program}");
            }
        }
        assert!(known("brainfuck").is_none());
    }

    #[test]
    fn the_first_installed_server_wins_and_nothing_is_invented() {
        let dir = std::env::temp_dir().join(format!("mz-lsp-path-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("pylsp"), "").unwrap();
        let path = std::env::join_paths([&dir]).unwrap();
        // Python prefers pyright, but only pylsp is installed.
        let s = detect("python", Some(&path)).unwrap();
        assert_eq!((s.command.as_str(), s.args.len()), ("pylsp", 0));
        std::fs::write(dir.join("pyright-langserver"), "").unwrap();
        assert_eq!(
            detect("python", Some(&path)).unwrap().command,
            "pyright-langserver"
        );
        assert_eq!(detect("python", Some(&path)).unwrap().args, ["--stdio"]);
        assert!(
            detect("rust", Some(&path)).is_none(),
            "rust-analyzer is not there"
        );
        assert!(detect("rust", None).is_none());
        assert!(detect("brainfuck", Some(&path)).is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn language_ids_follow_what_servers_expect() {
        let id = |l, f: &str| language_id(l, Path::new(f));
        assert_eq!(id("typescript", "a.tsx"), "typescriptreact");
        assert_eq!(id("typescript", "a.ts"), "typescript");
        assert_eq!(id("javascript", "a.jsx"), "javascriptreact");
        assert_eq!(id("markup", "a.html"), "html");
        assert_eq!(id("markup", "a.svg"), "xml");
        assert_eq!(id("shell", "a.sh"), "shellscript");
        assert_eq!(id("docker", "Dockerfile"), "dockerfile");
        assert_eq!(id("rust", "a.rs"), "rust");
    }
}
