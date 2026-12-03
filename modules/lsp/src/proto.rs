//! LSP wire format: message framing, request bodies and answer parsing. Pure functions, easy to test.

use std::io::BufRead;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::Event;

/// Largest message accepted from a server.
pub const MAX_MESSAGE: usize = 16 * 1024 * 1024;
/// Most diagnostics kept per file.
const MAX_DIAGS: usize = 500;

/// Diagnostic severity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiagSeverity {
    Error,
    Warning,
    Info,
    Hint,
}

/// A problem in a file. Lines are 0-based, columns are UTF-16 units as the server sent them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diag {
    pub line: usize,
    pub start: usize,
    pub end: usize,
    pub severity: DiagSeverity,
    pub message: String,
}

/// A place in a file (0-based line, UTF-16 column).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Location {
    pub path: PathBuf,
    pub line: usize,
    pub col: usize,
}

/// `Content-Length` framing.
pub fn frame(msg: &Value) -> Vec<u8> {
    let body = msg.to_string();
    let mut out = format!("Content-Length: {}\r\n\r\n", body.len()).into_bytes();
    out.extend_from_slice(body.as_bytes());
    out
}

/// Read one framed message. `Ok(None)` at end of stream or on a message that cannot be accepted.
pub fn read_message<R: BufRead>(r: &mut R) -> std::io::Result<Option<Value>> {
    let mut len: Option<usize> = None;
    loop {
        let mut line = String::new();
        if r.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some(v) = line.strip_prefix("Content-Length:") {
            len = v.trim().parse().ok();
        }
    }
    let Some(len) = len.filter(|l| *l <= MAX_MESSAGE) else {
        return Ok(None);
    };
    let mut body = vec![0; len];
    r.read_exact(&mut body)?;
    Ok(serde_json::from_slice(&body).ok().or(Some(Value::Null)))
}

/// Percent-encode a path into a `file://` URI.
pub fn path_to_uri(path: &Path) -> String {
    let mut out = String::from("file://");
    for b in path.to_string_lossy().bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// The file path of a `file://` URI (`None` for other schemes or bad escapes).
pub fn uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = rest.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok().map(PathBuf::from)
}

/// UTF-16 column of character column `col` in `line`.
pub fn utf16_col(line: &str, col: usize) -> usize {
    line.chars().take(col).map(char::len_utf16).sum()
}

/// Character column of UTF-16 column `utf16` in `line` (clamped to the line end).
pub fn char_col(line: &str, utf16: usize) -> usize {
    let mut units = 0;
    for (i, c) in line.chars().enumerate() {
        if units >= utf16 {
            return i;
        }
        units += c.len_utf16();
    }
    line.chars().count()
}

pub(crate) fn initialize_params(root: &Path) -> Value {
    json!({
        "processId": std::process::id(),
        "rootUri": path_to_uri(root),
        "workspaceFolders": [{"uri": path_to_uri(root), "name": root.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned())}],
        "capabilities": {
            "textDocument": {
                "synchronization": {"didSave": false},
                "publishDiagnostics": {"relatedInformation": false},
                "definition": {"linkSupport": false},
                "signatureHelp": {
                    "signatureInformation": {
                        "documentationFormat": ["plaintext", "markdown"],
                        "parameterInformation": {"labelOffsetSupport": true},
                        "activeParameterSupport": true
                    }
                },
                "completion": {
                    "completionItem": {
                        "snippetSupport": false,
                        "documentationFormat": ["plaintext"],
                        "resolveSupport": {"properties": ["detail", "documentation", "additionalTextEdits"]}
                    }
                },
                "rename": {"prepareSupport": false},
                "formatting": {"dynamicRegistration": false},
                "references": {"dynamicRegistration": false},
                "documentSymbol": {"hierarchicalDocumentSymbolSupport": true}
            },
            "workspace": {"workspaceEdit": {"documentChanges": true}},
            "window": {"workDoneProgress": true}
        }
    })
}

pub(crate) fn did_open(path: &Path, lang: &str, text: &str) -> Value {
    json!({"textDocument": {"uri": path_to_uri(path), "languageId": lang, "version": 1, "text": text}})
}

pub(crate) fn did_change(path: &Path, version: i64, text: &str) -> Value {
    json!({"textDocument": {"uri": path_to_uri(path), "version": version}, "contentChanges": [{"text": text}]})
}

/// One replaced range, as an LSP incremental change: `(start line, start UTF-16 column, end line, end UTF-16 column, new text)`.
pub type RangeChange = (usize, usize, usize, usize, String);

/// The smallest single range that turns `old` into `new` (common start and end are kept). `None` when equal.
pub fn single_change(old: &str, new: &str) -> Option<RangeChange> {
    if old == new {
        return None;
    }
    let (o, n): (Vec<char>, Vec<char>) = (old.chars().collect(), new.chars().collect());
    let prefix = o.iter().zip(&n).take_while(|(a, b)| a == b).count();
    let max_suffix = o.len().min(n.len()) - prefix;
    let suffix = o
        .iter()
        .rev()
        .zip(n.iter().rev())
        .take(max_suffix)
        .take_while(|(a, b)| a == b)
        .count();
    // (line, utf16 column) of a char index in `old`.
    let at = |idx: usize| {
        let mut line = 0;
        let mut col = 0;
        for c in &o[..idx] {
            if *c == '\n' {
                line += 1;
                col = 0;
            } else {
                col += c.len_utf16();
            }
        }
        (line, col)
    };
    let (sl, sc) = at(prefix);
    let (el, ec) = at(o.len() - suffix);
    let inserted: String = n[prefix..n.len() - suffix].iter().collect();
    Some((sl, sc, el, ec, inserted))
}

pub(crate) fn did_change_range(path: &Path, version: i64, c: &RangeChange) -> Value {
    json!({
        "textDocument": {"uri": path_to_uri(path), "version": version},
        "contentChanges": [{
            "range": {"start": {"line": c.0, "character": c.1}, "end": {"line": c.2, "character": c.3}},
            "text": c.4
        }]
    })
}

/// Whether an `initialize` answer says the server wants incremental changes (`textDocumentSync` 2 or `{change: 2}`).
pub(crate) fn wants_incremental(init_result: &Value) -> bool {
    let sync = &init_result["capabilities"]["textDocumentSync"];
    sync.as_u64() == Some(2) || sync.get("change").and_then(Value::as_u64) == Some(2)
}

pub(crate) fn position_params(path: &Path, line: usize, utf16: usize) -> Value {
    json!({"textDocument": {"uri": path_to_uri(path)}, "position": {"line": line, "character": utf16}})
}

fn position(v: &Value) -> Option<(usize, usize)> {
    Some((
        usize::try_from(v.get("line")?.as_u64()?).ok()?,
        usize::try_from(v.get("character")?.as_u64()?).ok()?,
    ))
}

fn severity(n: Option<u64>) -> DiagSeverity {
    match n {
        Some(1) => DiagSeverity::Error,
        Some(2) => DiagSeverity::Warning,
        Some(3) => DiagSeverity::Info,
        Some(4) => DiagSeverity::Hint,
        _ => DiagSeverity::Warning,
    }
}

/// Parse a `publishDiagnostics` notification's params.
pub fn parse_diagnostics(params: &Value) -> Option<(PathBuf, Vec<Diag>)> {
    let path = uri_to_path(params.get("uri")?.as_str()?)?;
    let diags = params
        .get("diagnostics")?
        .as_array()?
        .iter()
        .filter_map(|d| {
            let r = d.get("range")?;
            let (line, start) = position(r.get("start")?)?;
            let (end_line, end) = position(r.get("end")?)?;
            Some(Diag {
                line,
                start,
                // Multi-line ranges are underlined to the end of their first line only.
                end: if end_line == line { end } else { usize::MAX },
                severity: severity(d.get("severity").and_then(Value::as_u64)),
                message: d
                    .get("message")?
                    .as_str()?
                    .lines()
                    .next()
                    .unwrap_or("")
                    .to_owned(),
            })
        })
        .take(MAX_DIAGS)
        .collect();
    Some((path, diags))
}

/// Parse the result of a definition request (a location, a list of them, or location links).
pub fn parse_locations(result: &Value) -> Vec<Location> {
    let one = |v: &Value| -> Option<Location> {
        let uri = v.get("uri").or_else(|| v.get("targetUri"))?.as_str()?;
        let range = v.get("range").or_else(|| v.get("targetSelectionRange"))?;
        let (line, col) = position(range.get("start")?)?;
        Some(Location {
            path: uri_to_path(uri)?,
            line,
            col,
        })
    };
    match result {
        Value::Array(a) => a.iter().filter_map(one).collect(),
        Value::Object(_) => one(result).into_iter().collect(),
        _ => Vec::new(),
    }
}

/// One completion offered by a server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Completion {
    pub label: String,
    /// Short extra text (a type or signature), may be empty.
    pub detail: String,
    /// Text to insert (snippet placeholders already reduced to plain text).
    pub insert: String,
    /// Changes elsewhere in the file that come with it, such as the `import` line of a class (UTF-16 columns).
    pub extra: Vec<TextEdit>,
}

/// Most completions kept from one answer.
const MAX_COMPLETIONS: usize = 200;
/// Most extra edits (imports) accepted with one suggestion.
const MAX_EXTRA_EDITS: usize = 16;
/// Most hover text kept (characters).
const MAX_HOVER: usize = 1200;

/// Reduce an LSP snippet to plain text: `$0`, `$1` vanish, `${1:name}` becomes `name`, `\$` is a dollar sign.
pub fn plain_snippet(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '\\' if i + 1 < chars.len() => {
                out.push(chars[i + 1]);
                i += 2;
            }
            '$' if i + 1 < chars.len() && chars[i + 1].is_ascii_digit() => {
                i += 1;
                while i < chars.len() && chars[i].is_ascii_digit() {
                    i += 1;
                }
            }
            '$' if i + 1 < chars.len() && chars[i + 1] == '{' => {
                // `${1:default}` keeps the default, `${1}` keeps nothing.
                let mut j = i + 2;
                while j < chars.len() && chars[j].is_ascii_digit() {
                    j += 1;
                }
                if j < chars.len() && chars[j] == ':' {
                    j += 1;
                    let mut depth = 1;
                    while j < chars.len() {
                        match chars[j] {
                            '{' => {
                                depth += 1;
                                out.push('{');
                            }
                            '}' => {
                                depth -= 1;
                                if depth == 0 {
                                    break;
                                }
                                out.push('}');
                            }
                            c => out.push(c),
                        }
                        j += 1;
                    }
                } else {
                    while j < chars.len() && chars[j] != '}' {
                        j += 1;
                    }
                }
                i = j + 1;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    out
}

/// Parse a completion answer (a list, or `{ items: [...] }`).
pub fn parse_completions(result: &Value) -> Vec<Completion> {
    let items = match result {
        Value::Array(a) => a.as_slice(),
        Value::Object(o) => o
            .get("items")
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice),
        _ => &[],
    };
    // Servers rank their own suggestions with `sortText`; keeping that order matters when the list is cut.
    let mut ranked: Vec<(&str, &Value)> = items
        .iter()
        .map(|it| {
            // Without `sortText` the server's own order stays (the sort below is stable).
            let key = it.get("sortText").and_then(Value::as_str).unwrap_or("");
            (key, it)
        })
        .collect();
    ranked.sort_by(|a, b| a.0.cmp(b.0));
    ranked
        .into_iter()
        .map(|(_, it)| it)
        .filter_map(|it| {
            let label = it.get("label")?.as_str()?.trim().to_owned();
            if label.is_empty() {
                return None;
            }
            let raw = it
                .get("textEdit")
                .and_then(|e| e.get("newText"))
                .and_then(Value::as_str)
                .or_else(|| it.get("insertText").and_then(Value::as_str))
                .unwrap_or(&label);
            let snippet = it.get("insertTextFormat").and_then(Value::as_u64) == Some(2);
            let insert = if snippet {
                plain_snippet(raw)
            } else {
                raw.to_owned()
            };
            let detail = it
                .get("detail")
                .and_then(Value::as_str)
                .unwrap_or("")
                .lines()
                .next()
                .unwrap_or("")
                .to_owned();
            let extra = it
                .get("additionalTextEdits")
                .and_then(|e| parse_text_edits(e).ok())
                .filter(|e| e.len() <= MAX_EXTRA_EDITS)
                .unwrap_or_default();
            Some(Completion {
                label,
                detail,
                insert,
                extra,
            })
        })
        .take(MAX_COMPLETIONS)
        .collect()
}

/// Parse a hover answer into plain text lines: markdown fences and decoration are dropped.
pub fn parse_hover(result: &Value) -> Vec<String> {
    fn text_of(v: &Value) -> String {
        match v {
            Value::String(s) => s.clone(),
            Value::Object(o) => o
                .get("value")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
            Value::Array(a) => a.iter().map(text_of).collect::<Vec<_>>().join("\n"),
            _ => String::new(),
        }
    }
    let raw = result.get("contents").map(text_of).unwrap_or_default();
    let mut out = Vec::new();
    let mut chars = 0usize;
    for line in raw.lines() {
        let l = line.trim_end();
        if l.trim_start().starts_with("```") || l.trim() == "---" {
            continue;
        }
        let l: String = l
            .chars()
            .filter(|c| !c.is_control() || *c == '\t')
            .collect();
        chars += l.chars().count();
        if chars > MAX_HOVER {
            break;
        }
        out.push(l.replace('\t', "    "));
    }
    while out.first().is_some_and(|l| l.trim().is_empty()) {
        out.remove(0);
    }
    while out.last().is_some_and(|l| l.trim().is_empty()) {
        out.pop();
    }
    out
}

/// What a server says about the call being typed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signature {
    /// The whole signature, `fn push(&mut self, value: T)`.
    pub label: String,
    /// The parameter the cursor is on, when the server says which.
    pub active: Option<String>,
    /// First line of the documentation, may be empty.
    pub doc: String,
}

/// Longest signature or documentation line kept (characters).
const MAX_SIGNATURE: usize = 240;

fn one_line(s: &str, max: usize) -> String {
    let line = s
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with("```"))
        .unwrap_or("");
    line.chars().filter(|c| !c.is_control()).take(max).collect()
}

/// UTF-16 range `[from, to)` of `s`, as text.
fn utf16_slice(s: &str, from: usize, to: usize) -> String {
    let mut out = String::new();
    let mut at = 0;
    for c in s.chars() {
        if at >= to {
            break;
        }
        if at >= from {
            out.push(c);
        }
        at += c.len_utf16();
    }
    out
}

/// Parse a `signatureHelp` answer: the active signature and its active parameter.
pub fn parse_signature_help(result: &Value) -> Option<Signature> {
    let sigs = result.get("signatures")?.as_array()?;
    let index = result
        .get("activeSignature")
        .and_then(Value::as_u64)
        .and_then(|n| usize::try_from(n).ok())
        .unwrap_or(0);
    let sig = sigs.get(index).or_else(|| sigs.first())?;
    let label = one_line(sig.get("label")?.as_str()?, MAX_SIGNATURE);
    if label.is_empty() {
        return None;
    }
    let active_index = sig
        .get("activeParameter")
        .or_else(|| result.get("activeParameter"))
        .and_then(Value::as_u64)
        .and_then(|n| usize::try_from(n).ok());
    let active = active_index
        .and_then(|i| sig.get("parameters")?.as_array()?.get(i))
        .and_then(|p| match p.get("label")? {
            Value::String(s) => Some(one_line(s, 80)),
            Value::Array(r) => {
                let from = usize::try_from(r.first()?.as_u64()?).ok()?;
                let to = usize::try_from(r.get(1)?.as_u64()?).ok()?;
                Some(one_line(
                    &utf16_slice(sig.get("label")?.as_str()?, from, to),
                    80,
                ))
            }
            _ => None,
        })
        .filter(|s| !s.is_empty());
    let doc = sig
        .get("documentation")
        .map(|d| match d {
            Value::String(s) => s.clone(),
            other => other
                .get("value")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
        })
        .map(|d| one_line(&d, 120))
        .unwrap_or_default();
    Some(Signature { label, active, doc })
}

/// One change in a file. Positions are 0-based lines and UTF-16 columns, as the server sent them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextEdit {
    pub start: (usize, usize),
    pub end: (usize, usize),
    pub new_text: String,
}

/// All the changes for one file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEdit {
    pub path: PathBuf,
    pub edits: Vec<TextEdit>,
}

/// Most files and most edits accepted from one rename (a server is untrusted).
pub const MAX_EDIT_FILES: usize = 500;
pub const MAX_EDITS: usize = 20_000;
/// Longest replacement text accepted.
const MAX_EDIT_TEXT: usize = 256 * 1024;

fn parse_edit(e: &Value) -> Option<TextEdit> {
    let r = e.get("range")?;
    let new_text = e.get("newText")?.as_str()?;
    if new_text.len() > MAX_EDIT_TEXT {
        return None;
    }
    Some(TextEdit {
        start: position(r.get("start")?)?,
        end: position(r.get("end")?)?,
        new_text: new_text.to_owned(),
    })
}

/// Parse the answer to `textDocument/formatting`: a list of edits (or null for "nothing to change").
pub fn parse_text_edits(result: &Value) -> Result<Vec<TextEdit>, String> {
    let Some(list) = result.as_array() else {
        return Ok(Vec::new());
    };
    if list.len() > MAX_EDITS {
        return Err("the server asked for more changes than this editor accepts".into());
    }
    list.iter()
        .map(|e| {
            parse_edit(e).ok_or_else(|| "the server sent an edit that cannot be read".to_owned())
        })
        .collect()
}

/// A named place in a file, from `textDocument/documentSymbol`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Symbol {
    pub name: String,
    /// `function`, `class`, `field` ...
    pub kind: &'static str,
    /// 0-based line and UTF-16 column of the name.
    pub line: usize,
    pub col: usize,
    /// The symbol it is inside (a method's class), empty at top level.
    pub container: String,
}

/// Most symbols kept.
const MAX_SYMBOLS: usize = 5_000;

fn symbol_kind(n: u64) -> &'static str {
    match n {
        1 => "file",
        2 => "module",
        3 => "namespace",
        4 => "package",
        5 => "class",
        6 => "method",
        7 => "property",
        8 => "field",
        9 => "constructor",
        10 => "enum",
        11 => "interface",
        12 => "function",
        13 => "variable",
        14 => "constant",
        15 => "string",
        16 => "number",
        17 => "boolean",
        18 => "array",
        19 => "object",
        20 => "key",
        21 => "null",
        22 => "enum member",
        23 => "struct",
        24 => "event",
        25 => "operator",
        26 => "type",
        _ => "symbol",
    }
}

/// Parse `textDocument/documentSymbol`: either a tree (`DocumentSymbol`, with children) or a flat list
/// (`SymbolInformation`). The tree is flattened, parents first.
pub fn parse_symbols(result: &Value) -> Vec<Symbol> {
    fn walk(v: &Value, container: &str, out: &mut Vec<Symbol>, depth: usize) {
        if out.len() >= MAX_SYMBOLS || depth > 32 {
            return;
        }
        let Some(name) = v.get("name").and_then(Value::as_str) else {
            return;
        };
        let name: String = name.chars().filter(|c| !c.is_control()).take(120).collect();
        let kind = symbol_kind(v.get("kind").and_then(Value::as_u64).unwrap_or(0));
        // DocumentSymbol has `selectionRange`; SymbolInformation has `location.range`.
        let start = v
            .get("selectionRange")
            .or_else(|| v.get("range"))
            .or_else(|| v.get("location").and_then(|l| l.get("range")))
            .and_then(|r| position(r.get("start")?));
        let Some((line, col)) = start else {
            return;
        };
        let own_container = v
            .get("containerName")
            .and_then(Value::as_str)
            .unwrap_or(container)
            .chars()
            .filter(|c| !c.is_control())
            .take(80)
            .collect::<String>();
        out.push(Symbol {
            name: name.clone(),
            kind,
            line,
            col,
            container: own_container,
        });
        if let Some(children) = v.get("children").and_then(Value::as_array) {
            for c in children {
                walk(c, &name, out, depth + 1);
            }
        }
    }
    let mut out = Vec::new();
    if let Some(list) = result.as_array() {
        for v in list {
            walk(v, "", &mut out, 0);
        }
    }
    out
}

/// Parse a `WorkspaceEdit` (`changes` or `documentChanges`). Creating, renaming or deleting files is refused: a
/// rename of a symbol only changes text.
pub fn parse_workspace_edit(result: &Value) -> Result<Vec<FileEdit>, String> {
    if result.is_null() {
        return Ok(Vec::new());
    }
    let mut files: Vec<FileEdit> = Vec::new();
    let mut total = 0usize;
    let mut add = |uri: &str, edits: &[Value]| -> Result<(), String> {
        let path = uri_to_path(uri).ok_or("the server named a file that is not a local path")?;
        let parsed: Vec<TextEdit> = edits
            .iter()
            .map(|e| parse_edit(e).ok_or("the server sent an edit that cannot be read"))
            .collect::<Result<_, _>>()?;
        total += parsed.len();
        if total > MAX_EDITS || files.len() >= MAX_EDIT_FILES {
            return Err("the server asked for more changes than this editor accepts".into());
        }
        match files.iter_mut().find(|f| f.path == path) {
            Some(f) => f.edits.extend(parsed),
            None => files.push(FileEdit {
                path,
                edits: parsed,
            }),
        }
        Ok(())
    };
    if let Some(dc) = result.get("documentChanges").and_then(Value::as_array) {
        for item in dc {
            if item.get("kind").is_some() {
                return Err(
                    "the server wants to create, rename or delete files; that is not done here"
                        .into(),
                );
            }
            let uri = item
                .get("textDocument")
                .and_then(|t| t.get("uri"))
                .and_then(Value::as_str)
                .ok_or("the server sent a change without a file")?;
            let edits = item
                .get("edits")
                .and_then(Value::as_array)
                .ok_or("the server sent a change without edits")?;
            add(uri, edits)?;
        }
    } else if let Some(ch) = result.get("changes").and_then(Value::as_object) {
        for (uri, edits) in ch {
            add(uri, edits.as_array().map_or(&[][..], Vec::as_slice))?;
        }
    }
    Ok(files)
}

/// Byte offset in `text` of a 0-based line and UTF-16 column (columns past the end of a line stop at its end).
fn byte_offset(text: &str, starts: &[usize], line: usize, utf16: usize) -> Option<usize> {
    let start = *starts.get(line)?;
    let end = starts.get(line + 1).copied().unwrap_or(text.len());
    let body = text[start..end].trim_end_matches(['\n', '\r']);
    let mut units = 0;
    for (i, c) in body.char_indices() {
        if units >= utf16 {
            return Some(start + i);
        }
        units += c.len_utf16();
    }
    Some(start + body.len())
}

/// Apply edits to a text. Edits must not overlap; they all refer to the text as it is before any of them.
pub fn apply_edits(text: &str, edits: &[TextEdit]) -> Result<String, String> {
    let mut starts = vec![0usize];
    starts.extend(text.match_indices('\n').map(|(i, _)| i + 1));
    let mut spans = Vec::with_capacity(edits.len());
    for e in edits {
        let from = byte_offset(text, &starts, e.start.0, e.start.1)
            .ok_or("an edit points past the end of the file")?;
        let to = byte_offset(text, &starts, e.end.0, e.end.1)
            .ok_or("an edit points past the end of the file")?;
        if to < from {
            return Err("an edit ends before it starts".into());
        }
        spans.push((from, to, e.new_text.as_str()));
    }
    spans.sort_by_key(|(from, to, _)| (*from, *to));
    if spans.windows(2).any(|w| w[0].1 > w[1].0) {
        return Err("two edits overlap".into());
    }
    let mut out = text.to_owned();
    for (from, to, new) in spans.into_iter().rev() {
        out.replace_range(from..to, new);
    }
    Ok(out)
}

/// The answer to a request the server sent us (it has both `method` and `id`): empty, as a client with no
/// configuration and no extra features would give. `None` for anything else.
pub(crate) fn reply_to_server_request(msg: &Value) -> Option<Value> {
    let method = msg.get("method")?.as_str()?;
    let id = msg.get("id")?.clone();
    if !(id.is_i64() || id.is_u64() || id.is_string()) {
        return None;
    }
    let result = if method == "workspace/configuration" {
        let n = msg
            .get("params")
            .and_then(|p| p.get("items"))
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
        Value::Array(vec![Value::Null; n.min(64)])
    } else {
        Value::Null
    };
    Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
}

/// Cap on progress text: it goes to a status line.
const MAX_PROGRESS_TEXT: usize = 120;

fn progress_text(v: Option<&Value>) -> Option<String> {
    let t: String = v?
        .as_str()?
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_PROGRESS_TEXT)
        .collect();
    (!t.trim().is_empty()).then_some(t)
}

fn parse_progress(lang: &str, params: &Value) -> Option<Event> {
    use crate::ProgressStep;
    let token = match params.get("token")? {
        Value::String(s) => s.chars().take(80).collect(),
        Value::Number(n) => n.to_string(),
        _ => return None,
    };
    let value = params.get("value")?;
    let message = progress_text(value.get("message"));
    let percentage = value
        .get("percentage")
        .and_then(Value::as_u64)
        .map(|p| u32::try_from(p.min(100)).unwrap_or(100));
    let step = match value.get("kind")?.as_str()? {
        "begin" => ProgressStep::Begin {
            title: progress_text(value.get("title")).unwrap_or_default(),
            message,
            percentage,
        },
        "report" => ProgressStep::Report {
            message,
            percentage,
        },
        "end" => ProgressStep::End { message },
        _ => return None,
    };
    Some(Event::Progress {
        lang: lang.to_owned(),
        token,
        step,
    })
}

/// Turn a message from the server into an app event, if it is one we use.
pub(crate) fn event_from(lang: &str, msg: &Value) -> Option<Event> {
    if msg.get("method").and_then(Value::as_str) == Some("textDocument/publishDiagnostics") {
        let (path, diags) = parse_diagnostics(msg.get("params")?)?;
        return Some(Event::Diagnostics {
            lang: lang.to_owned(),
            path: path.to_string_lossy().into_owned(),
            diags,
        });
    }
    if msg.get("method").and_then(Value::as_str) == Some("$/progress") {
        return parse_progress(lang, msg.get("params")?);
    }
    // An answer to one of our requests (a server's own requests carry a `method` and are ignored).
    if msg.get("method").is_some() {
        return None;
    }
    let id = msg.get("id")?.as_i64()?;
    let result = msg.get("result").cloned().unwrap_or(Value::Null);
    Some(Event::Response {
        lang: lang.to_owned(),
        request: id,
        result,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn a_text_change_becomes_one_small_range() {
        assert_eq!(single_change("abc", "abc"), None);
        // Typing in the middle of a line.
        assert_eq!(
            single_change("fn a() {}\n", "fn ab() {}\n"),
            Some((0, 4, 0, 4, "b".into()))
        );
        // Deleting a line: the shared "t" of "two" and "three" stays, which is still exactly one range.
        assert_eq!(
            single_change("one\ntwo\nthree\n", "one\nthree\n"),
            Some((1, 1, 2, 1, String::new()))
        );
        // Positions count UTF-16 units: an astral character is two.
        assert_eq!(
            single_change("\u{1F600}x", "\u{1F600}yx"),
            Some((0, 2, 0, 2, "y".into()))
        );
        // Whole replacement, and appending at the end of the text.
        assert_eq!(single_change("a", "b"), Some((0, 0, 0, 1, "b".into())));
        assert_eq!(single_change("a\n", "a\nb"), Some((1, 0, 1, 0, "b".into())));
        // Applying the change gives back the new text.
        let (old, new) = ("let x = 1;\nlet y = 2;\n", "let x = 10;\nlet z = 2;\n");
        let c = single_change(old, new).unwrap();
        let edit = TextEdit {
            start: (c.0, c.1),
            end: (c.2, c.3),
            new_text: c.4,
        };
        assert_eq!(apply_edits(old, &[edit]).unwrap(), new);
    }

    #[test]
    fn incremental_sync_is_used_only_when_the_server_asks_for_it() {
        assert!(wants_incremental(
            &json!({"capabilities": {"textDocumentSync": 2}})
        ));
        assert!(wants_incremental(
            &json!({"capabilities": {"textDocumentSync": {"change": 2, "openClose": true}}})
        ));
        assert!(!wants_incremental(
            &json!({"capabilities": {"textDocumentSync": 1}})
        ));
        assert!(!wants_incremental(
            &json!({"capabilities": {"textDocumentSync": {"change": 1}}})
        ));
        assert!(!wants_incremental(&json!({})));
    }

    #[test]
    fn completions_keep_the_servers_ranking_and_carry_their_import_edits() {
        let result = json!({"isIncomplete": false, "items": [
            {"label": "zzz", "sortText": "2"},
            {"label": "List", "sortText": "0", "detail": "java.util.List",
             "additionalTextEdits": [{"range": {"start": {"line": 2, "character": 0}, "end": {"line": 2, "character": 0}}, "newText": "import java.util.List;\n"}]},
            {"label": "aaa", "sortText": "1"}]});
        let c = parse_completions(&result);
        assert_eq!(
            c.iter().map(|c| c.label.as_str()).collect::<Vec<_>>(),
            ["List", "aaa", "zzz"]
        );
        assert_eq!(c[0].extra.len(), 1);
        assert_eq!(c[0].extra[0].start, (2, 0));
        assert_eq!(c[0].extra[0].new_text, "import java.util.List;\n");
        assert!(c[1].extra.is_empty());
        // Too many extra edits from one suggestion: the suggestion stays, the edits are dropped.
        let many: Vec<Value> = (0..40)
            .map(|i| json!({"range": {"start": {"line": i, "character": 0}, "end": {"line": i, "character": 0}}, "newText": "x"}))
            .collect();
        let c = parse_completions(&json!([{"label": "a", "additionalTextEdits": many}]));
        assert!(c[0].extra.is_empty());
    }

    #[test]
    fn progress_messages_become_steps_and_hostile_ones_are_ignored() {
        use crate::ProgressStep::{Begin, End, Report};
        let begin = json!({"method": "$/progress", "params": {"token": "t1", "value": {"kind": "begin", "title": "Importing Maven project", "percentage": 0}}});
        let Some(Event::Progress { token, step, .. }) = event_from("java", &begin) else {
            panic!("a begin");
        };
        assert_eq!(token, "t1");
        assert_eq!(
            step,
            Begin {
                title: "Importing Maven project".into(),
                message: None,
                percentage: Some(0)
            }
        );
        let report = json!({"method": "$/progress", "params": {"token": 7, "value": {"kind": "report", "message": "a\u{1b}[31mb", "percentage": 4000}}});
        let Some(Event::Progress { token, step, .. }) = event_from("java", &report) else {
            panic!("a report");
        };
        assert_eq!(token, "7");
        assert_eq!(
            step,
            Report {
                message: Some("a[31mb".into()),
                percentage: Some(100)
            }
        );
        let end =
            json!({"method": "$/progress", "params": {"token": "t1", "value": {"kind": "end"}}});
        assert!(matches!(
            event_from("java", &end),
            Some(Event::Progress {
                step: End { .. },
                ..
            })
        ));
        for bad in [
            json!({"method": "$/progress", "params": {"token": [1], "value": {"kind": "end"}}}),
            json!({"method": "$/progress", "params": {"token": "x", "value": {"kind": "weird"}}}),
            json!({"method": "$/progress", "params": {"token": "x"}}),
            json!({"method": "$/progress"}),
        ] {
            assert_eq!(event_from("java", &bad), None, "{bad}");
        }
    }

    #[test]
    fn signature_help_names_the_active_parameter() {
        let r = json!({"signatures": [
            {"label": "fn a()", "parameters": []},
            {"label": "fn push(&mut self, value: T)", "documentation": {"kind": "markdown", "value": "\nAppends.\nMore."},
             "parameters": [{"label": [8, 17]}, {"label": "value: T"}], "activeParameter": 1}],
            "activeSignature": 1});
        let s = parse_signature_help(&r).unwrap();
        assert_eq!(s.label, "fn push(&mut self, value: T)");
        assert_eq!(s.active.as_deref(), Some("value: T"));
        assert_eq!(s.doc, "Appends.");
        // The top-level activeParameter and offset labels work too; an index past the list means "unknown".
        let r = json!({"signatures": [{"label": "f(a, b)", "parameters": [{"label": [2, 3]}, {"label": [5, 6]}]}], "activeParameter": 1});
        assert_eq!(
            parse_signature_help(&r).unwrap().active.as_deref(),
            Some("b")
        );
        let r = json!({"signatures": [{"label": "f(a)", "parameters": [{"label": "a"}], "activeParameter": 4}]});
        assert_eq!(parse_signature_help(&r).unwrap().active, None);
        assert_eq!(parse_signature_help(&json!({"signatures": []})), None);
        assert_eq!(parse_signature_help(&Value::Null), None);
        // Control characters never reach the screen.
        let r = json!({"signatures": [{"label": "f\u{1b}[31m(x)"}]});
        assert!(!parse_signature_help(&r).unwrap().label.contains('\u{1b}'));
    }

    fn edit(sl: usize, sc: usize, el: usize, ec: usize, t: &str) -> TextEdit {
        TextEdit {
            start: (sl, sc),
            end: (el, ec),
            new_text: t.into(),
        }
    }

    #[test]
    fn edits_apply_together_in_any_order_with_utf16_columns() {
        let text = "let a = 1;\nlet \u{1f600}x = a + a;\n";
        // The emoji takes 2 UTF-16 units, so `x` is at column 6 and the two `a` at 10 and 14.
        let out = apply_edits(
            text,
            &[
                edit(1, 14, 1, 15, "total"),
                edit(0, 4, 0, 5, "total"),
                edit(1, 10, 1, 11, "total"),
                edit(1, 6, 1, 7, "y"),
            ],
        )
        .unwrap();
        assert_eq!(out, "let total = 1;\nlet \u{1f600}y = total + total;\n");
        // A column past the end of the line stops at its end; the last (empty) line is addressable.
        assert_eq!(
            apply_edits("ab\n", &[edit(0, 99, 0, 99, "!")]).unwrap(),
            "ab!\n"
        );
        assert_eq!(
            apply_edits("ab\n", &[edit(1, 0, 1, 0, "c")]).unwrap(),
            "ab\nc"
        );
        assert!(apply_edits("ab\n", &[edit(5, 0, 5, 0, "c")]).is_err());
        assert!(
            apply_edits("abc", &[edit(0, 0, 0, 2, "x"), edit(0, 1, 0, 3, "y")]).is_err(),
            "overlap"
        );
        assert!(
            apply_edits("abc", &[edit(0, 2, 0, 1, "x")]).is_err(),
            "backwards"
        );
        assert_eq!(
            apply_edits("a\r\nb", &[edit(0, 5, 0, 5, "!")]).unwrap(),
            "a!\r\nb",
            "before the line break"
        );
        assert_eq!(apply_edits("same", &[]).unwrap(), "same");
    }

    #[test]
    fn workspace_edits_are_read_from_both_shapes_and_bounded() {
        let e = json!({"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1}}, "newText": "z"});
        let by_changes = json!({"changes": {"file:///tmp/a.rs": [e.clone()], "file:///tmp/b.rs": [e.clone(), e.clone()]}});
        let files = parse_workspace_edit(&by_changes).unwrap();
        assert_eq!(files.len(), 2);
        assert_eq!(files.iter().map(|f| f.edits.len()).sum::<usize>(), 3);
        let by_doc = json!({"documentChanges": [
            {"textDocument": {"uri": "file:///tmp/a.rs", "version": 3}, "edits": [e.clone()]},
            {"textDocument": {"uri": "file:///tmp/a.rs", "version": 3}, "edits": [e.clone()]}]});
        let files = parse_workspace_edit(&by_doc).unwrap();
        assert_eq!(
            (files.len(), files[0].edits.len()),
            (1, 2),
            "same file is merged"
        );
        assert_eq!(parse_workspace_edit(&Value::Null).unwrap(), Vec::new());
        // File operations, non-file addresses and broken edits are refused, not half applied.
        let create = json!({"documentChanges": [{"kind": "create", "uri": "file:///tmp/new.rs"}]});
        assert!(parse_workspace_edit(&create)
            .unwrap_err()
            .contains("not done here"));
        assert!(
            parse_workspace_edit(&json!({"changes": {"https://evil/x": [e.clone()]}})).is_err()
        );
        assert!(parse_workspace_edit(
            &json!({"changes": {"file:///tmp/a.rs": [{"newText": "x"}]}})
        )
        .is_err());
        let many: Vec<Value> = (0..MAX_EDITS + 1).map(|_| e.clone()).collect();
        assert!(parse_workspace_edit(&json!({"changes": {"file:///tmp/a.rs": many}})).is_err());
    }

    #[test]
    fn server_requests_get_an_empty_answer_and_nothing_else_does() {
        let ask = json!({"jsonrpc": "2.0", "id": 7, "method": "window/workDoneProgress/create", "params": {}});
        assert_eq!(
            reply_to_server_request(&ask).unwrap()["result"],
            Value::Null
        );
        let cfg =
            json!({"id": "a", "method": "workspace/configuration", "params": {"items": [{}, {}]}});
        assert_eq!(
            reply_to_server_request(&cfg).unwrap()["result"],
            json!([null, null])
        );
        assert_eq!(reply_to_server_request(&cfg).unwrap()["id"], "a");
        // Notifications (no id) and answers (no method) are not requests.
        assert!(reply_to_server_request(&json!({"method": "window/logMessage"})).is_none());
        assert!(reply_to_server_request(&json!({"id": 1, "result": null})).is_none());
        assert!(reply_to_server_request(&json!({"id": [1], "method": "x"})).is_none());
    }

    #[test]
    fn formatting_answers_and_symbols_are_parsed_in_both_shapes() {
        let e = json!({"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1}}, "newText": "x"});
        assert_eq!(
            parse_text_edits(&json!([e.clone(), e.clone()]))
                .unwrap()
                .len(),
            2
        );
        assert!(parse_text_edits(&Value::Null).unwrap().is_empty());
        assert!(parse_text_edits(&json!([{"newText": "x"}])).is_err());
        // A tree: the method is inside the class.
        let tree = json!([{"name": "Point", "kind": 5, "range": {"start": {"line": 0, "character": 0}, "end": {"line": 9, "character": 0}},
            "selectionRange": {"start": {"line": 0, "character": 6}, "end": {"line": 0, "character": 11}},
            "children": [{"name": "norm", "kind": 6, "range": {"start": {"line": 2, "character": 4}, "end": {"line": 4, "character": 0}},
                          "selectionRange": {"start": {"line": 2, "character": 8}, "end": {"line": 2, "character": 12}}}]}]);
        let s = parse_symbols(&tree);
        assert_eq!(s.len(), 2);
        assert_eq!(
            (s[0].name.as_str(), s[0].kind, s[0].line, s[0].col),
            ("Point", "class", 0, 6)
        );
        assert_eq!(
            (s[1].name.as_str(), s[1].kind, s[1].container.as_str()),
            ("norm", "method", "Point")
        );
        // A flat list.
        let flat = json!([{"name": "main", "kind": 12, "containerName": "app", "location": {"uri": "file:///a.rs", "range": {"start": {"line": 3, "character": 3}, "end": {"line": 3, "character": 7}}}}]);
        let f = parse_symbols(&flat);
        assert_eq!(
            (
                f[0].name.as_str(),
                f[0].kind,
                f[0].line,
                f[0].container.as_str()
            ),
            ("main", "function", 3, "app")
        );
        assert!(parse_symbols(&Value::Null).is_empty());
        assert!(
            parse_symbols(&json!([{"kind": 1}])).is_empty(),
            "no name, no symbol"
        );
        // Control characters never reach the screen.
        let bad = json!([{"name": "a\u{1b}[2Jb", "kind": 12, "range": {"start": {"line": 0, "character": 0}}}]);
        assert_eq!(parse_symbols(&bad)[0].name, "a[2Jb");
    }

    #[test]
    fn framing_round_trips_and_rejects_oversized_messages() {
        let msg = json!({"jsonrpc": "2.0", "id": 1, "result": null});
        let mut r = Cursor::new(frame(&msg));
        assert_eq!(read_message(&mut r).unwrap(), Some(msg));
        assert_eq!(read_message(&mut r).unwrap(), None, "end of stream");
        let huge = format!("Content-Length: {}\r\n\r\n", MAX_MESSAGE + 1);
        assert_eq!(read_message(&mut Cursor::new(huge)).unwrap(), None);
        assert_eq!(
            read_message(&mut Cursor::new("X: 1\r\n\r\n")).unwrap(),
            None,
            "no length"
        );
        let junk = "Content-Length: 3\r\n\r\n{{{";
        assert_eq!(
            read_message(&mut Cursor::new(junk)).unwrap(),
            Some(Value::Null),
            "bad json is skipped, not fatal"
        );
    }

    #[test]
    fn uris_round_trip_with_spaces_and_unicode() {
        let p = Path::new("/home/me/my proj/şifre.rs");
        let u = path_to_uri(p);
        assert_eq!(u, "file:///home/me/my%20proj/%C5%9Fifre.rs");
        assert_eq!(uri_to_path(&u).as_deref(), Some(p));
        assert_eq!(uri_to_path("http://x"), None);
        assert_eq!(uri_to_path("file:///a%zz"), None);
    }

    #[test]
    fn columns_convert_between_chars_and_utf16() {
        let line = "a😀b";
        assert_eq!(utf16_col(line, 2), 3);
        assert_eq!(char_col(line, 3), 2);
        assert_eq!(char_col(line, 1), 1);
        assert_eq!(char_col(line, 99), 3, "past the end is clamped");
    }

    #[test]
    fn diagnostics_are_parsed_defensively() {
        let params = json!({"uri": "file:///p/a.rs", "diagnostics": [
            {"range": {"start": {"line": 2, "character": 4}, "end": {"line": 2, "character": 9}}, "severity": 1, "message": "oops\nmore"},
            {"range": {"start": {"line": 5, "character": 0}, "end": {"line": 7, "character": 1}}, "message": "multi"},
            {"range": "bad"},
            {"message": "no range"}
        ]});
        let (path, d) = parse_diagnostics(&params).unwrap();
        assert_eq!(path, Path::new("/p/a.rs"));
        assert_eq!(d.len(), 2);
        assert_eq!(
            (d[0].line, d[0].start, d[0].end, d[0].severity),
            (2, 4, 9, DiagSeverity::Error)
        );
        assert_eq!(d[0].message, "oops");
        assert_eq!(d[1].end, usize::MAX);
        assert_eq!(d[1].severity, DiagSeverity::Warning);
        assert!(parse_diagnostics(&json!({"uri": "http://x", "diagnostics": []})).is_none());
    }

    #[test]
    fn definition_answers_come_in_three_shapes() {
        let loc = json!({"uri": "file:///a.rs", "range": {"start": {"line": 1, "character": 2}, "end": {"line": 1, "character": 5}}});
        assert_eq!(parse_locations(&loc).len(), 1);
        assert_eq!(parse_locations(&json!([loc.clone(), loc.clone()])).len(), 2);
        let link = json!([{"targetUri": "file:///b.rs", "targetSelectionRange": {"start": {"line": 3, "character": 0}, "end": {"line": 3, "character": 1}}}]);
        assert_eq!(parse_locations(&link)[0].line, 3);
        assert!(parse_locations(&Value::Null).is_empty());
    }

    #[test]
    fn events_are_picked_out_of_server_messages() {
        let n = json!({"method": "textDocument/publishDiagnostics", "params": {"uri": "file:///a.rs", "diagnostics": []}});
        assert!(matches!(
            event_from("rust", &n),
            Some(Event::Diagnostics { .. })
        ));
        let answer = json!({"id": 4, "result": [1]});
        assert!(matches!(
            event_from("rust", &answer),
            Some(Event::Response { request: 4, .. })
        ));
        let none = json!({"id": 5, "result": null});
        assert!(matches!(
            event_from("rust", &none),
            Some(Event::Response { request: 5, .. })
        ));
        let own = json!({"id": 6, "method": "window/workDoneProgress/create", "params": {}});
        assert_eq!(
            event_from("rust", &own),
            None,
            "a request from the server is not an answer"
        );
    }

    #[test]
    fn snippets_become_plain_text() {
        assert_eq!(
            plain_snippet("println!(\"${1:msg}\")$0"),
            "println!(\"msg\")"
        );
        assert_eq!(
            plain_snippet("fn ${1:name}(${2:a: u8}) {\n\t$0\n}"),
            "fn name(a: u8) {\n\t\n}"
        );
        assert_eq!(plain_snippet("cost \\$5 ${3}x"), "cost $5 x");
        assert_eq!(plain_snippet("${1:a{b}c}"), "a{b}c");
        assert_eq!(plain_snippet("plain"), "plain");
    }

    #[test]
    fn completions_come_as_a_list_or_an_object_with_items() {
        let list = json!([
            {"label": "push", "detail": "fn(&mut self, T)\nmore", "insertText": "push(${1:value})", "insertTextFormat": 2},
            {"label": "len", "textEdit": {"newText": "len()", "range": {}}},
            {"label": "plain"},
            {"label": ""},
            {"nolabel": 1}
        ]);
        let c = parse_completions(&list);
        assert_eq!(c.len(), 3);
        assert_eq!(
            (c[0].insert.as_str(), c[0].detail.as_str()),
            ("push(value)", "fn(&mut self, T)")
        );
        assert_eq!(c[1].insert, "len()");
        assert_eq!(c[2].insert, "plain");
        assert_eq!(
            parse_completions(&json!({"isIncomplete": false, "items": list})).len(),
            3
        );
        assert!(parse_completions(&Value::Null).is_empty());
        let many: Vec<Value> = (0..500)
            .map(|i| json!({"label": format!("c{i}")}))
            .collect();
        assert_eq!(
            parse_completions(&Value::Array(many)).len(),
            MAX_COMPLETIONS
        );
    }

    #[test]
    fn hover_text_is_reduced_to_plain_lines() {
        let h = json!({"contents": {"kind": "markdown", "value": "```rust\nfn main()\n```\n---\nEntry point.\n"}});
        assert_eq!(parse_hover(&h), ["fn main()", "Entry point."]);
        assert_eq!(
            parse_hover(&json!({"contents": "just text"})),
            ["just text"]
        );
        assert_eq!(
            parse_hover(&json!({"contents": [{"language": "rust", "value": "x: u8"}, "doc"]})),
            ["x: u8", "doc"]
        );
        assert!(parse_hover(&Value::Null).is_empty());
        let long = "a".repeat(5000);
        assert!(
            parse_hover(&json!({"contents": long})).is_empty(),
            "one huge line is dropped, not shown"
        );
    }
}
