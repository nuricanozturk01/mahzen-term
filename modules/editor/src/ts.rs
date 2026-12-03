//! Syntax colours from tree-sitter grammars.
//!
//! The hand-written highlighter in `core::syntax` works line by line and guesses; a grammar knows the structure, so
//! it colours a type as a type, a call as a call, and does not mistake a keyword inside a string. This module parses
//! the whole text when it changes, paints every byte with a token class from the grammar's highlight query, and
//! hands out one line at a time. It is only used where a grammar exists and the text is not huge; everywhere else the
//! old highlighter stays in charge, so nothing is ever left uncoloured.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use mahzenterm_core::syntax::Token;
use tree_sitter::{Language, Parser, Query, QueryCursor, StreamingIterator};

/// Above this size (bytes) the whole-text parse on every change would be felt while typing: use the line highlighter.
pub const MAX_BYTES: usize = 400 * 1024;

struct Config {
    language: Language,
    query: Query,
}

/// The grammar and highlight query for an editor language name (`core::syntax`), if there is one.
fn grammar(lang: &str) -> Option<(Language, String)> {
    let join = |a: &str, b: &str| format!("{a}\n{b}");
    Some(match lang {
        "rust" => (
            tree_sitter_rust::LANGUAGE.into(),
            tree_sitter_rust::HIGHLIGHTS_QUERY.into(),
        ),
        "java" => (
            tree_sitter_java::LANGUAGE.into(),
            tree_sitter_java::HIGHLIGHTS_QUERY.into(),
        ),
        "python" => (
            tree_sitter_python::LANGUAGE.into(),
            tree_sitter_python::HIGHLIGHTS_QUERY.into(),
        ),
        "javascript" => (
            tree_sitter_javascript::LANGUAGE.into(),
            tree_sitter_javascript::HIGHLIGHT_QUERY.into(),
        ),
        "typescript" => (
            tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            join(
                tree_sitter_javascript::HIGHLIGHT_QUERY,
                tree_sitter_typescript::HIGHLIGHTS_QUERY,
            ),
        ),
        "go" => (
            tree_sitter_go::LANGUAGE.into(),
            tree_sitter_go::HIGHLIGHTS_QUERY.into(),
        ),
        "c" => (
            tree_sitter_c::LANGUAGE.into(),
            tree_sitter_c::HIGHLIGHT_QUERY.into(),
        ),
        "json" => (
            tree_sitter_json::LANGUAGE.into(),
            tree_sitter_json::HIGHLIGHTS_QUERY.into(),
        ),
        "markup" => (
            tree_sitter_html::LANGUAGE.into(),
            tree_sitter_html::HIGHLIGHTS_QUERY.into(),
        ),
        "css" | "scss" => (
            tree_sitter_css::LANGUAGE.into(),
            tree_sitter_css::HIGHLIGHTS_QUERY.into(),
        ),
        "toml" => (
            tree_sitter_toml_ng::LANGUAGE.into(),
            tree_sitter_toml_ng::HIGHLIGHTS_QUERY.into(),
        ),
        "yaml" => (
            tree_sitter_yaml::LANGUAGE.into(),
            tree_sitter_yaml::HIGHLIGHTS_QUERY.into(),
        ),
        _ => return None,
    })
}

/// Whether a grammar exists for `lang`.
pub fn supports(lang: &str) -> bool {
    config(lang).is_some()
}

/// The compiled grammar of a language, built once (a failing query disables that language, nothing more).
fn config(lang: &str) -> Option<&'static Config> {
    static CACHE: OnceLock<Mutex<HashMap<String, Option<&'static Config>>>> = OnceLock::new();
    let mut cache = CACHE.get_or_init(Default::default).lock().ok()?;
    if let Some(found) = cache.get(lang) {
        return *found;
    }
    let built = grammar(lang).and_then(|(language, source)| {
        let query = Query::new(&language, &source).ok()?;
        Some(&*Box::leak(Box::new(Config { language, query })))
    });
    cache.insert(lang.to_owned(), built);
    built
}

/// The token class for a capture name of a highlight query, or `None` for names that keep the plain colour.
fn token_of(capture: &str) -> Option<Token> {
    let head = capture.split('.').next().unwrap_or(capture);
    Some(match head {
        "keyword" | "conditional" | "repeat" | "include" | "exception" | "storage" | "tag"
        | "operator.word" => Token::Keyword,
        "string" | "escape" | "character" => Token::String,
        "number" | "float" | "boolean" => Token::Number,
        "comment" => Token::Comment,
        "type" | "constructor" | "namespace" | "module" => Token::Type,
        "function" | "method" => Token::Function,
        "attribute" | "annotation" | "decorator" | "label" => Token::Attribute,
        "constant" => Token::Constant,
        "variable" if capture.ends_with("builtin") => Token::Keyword,
        _ => return None,
    })
}

const TOKENS: [Token; 9] = [
    Token::Plain,
    Token::Keyword,
    Token::String,
    Token::Number,
    Token::Comment,
    Token::Type,
    Token::Function,
    Token::Attribute,
    Token::Constant,
];

fn code_of(t: Token) -> u8 {
    TOKENS.iter().position(|x| *x == t).unwrap_or(0) as u8
}

/// The parsed colours of one text.
#[derive(Debug, Default)]
pub struct Highlight {
    /// The text version and language the colours belong to.
    version: u64,
    lang: &'static str,
    /// A refresh has run for `version` and `lang` (its result may still be "no grammar").
    valid: bool,
    active: bool,
    text: String,
    /// One token code per byte of `text`.
    codes: Vec<u8>,
    /// Byte offset where each line starts.
    starts: Vec<usize>,
}

impl Highlight {
    /// Whether the grammar colours this text (false: the caller uses the line highlighter).
    pub fn active(&self) -> bool {
        self.active
    }

    /// Bring the colours up to date. `text` is only called when something changed.
    pub fn refresh(&mut self, lang: &'static str, version: u64, text: impl FnOnce() -> String) {
        if self.valid && self.version == version && self.lang == lang {
            return;
        }
        self.valid = true;
        self.version = version;
        self.lang = lang;
        self.active = false;
        self.text.clear();
        self.codes.clear();
        self.starts.clear();
        let Some(cfg) = config(lang) else {
            return;
        };
        let source = text();
        if source.len() > MAX_BYTES {
            return;
        }
        let mut parser = Parser::new();
        if parser.set_language(&cfg.language).is_err() {
            return;
        }
        let Some(tree) = parser.parse(&source, None) else {
            return;
        };
        let mut codes = vec![0u8; source.len()];
        let names = cfg.query.capture_names();
        let mut cursor = QueryCursor::new();
        let mut caps = cursor.captures(&cfg.query, tree.root_node(), source.as_bytes());
        while let Some((m, idx)) = caps.next() {
            let cap = m.captures[*idx];
            let Some(token) = token_of(names[cap.index as usize]) else {
                continue;
            };
            let range = cap.node.byte_range();
            // Several grammars file number literals under "constant": a literal that starts with a digit is a number.
            let token = if token == Token::Constant
                && source[range.clone()].starts_with(|c: char| c.is_ascii_digit())
            {
                Token::Number
            } else {
                token
            };
            if let Some(slice) = codes.get_mut(range) {
                slice.fill(code_of(token));
            }
        }
        let mut starts = vec![0usize];
        starts.extend(source.match_indices('\n').map(|(i, _)| i + 1));
        self.text = source;
        self.codes = codes;
        self.starts = starts;
        self.active = true;
    }

    /// The pieces of line `line`, each with its token. `expect` is the line as the editor has it: when the stored
    /// text does not match it (the text moved on since the last refresh), `None` lets the caller fall back.
    pub fn line(&self, line: usize, expect: &str) -> Option<Vec<(Token, String)>> {
        if !self.active {
            return None;
        }
        let start = *self.starts.get(line)?;
        let end = self.starts.get(line + 1).map_or(self.text.len(), |e| e - 1);
        let raw = self.text.get(start..end)?;
        let raw = raw.strip_suffix('\r').unwrap_or(raw);
        if raw != expect {
            return None;
        }
        let codes = &self.codes[start..start + raw.len()];
        let mut out: Vec<(Token, String)> = Vec::new();
        for (i, c) in raw.char_indices() {
            let token =
                TOKENS[usize::from(codes.get(i).copied().unwrap_or(0)).min(TOKENS.len() - 1)];
            match out.last_mut() {
                Some((t, s)) if *t == token => s.push(c),
                _ => out.push((token, c.to_string())),
            }
        }
        if out.is_empty() {
            out.push((Token::Plain, String::new()));
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(lang: &'static str, text: &str) -> Vec<Vec<(Token, String)>> {
        let mut h = Highlight::default();
        h.refresh(lang, 1, || text.to_owned());
        assert!(h.active(), "{lang} has a grammar");
        text.lines()
            .enumerate()
            .map(|(i, l)| h.line(i, l).expect("line"))
            .collect()
    }

    fn token_of_word(line: &[(Token, String)], word: &str) -> Option<Token> {
        line.iter().find(|(_, s)| s.trim() == word).map(|(t, _)| *t)
    }

    #[test]
    fn every_listed_language_has_a_working_grammar_and_query() {
        for lang in [
            "rust",
            "java",
            "python",
            "javascript",
            "typescript",
            "go",
            "c",
            "json",
            "markup",
            "css",
            "scss",
            "toml",
            "yaml",
        ] {
            assert!(supports(lang), "{lang}: grammar or query does not load");
        }
        assert!(!supports("brainfuck") && !supports(""));
        // Left out for their size (see Cargo.toml): the line highlighter colours these.
        assert!(
            !supports("csharp")
                && !supports("cpp")
                && !supports("ruby")
                && !supports("php")
                && !supports("shell")
        );
    }

    #[test]
    fn java_is_coloured_by_structure_not_by_guessing() {
        let l = lines(
            "java",
            "public class Foo {\n    @Override\n    public String name() { return \"public\"; }\n}\n",
        );
        assert_eq!(token_of_word(&l[0], "class"), Some(Token::Keyword));
        assert_eq!(token_of_word(&l[0], "Foo"), Some(Token::Type), "{:?}", l[0]);
        assert_eq!(
            token_of_word(&l[1], "Override"),
            Some(Token::Attribute),
            "{:?}",
            l[1]
        );
        // The word `public` inside a string is a string, not a keyword.
        let in_string = l[2]
            .iter()
            .find(|(_, s)| s.contains("\"public\""))
            .map(|(t, _)| *t);
        assert_eq!(in_string, Some(Token::String), "{:?}", l[2]);
    }

    #[test]
    fn rust_and_python_basics() {
        let l = lines("rust", "fn main() {\n    let n: u32 = 42; // five\n}\n");
        assert_eq!(token_of_word(&l[0], "fn"), Some(Token::Keyword));
        assert_eq!(
            token_of_word(&l[0], "main"),
            Some(Token::Function),
            "{:?}",
            l[0]
        );
        assert_eq!(
            token_of_word(&l[1], "42"),
            Some(Token::Number),
            "{:?}",
            l[1]
        );
        assert!(
            l[1].iter()
                .any(|(t, s)| *t == Token::Comment && s.contains("five")),
            "{:?}",
            l[1]
        );
        let p = lines("python", "def f(x):\n    return 'a' + str(x)\n");
        assert_eq!(
            token_of_word(&p[0], "def"),
            Some(Token::Keyword),
            "{:?}",
            p[0]
        );
        assert!(p[1].iter().any(|(t, _)| *t == Token::String), "{:?}", p[1]);
    }

    #[test]
    fn pieces_rebuild_the_line_exactly_with_unicode_and_empty_lines() {
        let text = "let s = \"héllo \u{1F600}\";\n\nlet t = 1;\n";
        let mut h = Highlight::default();
        h.refresh("rust", 7, || text.to_owned());
        for (i, l) in text.lines().enumerate() {
            let pieces = h.line(i, l).unwrap();
            let rebuilt: String = pieces.iter().map(|(_, s)| s.as_str()).collect();
            assert_eq!(rebuilt, l);
        }
    }

    #[test]
    fn stale_text_big_text_unknown_language_and_crlf_fall_back_or_work() {
        let mut h = Highlight::default();
        h.refresh("rust", 1, || "let a = 1;\n".to_owned());
        assert!(
            h.line(0, "let a = 2;").is_none(),
            "the editor's line differs: fall back"
        );
        assert!(h.line(5, "x").is_none());
        // Same version again: nothing is rebuilt (the closure must not run).
        h.refresh("rust", 1, || panic!("must not rebuild"));
        // Too big: inactive.
        h.refresh("rust", 2, || "a".repeat(MAX_BYTES + 1));
        assert!(!h.active());
        // Unknown language: inactive.
        h.refresh("brainfuck", 3, || "+++".into());
        assert!(!h.active());
        // CRLF text: the carriage return is not part of the line.
        h.refresh("rust", 4, || "let a = 1;\r\nlet b = 2;\r\n".to_owned());
        assert!(h.line(1, "let b = 2;").is_some());
    }

    #[test]
    fn a_large_file_parses_fast_enough_to_do_on_every_keystroke() {
        let line = "pub fn compute(value: u64) -> u64 { let x = value * 3 + 1; x.wrapping_add(7) } // note\n";
        let text = line.repeat(MAX_BYTES / line.len() - 1);
        let t0 = std::time::Instant::now();
        let mut h = Highlight::default();
        h.refresh("rust", 1, || text.clone());
        let took = t0.elapsed();
        assert!(h.active());
        // Generous bound for a loaded CI machine; measured well under 100 ms in release.
        assert!(took < std::time::Duration::from_secs(5), "{took:?}");
    }
}
