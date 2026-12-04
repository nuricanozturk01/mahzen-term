//! A small Language Server Protocol client: diagnostics and go-to-definition for the built-in editor.
//!
//! Servers are **opt-in**: nothing is started unless the user names a command for a language in
//! `[modules.lsp.servers]`. The server is the user's own program, started with plain arguments (no shell), talking
//! JSON-RPC over stdio. Everything a server sends is untrusted: message sizes are capped and unknown or malformed
//! messages are ignored. Positions are converted between editor columns (characters) and LSP's UTF-16 units.

pub mod defaults;
pub mod proto;

use std::collections::BTreeMap;
use std::io::{BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

use futures_channel::mpsc::UnboundedSender;
use mahzenterm_core::command::CommandSpec;
use mahzenterm_core::module::{Capability, Module, ModuleManifest};
use serde::Deserialize;
use serde_json::{json, Value};

pub use proto::{
    apply_edits, parse_signature_help, parse_symbols, parse_text_edits, parse_workspace_edit,
    single_change, FileEdit, RangeChange, Signature, Symbol, TextEdit, MAX_EDITS, MAX_EDIT_FILES,
};
pub use proto::{
    char_col, parse_completions, parse_hover, parse_locations, path_to_uri, plain_snippet,
    uri_to_path, utf16_col, Completion, Diag, DiagSeverity, Location,
};

/// Command ids of this module.
pub mod id {
    pub const RESTART: &str = "lsp.restart";
    pub const STATUS: &str = "lsp.status";
    pub const INSTALL: &str = "lsp.install";
    pub const BROWSE: &str = "lsp.browse";
}

/// `[modules.lsp]` in the config.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    /// Language name (as the editor shows it, e.g. `rust`) to the server command line.
    pub servers: BTreeMap<String, Server>,
    /// Use the usual server of a language when it is installed and `servers` does not name one (default: yes).
    /// Servers are only ever started, never installed. Languages listed in `disabled` are left out.
    pub auto: bool,
    /// Languages that get no language server at all.
    pub disabled: Vec<String>,
    /// Stop a server nobody has used for this many minutes (it comes back when its file is focused again).
    /// Big servers such as jdtls hold hundreds of MB. 0 keeps servers running.
    pub idle_minutes: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            servers: BTreeMap::new(),
            auto: true,
            disabled: Vec::new(),
            idle_minutes: 15,
        }
    }
}

impl Settings {
    /// The server for `lang`: the one the user named, else (with `auto`) the usual one that is installed.
    pub fn server_for(&self, lang: &str, path_var: Option<&std::ffi::OsStr>) -> Option<Server> {
        if self.disabled.iter().any(|d| d == lang) {
            return None;
        }
        if let Some(s) = self.servers.get(lang) {
            return Some(s.clone());
        }
        self.auto
            .then(|| defaults::detect(lang, path_var))
            .flatten()
    }
}

/// One configured server.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Server {
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
}

impl Server {
    /// The arguments with placeholders filled in: `{project}` (the workspace folder), `{cache}` (a disposable data
    /// folder) and `{root_hash}` (a short stable id of the workspace, so each project gets its own server data).
    pub fn expanded(&self, root: &Path, cache: &Path) -> Server {
        let hash = format!("{:016x}", fnv1a(root.to_string_lossy().as_bytes()));
        let fill = |a: &str| {
            a.replace("{project}", &root.to_string_lossy())
                .replace("{cache}", &cache.to_string_lossy())
                .replace("{root_hash}", &hash)
        };
        Server {
            command: self.command.clone(),
            args: self.args.iter().map(|a| fill(a)).collect(),
        }
    }

    /// A command is usable when it is a bare program name or an absolute path, without control characters.
    pub fn usable(&self) -> bool {
        let c = self.command.as_str();
        !c.is_empty() && !c.starts_with('-') && !c.chars().any(char::is_control)
    }
}

/// Above this size a change is sent as the whole text: finding the changed range costs a pass over both texts.
const MAX_INCREMENTAL_BYTES: usize = 4 * 1024 * 1024;

/// A stable 64-bit hash (FNV-1a): the same folder always maps to the same server data folder.
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// What a running server tells the app.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Diagnostics {
        lang: String,
        path: String,
        diags: Vec<Diag>,
    },
    /// The answer to a request (`definition`, `hover`, `completion`, `signatureHelp`, `rename`, `formatting`, ...); the caller knows which one it asked.
    Response {
        lang: String,
        request: i64,
        result: Value,
    },
    /// Progress the server reports for long work (importing a Maven project, indexing).
    Progress {
        lang: String,
        token: String,
        step: ProgressStep,
    },
    /// The server ended (crash or exit).
    Exited { lang: String },
}

fn stderr_target(log: Option<&Path>) -> Stdio {
    let Some(path) = log else {
        return Stdio::null();
    };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    // Keep the log from growing for ever: start over once it passes 2 MiB.
    if std::fs::metadata(path).is_ok_and(|m| m.len() > 2 * 1024 * 1024) {
        let _ = std::fs::remove_file(path);
    }
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_or_else(|_| Stdio::null(), Stdio::from)
}

/// One step of a `$/progress` report.
#[derive(Debug, Clone, PartialEq)]
pub enum ProgressStep {
    Begin {
        title: String,
        message: Option<String>,
        percentage: Option<u32>,
    },
    Report {
        message: Option<String>,
        percentage: Option<u32>,
    },
    End {
        message: Option<String>,
    },
}

/// A running language server.
pub struct Client {
    /// Set when the server's `initialize` answer asks for incremental changes.
    incremental: Arc<std::sync::atomic::AtomicBool>,
    lang: String,
    child: Child,
    stdin: Arc<Mutex<ChildStdin>>,
    next_id: AtomicI64,
}

impl Client {
    /// Start `server` for `lang` with `root` as the workspace folder. Events arrive on `events`.
    pub fn start(
        lang: &str,
        server: &Server,
        root: &Path,
        events: UnboundedSender<Event>,
    ) -> Result<Self, String> {
        Self::start_logged(lang, server, root, events, None)
    }

    /// Like [`Client::start`], with the server's error output appended to `log` (so "why does it not work" has an answer).
    pub fn start_logged(
        lang: &str,
        server: &Server,
        root: &Path,
        events: UnboundedSender<Event>,
        log: Option<&Path>,
    ) -> Result<Self, String> {
        if !server.usable() {
            return Err(format!("the {lang} server command cannot be used"));
        }
        let mut child = Command::new(&server.command)
            .args(&server.args)
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(stderr_target(log))
            .spawn()
            .map_err(|e| format!("cannot start {}: {e}", server.command))?;
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            return Err("server pipes are not available".into());
        };
        let stdin = Arc::new(Mutex::new(stdin));
        let reader_lang = lang.to_owned();
        let reply_to = Arc::clone(&stdin);
        let incremental = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let incremental_flag = Arc::clone(&incremental);
        std::thread::spawn(move || {
            let mut r = BufReader::new(stdout);
            while let Ok(Some(body)) = proto::read_message(&mut r) {
                // Servers ask the client things too (progress, configuration, registrations): answer "nothing",
                // so none of them waits for us.
                if let Some(reply) = proto::reply_to_server_request(&body) {
                    if let Ok(mut s) = reply_to.lock() {
                        let _ = s.write_all(&proto::frame(&reply)).and_then(|()| s.flush());
                    }
                    continue;
                }
                // The first answer (id 1) is `initialize`: note how the server wants changes.
                if body.get("id").and_then(Value::as_i64) == Some(1) && body.get("method").is_none()
                {
                    if let Some(r) = body.get("result") {
                        incremental_flag.store(proto::wants_incremental(r), Ordering::Release);
                    }
                }
                if let Some(ev) = proto::event_from(&reader_lang, &body) {
                    if events.unbounded_send(ev).is_err() {
                        return;
                    }
                }
            }
            let _ = events.unbounded_send(Event::Exited { lang: reader_lang });
        });
        let client = Self {
            incremental,
            lang: lang.to_owned(),
            child,
            stdin,
            next_id: AtomicI64::new(1),
        };
        client.request("initialize", proto::initialize_params(root));
        client.notify("initialized", json!({}));
        Ok(client)
    }

    pub fn lang(&self) -> &str {
        &self.lang
    }

    fn send(&self, msg: &Value) {
        let framed = proto::frame(msg);
        if let Ok(mut s) = self.stdin.lock() {
            let _ = s.write_all(&framed).and_then(|()| s.flush());
        }
    }

    fn request(&self, method: &str, params: Value) -> i64 {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        id
    }

    fn notify(&self, method: &str, params: Value) {
        self.send(&json!({"jsonrpc": "2.0", "method": method, "params": params}));
    }

    pub fn did_open(&self, path: &Path, text: &str) {
        self.notify(
            "textDocument/didOpen",
            proto::did_open(path, &defaults::language_id(&self.lang, path), text),
        );
    }

    /// Send the whole new text (full sync keeps this client simple).
    pub fn did_change(&self, path: &Path, version: i64, text: &str) {
        self.notify(
            "textDocument/didChange",
            proto::did_change(path, version, text),
        );
    }

    /// Send what changed between `old` (what the server has) and `new`: one small range when the server takes
    /// incremental changes and the text is not huge, else the whole text.
    pub fn did_change_from(&self, path: &Path, version: i64, old: &str, new: &str) {
        if self.incremental.load(Ordering::Acquire) && old.len() <= MAX_INCREMENTAL_BYTES {
            if let Some(change) = proto::single_change(old, new) {
                self.notify(
                    "textDocument/didChange",
                    proto::did_change_range(path, version, &change),
                );
            }
            return;
        }
        self.did_change(path, version, new);
    }

    pub fn did_close(&self, path: &Path) {
        self.notify(
            "textDocument/didClose",
            json!({"textDocument": {"uri": path_to_uri(path)}}),
        );
    }

    /// Ask what is known about the symbol at a position. Returns the request id echoed in the event.
    pub fn hover(&self, path: &Path, line: usize, utf16: usize) -> i64 {
        self.request(
            "textDocument/hover",
            proto::position_params(path, line, utf16),
        )
    }

    /// Ask for completions at a position. Returns the request id echoed in the event.
    pub fn completion(&self, path: &Path, line: usize, utf16: usize) -> i64 {
        self.request(
            "textDocument/completion",
            proto::position_params(path, line, utf16),
        )
    }

    /// Ask what call is being typed at a position. Returns the request id echoed in the event.
    pub fn signature_help(&self, path: &Path, line: usize, utf16: usize) -> i64 {
        self.request(
            "textDocument/signatureHelp",
            proto::position_params(path, line, utf16),
        )
    }

    /// Ask for the changes that rename the symbol at a position. Returns the request id echoed in the event.
    pub fn rename(&self, path: &Path, line: usize, utf16: usize, new_name: &str) -> i64 {
        let mut params = proto::position_params(path, line, utf16);
        params["newName"] = json!(new_name);
        self.request("textDocument/rename", params)
    }

    /// Ask for the changes that format the whole file. Returns the request id echoed in the event.
    pub fn formatting(&self, path: &Path, tab_size: usize, insert_spaces: bool) -> i64 {
        self.request(
            "textDocument/formatting",
            json!({"textDocument": {"uri": path_to_uri(path)},
                   "options": {"tabSize": tab_size, "insertSpaces": insert_spaces,
                               "trimTrailingWhitespace": true, "insertFinalNewline": true}}),
        )
    }

    /// Ask where the symbol at a position is used (declaration included). Returns the request id.
    pub fn references(&self, path: &Path, line: usize, utf16: usize) -> i64 {
        let mut params = proto::position_params(path, line, utf16);
        params["context"] = json!({"includeDeclaration": true});
        self.request("textDocument/references", params)
    }

    /// Ask for the outline of a file (functions, types, fields). Returns the request id.
    pub fn document_symbols(&self, path: &Path) -> i64 {
        self.request(
            "textDocument/documentSymbol",
            json!({"textDocument": {"uri": path_to_uri(path)}}),
        )
    }

    /// Ask for the definition at a 0-based line and UTF-16 column. Returns the request id echoed in the event.
    pub fn definition(&self, path: &Path, line: usize, utf16: usize) -> i64 {
        self.request(
            "textDocument/definition",
            proto::position_params(path, line, utf16),
        )
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.request("shutdown", Value::Null);
        self.notify("exit", Value::Null);
        // Give a well-behaved server a moment, then make sure it is gone.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The module registration.
pub struct LspModule;

impl Module for LspModule {
    fn manifest(&self) -> ModuleManifest {
        ModuleManifest {
            id: "lsp",
            name: "Language Servers",
            version: env!("CARGO_PKG_VERSION"),
            capabilities: vec![Capability::ProcessSpawn],
        }
    }

    fn commands(&self) -> Vec<CommandSpec> {
        vec![
            CommandSpec::new(id::RESTART, "Language Servers: Restart", "Editor"),
            CommandSpec::new(id::STATUS, "Language Servers: Status", "Editor"),
            CommandSpec::new(
                id::BROWSE,
                "Language Servers: Browse and Install...",
                "Editor",
            ),
            CommandSpec::new(
                id::INSTALL,
                "Language Servers: Install for This File",
                "Editor",
            ),
        ]
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn placeholders_give_every_project_its_own_server_data_folder() {
        let server = Server {
            command: "jdtls".into(),
            args: vec![
                "-data".into(),
                "{cache}/jdtls/{root_hash}".into(),
                "{project}".into(),
            ],
        };
        let cache = Path::new("/c");
        let a = server.expanded(Path::new("/work/a"), cache);
        let b = server.expanded(Path::new("/work/b"), cache);
        assert_ne!(a.args[1], b.args[1]);
        assert_eq!(a, server.expanded(Path::new("/work/a"), cache), "stable");
        assert!(a.args[1].starts_with("/c/jdtls/") && !a.args[1].contains('{'));
        assert_eq!(a.args[2], "/work/a");
        assert_eq!(a.command, "jdtls");
    }

    #[test]
    fn the_java_default_gives_jdtls_its_own_data_folder() {
        let dir = std::env::temp_dir().join(format!("mahzenterm-jdtls-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let bin = dir.join("jdtls");
        std::fs::write(&bin, "").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let s = Settings::default().server_for("java", Some(dir.as_os_str()));
        let s = s.expect("jdtls is found on the given PATH");
        assert_eq!(s.args[0], "-data");
        assert!(s.args[1].contains("{root_hash}"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    use super::*;

    #[test]
    fn auto_detection_is_on_unless_a_language_is_named_or_disabled() {
        let dir = std::env::temp_dir().join(format!("mz-lsp-auto-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("gopls"), "").unwrap();
        let path = std::env::join_paths([&dir]).unwrap();
        let mut s = Settings::default();
        assert!(s.auto);
        assert_eq!(s.server_for("go", Some(&path)).unwrap().command, "gopls");
        assert!(s.server_for("rust", Some(&path)).is_none());
        // A named server wins over detection, whatever is installed.
        s.servers.insert(
            "go".into(),
            Server {
                command: "mine".into(),
                args: vec![],
            },
        );
        assert_eq!(s.server_for("go", Some(&path)).unwrap().command, "mine");
        s.servers.clear();
        s.disabled.push("go".into());
        assert!(s.server_for("go", Some(&path)).is_none());
        s.disabled.clear();
        s.auto = false;
        assert!(s.server_for("go", Some(&path)).is_none());
        // The config file can say so.
        let c: Settings = serde_json::from_str(r#"{"auto":false,"disabled":["python"]}"#).unwrap();
        assert!(!c.auto && c.disabled == ["python"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn settings_are_strict_and_commands_are_checked() {
        let s: Settings = toml_like(r#"{"servers":{"rust":{"command":"rust-analyzer"}}}"#);
        assert_eq!(s.servers["rust"].command, "rust-analyzer");
        assert!(serde_json::from_str::<Settings>(r#"{"bogus":1}"#).is_err());
        assert!(!Server {
            command: "-x".into(),
            args: vec![]
        }
        .usable());
        assert!(!Server {
            command: String::new(),
            args: vec![]
        }
        .usable());
        assert!(Server {
            command: "/usr/bin/clangd".into(),
            args: vec![]
        }
        .usable());
    }

    fn toml_like(json: &str) -> Settings {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn module_is_valid() {
        mahzenterm_core::module::validate(&LspModule).unwrap();
    }

    const FAKE: &str = r#"
import sys, json
def send(o):
    b = json.dumps(o).encode()
    sys.stdout.buffer.write(b"Content-Length: %d\r\n\r\n" % len(b) + b); sys.stdout.buffer.flush()
def read():
    n = 0
    while True:
        l = sys.stdin.buffer.readline()
        if not l: return None
        l = l.strip()
        if not l: break
        if l.lower().startswith(b"content-length:"): n = int(l.split(b":")[1])
    return json.loads(sys.stdin.buffer.read(n))
while True:
    m = read()
    if m is None: break
    if m.get("method") == "initialize" or "id" in m and m.get("method") == "initialize":
        send({"jsonrpc": "2.0", "id": m["id"], "result": {"capabilities": {}}})
    elif m.get("method") == "textDocument/didOpen":
        uri = m["params"]["textDocument"]["uri"]
        send({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {"uri": uri, "diagnostics": [
            {"range": {"start": {"line": 0, "character": 1}, "end": {"line": 0, "character": 3}}, "severity": 1, "message": "fake error"}]}})
    elif m.get("method") == "textDocument/definition":
        uri = m["params"]["textDocument"]["uri"]
        send({"jsonrpc": "2.0", "id": m["id"], "result": {"uri": uri, "range": {"start": {"line": 4, "character": 2}, "end": {"line": 4, "character": 3}}}})
    elif m.get("method") == "textDocument/signatureHelp":
        send({"jsonrpc": "2.0", "id": m["id"], "result": {"signatures": [{"label": "fn f(a, b)", "parameters": [{"label": "a"}, {"label": "b"}], "activeParameter": 1}]}})
    elif m.get("method") == "textDocument/rename":
        uri = m["params"]["textDocument"]["uri"]
        send({"jsonrpc": "2.0", "id": m["id"], "result": {"changes": {uri: [{"range": {"start": {"line": 0, "character": 3}, "end": {"line": 0, "character": 4}}, "newText": m["params"]["newName"]}]}}})
    elif m.get("method") == "exit":
        break
"#;

    #[test]
    fn a_fake_server_gives_diagnostics_and_definitions() {
        let Ok(py) = Command::new("python3").arg("--version").output() else {
            return;
        };
        if !py.status.success() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("mz-lsp-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("fake.py");
        std::fs::write(&script, FAKE).unwrap();
        let (tx, mut rx) = futures_channel::mpsc::unbounded();
        let server = Server {
            command: "python3".into(),
            args: vec![script.display().to_string()],
        };
        let client = Client::start("rust", &server, &dir, tx).unwrap();
        let file = dir.join("a.rs");
        client.did_open(&file, "fn x() {}\n");
        let wait = |rx: &mut futures_channel::mpsc::UnboundedReceiver<Event>| {
            // Generous: a cold Python on a loaded CI runner takes seconds. An answer ends the wait at once.
            for _ in 0..2400 {
                if let Ok(ev) = rx.try_recv() {
                    return Some(ev);
                }
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            None
        };
        // The answer to `initialize` comes first; it is not what this test is about.
        let mut first = wait(&mut rx);
        while matches!(first, Some(Event::Response { request: 1, .. })) {
            first = wait(&mut rx);
        }
        let Some(Event::Diagnostics { diags, .. }) = first else {
            panic!("no diagnostics")
        };
        assert_eq!(diags[0].message, "fake error");
        let id = client.definition(&file, 0, 1);
        let Some(Event::Response {
            request, result, ..
        }) = wait(&mut rx)
        else {
            panic!("no answer")
        };
        assert_eq!(request, id);
        let locations = parse_locations(&result);
        assert_eq!((locations[0].line, locations[0].col), (4, 2));
        // Signature help and rename travel the same way.
        let id = client.signature_help(&file, 0, 3);
        let Some(Event::Response {
            request, result, ..
        }) = wait(&mut rx)
        else {
            panic!("no signature answer")
        };
        assert_eq!(request, id);
        assert_eq!(
            parse_signature_help(&result).unwrap().active.as_deref(),
            Some("b")
        );
        let id = client.rename(&file, 0, 3, "renamed");
        let Some(Event::Response {
            request, result, ..
        }) = wait(&mut rx)
        else {
            panic!("no rename answer")
        };
        assert_eq!(request, id);
        let files = parse_workspace_edit(&result).unwrap();
        assert_eq!(
            apply_edits("fn x() {}\n", &files[0].edits).unwrap(),
            "fn renamed() {}\n"
        );
        drop(client);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Talks to a real rust-analyzer when one is installed (skipped otherwise): completion, signature help, rename.
    #[test]
    fn a_real_rust_analyzer_answers_completion_signature_and_rename() {
        // Not in CI: how long a shared runner takes to index is not something a test can rely on. Run it locally.
        if std::env::var_os("CI").is_some() {
            return;
        }
        // A rustup shim without the component starts but fails: that is "not installed" too.
        if !Command::new("rust-analyzer")
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
        {
            return;
        }
        let dir = std::env::temp_dir().join(format!("mz-ra-test-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(
            dir.join("Cargo.toml"),
            "[package]\nname = \"probe\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        )
        .unwrap();
        let src = "fn add_numbers(first: i32, second: i32) -> i32 {\n    first + second\n}\n\nfn main() {\n    let total = add_numbers(1, 2);\n    let more = add_numbers(3, 4);\n    println!(\"{total} {more}\");\n    let v: Vec<i32> = Vec::new();\n    v.le\n}\n";
        let file = dir.join("src/main.rs");
        std::fs::write(&file, src).unwrap();
        let (tx, mut rx) = futures_channel::mpsc::unbounded();
        let server = Server {
            command: "rust-analyzer".into(),
            args: vec![],
        };
        let client = Client::start("rust", &server, &dir, tx).unwrap();
        client.did_open(&file, src);
        // Wait for an answer to `id`, up to a minute (the first start indexes the standard library).
        let answer = |rx: &mut futures_channel::mpsc::UnboundedReceiver<Event>, id: i64| {
            for _ in 0..2400 {
                while let Ok(ev) = rx.try_recv() {
                    match ev {
                        Event::Response {
                            request, result, ..
                        } if request == id => return Some(result),
                        Event::Exited { .. } => return None,
                        _ => {}
                    }
                }
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            None
        };
        // Signature help just after `add_numbers(1, ` on line 5: the second parameter is active.
        let mut sig = None;
        for _ in 0..40 {
            let id = client.signature_help(&file, 5, 31);
            if let Some(r) = answer(&mut rx, id) {
                sig = parse_signature_help(&r);
                if sig.is_some() {
                    break;
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
        let sig = sig.expect("signature help from rust-analyzer");
        assert!(sig.label.contains("add_numbers"), "{sig:?}");
        assert!(
            sig.active.as_deref().is_some_and(|a| a.contains("second")),
            "{sig:?}"
        );
        // Completion after `v.le`.
        let id = client.completion(&file, 9, 8);
        let items = parse_completions(&answer(&mut rx, id).expect("completion answer"));
        assert!(
            items.iter().any(|c| c.label.starts_with("len")),
            "{items:?}"
        );
        // Rename `total` (line 5, column 8) to `sum`: the definition and the use in the macro.
        let id = client.rename(&file, 5, 9, "sum");
        let edit = parse_workspace_edit(&answer(&mut rx, id).expect("rename answer")).unwrap();
        assert_eq!(edit.len(), 1);
        let renamed = apply_edits(src, &edit[0].edits).unwrap();
        assert!(
            renamed.contains("let sum = add_numbers(1, 2);"),
            "{renamed}"
        );
        assert!(renamed.contains("{sum} {more}"), "{renamed}");
        // The outline, the uses of a function and formatting.
        let id = client.document_symbols(&file);
        let symbols = parse_symbols(&answer(&mut rx, id).expect("symbols answer"));
        assert!(
            symbols
                .iter()
                .any(|s| s.name == "add_numbers" && s.kind == "function"),
            "{symbols:?}"
        );
        let id = client.references(&file, 0, 4);
        let uses = parse_locations(&answer(&mut rx, id).expect("references answer"));
        assert!(uses.len() >= 3, "the definition and two calls: {uses:?}");
        let ugly = "fn   messy( a:i32 ){ let x=a ;}\n";
        client.did_change(&file, 2, ugly);
        let mut edits = Vec::new();
        for _ in 0..20 {
            let id = client.formatting(&file, 4, true);
            if let Some(r) = answer(&mut rx, id) {
                edits = parse_text_edits(&r).unwrap_or_default();
                if !edits.is_empty() {
                    break;
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(300));
        }
        assert!(
            !edits.is_empty(),
            "rustfmt through rust-analyzer gave no edits"
        );
        let formatted = apply_edits(ugly, &edits).unwrap();
        assert!(formatted.starts_with("fn messy(a: i32) {"), "{formatted}");
        drop(client);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_server_is_reported() {
        let (tx, _rx) = futures_channel::mpsc::unbounded();
        let r = Client::start(
            "rust",
            &Server {
                command: "definitely-not-a-server".into(),
                args: vec![],
            },
            Path::new("."),
            tx,
        );
        assert!(r.err().unwrap().starts_with("cannot start"));
    }
}
