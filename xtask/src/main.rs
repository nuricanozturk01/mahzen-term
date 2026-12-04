use std::path::PathBuf;
use std::process::ExitCode;

use xtask::{graph, perf, rules};

fn workspace_root() -> PathBuf {
    // xtask lives at <root>/xtask, independent of the current directory.
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map(PathBuf::from)
        .unwrap_or_default()
}

fn main() -> ExitCode {
    match std::env::args().nth(1).as_deref() {
        Some("check-deps") => match graph::load(&workspace_root()) {
            Ok(g) => {
                let v = rules::check(&g);
                if v.is_empty() {
                    println!("check-deps: ok");
                    ExitCode::SUCCESS
                } else {
                    for x in &v {
                        eprintln!("{} -> {}: {}", x.pkg, x.dep, x.reason);
                    }
                    ExitCode::FAILURE
                }
            }
            Err(e) => {
                eprintln!("xtask: {e:#}");
                ExitCode::FAILURE
            }
        },
        Some("perf") => {
            let args: Vec<String> = std::env::args().skip(2).collect();
            perf::main(&args, &workspace_root())
        }
        _ => {
            eprintln!(
                "usage: cargo run -p xtask -- check-deps | perf [--term NAME] [--bin PATH] [--runs N] [--only a,b] [--real-display]"
            );
            ExitCode::FAILURE
        }
    }
}
