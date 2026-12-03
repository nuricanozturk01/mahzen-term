//! Language servers for editor panes (opt-in, `[modules.lsp.servers.<language>]`): diagnostics underline problems,
//! F12 jumps to a definition. A server starts the first time a file of its language opens and stops with the app.
//! Edits are sent as whole-text changes after a short pause in typing.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use iced::futures::channel::mpsc;
use iced::Task;
use mahzenterm_editor::{Auto, CompletionItem, Diagnostic, Mode, Severity, SignatureHint};
use mahzenterm_lsp as lsp;

use super::finder::project_root;
use super::{Message, PaneKey, Shell};

/// Pause after the last edit before the new text is sent.
const FLUSH_AFTER: Duration = Duration::from_millis(350);

pub(super) type EventRx = Arc<Mutex<Option<mpsc::UnboundedReceiver<lsp::Event>>>>;

/// What a pending request was for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Ask {
    Definition,
    Hover,
    Completion,
    Signature,
    Rename,
    Format,
    References,
    Symbols,
    /// Suggestions after typing; the number is the editor's key counter when asked (an older answer is dropped).
    AutoCompletion(u64),
    /// The call being typed, same idea.
    AutoSignature(u64),
}

impl Ask {
    /// Asked by typing, not by a key press: no "asking..." message, no complaint when nothing comes back.
    fn automatic(self) -> bool {
        matches!(self, Ask::AutoCompletion(_) | Ask::AutoSignature(_))
    }
}

/// How long typing must pause before suggestions are asked for.
const AUTO_AFTER: Duration = Duration::from_millis(140);
/// Most file names listed in a confirmation question.
const LISTED_FILES: usize = 3;

/// A rename waiting for a yes: the project folder and the changes the server proposed.
#[derive(Debug)]
pub(super) struct PendingRename {
    root: PathBuf,
    files: Vec<lsp::FileEdit>,
}

/// Per-file sync state.
#[derive(Debug, Default)]
pub(super) struct Doc {
    pub version: i64,
    /// Hash of the text the server last saw.
    pub sent: u64,
    pub flush_pending: bool,
}

/// Whether a request made at counter `seq` still matches the editor. Suggestions belong to one exact position, so any
/// later key makes them stale; a signature belongs to the call being typed, so only a newer `(` or `,` does.
fn auto_is_current(state: &mahzenterm_editor::EditorState, auto: Auto, seq: u64) -> bool {
    match auto {
        Auto::Complete => state.key_seq == seq,
        Auto::Signature => state.signature_trigger == seq,
    }
}

fn hash_text(text: &str) -> u64 {
    let mut h = DefaultHasher::new();
    text.hash(&mut h);
    h.finish()
}

fn severity(s: lsp::DiagSeverity) -> Severity {
    match s {
        lsp::DiagSeverity::Error => Severity::Error,
        lsp::DiagSeverity::Warning => Severity::Warning,
        lsp::DiagSeverity::Info => Severity::Info,
        lsp::DiagSeverity::Hint => Severity::Hint,
    }
}

impl Shell {
    /// Tell a language server about a file that just opened (starting the server on first use).
    pub(super) fn lsp_attach(&mut self, key: PaneKey) {
        let Some(p) = self.editors.get(&key) else {
            return;
        };
        let lang = p.state.lang;
        let Some(path) = p.state.buffer.path().map(Path::to_path_buf) else {
            return;
        };
        let path_var = std::env::var_os("PATH");
        let Some(server) = self.lsp_settings.server_for(lang, path_var.as_deref()) else {
            // A language with a usual server that is not installed: say which, once per language.
            if self.lsp_settings.auto && !self.lsp_hinted.contains(lang) {
                if let Some(k) = lsp::defaults::known(lang)
                    .filter(|_| !self.lsp_settings.disabled.iter().any(|d| d == lang))
                {
                    self.lsp_hinted.insert(lang.to_owned());
                    if let Some(p) = self.editors.get_mut(&key) {
                        p.state.notice = Some(format!(
                            "no {lang} language server installed: {}",
                            k.install
                        ));
                    }
                }
            }
            return;
        };
        if !self.lsp_clients.contains_key(lang) {
            // Inside the open project the server works from its root; elsewhere from the file's repository.
            let root = match &self.project {
                Some(p) if path.starts_with(&p.root) => p.root.clone(),
                _ => project_root(path.parent().unwrap_or(Path::new("."))),
            };
            match lsp::Client::start(lang, &server, &root, self.lsp_tx.clone()) {
                Ok(c) => {
                    self.lsp_clients.insert(lang.to_owned(), c);
                }
                Err(e) => {
                    if let Some(p) = self.editors.get_mut(&key) {
                        p.state.notice = Some(e);
                    }
                    return;
                }
            }
        }
        let Some(client) = self.lsp_clients.get(lang) else {
            return;
        };
        let text = self.editors[&key].state.buffer.text();
        client.did_open(&path, &text);
        self.lsp_docs.insert(
            key,
            Doc {
                version: 1,
                sent: hash_text(&text),
                flush_pending: false,
            },
        );
    }

    /// After a message: schedule a send for every synced editor whose text may have changed.
    pub(super) fn lsp_sync(&mut self) -> Task<Message> {
        if self.lsp_docs.is_empty() {
            return Task::none();
        }
        let mut tasks = Vec::new();
        let keys: Vec<PaneKey> = self.lsp_docs.keys().copied().collect();
        for key in keys {
            let Some(p) = self.editors.get(&key) else {
                self.lsp_docs.remove(&key);
                continue;
            };
            let Some(doc) = self.lsp_docs.get_mut(&key) else {
                continue;
            };
            // The draw revision changes with every edit (and with cursor moves; the hash check filters those).
            let _ = p.state.revision;
            if doc.flush_pending {
                continue;
            }
            doc.flush_pending = true;
            tasks.push(Task::perform(
                crate::offload::sleep(FLUSH_AFTER),
                move |()| Message::LspFlush(key),
            ));
        }
        Task::batch(tasks)
    }

    /// Send the current text when it differs from what the server has.
    pub(super) fn on_lsp_flush(&mut self, key: PaneKey) -> Task<Message> {
        let (Some(p), Some(doc)) = (self.editors.get(&key), self.lsp_docs.get_mut(&key)) else {
            return Task::none();
        };
        doc.flush_pending = false;
        let text = p.state.buffer.text();
        let hash = hash_text(&text);
        if hash != doc.sent {
            doc.sent = hash;
            doc.version += 1;
            if let (Some(path), Some(client)) =
                (p.state.buffer.path(), self.lsp_clients.get(p.state.lang))
            {
                client.did_change(path, doc.version, &text);
            }
        }
        Task::none()
    }

    /// F12 (definition), hover and completion: ask the server about the symbol at the cursor.
    pub(super) fn lsp_request(&mut self, key: PaneKey, ask: Ask) {
        let Some(p) = self.editors.get_mut(&key) else {
            return;
        };
        let lang = p.state.lang;
        let (Some(client), Some(path)) = (
            self.lsp_clients.get(lang),
            p.state.buffer.path().map(Path::to_path_buf),
        ) else {
            if !ask.automatic() {
                p.state.notice = Some(format!(
                    "no language server for {lang}: set [modules.lsp.servers.{lang}] command"
                ));
            }
            return;
        };
        let (line, col) = p.state.buffer.line_col(p.state.buffer.cursor());
        let text = p.state.buffer.line(line);
        // Make sure the server has the latest text before asking.
        let all = p.state.buffer.text();
        if let Some(doc) = self.lsp_docs.get_mut(&key) {
            let hash = hash_text(&all);
            if hash != doc.sent {
                doc.sent = hash;
                doc.version += 1;
                client.did_change(&path, doc.version, &all);
            }
        }
        let at = lsp::utf16_col(&text, col);
        let id = match ask {
            Ask::Definition => client.definition(&path, line, at),
            Ask::Hover => client.hover(&path, line, at),
            Ask::Completion | Ask::AutoCompletion(_) => client.completion(&path, line, at),
            Ask::Signature | Ask::AutoSignature(_) => client.signature_help(&path, line, at),
            Ask::Format => client.formatting(&path, p.state.indent.size, !p.state.indent.tabs),
            Ask::References => client.references(&path, line, at),
            Ask::Symbols => client.document_symbols(&path),
            Ask::Rename => return,
        };
        self.lsp_pending.insert((lang.to_owned(), id), (key, ask));
        if !ask.automatic() {
            p.state.notice = Some("asking the language server...".into());
        }
    }

    /// After a key: if typing asked for suggestions or a signature, ask once typing pauses.
    pub(super) fn lsp_auto_schedule(&mut self, key: PaneKey) -> Task<Message> {
        let Some(p) = self.editors.get_mut(&key) else {
            return Task::none();
        };
        let Some((auto, seq)) = p.state.take_auto() else {
            return Task::none();
        };
        // Nothing is asked of a language that has no running server (and nothing is said about it).
        if !self.lsp_clients.contains_key(p.state.lang) {
            return Task::none();
        }
        Task::perform(crate::offload::sleep(AUTO_AFTER), move |()| {
            Message::LspAuto(key, auto, seq)
        })
    }

    /// The pause is over: ask, unless the user kept typing (the next pause asks instead).
    pub(super) fn on_lsp_auto(&mut self, key: PaneKey, auto: Auto, seq: u64) {
        if !self
            .editors
            .get(&key)
            .is_some_and(|p| auto_is_current(&p.state, auto, seq))
        {
            return;
        }
        self.lsp_request(
            key,
            match auto {
                Auto::Complete => Ask::AutoCompletion(seq),
                Auto::Signature => Ask::AutoSignature(seq),
            },
        );
    }

    /// F2: ask the server for the changes that rename the symbol at the cursor.
    pub(super) fn lsp_rename(&mut self, key: PaneKey, new_name: &str) {
        let Some(p) = self.editors.get_mut(&key) else {
            return;
        };
        let lang = p.state.lang;
        let (Some(client), Some(path)) = (
            self.lsp_clients.get(lang),
            p.state.buffer.path().map(Path::to_path_buf),
        ) else {
            p.state.notice = Some(format!(
                "no language server for {lang}: set [modules.lsp.servers.{lang}] command"
            ));
            return;
        };
        let (line, col) = p.state.buffer.line_col(p.state.buffer.cursor());
        let text = p.state.buffer.line(line);
        let all = p.state.buffer.text();
        if let Some(doc) = self.lsp_docs.get_mut(&key) {
            let hash = hash_text(&all);
            if hash != doc.sent {
                doc.sent = hash;
                doc.version += 1;
                client.did_change(&path, doc.version, &all);
            }
        }
        let id = client.rename(&path, line, lsp::utf16_col(&text, col), new_name);
        self.lsp_pending
            .insert((lang.to_owned(), id), (key, Ask::Rename));
        p.state.notice = Some("asking the language server...".into());
    }

    fn editor_notice(&mut self, key: PaneKey, text: String) {
        if let Some(p) = self.editors.get_mut(&key) {
            p.state.notice = Some(text);
            p.state.revision = p.state.revision.wrapping_add(1);
        }
    }

    /// Apply a server's edits to an open file: checked as a whole first, then made last position first so earlier
    /// positions hold still. Returns how many changes were made.
    fn edit_open_buffer_checked(
        &mut self,
        key: PaneKey,
        edits: &[lsp::TextEdit],
    ) -> Result<usize, String> {
        let Some(p) = self.editors.get_mut(&key) else {
            return Err("the file was closed".into());
        };
        let text = p.state.buffer.text();
        lsp::apply_edits(&text, edits)?;
        let mut edits = edits.to_vec();
        edits.sort_by_key(|e| std::cmp::Reverse((e.start, e.end)));
        let at = |buf: &mahzenterm_editor::Buffer, line: usize, utf16: usize| {
            let (start, end) = buf.line_range(line.min(buf.line_count().saturating_sub(1)));
            (start + lsp::char_col(&buf.line(line), utf16)).min(end)
        };
        for e in &edits {
            let (a, b) = (
                at(&p.state.buffer, e.start.0, e.start.1),
                at(&p.state.buffer, e.end.0, e.end.1),
            );
            p.state.buffer.replace_range(a, b, &e.new_text);
        }
        p.state.revision = p.state.revision.wrapping_add(1);
        Ok(edits.len())
    }

    /// The server proposed changes for a rename: apply them, or ask first when files on disk would change.
    fn on_rename_edits(&mut self, key: PaneKey, result: &serde_json::Value) {
        let notice = |s: &mut Shell, text: String| {
            if let Some(p) = s.editors.get_mut(&key) {
                p.state.notice = Some(text);
                p.state.revision = p.state.revision.wrapping_add(1);
            }
        };
        let files = match lsp::parse_workspace_edit(result) {
            Ok(f) if f.is_empty() => return notice(self, "nothing to rename here".into()),
            Ok(f) => f,
            Err(e) => return notice(self, format!("rename refused: {e}")),
        };
        let Some(root) = self
            .editors
            .get(&key)
            .and_then(|p| p.state.buffer.path().map(Path::to_path_buf))
            .map(|f| project_root(f.parent().unwrap_or(Path::new("."))))
            .and_then(|r| std::fs::canonicalize(r).ok())
        else {
            return;
        };
        let closed: Vec<&lsp::FileEdit> = files
            .iter()
            .filter(|f| self.editor_keys_for(&f.path).is_empty())
            .collect();
        for f in &closed {
            let inside = std::fs::canonicalize(&f.path).is_ok_and(|c| c.starts_with(&root));
            if !inside {
                return notice(
                    self,
                    format!(
                        "rename refused: it would change {}, outside the project",
                        f.path.display()
                    ),
                );
            }
        }
        if closed.is_empty() {
            let msg = self.apply_rename(&root, &files);
            return notice(self, msg);
        }
        let names: Vec<String> = closed
            .iter()
            .take(LISTED_FILES)
            .map(|f| {
                f.path
                    .strip_prefix(&root)
                    .unwrap_or(&f.path)
                    .display()
                    .to_string()
            })
            .collect();
        let more = closed.len().saturating_sub(LISTED_FILES);
        let list = if more > 0 {
            format!("{} and {more} more", names.join(", "))
        } else {
            names.join(", ")
        };
        let question = format!(
            "rename changes {} file(s) on disk that are not open ({list}); apply?",
            closed.len()
        );
        self.rename_pending
            .insert(key, PendingRename { root, files });
        if let Some(p) = self.editors.get_mut(&key) {
            p.state.mode = Mode::Confirm(question);
            p.state.revision = p.state.revision.wrapping_add(1);
        }
    }

    /// The answer to the question above.
    pub(super) fn on_rename_confirm(&mut self, key: PaneKey, yes: bool) {
        let Some(pending) = self.rename_pending.remove(&key) else {
            return;
        };
        let msg = if yes {
            self.apply_rename(&pending.root, &pending.files)
        } else {
            "rename cancelled".to_owned()
        };
        if let Some(p) = self.editors.get_mut(&key) {
            p.state.notice = Some(msg);
            p.state.revision = p.state.revision.wrapping_add(1);
        }
    }

    /// Editor panes that show `path`.
    fn editor_keys_for(&self, path: &Path) -> Vec<PaneKey> {
        let want = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        self.editors
            .iter()
            .filter(|(_, p)| {
                p.state
                    .buffer
                    .path()
                    .is_some_and(|b| b == path || std::fs::canonicalize(b).is_ok_and(|c| c == want))
            })
            .map(|(k, _)| *k)
            .collect()
    }

    /// Make the changes. Everything is checked first (every edit must fit its file and none may overlap), so a bad
    /// answer changes nothing. Open files change in the editor (undoable, not saved); the others are written.
    fn apply_rename(&mut self, root: &Path, files: &[lsp::FileEdit]) -> String {
        enum Target {
            Open(Vec<PaneKey>),
            Disk(String, std::fs::Permissions),
        }
        let mut plan: Vec<(&lsp::FileEdit, Target, Option<String>)> = Vec::new();
        for f in files {
            let keys = self.editor_keys_for(&f.path);
            if let Some(k) = keys.first() {
                let text = self.editors[k].state.buffer.text();
                if let Err(e) = lsp::apply_edits(&text, &f.edits) {
                    return format!("rename refused for {}: {e}", f.path.display());
                }
                plan.push((f, Target::Open(keys), None));
                continue;
            }
            let checked = std::fs::canonicalize(&f.path)
                .map_err(|e| e.to_string())
                .and_then(|c| {
                    if !c.starts_with(root) {
                        return Err("outside the project".to_owned());
                    }
                    let meta = std::fs::metadata(&c).map_err(|e| e.to_string())?;
                    if !meta.is_file() || meta.len() > mahzenterm_editor::MAX_FILE_BYTES {
                        return Err("not a regular file this editor opens".to_owned());
                    }
                    let text = std::fs::read_to_string(&c).map_err(|e| e.to_string())?;
                    let new = lsp::apply_edits(&text, &f.edits)?;
                    Ok((c, new, meta.permissions(), text))
                });
            match checked {
                Ok((c, new, perms, text)) => {
                    drop(text);
                    plan.push((f, Target::Disk(new, perms), Some(c.display().to_string())));
                }
                Err(e) => return format!("rename refused for {}: {e}", f.path.display()),
            }
        }
        let (mut in_editors, mut on_disk) = (0usize, 0usize);
        for (f, target, canon) in plan {
            match target {
                Target::Open(keys) => {
                    // Every pane on this file gets the same changes, last position first so earlier ones hold still.
                    let mut edits = f.edits.clone();
                    edits.sort_by_key(|e| std::cmp::Reverse((e.start, e.end)));
                    for k in keys {
                        if let Some(p) = self.editors.get_mut(&k) {
                            for e in &edits {
                                let at = |line: usize, utf16: usize| {
                                    let (start, end) = p.state.buffer.line_range(
                                        line.min(p.state.buffer.line_count().saturating_sub(1)),
                                    );
                                    let text = p.state.buffer.line(line);
                                    (start + lsp::char_col(&text, utf16)).min(end)
                                };
                                let (a, b) = (at(e.start.0, e.start.1), at(e.end.0, e.end.1));
                                p.state.buffer.replace_range(a, b, &e.new_text);
                            }
                            p.state.revision = p.state.revision.wrapping_add(1);
                        }
                    }
                    in_editors += 1;
                }
                Target::Disk(new, perms) => {
                    let path = PathBuf::from(canon.unwrap_or_default());
                    let tmp = path.with_extension("mahzenterm-rename");
                    let written = std::fs::write(&tmp, new)
                        .and_then(|()| std::fs::set_permissions(&tmp, perms))
                        .and_then(|()| std::fs::rename(&tmp, &path));
                    if let Err(e) = written {
                        let _ = std::fs::remove_file(&tmp);
                        return format!(
                            "rename stopped at {}: {e} ({in_editors} open file(s) and {on_disk} on disk were changed)",
                            path.display()
                        );
                    }
                    on_disk += 1;
                }
            }
        }
        let n: usize = files.iter().map(|f| f.edits.len()).sum();
        format!(
            "renamed {n} place(s): {in_editors} open file(s) changed (not saved), {on_disk} file(s) written"
        )
    }

    /// An answer arrived: show it where it was asked for (the file may have been closed meanwhile).
    fn on_lsp_response(&mut self, lang: String, request: i64, result: &serde_json::Value) {
        let Some((key, ask)) = self.lsp_pending.remove(&(lang, request)) else {
            return;
        };
        if !ask.automatic() {
            if let Some(p) = self.editors.get_mut(&key) {
                p.state.notice = None;
            }
        }
        match ask {
            Ask::Rename => self.on_rename_edits(key, result),
            Ask::Format => match lsp::parse_text_edits(result) {
                Err(e) => self.editor_notice(key, format!("format refused: {e}")),
                Ok(edits) if edits.is_empty() => {
                    self.editor_notice(key, "already formatted".into())
                }
                Ok(edits) => {
                    let msg = match self.edit_open_buffer_checked(key, &edits) {
                        Ok(n) => format!("formatted ({n} changes, not saved)"),
                        Err(e) => format!("format refused: {e}"),
                    };
                    self.editor_notice(key, msg);
                }
            },
            Ask::References => {
                let places = lsp::parse_locations(result);
                if places.is_empty() {
                    self.editor_notice(key, "no uses found".into());
                } else {
                    self.open_references_picker(&places);
                }
            }
            Ask::Symbols => {
                let symbols = lsp::parse_symbols(result);
                let file = self
                    .editors
                    .get(&key)
                    .and_then(|p| p.state.buffer.path().map(Path::to_path_buf));
                let lines: Vec<String> = self
                    .editors
                    .get(&key)
                    .map(|p| {
                        (0..p.state.buffer.line_count())
                            .map(|l| p.state.buffer.line(l))
                            .collect()
                    })
                    .unwrap_or_default();
                match (file, symbols.is_empty()) {
                    (Some(f), false) => self.open_symbols_picker(&f, &symbols, &lines),
                    _ => self.editor_notice(key, "no symbols in this file".into()),
                }
            }
            Ask::AutoCompletion(seq) | Ask::AutoSignature(seq)
                if !self.editors.get(&key).is_some_and(|p| {
                    let auto = if matches!(ask, Ask::AutoSignature(_)) {
                        Auto::Signature
                    } else {
                        Auto::Complete
                    };
                    auto_is_current(&p.state, auto, seq)
                }) => {}
            Ask::Signature | Ask::AutoSignature(_) => {
                let hint = lsp::parse_signature_help(result).map(|s| SignatureHint {
                    label: s.label,
                    active: s.active,
                    doc: s.doc,
                });
                if let Some(p) = self.editors.get_mut(&key) {
                    match hint {
                        Some(h) => p.state.show_signature(h),
                        None if ask == Ask::Signature => {
                            p.state.notice = Some("no call to show here".into());
                        }
                        None => {}
                    }
                }
            }
            Ask::Definition => {
                let locations = lsp::parse_locations(result);
                match locations.first() {
                    Some(loc) => {
                        let text = std::fs::read_to_string(&loc.path)
                            .ok()
                            .and_then(|t| t.lines().nth(loc.line).map(str::to_owned))
                            .unwrap_or_default();
                        let col = lsp::char_col(&text, loc.col) + 1;
                        let path = loc.path.clone();
                        self.open_editor_file(&path, Some((loc.line + 1, col)));
                    }
                    None => {
                        if let Some(p) = self.editors.get_mut(&key) {
                            p.state.notice = Some("no definition found".into());
                        }
                    }
                }
            }
            Ask::Hover => {
                if let Some(p) = self.editors.get_mut(&key) {
                    p.state.show_hover(lsp::parse_hover(result));
                }
            }
            Ask::Completion | Ask::AutoCompletion(_) => {
                if let Some(p) = self.editors.get_mut(&key) {
                    let items = lsp::parse_completions(result)
                        .into_iter()
                        .map(|c| CompletionItem {
                            label: c.label,
                            detail: c.detail,
                            insert: c.insert,
                        })
                        .collect();
                    if ask.automatic() {
                        p.state.show_completions_quiet(items);
                    } else {
                        p.state.show_completions(items);
                    }
                }
            }
        }
    }

    pub(super) fn on_lsp_event(&mut self, ev: lsp::Event) {
        match ev {
            lsp::Event::Diagnostics { path, diags, .. } => {
                let path = PathBuf::from(path);
                let keys: Vec<PaneKey> = self
                    .editors
                    .iter()
                    .filter(|(_, p)| p.state.buffer.path().is_some_and(|b| b == path))
                    .map(|(k, _)| *k)
                    .collect();
                for k in keys {
                    if let Some(p) = self.editors.get_mut(&k) {
                        p.state.diagnostics = diags
                            .iter()
                            .map(|d| {
                                let text = p.state.buffer.line(d.line);
                                Diagnostic {
                                    line: d.line,
                                    start_col: lsp::char_col(&text, d.start),
                                    end_col: if d.end == usize::MAX {
                                        text.chars().count()
                                    } else {
                                        lsp::char_col(&text, d.end)
                                    },
                                    severity: severity(d.severity),
                                    message: d.message.clone(),
                                }
                            })
                            .collect();
                        p.state.revision = p.state.revision.wrapping_add(1);
                    }
                }
            }
            lsp::Event::Response {
                lang,
                request,
                result,
            } => self.on_lsp_response(lang, request, &result),
            lsp::Event::Exited { lang } => {
                self.lsp_clients.remove(&lang);
                self.lsp_docs
                    .retain(|k, _| self.editors.get(k).is_none_or(|p| p.state.lang != lang));
                for p in self.editors.values_mut().filter(|p| p.state.lang == lang) {
                    p.state.notice = Some(format!("the {lang} language server stopped"));
                    p.state.diagnostics.clear();
                }
            }
        }
    }

    /// Stop every server and start fresh for the open files (palette: "Language Servers: Restart").
    pub(super) fn lsp_restart(&mut self) {
        self.lsp_clients.clear();
        self.lsp_docs.clear();
        self.lsp_pending.clear();
        let keys: Vec<PaneKey> = self.editors.keys().copied().collect();
        for k in keys {
            self.lsp_attach(k);
        }
    }
}

pub(super) fn event_stream(
    src: &super::LspSource,
) -> impl iced::futures::Stream<Item = Message> + use<> {
    use iced::futures::StreamExt;
    let rx = src.0.lock().ok().and_then(|mut g| g.take());
    iced::futures::stream::iter(rx).flatten().map(Message::Lsp)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open(s: &mut Shell, dir: &Path, name: &str, text: &str) -> (PaneKey, PathBuf) {
        let file = dir.join(name);
        std::fs::write(&file, text).unwrap();
        s.open_editor_file(&file, None);
        s.queue_editor_loads();
        let (key, p) = s.editor_queue.pop().unwrap();
        let loaded = std::sync::Arc::new(std::sync::Mutex::new(Some(
            mahzenterm_editor::Buffer::open(&p).map_err(|e| e.to_string()),
        )));
        s.on_editor_loaded(key, &loaded);
        (key, std::fs::canonicalize(file).unwrap())
    }

    #[test]
    fn diagnostics_underline_the_right_columns_even_after_wide_characters() {
        let d = tempfile::tempdir().unwrap();
        let mut s = super::super::tests::shell();
        let (key, path) = open(&mut s, d.path(), "a.rs", "let \u{1f600}x = 1;\n");
        // The server counts the emoji as two units: `x` is at UTF-16 column 7, character column 6.
        s.on_lsp_event(lsp::Event::Diagnostics {
            lang: "rust".into(),
            path: path.to_string_lossy().into_owned(),
            diags: vec![lsp::Diag {
                line: 0,
                start: 7,
                end: 8,
                severity: lsp::DiagSeverity::Error,
                message: "bad".into(),
            }],
        });
        let d = &s.editors[&key].state.diagnostics;
        assert_eq!(
            (d[0].start_col, d[0].end_col, d[0].severity),
            (6, 7, Severity::Error)
        );
        // Other files are untouched.
        s.on_lsp_event(lsp::Event::Diagnostics {
            lang: "rust".into(),
            path: "/nowhere.rs".into(),
            diags: Vec::new(),
        });
        assert_eq!(s.editors[&key].state.diagnostics.len(), 1);
    }

    #[test]
    fn a_definition_answer_opens_the_target_at_its_position() {
        let d = tempfile::tempdir().unwrap();
        let mut s = super::super::tests::shell();
        let (key, _) = open(&mut s, d.path(), "a.rs", "fn a() {}\n");
        let target = d.path().join("b.rs");
        std::fs::write(&target, "// one\nfn b() {}\n").unwrap();
        s.lsp_pending
            .insert(("rust".into(), 7), (key, Ask::Definition));
        let tabs = s.window.tabs.len();
        let loc = serde_json::json!({"uri": lsp::path_to_uri(&target), "range": {"start": {"line": 1, "character": 3}, "end": {"line": 1, "character": 4}}});
        s.on_lsp_event(lsp::Event::Response {
            lang: "rust".into(),
            request: 7,
            result: loc,
        });
        assert_eq!(s.window.tabs.len(), tabs + 1);
        assert!(s.lsp_pending.is_empty());
        // An answer nobody asked for is ignored.
        s.on_lsp_event(lsp::Event::Response {
            lang: "rust".into(),
            request: 99,
            result: serde_json::Value::Null,
        });
    }

    #[test]
    fn hover_and_completion_answers_reach_the_editor() {
        let d = tempfile::tempdir().unwrap();
        let mut s = super::super::tests::shell();
        let (key, _) = open(&mut s, d.path(), "a.rs", "let x = ve");
        s.editors.get_mut(&key).unwrap().state.goto(1, 11);
        s.lsp_pending.insert(("rust".into(), 1), (key, Ask::Hover));
        s.on_lsp_event(lsp::Event::Response { lang: "rust".into(), request: 1, result: serde_json::json!({"contents": {"kind": "markdown", "value": "```rust\nVec<T>\n```"}}) });
        assert_eq!(
            s.editors[&key].state.hover.as_deref(),
            Some(&["Vec<T>".to_owned()][..])
        );
        s.lsp_pending
            .insert(("rust".into(), 2), (key, Ask::Completion));
        s.on_lsp_event(lsp::Event::Response {
            lang: "rust".into(),
            request: 2,
            result: serde_json::json!([{"label": "vec!", "insertText": "vec![${1}]", "insertTextFormat": 2}, {"label": "other"}]),
        });
        let c = s.editors[&key].state.completion.as_ref().unwrap();
        assert_eq!(c.items().next().unwrap().insert, "vec![]");
        // The pane closed before the answer came: nothing breaks.
        let gone = (
            s.window.active_tab().id,
            mahzenterm_core::workspace::PaneId(9999),
        );
        s.lsp_pending.insert(("rust".into(), 3), (gone, Ask::Hover));
        s.on_lsp_event(lsp::Event::Response {
            lang: "rust".into(),
            request: 3,
            result: serde_json::Value::Null,
        });
    }

    #[test]
    fn without_a_configured_server_f12_explains_what_to_set() {
        let d = tempfile::tempdir().unwrap();
        let mut s = super::super::tests::shell();
        let (key, _) = open(&mut s, d.path(), "a.rs", "fn a() {}\n");
        s.lsp_request(key, Ask::Definition);
        assert!(s.editors[&key]
            .state
            .notice
            .as_deref()
            .unwrap()
            .contains("modules.lsp.servers.rust"));
    }

    #[test]
    fn a_crashed_server_is_forgotten_and_the_editor_says_so() {
        let d = tempfile::tempdir().unwrap();
        let mut s = super::super::tests::shell();
        let (key, _) = open(&mut s, d.path(), "a.rs", "x\n");
        s.editors
            .get_mut(&key)
            .unwrap()
            .state
            .diagnostics
            .push(Diagnostic {
                line: 0,
                start_col: 0,
                end_col: 1,
                severity: Severity::Error,
                message: "m".into(),
            });
        s.on_lsp_event(lsp::Event::Exited {
            lang: "rust".into(),
        });
        assert!(s.editors[&key].state.diagnostics.is_empty());
        assert!(s.editors[&key]
            .state
            .notice
            .as_deref()
            .unwrap()
            .contains("stopped"));
    }

    fn edit_json(path: &Path, line: usize, from: usize, to: usize, new: &str) -> serde_json::Value {
        serde_json::json!({"textDocument": {"uri": lsp::path_to_uri(path), "version": 1},
            "edits": [{"range": {"start": {"line": line, "character": from}, "end": {"line": line, "character": to}}, "newText": new}]})
    }

    fn respond(s: &mut Shell, key: PaneKey, ask: Ask, id: i64, result: serde_json::Value) {
        s.lsp_pending.insert(("rust".into(), id), (key, ask));
        s.on_lsp_event(lsp::Event::Response {
            lang: "rust".into(),
            request: id,
            result,
        });
    }

    #[test]
    fn automatic_suggestions_show_only_for_the_position_they_were_asked_at() {
        let d = tempfile::tempdir().unwrap();
        let mut s = super::super::tests::shell();
        let (key, _) = open(&mut s, d.path(), "a.rs", "ve");
        s.editors.get_mut(&key).unwrap().state.goto(1, 3);
        let seq = s.editors[&key].state.key_seq;
        let items = serde_json::json!([{"label": "vec!"}, {"label": "value"}]);
        respond(&mut s, key, Ask::AutoCompletion(seq), 1, items.clone());
        assert!(s.editors[&key].state.completion.is_some());
        assert_eq!(s.editors[&key].state.notice, None, "asking was silent");
        // The user typed on in the meantime: the old answer is dropped.
        let mut s2 = super::super::tests::shell();
        let (key2, _) = open(&mut s2, d.path(), "b.rs", "ve");
        s2.editors.get_mut(&key2).unwrap().state.goto(1, 3);
        let old = s2.editors[&key2].state.key_seq;
        s2.editors.get_mut(&key2).unwrap().state.type_text("c");
        respond(&mut s2, key2, Ask::AutoCompletion(old), 2, items);
        assert!(s2.editors[&key2].state.completion.is_none());
        // An empty automatic answer says nothing; a manual one does.
        let now = s2.editors[&key2].state.key_seq;
        respond(
            &mut s2,
            key2,
            Ask::AutoCompletion(now),
            3,
            serde_json::json!([]),
        );
        assert_eq!(s2.editors[&key2].state.notice, None);
        respond(&mut s2, key2, Ask::Completion, 4, serde_json::json!([]));
        assert_eq!(
            s2.editors[&key2].state.notice.as_deref(),
            Some("no suggestions")
        );
    }

    #[test]
    fn signature_answers_show_the_active_parameter() {
        let d = tempfile::tempdir().unwrap();
        let mut s = super::super::tests::shell();
        let (key, _) = open(&mut s, d.path(), "a.rs", "add(1, ");
        s.editors.get_mut(&key).unwrap().state.goto(1, 8);
        let answer = serde_json::json!({"signatures": [{"label": "fn add(a: i32, b: i32)", "parameters": [{"label": "a: i32"}, {"label": "b: i32"}], "activeParameter": 1}]});
        // As typed: `(` asked, then more keys (the space after a comma) came before the answer.
        let st = &mut s.editors.get_mut(&key).unwrap().state;
        st.type_text(",");
        let (_, seq) = st.take_auto().unwrap();
        st.type_text(" ");
        respond(&mut s, key, Ask::AutoSignature(seq), 1, answer.clone());
        let hint = s.editors[&key].state.signature.clone().unwrap();
        assert_eq!(hint.active.as_deref(), Some("b: i32"));
        // Stale answers are dropped; a manual ask with nothing to show says so.
        s.editors.get_mut(&key).unwrap().state.signature = None;
        // A newer `,` replaced that request: the older answer is dropped.
        let st = &mut s.editors.get_mut(&key).unwrap().state;
        st.type_text(",");
        st.take_auto();
        respond(&mut s, key, Ask::AutoSignature(seq), 2, answer);
        assert!(s.editors[&key].state.signature.is_none());
        respond(&mut s, key, Ask::Signature, 3, serde_json::Value::Null);
        assert_eq!(
            s.editors[&key].state.notice.as_deref(),
            Some("no call to show here")
        );
    }

    #[test]
    fn a_signature_request_survives_the_space_typed_after_a_comma() {
        let d = tempfile::tempdir().unwrap();
        let mut s = super::super::tests::shell();
        let (key, _) = open(&mut s, d.path(), "a.rs", "add(1");
        s.editors.get_mut(&key).unwrap().state.goto(1, 6);
        let st = &mut s.editors.get_mut(&key).unwrap().state;
        st.type_text(",");
        let (auto, seq) = st.take_auto().unwrap();
        st.type_text(" ");
        assert!(auto_is_current(st, auto, seq), "the call is the same");
        st.type_text("(");
        st.take_auto();
        assert!(!auto_is_current(st, auto, seq), "a newer `(` replaces it");
        // Suggestions are exact: any key after the request makes them stale.
        st.type_text("a");
        let (auto, seq) = st.take_auto().unwrap();
        assert!(auto_is_current(st, auto, seq));
        st.type_text("b");
        assert!(!auto_is_current(st, auto, seq));
    }

    #[test]
    fn a_rename_inside_open_files_changes_the_editor_and_can_be_undone() {
        let d = tempfile::tempdir().unwrap();
        let mut s = super::super::tests::shell();
        let (key, path) = open(
            &mut s,
            d.path(),
            "a.rs",
            "let \u{1f600}total = 1;\nuse(total);\n",
        );
        // `total` is at UTF-16 columns 6..11 on line 0 (the emoji takes two units) and 4..9 on line 1.
        let changes = serde_json::json!({"documentChanges": [
            {"textDocument": {"uri": lsp::path_to_uri(&path), "version": 1}, "edits": [
                {"range": {"start": {"line": 1, "character": 4}, "end": {"line": 1, "character": 9}}, "newText": "sum"},
                {"range": {"start": {"line": 0, "character": 6}, "end": {"line": 0, "character": 11}}, "newText": "sum"}]}]});
        respond(&mut s, key, Ask::Rename, 1, changes);
        let p = &s.editors[&key].state;
        assert_eq!(p.buffer.text(), "let \u{1f600}sum = 1;\nuse(sum);\n");
        assert!(
            p.notice
                .as_deref()
                .unwrap()
                .starts_with("renamed 2 place(s)"),
            "{:?}",
            p.notice
        );
        assert!(p.buffer.is_dirty(), "open files are changed, not saved");
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "let \u{1f600}total = 1;\nuse(total);\n"
        );
        // Undo brings the old name back (one step per place, so it takes a few presses at most).
        for _ in 0..4 {
            s.editors.get_mut(&key).unwrap().state.run("editor.undo");
        }
        assert_eq!(
            s.editors[&key].state.buffer.text(),
            "let \u{1f600}total = 1;\nuse(total);\n"
        );
        assert!(!s.editors[&key].state.buffer.is_dirty());
    }

    #[test]
    fn a_rename_touching_closed_files_asks_first_and_writes_only_on_yes() {
        let d = tempfile::tempdir().unwrap();
        let mut s = super::super::tests::shell();
        let (key, path) = open(&mut s, d.path(), "a.rs", "fn old() {}\n");
        let other = std::fs::canonicalize(d.path()).unwrap().join("b.rs");
        std::fs::write(&other, "old();\n").unwrap();
        let changes = |new: &str| {
            serde_json::json!({"documentChanges": [
                edit_json(&path, 0, 3, 6, new), edit_json(&other, 0, 0, 3, new)]})
        };
        // No: nothing changes anywhere.
        respond(&mut s, key, Ask::Rename, 1, changes("fresh"));
        let Mode::Confirm(q) = s.editors[&key].state.mode.clone() else {
            panic!("a question was expected");
        };
        assert!(q.contains("b.rs") && q.contains("1 file"), "{q}");
        s.on_rename_confirm(key, false);
        assert_eq!(std::fs::read_to_string(&other).unwrap(), "old();\n");
        assert_eq!(s.editors[&key].state.buffer.text(), "fn old() {}\n");
        assert_eq!(
            s.editors[&key].state.notice.as_deref(),
            Some("rename cancelled")
        );
        // Yes: the open file changes in the editor, the other on disk, permissions kept.
        let mode_before = std::fs::metadata(&other).unwrap().permissions();
        respond(&mut s, key, Ask::Rename, 2, changes("fresh"));
        s.on_rename_confirm(key, true);
        assert_eq!(std::fs::read_to_string(&other).unwrap(), "fresh();\n");
        assert_eq!(
            std::fs::metadata(&other).unwrap().permissions(),
            mode_before
        );
        assert_eq!(s.editors[&key].state.buffer.text(), "fn fresh() {}\n");
        assert!(s.rename_pending.is_empty());
        let leftovers: Vec<_> = std::fs::read_dir(d.path())
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(leftovers.len(), 2, "no temporary files left: {leftovers:?}");
    }

    #[test]
    fn a_rename_the_server_gets_wrong_changes_nothing() {
        let d = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let mut s = super::super::tests::shell();
        let (key, path) = open(&mut s, d.path(), "a.rs", "fn old() {}\n");
        let theirs = outside.path().join("secret.rs");
        std::fs::write(&theirs, "keep\n").unwrap();
        // A file outside the project is refused before anything happens.
        respond(
            &mut s,
            key,
            Ask::Rename,
            1,
            serde_json::json!({"documentChanges": [edit_json(&path, 0, 3, 6, "x"), edit_json(&theirs, 0, 0, 4, "gone")]}),
        );
        assert!(s.editors[&key]
            .state
            .notice
            .as_deref()
            .unwrap()
            .contains("outside the project"));
        assert_eq!(std::fs::read_to_string(&theirs).unwrap(), "keep\n");
        assert_eq!(s.editors[&key].state.buffer.text(), "fn old() {}\n");
        // Overlapping edits, edits past the end, and file operations are refused whole.
        let overlap = serde_json::json!({"documentChanges": [{"textDocument": {"uri": lsp::path_to_uri(&path), "version": 1}, "edits": [
            {"range": {"start": {"line": 0, "character": 3}, "end": {"line": 0, "character": 6}}, "newText": "a"},
            {"range": {"start": {"line": 0, "character": 4}, "end": {"line": 0, "character": 7}}, "newText": "b"}]}]});
        respond(&mut s, key, Ask::Rename, 2, overlap);
        assert!(s.editors[&key]
            .state
            .notice
            .as_deref()
            .unwrap()
            .contains("overlap"));
        respond(
            &mut s,
            key,
            Ask::Rename,
            3,
            serde_json::json!({"documentChanges": [{"kind": "delete", "uri": lsp::path_to_uri(&path)}]}),
        );
        assert!(s.editors[&key]
            .state
            .notice
            .as_deref()
            .unwrap()
            .contains("rename refused"));
        respond(&mut s, key, Ask::Rename, 4, serde_json::Value::Null);
        assert_eq!(
            s.editors[&key].state.notice.as_deref(),
            Some("nothing to rename here")
        );
        assert_eq!(s.editors[&key].state.buffer.text(), "fn old() {}\n");
        assert!(path.exists());
    }

    #[test]
    fn rename_without_a_running_server_explains_itself() {
        let d = tempfile::tempdir().unwrap();
        let mut s = super::super::tests::shell();
        let (key, _) = open(&mut s, d.path(), "a.rs", "fn old() {}\n");
        s.lsp_rename(key, "new");
        assert!(s.editors[&key]
            .state
            .notice
            .as_deref()
            .unwrap()
            .contains("modules.lsp.servers.rust"));
        // Typing never complains: no server, no request, no message.
        s.editors.get_mut(&key).unwrap().state.type_text("x");
        let _ = s.lsp_auto_schedule(key);
        assert_eq!(
            s.editors[&key]
                .state
                .notice
                .as_deref()
                .map(|n| n.contains("language server")),
            Some(true),
            "the earlier message stays; nothing new was added"
        );
    }

    #[test]
    fn a_format_answer_edits_the_buffer_as_a_whole_or_not_at_all() {
        let d = tempfile::tempdir().unwrap();
        let mut s = super::super::tests::shell();
        let (key, _) = open(&mut s, d.path(), "a.rs", "fn   a( ){}\n");
        let edit = |l, c, el, ec, t: &str| serde_json::json!({"range": {"start": {"line": l, "character": c}, "end": {"line": el, "character": ec}}, "newText": t});
        respond(
            &mut s,
            key,
            Ask::Format,
            1,
            serde_json::json!([edit(0, 2, 0, 5, " "), edit(0, 6, 0, 9, "() ")]),
        );
        let p = &s.editors[&key].state;
        assert_eq!(p.buffer.text(), "fn a() {}\n");
        assert!(p
            .notice
            .as_deref()
            .unwrap()
            .starts_with("formatted (2 changes"));
        assert!(
            p.buffer.is_dirty(),
            "formatting is an edit; saving is the user's step"
        );
        // Nothing to do, and a bad answer that changes nothing.
        respond(&mut s, key, Ask::Format, 2, serde_json::json!([]));
        assert_eq!(
            s.editors[&key].state.notice.as_deref(),
            Some("already formatted")
        );
        respond(
            &mut s,
            key,
            Ask::Format,
            3,
            serde_json::json!([edit(0, 0, 0, 3, "x"), edit(0, 2, 0, 4, "y")]),
        );
        assert!(s.editors[&key]
            .state
            .notice
            .as_deref()
            .unwrap()
            .contains("overlap"));
        assert_eq!(s.editors[&key].state.buffer.text(), "fn a() {}\n");
        respond(
            &mut s,
            key,
            Ask::Format,
            4,
            serde_json::json!([{"newText": "x"}]),
        );
        assert!(s.editors[&key]
            .state
            .notice
            .as_deref()
            .unwrap()
            .contains("format refused"));
    }

    #[test]
    fn references_and_symbols_open_pickers_that_narrow_and_jump() {
        let d = tempfile::tempdir().unwrap();
        let mut s = super::super::tests::shell();
        let (key, path) = open(
            &mut s,
            d.path(),
            "a.rs",
            "fn one() {}\nfn two() { one(); }\n",
        );
        let at = |l: usize, c: usize| serde_json::json!({"start": {"line": l, "character": c}, "end": {"line": l, "character": c + 3}});
        respond(
            &mut s,
            key,
            Ask::References,
            1,
            serde_json::json!([{"uri": lsp::path_to_uri(&path), "range": at(0, 3)}, {"uri": lsp::path_to_uri(&path), "range": at(1, 13)}]),
        );
        let f = s.finder.as_ref().unwrap();
        assert_eq!(f.mode, super::super::finder::Mode::References);
        assert_eq!(f.items.len(), 2);
        assert_eq!(f.items[1].at, Some((2, 14)));
        assert!(f.items[1].detail.contains("one();"), "{:?}", f.items[1]);
        // Enter opens the place: the pane for the file with the cursor there.
        s.finder.as_mut().unwrap().selected = 1;
        let _ = s.finder_open(None, false);
        assert_eq!(
            s.editors[&key]
                .state
                .buffer
                .line_col(s.editors[&key].state.buffer.cursor()),
            (1, 13)
        );
        // Symbols: narrow by typing, then jump.
        let sym = |n: &str, line: usize| serde_json::json!({"name": n, "kind": 12, "range": at(line, 3), "selectionRange": at(line, 3)});
        respond(
            &mut s,
            key,
            Ask::Symbols,
            2,
            serde_json::json!([sym("one", 0), sym("two", 1)]),
        );
        let f = s.finder.as_mut().unwrap();
        assert_eq!(f.items.len(), 2);
        f.query = "tw".into();
        f.rank_files();
        assert_eq!(f.items.len(), 1);
        assert_eq!(
            (f.items[0].path.as_str(), f.items[0].detail.as_str()),
            ("two", "function")
        );
        let _ = s.finder_open(None, false);
        assert_eq!(
            s.editors[&key]
                .state
                .buffer
                .line_col(s.editors[&key].state.buffer.cursor()),
            (1, 3)
        );
        // No answer: a message, no picker.
        respond(&mut s, key, Ask::References, 3, serde_json::Value::Null);
        assert_eq!(
            s.editors[&key].state.notice.as_deref(),
            Some("no uses found")
        );
        respond(&mut s, key, Ask::Symbols, 4, serde_json::json!([]));
        assert_eq!(
            s.editors[&key].state.notice.as_deref(),
            Some("no symbols in this file")
        );
        assert!(s.finder.is_none());
    }
}
