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
            &[("jdtls", &[])],
            "install Eclipse JDT LS (brew install jdtls)",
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
        _ => return None,
    };
    Some(Known {
        candidates,
        install,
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
