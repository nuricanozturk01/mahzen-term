//! Health: the URLs you list under `[modules.health]`, their status code and recent latency. Requests are made with
//! the user's `curl`, only while the card or panel is open.

use std::time::Duration;

use mahzenterm_core::proc;
use serde::Deserialize;

use mahzenterm_core::command::CommandSpec;
use mahzenterm_core::module::{Capability, Module, ModuleManifest};
use mahzenterm_ui_kit::listpanel::ListRow;
use mahzenterm_ui_kit::{InfoCard, InfoRow, InfoTone};

/// `[modules.health]`.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub urls: Vec<String>,
}

const MAX_URLS: usize = 10;
const HISTORY: usize = 12;

impl Settings {
    /// Only plain web addresses reach `curl`.
    pub fn urls(&self) -> Vec<String> {
        self.urls
            .iter()
            .filter(|u| {
                (u.starts_with("http://") || u.starts_with("https://"))
                    && !u.chars().any(|c| c.is_whitespace() || c.is_control())
            })
            .take(MAX_URLS)
            .cloned()
            .collect()
    }
}

/// One answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Probe {
    /// 0 when nothing answered.
    pub code: u16,
    pub millis: u32,
}

impl Probe {
    pub fn up(self) -> bool {
        (200..400).contains(&self.code)
    }
}

/// `curl -w "%{http_code} %{time_total}"`.
pub fn parse(out: &str) -> Probe {
    let mut f = out.split_whitespace();
    let code = f.next().and_then(|c| c.parse().ok()).unwrap_or(0);
    let secs: f32 = f
        .next()
        .and_then(|c| c.replace(',', ".").parse().ok())
        .unwrap_or(0.0);
    Probe {
        code,
        millis: (secs * 1000.0) as u32,
    }
}

/// Ask one URL. Blocks.
pub fn probe(url: &str) -> Probe {
    let sink = if std::path::Path::new("/dev/null").exists() {
        "/dev/null"
    } else {
        "NUL"
    };
    proc::capture(
        "curl",
        &[
            "-s",
            "-o",
            sink,
            "--max-time",
            "5",
            "-w",
            "%{http_code} %{time_total}",
            "--",
            url,
        ],
        None,
        Duration::from_secs(7),
        256,
    )
    .map_or(Probe { code: 0, millis: 0 }, |r| parse(&r.stdout))
}

/// Recent answers of one URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Service {
    pub url: String,
    pub recent: Vec<Probe>,
}

/// Add new answers; returns the URLs that were up and are down now.
pub fn record(services: &mut Vec<Service>, answers: Vec<(String, Probe)>) -> Vec<String> {
    let mut fell = Vec::new();
    services.retain(|s| answers.iter().any(|a| a.0 == s.url));
    for (url, probe) in answers {
        if let Some(s) = services.iter_mut().find(|s| s.url == url) {
            if s.recent.last().is_some_and(|p| p.up()) && !probe.up() {
                fell.push(url.clone());
            }
            s.recent.push(probe);
            if s.recent.len() > HISTORY {
                s.recent.remove(0);
            }
        } else {
            services.push(Service {
                url,
                recent: vec![probe],
            });
        }
    }
    fell
}

/// Latency bars; a failed answer is `x`.
pub fn spark(recent: &[Probe]) -> String {
    const BARS: [char; 8] = [
        '\u{2581}', '\u{2582}', '\u{2583}', '\u{2584}', '\u{2585}', '\u{2586}', '\u{2587}',
        '\u{2588}',
    ];
    let max = recent.iter().map(|p| p.millis).max().unwrap_or(0).max(1);
    recent
        .iter()
        .map(|p| {
            if p.up() {
                BARS[(p.millis as usize * 7) / max as usize]
            } else {
                'x'
            }
        })
        .collect()
}

fn short(url: &str) -> String {
    url.split_once("://")
        .map_or(url, |(_, r)| r)
        .trim_end_matches('/')
        .chars()
        .take(22)
        .collect()
}

fn latest(s: &Service) -> (String, InfoTone) {
    match s.recent.last() {
        Some(p) if p.up() => (format!("{} \u{b7} {} ms", p.code, p.millis), InfoTone::Good),
        Some(p) if p.code > 0 => (format!("{}", p.code), InfoTone::Bad),
        Some(_) => ("down".into(), InfoTone::Bad),
        None => ("...".into(), InfoTone::Dim),
    }
}

const HOW: &str = "add [modules.health] urls = [\"http://...\"]";

pub fn card(services: &[Service]) -> InfoCard {
    let up = services
        .iter()
        .filter(|s| s.recent.last().is_some_and(|p| p.up()))
        .count();
    InfoCard {
        title: "Health".into(),
        badge: if services.is_empty() {
            String::new()
        } else {
            format!("{up}/{} up", services.len())
        },
        rows: services
            .iter()
            .map(|s| {
                let (value, tone) = latest(s);
                InfoRow::new(short(&s.url), value, tone)
            })
            .collect(),
        empty: HOW.into(),
    }
}

pub fn rows(services: &[Service]) -> Vec<ListRow> {
    services
        .iter()
        .map(|s| {
            let (value, tone) = latest(s);
            ListRow {
                tone,
                cells: vec![
                    (s.url.chars().take(60).collect(), 7),
                    (spark(&s.recent), 3),
                    (value, 2),
                ],
            }
        })
        .collect()
}

/// Command ids of this module.
pub mod id {
    pub const TOGGLE: &str = "health.toggle";
    pub const PANEL: &str = "health.panel";
}

/// Module registration.
pub struct HealthModule;

impl Module for HealthModule {
    fn manifest(&self) -> ModuleManifest {
        ModuleManifest {
            id: "health",
            name: "Health",
            version: env!("CARGO_PKG_VERSION"),
            capabilities: vec![Capability::ProcessSpawn],
        }
    }

    fn commands(&self) -> Vec<CommandSpec> {
        vec![
            CommandSpec::new(id::TOGGLE, "Widgets: Health", "Widgets"),
            CommandSpec::new(id::PANEL, "Health: Services", "Health").key("Ctrl+Alt+Shift+H"),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_web_urls_are_asked() {
        let s = Settings {
            urls: vec![
                "http://a".into(),
                "file:///etc/passwd".into(),
                "-K x".into(),
                "https://b c".into(),
            ],
        };
        assert_eq!(s.urls(), ["http://a"]);
    }

    #[test]
    fn going_down_is_reported_once() {
        let mut v = Vec::new();
        let up = parse("200 0.012");
        assert_eq!(
            up,
            Probe {
                code: 200,
                millis: 12
            }
        );
        assert!(record(&mut v, vec![("u".into(), up)]).is_empty());
        assert_eq!(record(&mut v, vec![("u".into(), parse("000 0"))]), ["u"]);
        assert!(record(&mut v, vec![("u".into(), parse(""))]).is_empty());
        assert_eq!(spark(&v[0].recent), "\u{2588}xx");
        assert_eq!(card(&v).badge, "0/1 up");
    }

    #[test]
    fn module_is_valid() {
        mahzenterm_core::module::validate(&HealthModule).unwrap();
    }
}
