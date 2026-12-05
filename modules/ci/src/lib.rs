//! CI: the GitHub Actions runs of the focused folder's branch. Uses `gh` when installed (private repositories),
//! else the public API through `curl`. Asked only while the card or panel is open.

use std::path::Path;
use std::time::Duration;

use mahzenterm_core::proc::{self, RunError};
use serde_json::Value;

use mahzenterm_core::command::CommandSpec;
use mahzenterm_core::module::{Capability, Module, ModuleManifest};
use mahzenterm_ui_kit::listpanel::ListRow;
use mahzenterm_ui_kit::{InfoCard, InfoRow, InfoTone};

const TIMEOUT: Duration = Duration::from_secs(10);
const MAX_OUTPUT: usize = 4 * 1024 * 1024;

/// One workflow run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    pub id: u64,
    pub name: String,
    /// `success`, `failure`, `in_progress`, ...
    pub state: String,
    pub url: String,
}

impl Run {
    pub fn finished(&self) -> bool {
        !matches!(
            self.state.as_str(),
            "in_progress" | "queued" | "waiting" | "pending" | "requested"
        )
    }

    fn tone(&self) -> InfoTone {
        match self.state.as_str() {
            "success" => InfoTone::Good,
            "failure" | "timed_out" | "startup_failure" => InfoTone::Bad,
            _ if !self.finished() => InfoTone::Accent,
            _ => InfoTone::Dim,
        }
    }
}

/// What was found out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub repo: String,
    pub branch: String,
    pub runs: Vec<Run>,
    /// `gh` answered, so logs can be shown.
    pub logs: bool,
}

/// `owner/name` of a GitHub remote address.
pub fn github_repo(remote: &str) -> Option<String> {
    let r = remote.trim();
    let rest = r
        .strip_prefix("git@github.com:")
        .or_else(|| r.strip_prefix("ssh://git@github.com/"))
        .or_else(|| r.strip_prefix("https://github.com/"))?;
    let rest = rest.trim_end_matches('/').trim_end_matches(".git");
    let ok = |s: &str| {
        !s.is_empty()
            && !s.starts_with('-')
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
    };
    let (owner, name) = rest.split_once('/')?;
    (ok(owner) && ok(name)).then(|| format!("{owner}/{name}"))
}

/// Runs from the API (`workflow_runs`) or from `gh run list --json` (an array).
pub fn parse_runs(json: &str) -> Option<Vec<Run>> {
    let v: Value = serde_json::from_str(json).ok()?;
    let list = v.get("workflow_runs").unwrap_or(&v).as_array()?;
    let text = |r: &Value, keys: &[&str]| {
        keys.iter()
            .find_map(|k| r.get(k).and_then(Value::as_str).filter(|s| !s.is_empty()))
            .map(|s| {
                s.chars()
                    .filter(|c| !c.is_control())
                    .take(200)
                    .collect::<String>()
            })
            .unwrap_or_default()
    };
    Some(
        list.iter()
            .take(10)
            .map(|r| Run {
                id: r
                    .get("databaseId")
                    .or_else(|| r.get("id"))
                    .and_then(Value::as_u64)
                    .unwrap_or(0),
                name: text(r, &["workflowName", "name"]),
                state: text(r, &["conclusion", "status"]),
                url: text(r, &["html_url", "url"]),
            })
            .collect(),
    )
}

fn run(program: &str, args: &[&str], dir: &Path) -> Result<String, String> {
    match proc::capture(program, args, Some(dir), TIMEOUT, MAX_OUTPUT) {
        Ok(r) if r.success => Ok(r.stdout),
        Ok(r) => Err(r
            .stderr
            .lines()
            .next()
            .unwrap_or("failed")
            .chars()
            .take(80)
            .collect()),
        Err(RunError::NotFound) => Err(format!("{program} not found")),
        Err(RunError::Timeout) => Err(format!("{program} did not answer")),
        Err(RunError::Spawn(m)) => Err(m),
    }
}

/// Look up the runs for the repository in `dir`. Blocks.
pub fn fetch(dir: &Path) -> Result<Report, String> {
    let remote = run("git", &["remote", "get-url", "origin"], dir)
        .map_err(|_| "no git remote here".to_owned())?;
    let repo = github_repo(&remote).ok_or_else(|| "origin is not on GitHub".to_owned())?;
    let branch = run("git", &["rev-parse", "--abbrev-ref", "HEAD"], dir)?
        .trim()
        .to_owned();
    if branch.starts_with('-')
        || !branch
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./".contains(c))
    {
        return Err("unusual branch name".into());
    }
    let gh = run(
        "gh",
        &[
            "run",
            "list",
            "--repo",
            &repo,
            "--branch",
            &branch,
            "--limit",
            "10",
            "--json",
            "databaseId,workflowName,status,conclusion,url",
        ],
        dir,
    );
    let (json, logs) = match gh {
        Ok(j) => (j, true),
        Err(_) => {
            let url = format!(
                "https://api.github.com/repos/{repo}/actions/runs?per_page=10&branch={}",
                branch.replace('/', "%2F")
            );
            (
                run(
                    "curl",
                    &[
                        "-sf",
                        "--max-time",
                        "8",
                        "-H",
                        "User-Agent: mahzenterm",
                        "--",
                        &url,
                    ],
                    dir,
                )
                .map_err(|_| {
                    "GitHub did not answer (private repository? install gh and sign in)".to_owned()
                })?,
                false,
            )
        }
    };
    let runs = parse_runs(&json).ok_or_else(|| "unexpected answer from GitHub".to_owned())?;
    Ok(Report {
        repo,
        branch,
        runs,
        logs,
    })
}

/// Runs that were still going in `old` and are over in `new`.
pub fn newly_finished<'a>(old: &Report, new: &'a Report) -> Vec<&'a Run> {
    new.runs
        .iter()
        .filter(|r| r.finished() && old.runs.iter().any(|o| o.id == r.id && !o.finished()))
        .collect()
}

pub fn card(result: &Result<Report, String>) -> InfoCard {
    let mut card = InfoCard {
        title: "CI".into(),
        empty: "no runs for this branch".into(),
        ..InfoCard::default()
    };
    match result {
        Ok(r) => {
            card.badge = r.branch.chars().take(18).collect();
            card.rows = r
                .runs
                .iter()
                .take(8)
                .map(|x| {
                    InfoRow::new(
                        x.name.chars().take(18).collect::<String>(),
                        x.state.replace('_', " "),
                        x.tone(),
                    )
                })
                .collect();
        }
        Err(e) => {
            card.badge = "unavailable".into();
            card.empty = e.clone();
        }
    }
    card
}

pub fn rows(report: &Report) -> Vec<ListRow> {
    report
        .runs
        .iter()
        .map(|x| ListRow {
            tone: x.tone(),
            cells: vec![
                (x.name.clone(), 6),
                (x.state.replace('_', " "), 3),
                (format!("#{}", x.id), 3),
            ],
        })
        .collect()
}

/// Command ids of this module.
pub mod id {
    pub const TOGGLE: &str = "ci.toggle";
    pub const PANEL: &str = "ci.panel";
}

/// Module registration.
pub struct CIModule;

impl Module for CIModule {
    fn manifest(&self) -> ModuleManifest {
        ModuleManifest {
            id: "ci",
            name: "CI",
            version: env!("CARGO_PKG_VERSION"),
            capabilities: vec![Capability::ProcessSpawn],
        }
    }

    fn commands(&self) -> Vec<CommandSpec> {
        vec![
            CommandSpec::new(id::TOGGLE, "Widgets: CI", "Widgets"),
            CommandSpec::new(id::PANEL, "CI: Runs of This Branch", "CI").key("Ctrl+Alt+C"),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remotes_name_their_repository() {
        for r in [
            "git@github.com:a/b.git",
            "https://github.com/a/b",
            "ssh://git@github.com/a/b.git\n",
        ] {
            assert_eq!(github_repo(r).as_deref(), Some("a/b"), "{r}");
        }
        for r in [
            "https://gitlab.com/a/b",
            "git@github.com:a",
            "git@github.com:a/b/c",
            "git@github.com:-x/y",
        ] {
            assert_eq!(github_repo(r), None, "{r}");
        }
    }

    #[test]
    fn both_answers_are_read_and_finishing_is_noticed() {
        let api = r#"{"workflow_runs":[{"id":5,"name":"CI","status":"in_progress","conclusion":null,"html_url":"https://g/5"}]}"#;
        let gh = r#"[{"databaseId":5,"workflowName":"CI","status":"completed","conclusion":"failure","url":"https://g/5"}]"#;
        let rep = |j| Report {
            repo: "a/b".into(),
            branch: "main".into(),
            runs: parse_runs(j).unwrap(),
            logs: false,
        };
        let (old, new) = (rep(api), rep(gh));
        assert!(!old.runs[0].finished());
        assert_eq!(newly_finished(&old, &new)[0].state, "failure");
        assert_eq!(card(&Ok(new)).rows[0].tone, InfoTone::Bad);
    }

    #[test]
    fn module_is_valid() {
        mahzenterm_core::module::validate(&CIModule).unwrap();
    }
}
