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
use mahzenterm_core::workspace::PaneKind;
use mahzenterm_editor::{Auto, CompletionItem, Diagnostic, Mode, Severity, SignatureHint};
use mahzenterm_lsp as lsp;

use super::finder::project_root;
use super::{Message, PaneKey, Shell};

/// Pause after the last edit before the new text is sent.
/// How often idle servers are looked for.
const IDLE_CHECK_EVERY: Duration = Duration::from_secs(60);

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
    /// The text the server last saw, kept (while small) so the next change can be sent as one range.
    pub text: String,
}

/// Whether a request made at counter `seq` still matches the editor. Suggestions belong to one exact position, so any
/// later key makes them stale; a signature belongs to the call being typed, so only a newer `(` or `,` does.
fn auto_is_current(state: &mahzenterm_editor::EditorState, auto: Auto, seq: u64) -> bool {
    match auto {
        Auto::Complete => state.key_seq == seq,
        Auto::Signature => state.signature_trigger == seq,
    }
}

/// Keep a copy of the text sent to the server only while it is small.
fn keep_text(text: &str) -> String {
    if text.len() <= 2 * 1024 * 1024 {
        text.to_owned()
    } else {
        String::new()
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
        let path_var = Some(mahzenterm_platform::path_with_installed_tools());
        let Some(server) = self.lsp_settings.server_for(lang, path_var.as_deref()) else {
            // A language with a usual server that is not installed: say which, once per language.
            if self.lsp_settings.auto && !self.lsp_hinted.contains(lang) {
                if let Some(k) = lsp::defaults::known(lang)
                    .filter(|_| !self.lsp_settings.disabled.iter().any(|d| d == lang))
                {
                    self.lsp_hinted.insert(lang.to_owned());
                    if let Some(p) = self.editors.get_mut(&key) {
                        p.state.notice = Some(format!(
                            "no {lang} language server installed: {} (palette: Language Servers: Install for This File)",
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
            let cache = mahzenterm_platform::cache_dir().unwrap_or_else(std::env::temp_dir);
            let mut server = server.expanded(&root, &cache);
            // Lombok writes getters and constructors at compile time: without its agent the Java server does not
            // know them and reports a wall of false errors. Use the jar the build tool already downloaded.
            if lang == "java" && lsp::defaults::project_uses_lombok(&root) {
                match mahzenterm_platform::home_dir()
                    .as_deref()
                    .and_then(lsp::defaults::find_lombok_jar)
                {
                    Some(jar) => server
                        .args
                        .push(format!("--jvm-arg=-javaagent:{}", jar.display())),
                    None => {
                        if let Some(p) = self.editors.get_mut(&key) {
                            p.state.notice = Some(
                                "this project uses Lombok but no lombok jar was found in ~/.m2 or ~/.gradle: build the project once (mvn compile / gradle build), then Language Servers: Restart".into(),
                            );
                        }
                    }
                }
            }
            // A server installed through MahzenTerm is not on the user's PATH: start it by its full path.
            if let Some(full) = lsp::defaults::on_path(&server.command, path_var.as_deref()) {
                server.command = full.to_string_lossy().into_owned();
            }
            let log = cache.join("lsp").join(format!("{lang}.log"));
            match lsp::Client::start_logged(lang, &server, &root, self.lsp_tx.clone(), Some(&log)) {
                Ok(c) => {
                    self.lsp_clients.insert(lang.to_owned(), c);
                    self.lsp_logs.insert(lang.to_owned(), log);
                    self.set_server_status(lang, Some(format!("{lang}: starting")));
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
                text: keep_text(&text),
            },
        );
    }

    /// After a message: schedule a send for every synced editor whose text may have changed.
    pub(super) fn lsp_sync(&mut self) -> Task<Message> {
        let mut tasks = Vec::new();
        self.lsp_follow_focus();
        if !self.lsp_clients.is_empty()
            && !self.lsp_idle_armed
            && self.lsp_settings.idle_minutes > 0
        {
            self.lsp_idle_armed = true;
            tasks.push(Task::perform(
                crate::offload::sleep(IDLE_CHECK_EVERY),
                |()| Message::LspIdleCheck,
            ));
        }
        if self.lsp_docs.is_empty() {
            return Task::batch(tasks);
        }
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
                if doc.text.is_empty() && !text.is_empty() {
                    client.did_change(path, doc.version, &text); // the old text was too big to keep
                } else {
                    client.did_change_from(path, doc.version, &doc.text, &text);
                }
            }
            doc.text = keep_text(&text);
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
                    "no language server for {lang} yet: palette (Ctrl+Shift+P) > Language Servers: Install for This File"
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
                "no language server for {lang} yet: palette (Ctrl+Shift+P) > Language Servers: Install for This File"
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
                            extra: c
                                .extra
                                .iter()
                                .map(|e| {
                                    let col = |(line, u16col): (usize, usize)| {
                                        (line, lsp::char_col(&p.state.buffer.line(line), u16col))
                                    };
                                    mahzenterm_editor::ExtraEdit {
                                        start: col(e.start),
                                        end: col(e.end),
                                        text: e.new_text.clone(),
                                    }
                                })
                                .collect(),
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
            } => {
                // Request 1 is `initialize`: the server is up. Work it reports afterwards replaces this line.
                if request == 1 && !self.lsp_progress.keys().any(|(l, _)| *l == lang) {
                    self.set_server_status(&lang, None);
                }
                self.on_lsp_response(lang, request, &result);
            }
            lsp::Event::Progress { lang, token, step } => self.on_lsp_progress(&lang, token, step),
            lsp::Event::Exited { lang } => {
                self.lsp_clients.remove(&lang);
                self.lsp_progress.retain(|(l, _), _| *l != lang);
                self.set_server_status(&lang, None);
                let log_hint = self
                    .lsp_logs
                    .get(&lang)
                    .map(|p| format!(" (details: {})", p.display()))
                    .unwrap_or_default();
                self.lsp_docs
                    .retain(|k, _| self.editors.get(k).is_none_or(|p| p.state.lang != lang));
                for p in self.editors.values_mut().filter(|p| p.state.lang == lang) {
                    p.state.notice = Some(format!("the {lang} language server stopped{log_hint}"));
                    p.state.diagnostics.clear();
                }
            }
        }
    }

    /// Show (or clear) what the `lang` server is doing in the footer of every editor of that language.
    fn set_server_status(&mut self, lang: &str, status: Option<String>) {
        for p in self.editors.values_mut().filter(|p| p.state.lang == lang) {
            p.state.server_status.clone_from(&status);
        }
    }

    fn on_lsp_progress(&mut self, lang: &str, token: String, step: lsp::ProgressStep) {
        use lsp::ProgressStep::{Begin, End, Report};
        let key = (lang.to_owned(), token);
        let pct = |p: Option<u32>| p.map(|p| format!(" {p}%")).unwrap_or_default();
        let status = match step {
            Begin {
                title,
                message,
                percentage,
            } => {
                let line = format!(
                    "{lang}: {title}{}{}",
                    message.map(|m| format!(" {m}")).unwrap_or_default(),
                    pct(percentage)
                );
                self.lsp_progress.insert(key, title);
                Some(line)
            }
            Report {
                message,
                percentage,
            } => {
                let Some(title) = self.lsp_progress.get(&key).cloned() else {
                    return;
                };
                Some(format!(
                    "{lang}: {title}{}{}",
                    message.map(|m| format!(" {m}")).unwrap_or_default(),
                    pct(percentage)
                ))
            }
            End { .. } => {
                self.lsp_progress.remove(&key);
                // Another task may still run: show it; otherwise the server is ready.
                self.lsp_progress
                    .iter()
                    .find(|((l, _), _)| l == lang)
                    .map(|(_, t)| format!("{lang}: {t}"))
            }
        };
        self.set_server_status(lang, status);
    }

    /// What each language open in an editor has: a running server, a usual one that is missing (with how to get it), or none.
    pub(super) fn lsp_status_text(&self) -> String {
        let mut langs: Vec<&str> = self.editors.values().map(|p| p.state.lang).collect();
        langs.sort_unstable();
        langs.dedup();
        let path_var = Some(mahzenterm_platform::path_with_installed_tools());
        let parts: Vec<String> = langs
            .into_iter()
            .filter(|l| !l.is_empty())
            .map(|lang| {
                if self.lsp_clients.contains_key(lang) {
                    let busy = self
                        .lsp_progress
                        .iter()
                        .find(|((l, _), _)| l == lang)
                        .map(|(_, t)| format!(", {t}"))
                        .unwrap_or_default();
                    let log = self
                        .lsp_logs
                        .get(lang)
                        .map(|p| format!(", log {}", p.display()))
                        .unwrap_or_default();
                    format!("{lang}: running{busy}{log}")
                } else if self.lsp_settings.disabled.iter().any(|d| d == lang) {
                    format!("{lang}: switched off in [modules.lsp] disabled")
                } else if self.lsp_settings.server_for(lang, path_var.as_deref()).is_some() {
                    format!("{lang}: server found but not running (try Language Servers: Restart)")
                } else if let Some(k) = lsp::defaults::known(lang) {
                    format!("{lang}: no server installed. {}", k.install)
                } else {
                    format!("{lang}: no language server known (name one in [modules.lsp.servers.{lang}])")
                }
            })
            .collect();
        if parts.is_empty() {
            "open a file in the editor first".into()
        } else {
            parts.join("  |  ")
        }
    }

    /// `lsp.browse`: every language with a known server, whether it is installed, and how to get it.
    pub(super) fn open_language_picker(&mut self) {
        let path_var = Some(mahzenterm_platform::path_with_installed_tools());
        let mut langs: Vec<&str> = lsp::defaults::KNOWN.to_vec();
        for id in mahzenterm_core::languages::pack_ids() {
            if !langs.contains(&id) {
                langs.push(id);
            }
        }
        langs.sort_unstable();
        let rows: Vec<String> = langs
            .into_iter()
            .map(|lang| {
                let server = lsp::defaults::known(lang)
                    .and_then(|k| k.candidates.first().map(|c| c.0))
                    .unwrap_or("-");
                let state = if lsp::defaults::detect(lang, path_var.as_deref()).is_some() {
                    "installed".to_owned()
                } else if let Some(line) = lsp::defaults::install_plan(lang, path_var.as_deref()) {
                    format!("not installed  \u{b7}  Enter runs: {line}")
                } else if lang == "java" && path_var.as_deref().is_some_and(can_download_jdtls) {
                    "not installed  \u{b7}  Enter downloads it from download.eclipse.org (checked, about 50 MB)".to_owned()
                } else {
                    "not installed  \u{b7}  no package manager found for it".to_owned()
                };
                format!("{lang}  \u{b7}  {server}  \u{b7}  {state}")
            })
            .collect();
        self.palette = None;
        let mut f = super::finder::Finder::new(super::finder::Mode::Languages, PathBuf::new());
        f.index = Some(rows);
        f.busy = false;
        f.rank_files();
        self.finder = Some(f);
    }

    /// Enter in the language list: the install tab for `lang` (it shows the command and asks first).
    pub(super) fn install_language(&mut self, lang: &str) {
        let path_var = Some(mahzenterm_platform::path_with_installed_tools());
        if lsp::defaults::detect(lang, path_var.as_deref()).is_some() {
            self.problem = Some(format!("the {lang} language server is already installed"));
            return;
        }
        let plan = lsp::defaults::install_plan(lang, path_var.as_deref());
        let (shell, args) = match plan {
            Some(line) => confirm_install_script(line),
            // Java has no package on most Linux systems: download it from the project (checked, after asking).
            None if lang == "java" => match (jdtls_dir(), path_var.as_deref()) {
                (Some(dir), Some(path)) if can_download_jdtls(path) => jdtls_download_script(&dir),
                _ => {
                    self.problem = Some(
                        "to install the Java server you need curl, tar and python3 (or Homebrew: brew install jdtls)".into(),
                    );
                    return;
                }
            },
            None => {
                self.problem = Some(format!(
                    "no package manager found to install the {lang} server: {}",
                    lsp::defaults::known(lang).map_or("see its documentation", |k| k.install)
                ));
                return;
            }
        };
        let cwd = self.focused_cwd();
        self.window.new_tab(PaneKind::Terminal {
            cwd,
            shell: Some(shell),
            args,
        });
        self.sync();
    }

    /// `lsp.install`: a terminal tab that shows the install command, asks, and only then runs it.
    pub(super) fn lsp_install(&mut self) {
        let key = self.focused_key();
        let Some(lang) = self.editors.get(&key).map(|p| p.state.lang) else {
            self.problem = Some("open a file in the editor first".into());
            return;
        };
        if lang.is_empty() || lsp::defaults::known(lang).is_none() {
            self.problem = Some(format!(
                "no language server is known for {}: name one in [modules.lsp.servers.<language>] or add a language pack",
                if lang.is_empty() { "this file" } else { lang }
            ));
            return;
        }
        self.install_language(lang);
    }

    /// `lsp.status`: say it in the focused editor's message line.
    pub(super) fn lsp_status(&mut self) {
        let text = self.lsp_status_text();
        let key = self.focused_key();
        if let Some(p) = self.editors.get_mut(&key) {
            p.state.notice = Some(text);
        } else {
            self.problem = Some(text);
        }
    }

    /// The focused editor's server counts as used; a server stopped for being idle starts again when its file is focused.
    fn lsp_follow_focus(&mut self) {
        let key = self.focused_key();
        let Some(lang) = self.editors.get(&key).map(|p| p.state.lang) else {
            return;
        };
        if self.lsp_clients.contains_key(lang) {
            self.lsp_used
                .insert(lang.to_owned(), std::time::Instant::now());
        } else if !lang.is_empty()
            && !self.lsp_stopped.contains(lang)
            && self
                .lsp_probed
                .get(lang)
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(5))
        {
            // A server installed meanwhile (the install tab, a package manager) starts without a restart.
            self.lsp_probed
                .insert(lang.to_owned(), std::time::Instant::now());
            let path = mahzenterm_platform::path_with_installed_tools();
            if self.lsp_settings.server_for(lang, Some(&path)).is_some() {
                let keys: Vec<PaneKey> = self
                    .editors
                    .iter()
                    .filter(|(_, p)| p.state.lang == lang)
                    .map(|(k, _)| *k)
                    .collect();
                for k in keys {
                    self.lsp_attach(k);
                }
            }
        } else if self.lsp_stopped.remove(lang) {
            let keys: Vec<PaneKey> = self
                .editors
                .iter()
                .filter(|(_, p)| p.state.lang == lang)
                .map(|(k, _)| *k)
                .collect();
            for k in keys {
                self.lsp_attach(k);
            }
        }
    }

    /// Stop servers unused for `idle_minutes`. Their open files stay open; the server returns on focus.
    pub(super) fn lsp_idle_check(&mut self, now: std::time::Instant) {
        self.lsp_idle_armed = false;
        let limit = Duration::from_secs(u64::from(self.lsp_settings.idle_minutes) * 60);
        if limit.is_zero() {
            return;
        }
        let idle: Vec<String> = self
            .lsp_clients
            .keys()
            .filter(|l| {
                self.lsp_used
                    .get(*l)
                    .is_none_or(|t| now.saturating_duration_since(*t) >= limit)
            })
            .cloned()
            .collect();
        for lang in idle {
            self.lsp_clients.remove(&lang);
            self.lsp_progress.retain(|(l, _), _| *l != lang);
            self.lsp_docs
                .retain(|k, _| self.editors.get(k).is_none_or(|p| p.state.lang != lang));
            self.set_server_status(&lang, None);
            for p in self.editors.values_mut().filter(|p| p.state.lang == lang) {
                p.state.diagnostics.clear();
            }
            self.lsp_stopped.insert(lang);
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

/// Where MahzenTerm keeps the language servers it downloaded for the user.
pub(super) fn jdtls_dir() -> Option<PathBuf> {
    mahzenterm_platform::data_dir().map(|d| d.join("tools").join("jdtls"))
}

/// Whether the tools the jdtls download needs are on `path_var`.
fn can_download_jdtls(path_var: &std::ffi::OsStr) -> bool {
    !cfg!(windows)
        && ["curl", "tar", "python3"]
            .iter()
            .all(|t| lsp::defaults::on_path(t, Some(path_var)).is_some())
}

/// Quote `s` for a POSIX shell.
fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// A shell script that downloads the Eclipse JDT language server, checks its SHA-256 against the checksum the project
/// publishes next to it, and unpacks it into `dest`, after showing what it will fetch and asking.
pub(super) fn jdtls_download_script(dest: &Path) -> (String, Vec<String>) {
    let dest = sh_quote(&dest.to_string_lossy());
    let script = format!(
        r#"set -e
BASE=https://download.eclipse.org/jdtls/snapshots
NAME=$(curl -fsSL "$BASE/latest.txt")
DEST={dest}
printf 'About to download the Eclipse JDT language server (about 50 MB):\n  %s/%s\ninto:\n  %s\n\nDownload and install it? [y/N] ' "$BASE" "$NAME" "$DEST"
read a
case "$a" in y|Y) ;; *) echo Cancelled; printf 'Press Enter to close. '; read _; exit 0 ;; esac
mkdir -p "$DEST"
curl -fL "$BASE/$NAME" -o "$DEST/jdtls.tar.gz"
WANT=$(curl -fsSL "$BASE/$NAME.sha256")
if command -v sha256sum >/dev/null 2>&1; then GOT=$(sha256sum "$DEST/jdtls.tar.gz" | cut -d' ' -f1); else GOT=$(shasum -a 256 "$DEST/jdtls.tar.gz" | cut -d' ' -f1); fi
if [ "$WANT" != "$GOT" ]; then rm -f "$DEST/jdtls.tar.gz"; echo "Checksum does not match: the download was removed."; printf 'Press Enter to close. '; read _; exit 1; fi
tar -xzf "$DEST/jdtls.tar.gz" -C "$DEST"
rm -f "$DEST/jdtls.tar.gz"
printf '\nInstalled. Open a .java file: the server starts by itself (it needs a JDK 17 or newer on the PATH). Press Enter to close. '
read _
"#
    );
    ("sh".into(), vec!["-c".into(), script])
}

/// A shell script that shows `line`, asks, and runs it only on `y`. `line` comes from the built-in table (plain
/// words, no quoting), so it is safe to splice in.
pub(super) fn confirm_install_script(line: &str) -> (String, Vec<String>) {
    if std::env::consts::OS == "windows" {
        (
            "cmd".into(),
            vec![
                "/v:on".into(),
                "/c".into(),
                format!(
                    "echo About to run: {line} & set /p a=Run it? [y/N]: & if /i \"!a!\"==\"y\" ({line}) else (echo Cancelled) & echo. & echo Then run Language Servers: Restart from the palette. & pause"
                ),
            ],
        )
    } else {
        (
            "sh".into(),
            vec![
                "-c".into(),
                format!(
                    "printf 'About to run:\\n  %s\\n\\nRun it? [y/N] ' '{line}'; read a; case \"$a\" in y|Y) {line}; code=$?; printf '\\n[finished with exit code %s]\\n' \"$code\" ;; *) echo Cancelled ;; esac; printf 'Then run Language Servers: Restart from the palette (Ctrl+Shift+P). Press Enter to close. '; read _"
                ),
            ],
        )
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
            .contains("Install for This File"));
    }

    #[test]
    fn server_progress_shows_in_the_footer_until_the_work_ends() {
        let d = tempfile::tempdir().unwrap();
        let mut s = super::super::tests::shell();
        let (key, _) = open(&mut s, d.path(), "A.java", "class A {}\n");
        let progress = |kind: serde_json::Value| lsp::Event::Progress {
            lang: "java".into(),
            token: "t".into(),
            step: serde_json::from_value::<ProgressJson>(kind).unwrap().0,
        };
        s.on_lsp_event(progress(
            serde_json::json!({"begin": ["Importing Maven project", 0]}),
        ));
        let status = |s: &Shell| s.editors[&key].state.server_status.clone();
        let lang = s.editors[&key].state.lang;
        assert_eq!(lang, "java");
        assert_eq!(
            status(&s).as_deref(),
            Some("java: Importing Maven project 0%")
        );
        s.on_lsp_event(progress(serde_json::json!({"report": 42})));
        assert_eq!(
            status(&s).as_deref(),
            Some("java: Importing Maven project 42%")
        );
        s.on_lsp_event(progress(serde_json::json!({"end": true})));
        assert_eq!(status(&s), None, "ready: nothing is shown");
        // A report for work that never began is ignored.
        s.on_lsp_event(progress(serde_json::json!({"report": 5})));
        assert_eq!(status(&s), None);
    }

    struct ProgressJson(lsp::ProgressStep);

    impl<'de> serde::Deserialize<'de> for ProgressJson {
        fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            let v = serde_json::Value::deserialize(d)?;
            let step = if let Some(b) = v.get("begin") {
                lsp::ProgressStep::Begin {
                    title: b[0].as_str().unwrap_or_default().to_owned(),
                    message: None,
                    percentage: b[1].as_u64().map(|p| p as u32),
                }
            } else if let Some(r) = v.get("report") {
                lsp::ProgressStep::Report {
                    message: None,
                    percentage: r.as_u64().map(|p| p as u32),
                }
            } else {
                lsp::ProgressStep::End { message: None }
            };
            Ok(Self(step))
        }
    }

    #[test]
    fn the_status_says_what_each_open_language_has_and_how_to_get_it() {
        let d = tempfile::tempdir().unwrap();
        let mut s = super::super::tests::shell();
        assert_eq!(s.lsp_status_text(), "open a file in the editor first");
        open(&mut s, d.path(), "A.java", "class A {}\n");
        open(&mut s, d.path(), "b.zig", "const x = 1;\n");
        s.lsp_settings.auto = false;
        let text = s.lsp_status_text();
        // With auto-detection off there is no server and the line names the way out for each language.
        assert!(text.contains("java:"), "{text}");
        assert!(!text.contains("running"), "{text}");
        s.lsp_settings.disabled.push("java".into());
        assert!(s.lsp_status_text().contains("switched off"));
    }

    /// Downloads the real server (about 50 MB): run with `cargo test -p mahzenterm real_jdtls -- --ignored`.
    #[cfg(unix)]
    #[test]
    #[ignore = "needs network access and downloads about 50 MB"]
    fn real_jdtls_downloads_checks_and_unpacks() {
        use std::io::Write;
        use std::process::{Command, Stdio};
        let dest = std::env::temp_dir().join(format!("mz-jdtls-{}", std::process::id()));
        let (prog, args) = jdtls_download_script(&dest);
        let mut child = Command::new(prog)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(b"y\n\n").unwrap();
        let out = child.wait_with_output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success(), "{text}");
        assert!(text.contains("Installed."), "{text}");
        assert!(dest.join("bin/jdtls").is_file(), "{text}");
        let path = mahzenterm_platform::path_with_managed_tools(None, dest.parent());
        let _ = path;
        eprintln!("jdtls unpacked into {}", dest.display());
    }

    #[cfg(unix)]
    #[test]
    fn the_install_script_runs_the_command_only_after_a_yes() {
        use std::io::Write;
        use std::process::{Command, Stdio};
        let run = |answer: &str| {
            let (prog, args) = confirm_install_script("echo INSTALLING");
            let mut child = Command::new(prog)
                .args(args)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            child
                .stdin
                .take()
                .unwrap()
                .write_all(format!("{answer}\n\n").as_bytes())
                .unwrap();
            String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap()
        };
        let yes = run("y");
        assert!(yes.contains("About to run:\n  echo INSTALLING"), "{yes}");
        assert!(yes.contains("INSTALLING\n"), "{yes}");
        assert!(yes.contains("exit code 0"), "{yes}");
        let no = run("n");
        assert!(no.contains("Cancelled"), "{no}");
        assert!(!no.contains("INSTALLING\n[finished"), "{no}");
        assert!(!no.contains("exit code"), "{no}");
    }

    #[test]
    fn the_language_list_names_every_language_with_its_state() {
        let mut s = super::super::tests::shell();
        s.open_language_picker();
        let f = s.finder.as_ref().expect("the list is open");
        assert!(f.items.len() >= 30, "{}", f.items.len());
        let java = f
            .items
            .iter()
            .find(|i| i.path.starts_with("java  "))
            .unwrap();
        assert!(java.path.contains("jdtls"), "{}", java.path);
        assert!(
            java.path.contains("installed") || java.path.contains("not installed"),
            "{}",
            java.path
        );
        // Asking to install something no package manager can install explains itself and opens nothing.
        let tabs = s.window.tabs.len();
        s.problem = None;
        s.install_language("brainfuck");
        assert!(s.problem.is_some());
        assert_eq!(s.window.tabs.len(), tabs);
    }

    #[test]
    fn installing_a_server_needs_an_editor_and_a_language_with_a_way_in() {
        let mut s = super::super::tests::shell();
        s.lsp_install();
        assert_eq!(
            s.problem.as_deref(),
            Some("open a file in the editor first")
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_server_nobody_uses_is_stopped_and_comes_back_when_its_file_is_focused() {
        use std::time::{Duration, Instant};
        let d = tempfile::tempdir().unwrap();
        let mut s = super::super::tests::shell();
        let (key, _) = open(&mut s, d.path(), "a.rs", "fn a() {}\n");
        // A stand-in server: any program that stays alive.
        let fake = lsp::Server {
            command: "sleep".into(),
            args: vec!["60".into()],
        };
        let client = lsp::Client::start("rust", &fake, d.path(), s.lsp_tx.clone()).unwrap();
        s.lsp_clients.insert("rust".into(), client);
        s.lsp_used.insert("rust".into(), Instant::now());
        s.lsp_settings.idle_minutes = 15;
        // Soon after use: kept.
        s.lsp_idle_check(Instant::now() + Duration::from_secs(14 * 60));
        assert!(s.lsp_clients.contains_key("rust"));
        // Idle for the limit: stopped, remembered as stopped, the open file stays.
        s.lsp_idle_check(Instant::now() + Duration::from_secs(16 * 60));
        assert!(!s.lsp_clients.contains_key("rust"));
        assert!(s.lsp_stopped.contains("rust"));
        assert!(s.editors.contains_key(&key));
        // Focusing the file again starts the server again.
        s.lsp_settings.servers.insert("rust".into(), fake.clone());
        s.set_focus(key);
        s.lsp_follow_focus();
        assert!(s.lsp_clients.contains_key("rust"), "back on focus");
        assert!(!s.lsp_stopped.contains("rust"));
        s.lsp_clients.remove("rust");
        // 0 minutes means never.
        let client = lsp::Client::start("rust", &fake, d.path(), s.lsp_tx.clone()).unwrap();
        s.lsp_clients.insert("rust".into(), client);
        s.lsp_settings.idle_minutes = 0;
        s.lsp_idle_check(Instant::now() + Duration::from_secs(10_000 * 60));
        assert!(s.lsp_clients.contains_key("rust"));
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
            .contains("Install for This File"));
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
        // The files are read off the UI thread; do here what that task does.
        assert!(s.finder.is_none() && s.queued.len() == 1);
        let place = |line, col| mahzenterm_lsp::Location {
            path: path.clone(),
            line,
            col,
        };
        let places = [place(0, 3), place(1, 13)];
        let root = d.path().to_path_buf();
        let items = super::super::finder::reference_items(&root, &places);
        let _ = s.update(Message::References(root, items));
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
