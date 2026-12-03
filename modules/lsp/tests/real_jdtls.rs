//! Talks to a real Eclipse JDT language server. Ignored by default: it needs a downloaded server and a JDK.
//!
//! `MZ_JDTLS=/path/to/jdtls/bin/jdtls cargo test -p mahzenterm-lsp --test real_jdtls -- --ignored --nocapture`

use std::time::{Duration, Instant};

use futures_channel::mpsc;
use mahzenterm_lsp::{parse_completions, Client, Event, Server};

#[test]
#[ignore = "needs MZ_JDTLS pointing at a jdtls launcher and a JDK 17 or newer"]
fn the_java_server_completes_a_method_name() {
    let launcher = std::env::var("MZ_JDTLS").expect("set MZ_JDTLS to the jdtls launcher");
    let dir = std::env::temp_dir().join(format!("mz-java-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("Foo.java");
    let source =
        "public class Foo {\n    void f() {\n        String s = \"a\";\n        s.toUp\n    }\n}\n";
    std::fs::write(&file, source).unwrap();
    let data = dir.join("jdtls-data");
    let server = Server {
        command: launcher,
        args: vec!["-data".into(), data.to_string_lossy().into_owned()],
    };
    let (tx, mut rx) = mpsc::unbounded();
    let client = Client::start_logged("java", &server, &dir, tx, Some(&dir.join("jdtls.log")))
        .expect("starts");
    client.did_open(&file, source);
    let started = Instant::now();
    let deadline = started + Duration::from_secs(180);
    let mut asked = 0i64;
    let mut last_ask = None::<Instant>;
    let mut found = Vec::new();
    while Instant::now() < deadline && found.is_empty() {
        // Ask again every few seconds: the first answers can be empty while the project is being set up.
        if last_ask.is_none_or(|t| t.elapsed() >= Duration::from_secs(5)) {
            last_ask = Some(Instant::now());
            asked = client.completion(&file, 3, 14);
        }
        while let Ok(ev) = rx.try_recv() {
            if let Event::Response {
                request, result, ..
            } = ev
            {
                if request == asked {
                    let items = parse_completions(&result);
                    if items.iter().any(|c| c.label.starts_with("toUpperCase")) {
                        found = items;
                    }
                }
            }
        }
        std::thread::sleep(Duration::from_millis(400));
    }
    drop(client);
    let log = std::fs::read_to_string(dir.join("jdtls.log")).unwrap_or_default();
    assert!(
        !found.is_empty(),
        "no toUpperCase in the answers within 180 s; server log:\n{}",
        &log[log.len().saturating_sub(2000)..]
    );
    println!(
        "completion works: {} items, first {:?}",
        found.len(),
        found.first().map(|c| &c.label)
    );
    let _ = std::fs::remove_dir_all(&dir);
}
