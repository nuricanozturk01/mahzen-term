//! A small, dependency-free source highlighter shared by the file viewer (`tf cat`) and the built-in editor.
//!
//! It knows enough about common languages to colour keywords, strings, numbers, comments and type names, one line at a
//! time (the only state carried between lines is "inside a block comment"). It never loses or adds text: the pieces of a
//! line, joined, are the line. Colours are the caller's business: a [`Token`] is only a class.

/// What a piece of source text is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Token {
    Plain,
    Keyword,
    String,
    Number,
    Comment,
    Type,
    /// A name that is being called or declared as a function: `name(`.
    Function,
    /// `#[derive(..)]`, `@Override`, `@decorator`.
    Attribute,
    /// `MAX_SIZE`, `PI`: names in capitals.
    Constant,
}

/// Language name for a file extension, if the highlighter knows it.
pub fn language_for_extension(ext: &str) -> Option<&'static str> {
    builtin_language_for_extension(ext).or_else(|| crate::languages::extension_language(ext))
}

/// The built-in language of an extension (language packs are not consulted).
pub fn builtin_language_for_extension(ext: &str) -> Option<&'static str> {
    Some(match ext {
        "rs" => "rust",
        "py" | "pyi" | "pyw" => "python",
        "js" | "mjs" | "cjs" | "jsx" => "javascript",
        "ts" | "tsx" | "mts" | "cts" => "typescript",
        "vue" | "svelte" | "astro" => "markup",
        "go" => "go",
        "c" | "h" => "c",
        "cc" | "cpp" | "cxx" | "hpp" | "hh" | "hxx" | "ino" => "cpp",
        "m" | "mm" => "objc",
        "java" => "java",
        "kt" | "kts" => "kotlin",
        "scala" | "sc" => "scala",
        "groovy" | "gradle" => "groovy",
        "cs" => "csharp",
        "swift" => "swift",
        "dart" => "dart",
        "php" => "php",
        "zig" => "zig",
        "ex" | "exs" => "elixir",
        "erl" | "hrl" => "erlang",
        "hs" => "haskell",
        "ml" | "mli" => "ocaml",
        "fs" | "fsx" => "fsharp",
        "clj" | "cljs" | "cljc" => "clojure",
        "jl" => "julia",
        "r" => "r",
        "pl" | "pm" => "perl",
        "ps1" | "psm1" => "powershell",
        "sh" | "bash" | "zsh" | "fish" => "shell",
        "mk" => "make",
        "cmake" => "cmake",
        "nix" => "nix",
        "toml" => "toml",
        "yaml" | "yml" => "yaml",
        "json" | "jsonc" | "json5" => "json",
        "ini" | "cfg" | "conf" | "properties" | "env" => "ini",
        "sql" => "sql",
        "proto" => "proto",
        "graphql" | "gql" => "graphql",
        "tf" | "tfvars" | "hcl" => "terraform",
        "html" | "htm" | "xml" | "svg" | "xhtml" => "markup",
        "css" => "css",
        "scss" | "sass" | "less" => "scss",
        "lua" => "lua",
        "rb" | "rake" | "gemspec" => "ruby",
        "md" | "markdown" => "markdown",
        _ => return None,
    })
}

/// Language for a whole file name: names without an extension (`Dockerfile`, `Makefile`), then the extension.
pub fn language_for_path(path: &std::path::Path) -> Option<&'static str> {
    let name = path.file_name()?.to_str()?;
    let lower = name.to_ascii_lowercase();
    match lower.as_str() {
        "dockerfile" | "containerfile" => return Some("docker"),
        "makefile" | "gnumakefile" => return Some("make"),
        "cmakelists.txt" => return Some("cmake"),
        "gemfile" | "rakefile" | "podfile" | "vagrantfile" => return Some("ruby"),
        "jenkinsfile" => return Some("groovy"),
        ".gitignore" | ".dockerignore" | ".editorconfig" | ".gitattributes" => return Some("ini"),
        ".bashrc" | ".zshrc" | ".profile" | ".bash_profile" => return Some("shell"),
        "go.mod" | "go.sum" => return Some("go"),
        "cargo.lock" | "pipfile" | "poetry.lock" => return Some("toml"),
        _ => {}
    }
    if lower.starts_with("dockerfile.") {
        return Some("docker");
    }
    language_for_extension(&path.extension()?.to_str()?.to_ascii_lowercase())
}

fn keywords(lang: &str) -> &'static [&'static str] {
    const C_LIKE: &[&str] = &[
        "if", "else", "for", "while", "do", "switch", "case", "default", "break", "continue",
        "return", "goto", "sizeof", "typedef", "struct", "union", "enum", "static", "const",
        "extern", "volatile", "inline", "register", "void", "int", "char", "short", "long",
        "float", "double", "signed", "unsigned", "bool", "NULL", "true", "false", "include",
        "define", "ifdef", "ifndef", "endif", "pragma",
    ];
    match lang {
        "rust" => &[
            "fn",
            "let",
            "mut",
            "pub",
            "struct",
            "enum",
            "impl",
            "trait",
            "use",
            "mod",
            "match",
            "if",
            "else",
            "for",
            "while",
            "loop",
            "return",
            "self",
            "Self",
            "super",
            "crate",
            "const",
            "static",
            "async",
            "await",
            "move",
            "where",
            "as",
            "in",
            "ref",
            "type",
            "unsafe",
            "dyn",
            "true",
            "false",
            "break",
            "continue",
            "extern",
            "macro_rules",
        ],
        "python" => &[
            "def", "class", "import", "from", "return", "if", "elif", "else", "for", "while", "in",
            "not", "and", "or", "is", "None", "True", "False", "with", "as", "try", "except",
            "finally", "raise", "lambda", "yield", "pass", "break", "continue", "async", "await",
            "self", "cls", "global", "nonlocal", "del", "assert", "match", "case",
        ],
        "javascript" | "typescript" => &[
            "function",
            "const",
            "let",
            "var",
            "return",
            "if",
            "else",
            "for",
            "while",
            "do",
            "class",
            "extends",
            "import",
            "export",
            "from",
            "default",
            "new",
            "this",
            "super",
            "async",
            "await",
            "try",
            "catch",
            "finally",
            "throw",
            "true",
            "false",
            "null",
            "undefined",
            "typeof",
            "instanceof",
            "in",
            "of",
            "delete",
            "void",
            "yield",
            "switch",
            "case",
            "break",
            "continue",
            "interface",
            "type",
            "enum",
            "implements",
            "namespace",
            "declare",
            "readonly",
            "public",
            "private",
            "protected",
            "static",
            "abstract",
            "as",
            "keyof",
            "satisfies",
        ],
        "go" => &[
            "func",
            "package",
            "import",
            "var",
            "const",
            "type",
            "struct",
            "interface",
            "return",
            "if",
            "else",
            "for",
            "range",
            "switch",
            "case",
            "default",
            "go",
            "defer",
            "chan",
            "map",
            "nil",
            "true",
            "false",
            "select",
            "break",
            "continue",
            "fallthrough",
            "goto",
        ],
        "c" | "objc" => C_LIKE,
        "cpp" => &[
            "if",
            "else",
            "for",
            "while",
            "do",
            "switch",
            "case",
            "default",
            "break",
            "continue",
            "return",
            "class",
            "struct",
            "union",
            "enum",
            "namespace",
            "using",
            "template",
            "typename",
            "public",
            "private",
            "protected",
            "virtual",
            "override",
            "final",
            "static",
            "const",
            "constexpr",
            "auto",
            "new",
            "delete",
            "this",
            "nullptr",
            "true",
            "false",
            "try",
            "catch",
            "throw",
            "operator",
            "inline",
            "explicit",
            "void",
            "int",
            "char",
            "short",
            "long",
            "float",
            "double",
            "bool",
            "unsigned",
            "signed",
            "include",
            "define",
            "typedef",
            "sizeof",
        ],
        "java" => &[
            "class",
            "interface",
            "enum",
            "extends",
            "implements",
            "public",
            "private",
            "protected",
            "static",
            "final",
            "abstract",
            "synchronized",
            "volatile",
            "transient",
            "native",
            "new",
            "this",
            "super",
            "return",
            "if",
            "else",
            "for",
            "while",
            "do",
            "switch",
            "case",
            "default",
            "break",
            "continue",
            "try",
            "catch",
            "finally",
            "throw",
            "throws",
            "import",
            "package",
            "void",
            "int",
            "long",
            "short",
            "byte",
            "char",
            "float",
            "double",
            "boolean",
            "null",
            "true",
            "false",
            "instanceof",
            "var",
            "record",
            "sealed",
            "permits",
        ],
        "kotlin" => &[
            "fun",
            "val",
            "var",
            "class",
            "object",
            "interface",
            "enum",
            "data",
            "sealed",
            "open",
            "abstract",
            "override",
            "private",
            "protected",
            "public",
            "internal",
            "companion",
            "import",
            "package",
            "return",
            "if",
            "else",
            "when",
            "for",
            "while",
            "do",
            "break",
            "continue",
            "try",
            "catch",
            "finally",
            "throw",
            "is",
            "as",
            "in",
            "null",
            "true",
            "false",
            "this",
            "super",
            "suspend",
            "inline",
            "typealias",
            "lateinit",
            "by",
            "init",
            "constructor",
        ],
        "scala" | "groovy" => &[
            "def",
            "val",
            "var",
            "class",
            "object",
            "trait",
            "extends",
            "with",
            "import",
            "package",
            "return",
            "if",
            "else",
            "match",
            "case",
            "for",
            "while",
            "do",
            "yield",
            "try",
            "catch",
            "finally",
            "throw",
            "new",
            "this",
            "super",
            "null",
            "true",
            "false",
            "override",
            "private",
            "protected",
            "public",
            "implicit",
            "lazy",
            "sealed",
            "final",
            "abstract",
            "type",
            "given",
            "using",
            "enum",
            "static",
            "in",
            "as",
        ],
        "csharp" => &[
            "class",
            "struct",
            "interface",
            "enum",
            "namespace",
            "using",
            "public",
            "private",
            "protected",
            "internal",
            "static",
            "readonly",
            "const",
            "virtual",
            "override",
            "abstract",
            "sealed",
            "partial",
            "async",
            "await",
            "new",
            "this",
            "base",
            "return",
            "if",
            "else",
            "for",
            "foreach",
            "while",
            "do",
            "switch",
            "case",
            "default",
            "break",
            "continue",
            "try",
            "catch",
            "finally",
            "throw",
            "null",
            "true",
            "false",
            "var",
            "void",
            "int",
            "long",
            "string",
            "bool",
            "double",
            "float",
            "char",
            "byte",
            "object",
            "is",
            "as",
            "in",
            "out",
            "ref",
            "params",
            "get",
            "set",
            "record",
            "init",
            "yield",
            "lock",
            "typeof",
            "nameof",
        ],
        "swift" => &[
            "func",
            "let",
            "var",
            "class",
            "struct",
            "enum",
            "protocol",
            "extension",
            "import",
            "return",
            "if",
            "else",
            "guard",
            "switch",
            "case",
            "default",
            "for",
            "while",
            "repeat",
            "break",
            "continue",
            "in",
            "do",
            "try",
            "catch",
            "throw",
            "throws",
            "async",
            "await",
            "nil",
            "true",
            "false",
            "self",
            "Self",
            "super",
            "init",
            "deinit",
            "public",
            "private",
            "internal",
            "fileprivate",
            "open",
            "static",
            "final",
            "override",
            "mutating",
            "lazy",
            "weak",
            "where",
            "as",
            "is",
            "some",
            "any",
            "actor",
        ],
        "dart" => &[
            "class",
            "extends",
            "implements",
            "with",
            "mixin",
            "abstract",
            "import",
            "export",
            "library",
            "part",
            "return",
            "if",
            "else",
            "for",
            "while",
            "do",
            "switch",
            "case",
            "default",
            "break",
            "continue",
            "try",
            "catch",
            "finally",
            "throw",
            "new",
            "this",
            "super",
            "null",
            "true",
            "false",
            "var",
            "final",
            "const",
            "late",
            "static",
            "void",
            "int",
            "double",
            "bool",
            "String",
            "async",
            "await",
            "yield",
            "is",
            "as",
            "in",
            "required",
            "factory",
            "get",
            "set",
            "enum",
            "typedef",
        ],
        "php" => &[
            "function",
            "class",
            "interface",
            "trait",
            "extends",
            "implements",
            "namespace",
            "use",
            "public",
            "private",
            "protected",
            "static",
            "abstract",
            "final",
            "const",
            "return",
            "if",
            "else",
            "elseif",
            "foreach",
            "for",
            "while",
            "do",
            "switch",
            "case",
            "default",
            "break",
            "continue",
            "try",
            "catch",
            "finally",
            "throw",
            "new",
            "this",
            "self",
            "parent",
            "null",
            "true",
            "false",
            "echo",
            "print",
            "isset",
            "empty",
            "array",
            "fn",
            "match",
            "yield",
            "as",
            "instanceof",
            "require",
            "require_once",
            "include",
            "include_once",
        ],
        "zig" => &[
            "fn",
            "const",
            "var",
            "pub",
            "struct",
            "enum",
            "union",
            "error",
            "try",
            "catch",
            "return",
            "if",
            "else",
            "for",
            "while",
            "switch",
            "break",
            "continue",
            "defer",
            "errdefer",
            "comptime",
            "inline",
            "test",
            "usingnamespace",
            "null",
            "undefined",
            "true",
            "false",
            "and",
            "or",
            "orelse",
            "async",
            "await",
            "suspend",
            "extern",
            "export",
        ],
        "elixir" | "erlang" => &[
            "def",
            "defp",
            "defmodule",
            "defstruct",
            "defmacro",
            "do",
            "end",
            "fn",
            "if",
            "else",
            "unless",
            "case",
            "cond",
            "with",
            "for",
            "when",
            "import",
            "alias",
            "use",
            "require",
            "nil",
            "true",
            "false",
            "and",
            "or",
            "not",
            "in",
            "receive",
            "after",
            "try",
            "catch",
            "rescue",
            "raise",
            "module",
            "export",
            "spawn",
            "fun",
            "of",
            "begin",
        ],
        "haskell" | "ocaml" | "fsharp" => &[
            "module",
            "import",
            "where",
            "let",
            "in",
            "if",
            "then",
            "else",
            "case",
            "of",
            "do",
            "data",
            "type",
            "newtype",
            "class",
            "instance",
            "deriving",
            "infix",
            "infixl",
            "infixr",
            "forall",
            "qualified",
            "as",
            "hiding",
            "match",
            "with",
            "fun",
            "function",
            "rec",
            "val",
            "open",
            "and",
            "or",
            "not",
            "true",
            "false",
            "begin",
            "end",
            "mutable",
            "when",
            "type",
            "namespace",
            "member",
            "inherit",
            "new",
            "override",
            "abstract",
            "interface",
        ],
        "clojure" => &[
            "def",
            "defn",
            "defmacro",
            "defmulti",
            "defmethod",
            "defprotocol",
            "defrecord",
            "let",
            "fn",
            "if",
            "when",
            "cond",
            "do",
            "loop",
            "recur",
            "ns",
            "require",
            "import",
            "nil",
            "true",
            "false",
            "quote",
            "and",
            "or",
            "not",
        ],
        "julia" => &[
            "function", "end", "if", "elseif", "else", "for", "while", "return", "break",
            "continue", "struct", "mutable", "abstract", "type", "module", "import", "using",
            "export", "const", "let", "do", "try", "catch", "finally", "begin", "macro", "true",
            "false", "nothing", "in", "isa", "where",
        ],
        "r" => &[
            "function", "if", "else", "for", "while", "repeat", "break", "next", "return", "in",
            "TRUE", "FALSE", "NULL", "NA", "Inf", "NaN", "library", "require", "source",
        ],
        "perl" => &[
            "sub", "my", "our", "local", "use", "no", "package", "require", "return", "if",
            "elsif", "else", "unless", "for", "foreach", "while", "until", "do", "last", "next",
            "redo", "die", "warn", "print", "say", "eq", "ne", "lt", "gt", "and", "or", "not",
            "qw", "undef", "bless", "ref", "BEGIN", "END",
        ],
        "powershell" => &[
            "function", "param", "if", "elseif", "else", "foreach", "for", "while", "do", "switch",
            "return", "break", "continue", "try", "catch", "finally", "throw", "begin", "process",
            "end", "filter", "class", "enum", "using", "import", "in", "not", "and", "or", "true",
            "false", "null",
        ],
        "shell" | "make" | "docker" => &[
            "if",
            "then",
            "else",
            "elif",
            "fi",
            "for",
            "do",
            "done",
            "while",
            "until",
            "case",
            "esac",
            "function",
            "in",
            "echo",
            "export",
            "local",
            "return",
            "set",
            "unset",
            "source",
            "alias",
            "readonly",
            "shift",
            "trap",
            "exit",
            "FROM",
            "RUN",
            "COPY",
            "ADD",
            "CMD",
            "ENTRYPOINT",
            "ENV",
            "WORKDIR",
            "ARG",
            "EXPOSE",
            "VOLUME",
            "USER",
            "LABEL",
            "HEALTHCHECK",
            "AS",
            "ifeq",
            "ifneq",
            "ifdef",
            "ifndef",
            "endif",
            "include",
            "define",
            "endef",
            ".PHONY",
        ],
        "cmake" => &[
            "if",
            "elseif",
            "else",
            "endif",
            "foreach",
            "endforeach",
            "while",
            "endwhile",
            "function",
            "endfunction",
            "macro",
            "endmacro",
            "set",
            "unset",
            "option",
            "project",
            "add_executable",
            "add_library",
            "target_link_libraries",
            "find_package",
            "include",
            "message",
            "return",
            "cmake_minimum_required",
            "target_include_directories",
        ],
        "nix" => &[
            "let", "in", "if", "then", "else", "with", "rec", "inherit", "import", "assert", "or",
            "true", "false", "null",
        ],
        "sql" => &[
            "select",
            "from",
            "where",
            "insert",
            "into",
            "update",
            "delete",
            "create",
            "table",
            "alter",
            "drop",
            "index",
            "view",
            "join",
            "left",
            "right",
            "inner",
            "outer",
            "full",
            "cross",
            "on",
            "group",
            "by",
            "order",
            "having",
            "limit",
            "offset",
            "union",
            "all",
            "distinct",
            "and",
            "or",
            "not",
            "null",
            "is",
            "in",
            "like",
            "between",
            "exists",
            "as",
            "set",
            "values",
            "primary",
            "key",
            "foreign",
            "references",
            "default",
            "unique",
            "check",
            "begin",
            "commit",
            "rollback",
            "case",
            "when",
            "then",
            "else",
            "end",
            "with",
            "returning",
            "SELECT",
            "FROM",
            "WHERE",
            "INSERT",
            "INTO",
            "UPDATE",
            "DELETE",
            "CREATE",
            "TABLE",
            "ALTER",
            "DROP",
            "INDEX",
            "VIEW",
            "JOIN",
            "LEFT",
            "RIGHT",
            "INNER",
            "OUTER",
            "ON",
            "GROUP",
            "BY",
            "ORDER",
            "HAVING",
            "LIMIT",
            "OFFSET",
            "UNION",
            "ALL",
            "DISTINCT",
            "AND",
            "OR",
            "NOT",
            "NULL",
            "IS",
            "IN",
            "LIKE",
            "BETWEEN",
            "EXISTS",
            "AS",
            "SET",
            "VALUES",
            "PRIMARY",
            "KEY",
            "FOREIGN",
            "REFERENCES",
            "DEFAULT",
            "UNIQUE",
            "CHECK",
            "BEGIN",
            "COMMIT",
            "ROLLBACK",
            "CASE",
            "WHEN",
            "THEN",
            "ELSE",
            "END",
            "WITH",
            "RETURNING",
        ],
        "proto" => &[
            "syntax", "package", "import", "option", "message", "enum", "service", "rpc",
            "returns", "stream", "oneof", "map", "repeated", "optional", "required", "reserved",
            "extend", "true", "false", "int32", "int64", "uint32", "uint64", "sint32", "sint64",
            "fixed32", "fixed64", "bool", "string", "bytes", "float", "double",
        ],
        "graphql" => &[
            "query",
            "mutation",
            "subscription",
            "fragment",
            "on",
            "type",
            "interface",
            "union",
            "enum",
            "input",
            "scalar",
            "schema",
            "extend",
            "directive",
            "implements",
            "true",
            "false",
            "null",
        ],
        "terraform" => &[
            "resource",
            "data",
            "variable",
            "output",
            "module",
            "provider",
            "locals",
            "terraform",
            "required_providers",
            "for_each",
            "count",
            "depends_on",
            "lifecycle",
            "dynamic",
            "for",
            "in",
            "if",
            "true",
            "false",
            "null",
        ],
        "lua" | "ruby" => &[
            "function",
            "local",
            "end",
            "if",
            "then",
            "else",
            "elseif",
            "elsif",
            "unless",
            "for",
            "while",
            "until",
            "do",
            "return",
            "def",
            "class",
            "module",
            "nil",
            "true",
            "false",
            "require",
            "require_relative",
            "and",
            "or",
            "not",
            "in",
            "repeat",
            "break",
            "next",
            "begin",
            "rescue",
            "ensure",
            "raise",
            "yield",
            "self",
            "attr_accessor",
            "puts",
            "case",
            "when",
            "lambda",
            "proc",
            "include",
            "extend",
            "private",
            "public",
            "protected",
            "super",
        ],
        "css" | "scss" => &[
            "@media",
            "@import",
            "@mixin",
            "@include",
            "@extend",
            "@keyframes",
            "@font-face",
            "@use",
            "@if",
            "@else",
            "@each",
            "@for",
            "@function",
            "@return",
            "!important",
            "inherit",
            "initial",
            "none",
            "auto",
        ],
        "markup" => &[],
        "toml" | "yaml" | "json" | "ini" => &["true", "false", "null", "yes", "no", "on", "off"],
        _ => &[],
    }
}

/// The line comment marker of a language (`//`, `#` ...), if it has one.
pub fn line_comment(lang: &str) -> Option<&'static str> {
    if let Some(c) = crate::languages::pack(lang).and_then(|p| p.line_comment) {
        return Some(c);
    }
    match lang {
        "rust" | "javascript" | "typescript" | "go" | "c" | "cpp" | "objc" | "java" | "kotlin"
        | "scala" | "groovy" | "csharp" | "swift" | "dart" | "php" | "zig" | "scss" | "proto"
        | "graphql" | "terraform" => Some("//"),
        "python" | "shell" | "make" | "docker" | "toml" | "yaml" | "ruby" | "elixir" | "r"
        | "perl" | "powershell" | "cmake" | "nix" | "julia" | "ini" => Some("#"),
        "sql" | "lua" | "haskell" => Some("--"),
        "erlang" => Some("%"),
        "clojure" => Some(";"),
        _ => None,
    }
}

fn has_block_comments(lang: &str) -> bool {
    matches!(
        lang,
        "rust"
            | "javascript"
            | "typescript"
            | "go"
            | "c"
            | "cpp"
            | "objc"
            | "java"
            | "kotlin"
            | "scala"
            | "groovy"
            | "csharp"
            | "swift"
            | "dart"
            | "php"
            | "css"
            | "scss"
            | "sql"
            | "proto"
            | "terraform"
    )
}

/// Highlight one line. `in_block` carries `/* ... */` state across lines.
pub fn highlight_line(lang: &str, line: &str, in_block: &mut bool) -> Vec<(Token, String)> {
    if lang.is_empty() {
        return vec![(Token::Plain, line.to_owned())];
    }
    let kws = keywords(lang);
    let chars: Vec<char> = line.chars().collect();
    let mut out: Vec<(Token, String)> = Vec::new();
    let mut i = 0;
    let push = |out: &mut Vec<(Token, String)>, s: String, st: Token| {
        if !s.is_empty() {
            out.push((st, s));
        }
    };
    let starts = |i: usize, pat: &str| {
        let p: Vec<char> = pat.chars().collect();
        chars.len() >= i + p.len() && chars[i..i + p.len()] == p[..]
    };
    while i < chars.len() {
        if *in_block {
            let start = i;
            while i < chars.len() && !starts(i, "*/") {
                i += 1;
            }
            if i < chars.len() {
                i += 2;
                *in_block = false;
            }
            push(&mut out, chars[start..i].iter().collect(), Token::Comment);
            continue;
        }
        let c = chars[i];
        if has_block_comments(lang) && starts(i, "/*") {
            *in_block = true;
            let start = i;
            i += 2;
            while i < chars.len() && !starts(i, "*/") {
                i += 1;
            }
            if i < chars.len() {
                i += 2;
                *in_block = false;
            }
            push(&mut out, chars[start..i].iter().collect(), Token::Comment);
            continue;
        }
        if let Some(lc) = line_comment(lang) {
            if starts(i, lc) {
                push(&mut out, chars[i..].iter().collect(), Token::Comment);
                break;
            }
        }
        if c == '"' || c == '\'' || (c == '`' && lang != "shell") {
            // A lifetime or label in Rust ('a) is not a string.
            let is_lifetime = lang == "rust"
                && c == '\''
                && chars.get(i + 2).is_some_and(|n| *n != '\'')
                && chars.get(i + 1).is_some_and(|n| n.is_alphabetic());
            if !is_lifetime {
                let start = i;
                i += 1;
                while i < chars.len() && chars[i] != c {
                    if chars[i] == '\\' {
                        i += 1;
                    }
                    i += 1;
                }
                i = (i + 1).min(chars.len());
                push(&mut out, chars[start..i].iter().collect(), Token::String);
                continue;
            }
        }
        // `#[derive(Debug)]`, `#![allow(..)]`, `@Override`, `@decorator.name`.
        let attr_start =
            (c == '#' && lang == "rust" && matches!(chars.get(i + 1), Some('[' | '!')))
                || (c == '@'
                    && matches!(
                        lang,
                        "python"
                            | "java"
                            | "kotlin"
                            | "scala"
                            | "groovy"
                            | "typescript"
                            | "javascript"
                            | "csharp"
                            | "dart"
                            | "swift"
                    )
                    && chars.get(i + 1).is_some_and(|n| n.is_alphabetic()));
        if attr_start {
            let start = i;
            i += 1;
            if c == '#' {
                // To the closing bracket on this line (or the end of it).
                while i < chars.len() && chars[i] != ']' {
                    i += 1;
                }
                i = (i + 1).min(chars.len());
            } else {
                while i < chars.len()
                    && (chars[i].is_alphanumeric() || matches!(chars[i], '_' | '.'))
                {
                    i += 1;
                }
            }
            push(&mut out, chars[start..i].iter().collect(), Token::Attribute);
            continue;
        }
        if c.is_ascii_digit() {
            let start = i;
            while i < chars.len()
                && (chars[i].is_ascii_alphanumeric() || chars[i] == '.' || chars[i] == '_')
            {
                i += 1;
            }
            push(&mut out, chars[start..i].iter().collect(), Token::Number);
            continue;
        }
        if c.is_alphabetic() || c == '_' {
            let start = i;
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            let call = chars.get(i) == Some(&'(') || (lang == "rust" && chars.get(i) == Some(&'!'));
            let style = if kws.contains(&word.as_str()) {
                Token::Keyword
            } else if word.chars().next().is_some_and(char::is_uppercase)
                && word.chars().any(char::is_lowercase)
            {
                Token::Type
            } else if word.len() > 1
                && word
                    .chars()
                    .all(|c| c.is_uppercase() || c.is_ascii_digit() || c == '_')
                && word.chars().any(char::is_uppercase)
            {
                Token::Constant
            } else if call {
                Token::Function
            } else {
                Token::Plain
            };
            push(&mut out, word, style);
            continue;
        }
        let start = i;
        while i < chars.len()
            && !(chars[i].is_alphanumeric() || matches!(chars[i], '_' | '"' | '\'' | '`'))
            && !(has_block_comments(lang) && starts(i, "/*"))
            && line_comment(lang).is_none_or(|lc| !starts(i, lc))
        {
            i += 1;
        }
        if i == start {
            i += 1;
        }
        push(&mut out, chars[start..i].iter().collect(), Token::Plain);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pieces(lang: &str, line: &str) -> Vec<(String, Token)> {
        let mut b = false;
        highlight_line(lang, line, &mut b)
            .into_iter()
            .map(|(t, s)| (s, t))
            .collect()
    }

    #[test]
    fn rust_keywords_strings_comments_numbers() {
        let k = pieces("rust", "let x = \"hi\"; // note 42");
        assert!(k.contains(&("let".into(), Token::Keyword)));
        assert!(k.contains(&("\"hi\"".into(), Token::String)));
        assert!(k
            .iter()
            .any(|(t, c)| t.starts_with("// note") && *c == Token::Comment));
        assert!(pieces("rust", "x = 42;").contains(&("42".into(), Token::Number)));
        assert!(pieces("rust", "let v: Vec<String>").contains(&("Vec".into(), Token::Type)));
    }

    #[test]
    fn highlighting_never_loses_or_adds_text() {
        for lang in ["rust", "python", "c", "shell", "toml", "unknown", ""] {
            for line in [
                "fn main() { println!(\"a\\\"b\"); }",
                "'a: loop {}",
                "# comment",
                "x /* y */ z",
                "",
                "\u{e9}t\u{e9} = 'x' + 12.5e3",
            ] {
                let mut b = false;
                let joined: String = highlight_line(lang, line, &mut b)
                    .into_iter()
                    .map(|(_, s)| s)
                    .collect();
                assert_eq!(joined, line, "{lang}: {line}");
            }
        }
    }

    #[test]
    fn block_comments_span_lines() {
        let mut b = false;
        highlight_line("c", "a /* start", &mut b);
        assert!(b);
        let spans = highlight_line("c", "still */ int", &mut b);
        assert!(!b);
        assert_eq!(spans[0].0, Token::Comment);
    }

    #[test]
    fn functions_constants_and_attributes_are_told_apart() {
        let k = pieces(
            "rust",
            "#[derive(Debug)] fn run() { MAX_SIZE; println!(x); helper(1) }",
        );
        assert!(k.contains(&("#[derive(Debug)]".into(), Token::Attribute)));
        assert!(k.contains(&("run".into(), Token::Function)));
        assert!(k.contains(&("MAX_SIZE".into(), Token::Constant)));
        assert!(
            k.contains(&("println".into(), Token::Function)),
            "macros read as calls"
        );
        assert!(k.contains(&("helper".into(), Token::Function)));
        let j = pieces("java", "@Override public void run() {}");
        assert!(j.contains(&("@Override".into(), Token::Attribute)));
        assert!(
            pieces("python", "@app.route('/')").contains(&("@app.route".into(), Token::Attribute))
        );
        // `a` and `I` are not constants.
        assert!(!pieces("rust", "let a = I;")
            .iter()
            .any(|(_, t)| *t == Token::Constant));
    }

    #[test]
    fn many_languages_and_file_names_are_known() {
        use std::path::Path;
        for (file, lang) in [
            ("a.tsx", "typescript"),
            ("a.php", "php"),
            ("a.swift", "swift"),
            ("a.dart", "dart"),
            ("a.cs", "csharp"),
            ("a.zig", "zig"),
            ("a.ex", "elixir"),
            ("a.hs", "haskell"),
            ("a.tf", "terraform"),
            ("a.proto", "proto"),
            ("a.vue", "markup"),
            ("a.scss", "scss"),
            ("a.scala", "scala"),
            ("a.gradle", "groovy"),
            ("a.ps1", "powershell"),
            ("Dockerfile", "docker"),
            ("Makefile", "make"),
            ("CMakeLists.txt", "cmake"),
            ("Gemfile", "ruby"),
            ("src/Dockerfile.dev", "docker"),
            (".gitignore", "ini"),
            ("go.mod", "go"),
            ("README.md", "markdown"),
        ] {
            assert_eq!(language_for_path(Path::new(file)), Some(lang), "{file}");
        }
        assert_eq!(language_for_path(Path::new("notes.unknownext")), None);
        // Each of them has comments and keywords, and highlighting keeps the text whole.
        for lang in [
            "php",
            "swift",
            "dart",
            "csharp",
            "zig",
            "elixir",
            "haskell",
            "terraform",
            "proto",
            "scala",
            "powershell",
            "cmake",
            "nix",
            "julia",
            "clojure",
            "erlang",
        ] {
            assert!(line_comment(lang).is_some(), "{lang} has a comment marker");
            assert!(!keywords(lang).is_empty(), "{lang} has keywords");
            let mut b = false;
            let line = "x = foo(1) // c \"s\" 'q' @a";
            let joined: String = highlight_line(lang, line, &mut b)
                .into_iter()
                .map(|(_, s)| s)
                .collect();
            assert_eq!(joined, line, "{lang}");
        }
    }

    #[test]
    fn extensions_map_to_languages() {
        assert_eq!(language_for_extension("rs"), Some("rust"));
        assert_eq!(language_for_extension("yml"), Some("yaml"));
        assert_eq!(language_for_extension("zzz"), None);
    }
}
