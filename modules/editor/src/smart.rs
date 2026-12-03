//! Editing comfort that does not need the window: which indentation a file uses (`.editorconfig`, else the language's
//! habit), when typing a bracket or quote also writes its partner, and where Enter should indent. Pure functions on
//! strings, so every rule is tested on its own.

use std::path::Path;

/// How one level of indentation is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Indent {
    pub tabs: bool,
    /// Columns per level (the width of a tab when `tabs`).
    pub size: usize,
}

impl Indent {
    /// One level as text.
    pub fn unit(self) -> String {
        if self.tabs {
            "\t".to_owned()
        } else {
            " ".repeat(self.size.max(1))
        }
    }
}

impl Default for Indent {
    fn default() -> Self {
        Self {
            tabs: false,
            size: 4,
        }
    }
}

/// What the language itself usually does: tabs for Go and Makefiles, two spaces for the web languages, else four.
pub fn language_indent(lang: &str) -> Indent {
    match lang {
        "go" | "make" => Indent {
            tabs: true,
            size: 4,
        },
        "javascript" | "typescript" | "json" | "yaml" | "markup" | "css" | "ruby" | "lua"
        | "vue" | "svelte" | "scss" | "elixir" | "dart" | "terraform" | "graphql" => Indent {
            tabs: false,
            size: 2,
        },
        _ => Indent::default(),
    }
}

/// The indentation for `path`: the nearest `.editorconfig` that says something (up to the filesystem root, stopping at
/// `root = true`), else the language's habit.
pub fn indent_for(path: Option<&Path>, lang: &str) -> Indent {
    let mut indent = language_indent(lang);
    let Some(path) = path else {
        return indent;
    };
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let mut configs = Vec::new();
    let mut dir = path.parent();
    while let Some(d) = dir {
        if let Ok(text) = std::fs::read_to_string(d.join(".editorconfig")) {
            let root = text.lines().any(|l| {
                let l = l.trim().to_ascii_lowercase().replace(' ', "");
                l == "root=true"
            });
            configs.push(text);
            if root {
                break;
            }
        }
        dir = d.parent();
    }
    // Files nearer the file win, and later sections win over earlier ones.
    for text in configs.iter().rev() {
        indent = apply_editorconfig(text, name, indent);
    }
    indent
}

/// Apply the sections of one `.editorconfig` that match `file_name`.
pub fn apply_editorconfig(text: &str, file_name: &str, mut indent: Indent) -> Indent {
    let mut matches = false;
    let (mut style, mut size, mut tab_width) = (None::<bool>, None::<usize>, None::<usize>);
    let flush = |matches: bool,
                 style: &mut Option<bool>,
                 size: &mut Option<usize>,
                 tab_width: &mut Option<usize>,
                 indent: &mut Indent| {
        if matches {
            if let Some(t) = style.take() {
                indent.tabs = t;
            }
            if let Some(w) = tab_width.take() {
                indent.size = w;
            }
            if let Some(s) = size.take() {
                indent.size = s;
            }
        }
        *style = None;
        *size = None;
        *tab_width = None;
    };
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('#') || line.starts_with(';') || line.is_empty() {
            continue;
        }
        if let Some(sec) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            flush(matches, &mut style, &mut size, &mut tab_width, &mut indent);
            matches = glob_matches(sec, file_name);
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let (k, v) = (k.trim().to_ascii_lowercase(), v.trim().to_ascii_lowercase());
        match k.as_str() {
            "indent_style" => style = Some(v == "tab"),
            "indent_size" => size = v.parse().ok().filter(|n| (1..=16).contains(n)),
            "tab_width" => tab_width = v.parse().ok().filter(|n| (1..=16).contains(n)),
            _ => {}
        }
    }
    flush(matches, &mut style, &mut size, &mut tab_width, &mut indent);
    indent
}

/// The `.editorconfig` section patterns that matter here: `*`, `*.ext`, `*.{a,b}`, a literal name, `**`.
fn glob_matches(section: &str, name: &str) -> bool {
    let section = section.trim_start_matches("**/").trim_start_matches('/');
    if section == "*" || section == "**" {
        return true;
    }
    if let Some(list) = section
        .strip_prefix("*.{")
        .and_then(|s| s.strip_suffix('}'))
    {
        return list
            .split(',')
            .any(|e| name.ends_with(&format!(".{}", e.trim())));
    }
    if let Some(ext) = section.strip_prefix("*.") {
        return name.ends_with(&format!(".{ext}"));
    }
    if let Some(list) = section.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
        return list.split(',').any(|n| n.trim() == name);
    }
    section == name
}

/// The partner of an opening bracket or quote.
pub fn closer_for(open: char) -> Option<char> {
    match open {
        '(' => Some(')'),
        '[' => Some(']'),
        '{' => Some('}'),
        '"' => Some('"'),
        '\'' => Some('\''),
        '`' => Some('`'),
        _ => None,
    }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// What typing `c` does at the cursor, given the characters around it.
#[derive(Debug, PartialEq, Eq)]
pub enum Typed {
    /// Nothing special: insert `c` as usual.
    Plain,
    /// Insert the pair and leave the cursor between.
    Pair(char),
    /// The partner is already next: step over it instead of typing.
    StepOver,
    /// Surround the selection.
    Surround(char),
}

/// Decide what typing `c` does. `prev` and `next` are the characters around the cursor on its line; `selected` is
/// whether text is selected; `lang` tells Rust lifetimes (`'a`) from quotes.
pub fn on_type(
    c: char,
    prev: Option<char>,
    next: Option<char>,
    selected: bool,
    lang: &str,
) -> Typed {
    if let Some(close) = closer_for(c) {
        if selected {
            return Typed::Surround(close);
        }
        let quote = matches!(c, '"' | '\'' | '`');
        if quote && next == Some(c) {
            return Typed::StepOver;
        }
        // A quote right after a word is an apostrophe, a prime or a Rust lifetime, not the start of a string.
        if quote && (prev.is_some_and(is_word) || (lang == "rust" && c == '\'')) {
            return Typed::Plain;
        }
        // A pair is only written when what follows cannot be confused by it.
        let ok = next.is_none_or(|n| {
            n.is_whitespace() || matches!(n, ')' | ']' | '}' | ',' | ';' | ':' | '.')
        });
        if ok && !(quote && next.is_some_and(is_word)) {
            return Typed::Pair(close);
        }
        return Typed::Plain;
    }
    if matches!(c, ')' | ']' | '}') && next == Some(c) && !selected {
        return Typed::StepOver;
    }
    Typed::Plain
}

/// Whether backspace between `prev` and `next` removes the pair (`(|)`, `"|"`).
pub fn removes_pair(prev: Option<char>, next: Option<char>) -> bool {
    matches!((prev, next), (Some(p), Some(n)) if closer_for(p) == Some(n))
}

/// The text Enter inserts, and where the cursor ends relative to its start, when the line before the cursor is
/// `before` and after it `after`. `base` is the indentation already on the line.
pub fn newline_text(
    before: &str,
    after: &str,
    base: &str,
    unit: &str,
    lang: &str,
) -> (String, usize) {
    let trimmed = before.trim_end();
    let opener = trimmed.chars().last();
    let next = after.trim_start().chars().next();
    let opens_block = matches!(opener, Some('{' | '[' | '('))
        || (matches!(lang, "python" | "yaml") && opener == Some(':'))
        || (lang == "ruby"
            && [
                "do", "then", "begin", "def", "class", "if", "else", "elsif", "while", "unless",
            ]
            .iter()
            .any(|k| trimmed.ends_with(k) || trimmed.split_whitespace().next() == Some(*k)));
    if !opens_block {
        let text = format!("\n{base}");
        let n = text.chars().count();
        return (text, n);
    }
    let inner = format!("{base}{unit}");
    // Between a bracket and its partner (`{|}`): the partner goes on its own line below.
    let between = matches!(
        (opener, next),
        (Some('{'), Some('}')) | (Some('['), Some(']')) | (Some('('), Some(')'))
    );
    if between {
        let first = format!("\n{inner}");
        let cursor = first.chars().count();
        (format!("{first}\n{base}"), cursor)
    } else {
        let text = format!("\n{inner}");
        let n = text.chars().count();
        (text, n)
    }
}

/// When a closing bracket is typed on a line that holds only indentation, the indentation shrinks one level.
pub fn dedent_for_closer(line_before_cursor: &str, c: char, unit: &str) -> Option<usize> {
    if !matches!(c, ')' | ']' | '}')
        || line_before_cursor.is_empty()
        || !line_before_cursor.chars().all(|x| x == ' ' || x == '\t')
    {
        return None;
    }
    line_before_cursor
        .strip_suffix(unit)
        .map(|rest| rest.chars().count())
        .or_else(|| {
            // A line indented with other characters than the unit: remove up to one unit's width of spaces.
            let n = unit.chars().count();
            (line_before_cursor.chars().count() >= n && line_before_cursor.ends_with(' '))
                .then(|| line_before_cursor.chars().count() - n)
        })
}

/// The index (in characters) of the bracket that matches the one at `idx`, searching at most `limit` characters.
/// Brackets inside strings and `//` or `#` comments on the same line are not told apart: this is a hint for the eye.
pub fn matching_bracket(text: &[char], idx: usize, limit: usize) -> Option<usize> {
    let c = *text.get(idx)?;
    let (open, close, forward) = match c {
        '(' => ('(', ')', true),
        '[' => ('[', ']', true),
        '{' => ('{', '}', true),
        ')' => ('(', ')', false),
        ']' => ('[', ']', false),
        '}' => ('{', '}', false),
        _ => return None,
    };
    let mut depth = 0usize;
    if forward {
        for (i, ch) in text.iter().enumerate().skip(idx).take(limit) {
            if *ch == open {
                depth += 1;
            } else if *ch == close {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
        }
    } else {
        let lo = idx.saturating_sub(limit);
        for i in (lo..=idx).rev() {
            let ch = text[i];
            if ch == close {
                depth += 1;
            } else if ch == open {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editorconfig_sections_apply_in_order_for_matching_files() {
        let cfg = "root = true\n[*]\nindent_style = space\nindent_size = 4\n[*.{js,ts}]\nindent_size = 2\n[Makefile]\nindent_style = tab\n[*.md]\nindent_size = 8\n";
        let d = Indent::default();
        assert_eq!(
            apply_editorconfig(cfg, "a.rs", d),
            Indent {
                tabs: false,
                size: 4
            }
        );
        assert_eq!(
            apply_editorconfig(cfg, "app.ts", d),
            Indent {
                tabs: false,
                size: 2
            }
        );
        assert!(apply_editorconfig(cfg, "Makefile", d).tabs);
        assert_eq!(apply_editorconfig(cfg, "x.md", d).size, 8);
        // Bad values are ignored.
        assert_eq!(
            apply_editorconfig("[*]\nindent_size = 99\nindent_style = tab\n", "a", d),
            Indent {
                tabs: true,
                size: 4
            }
        );
    }

    #[test]
    fn the_nearest_editorconfig_wins_and_root_stops_the_search() {
        let base = std::env::temp_dir().join(format!("mz-ec-{}", std::process::id()));
        let sub = base.join("a/b");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(base.join(".editorconfig"), "[*]\nindent_size = 8\n").unwrap();
        std::fs::write(
            base.join("a/.editorconfig"),
            "root = true\n[*]\nindent_style = tab\n",
        )
        .unwrap();
        // The file in a/b sees a/.editorconfig (root) and never the one above it.
        assert_eq!(
            indent_for(Some(&sub.join("x.rs")), "rust"),
            Indent {
                tabs: true,
                size: 4
            }
        );
        std::fs::remove_dir_all(&base).unwrap();
        // Without any file the language decides.
        assert_eq!(
            indent_for(None, "go"),
            Indent {
                tabs: true,
                size: 4
            }
        );
        assert_eq!(indent_for(None, "typescript").unit(), "  ");
        assert_eq!(indent_for(None, "rust").unit(), "    ");
    }

    #[test]
    fn brackets_and_quotes_pair_up_only_where_it_helps() {
        let t = |c, p, n, sel, lang| on_type(c, p, n, sel, lang);
        assert_eq!(t('(', Some(' '), None, false, "rust"), Typed::Pair(')'));
        assert_eq!(t('{', None, None, false, "rust"), Typed::Pair('}'));
        assert_eq!(
            t('(', Some('f'), Some(')'), false, "rust"),
            Typed::Pair(')')
        );
        assert_eq!(
            t('(', None, Some('x'), false, "rust"),
            Typed::Plain,
            "no pair before a word"
        );
        assert_eq!(t('"', Some(' '), None, false, "rust"), Typed::Pair('"'));
        assert_eq!(
            t('"', Some('a'), None, false, "rust"),
            Typed::Plain,
            "after a word it is not a string start"
        );
        assert_eq!(
            t('\'', Some(' '), None, false, "rust"),
            Typed::Plain,
            "Rust lifetimes"
        );
        assert_eq!(t('\'', Some(' '), None, false, "python"), Typed::Pair('\''));
        assert_eq!(t('"', Some('a'), Some('"'), false, "rust"), Typed::StepOver);
        assert_eq!(t(')', Some('x'), Some(')'), false, "rust"), Typed::StepOver);
        assert_eq!(t(')', Some('x'), Some(']'), false, "rust"), Typed::Plain);
        assert_eq!(t('(', None, None, true, "rust"), Typed::Surround(')'));
        assert_eq!(t('a', None, None, false, "rust"), Typed::Plain);
        assert!(removes_pair(Some('('), Some(')')) && removes_pair(Some('"'), Some('"')));
        assert!(!removes_pair(Some('('), Some(']')) && !removes_pair(None, Some(')')));
    }

    #[test]
    fn enter_indents_after_openers_and_splits_a_pair() {
        let u = "    ";
        assert_eq!(
            newline_text("fn a() {", "", "", u, "rust"),
            ("\n    ".into(), 5)
        );
        assert_eq!(
            newline_text("fn a() {", "}", "", u, "rust"),
            ("\n    \n".into(), 5)
        );
        assert_eq!(
            newline_text("  call(", ")", "  ", u, "rust"),
            ("\n      \n  ".into(), 7)
        );
        assert_eq!(
            newline_text("let x = 1;", "", "  ", u, "rust"),
            ("\n  ".into(), 3)
        );
        assert_eq!(
            newline_text("def f():", "", "", u, "python"),
            ("\n    ".into(), 5)
        );
        assert_eq!(
            newline_text("x = {a: 1}", "", "", u, "python"),
            ("\n".into(), 1),
            "a closed block adds no level"
        );
        assert_eq!(
            newline_text("if x:", "", "", u, "rust"),
            ("\n".into(), 1),
            ": only means a block in Python and YAML"
        );
        assert_eq!(
            newline_text("key:", "", "  ", "  ", "yaml"),
            ("\n    ".into(), 5)
        );
    }

    #[test]
    fn a_closing_bracket_on_an_indented_empty_line_dedents() {
        assert_eq!(dedent_for_closer("        ", '}', "    "), Some(4));
        assert_eq!(dedent_for_closer("\t\t", '}', "\t"), Some(1));
        assert_eq!(dedent_for_closer("    x", '}', "    "), None);
        assert_eq!(dedent_for_closer("", '}', "    "), None);
        assert_eq!(dedent_for_closer("    ", 'a', "    "), None);
    }

    #[test]
    fn matching_brackets_are_found_both_ways_with_nesting() {
        let t: Vec<char> = "f(a[1], (b))".chars().collect();
        assert_eq!(matching_bracket(&t, 1, 100), Some(11));
        assert_eq!(matching_bracket(&t, 11, 100), Some(1));
        assert_eq!(matching_bracket(&t, 3, 100), Some(5));
        assert_eq!(matching_bracket(&t, 8, 100), Some(10));
        assert_eq!(matching_bracket(&t, 0, 100), None, "not a bracket");
        let open: Vec<char> = "(((".chars().collect();
        assert_eq!(matching_bracket(&open, 0, 100), None, "no partner");
        assert_eq!(matching_bracket(&t, 1, 3), None, "beyond the search limit");
    }
}
