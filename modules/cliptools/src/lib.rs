//! Clipboard tools: recognise a JWT, JSON, base64, a timestamp or a URL-encoded string and decode it on this
//! machine. Nothing is sent anywhere, and nothing is kept.

use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD};
use base64::Engine as _;
use serde_json::Value;

use mahzenterm_core::command::CommandSpec;
use mahzenterm_core::module::{Capability, Module, ModuleManifest};
use mahzenterm_ui_kit::listpanel::ListRow;
use mahzenterm_ui_kit::{InfoCard, InfoRow, InfoTone};

const MAX_INPUT: usize = 64 * 1024;

/// What the text turned out to be.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Decoded {
    pub kind: &'static str,
    /// `(label, value)` lines to show.
    pub fields: Vec<(String, String)>,
    /// What "copy" puts on the clipboard.
    pub result: String,
}

fn b64(s: &str) -> Option<String> {
    [&STANDARD, &URL_SAFE, &STANDARD_NO_PAD, &URL_SAFE_NO_PAD]
        .iter()
        .find_map(|e| e.decode(s).ok())
        .and_then(|b| String::from_utf8(b).ok())
        .filter(|t| !t.is_empty() && t.chars().all(|c| !c.is_control() || c.is_whitespace()))
}

/// `YYYY-MM-DD HH:MM:SS UTC` of a Unix time.
pub fn utc(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let t = secs.rem_euclid(86_400);
    // Howard Hinnant's civil-from-days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02} UTC",
        t / 3600,
        t % 3600 / 60,
        t % 60
    )
}

fn relative(then: i64, now: i64) -> String {
    let d = (then - now).abs();
    let size = match d {
        0..=119 => format!("{d} s"),
        120..=7199 => format!("{} min", d / 60),
        7200..=172_799 => format!("{} h", d / 3600),
        _ => format!("{} days", d / 86_400),
    };
    if then < now {
        format!("{size} ago")
    } else {
        format!("in {size}")
    }
}

fn jwt(s: &str, now: i64) -> Option<Decoded> {
    let parts: Vec<&str> = s.split('.').collect();
    if parts.len() != 3 {
        return None;
    }
    let json = |p: &str| serde_json::from_str::<Value>(&b64(p)?).ok();
    let (header, claims) = (json(parts[0])?, json(parts[1])?);
    let mut fields = Vec::new();
    if let Some(exp) = claims.get("exp").and_then(Value::as_i64) {
        let state = if exp < now { "EXPIRED" } else { "valid" };
        fields.push((
            "expires".to_owned(),
            format!("{state}, {}", relative(exp, now)),
        ));
    }
    if let Some(a) = header.get("alg").and_then(Value::as_str) {
        fields.push(("alg".into(), a.to_owned()));
    }
    for (k, v) in claims.as_object()? {
        let text = match (k.as_str(), v.as_i64()) {
            ("exp" | "iat" | "nbf", Some(n)) => utc(n),
            _ => v.as_str().map_or_else(|| v.to_string(), str::to_owned),
        };
        fields.push((k.clone(), text));
    }
    Some(Decoded {
        kind: "JWT",
        fields,
        result: serde_json::to_string_pretty(&claims).ok()?,
    })
}

fn lines_of(s: &str) -> Vec<(String, String)> {
    s.lines()
        .take(40)
        .enumerate()
        .map(|(i, l)| ((i + 1).to_string(), l.to_owned()))
        .collect()
}

fn percent(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    let mut changed = false;
    while i < b.len() {
        let hex = (b[i] == b'%')
            .then(|| s.get(i + 1..i + 3))
            .flatten()
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        if let Some(v) = hex {
            out.push(v);
            changed = true;
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    changed.then(|| String::from_utf8(out).ok()).flatten()
}

/// Recognise and decode `text`.
pub fn decode(text: &str, now: i64) -> Option<Decoded> {
    let s = text.trim();
    if s.is_empty() || s.len() > MAX_INPUT {
        return None;
    }
    let bare = s.strip_prefix("Bearer ").unwrap_or(s);
    if let Some(d) = jwt(bare, now) {
        return Some(d);
    }
    if s.starts_with(['{', '[']) {
        let v: Value = serde_json::from_str(s).ok()?;
        let pretty = serde_json::to_string_pretty(&v).ok()?;
        return Some(Decoded {
            kind: "JSON",
            fields: lines_of(&pretty),
            result: pretty,
        });
    }
    if matches!(s.len(), 10 | 13) && s.bytes().all(|b| b.is_ascii_digit()) {
        let mut n: i64 = s.parse().ok()?;
        if s.len() == 13 {
            n /= 1000;
        }
        return Some(Decoded {
            kind: "Timestamp",
            fields: vec![("UTC".into(), utc(n)), ("when".into(), relative(n, now))],
            result: utc(n),
        });
    }
    if let Some(p) = percent(s) {
        return Some(Decoded {
            kind: "URL encoded",
            fields: lines_of(&p),
            result: p,
        });
    }
    if s.len() >= 8 && !s.contains(char::is_whitespace) {
        if let Some(t) = b64(s) {
            return Some(Decoded {
                kind: "Base64",
                fields: lines_of(&t),
                result: t,
            });
        }
    }
    None
}

pub fn card(d: Option<&Decoded>) -> InfoCard {
    InfoCard {
        title: "Clipboard".into(),
        badge: d.map_or_else(String::new, |d| d.kind.to_owned()),
        rows: d.map_or_else(Vec::new, |d| {
            d.fields
                .iter()
                .take(mahzenterm_ui_kit::infocard::MAX_ROWS)
                .map(|(k, v)| {
                    let tone = if v.starts_with("EXPIRED") {
                        InfoTone::Bad
                    } else {
                        InfoTone::Normal
                    };
                    InfoRow::new(
                        k.chars().take(10).collect::<String>(),
                        v.chars().take(26).collect::<String>(),
                        tone,
                    )
                })
                .collect()
        }),
        empty: "copy a JWT, JSON, base64 or time".into(),
    }
}

pub fn rows(d: Option<&Decoded>) -> Vec<ListRow> {
    d.map_or_else(Vec::new, |d| {
        d.fields
            .iter()
            .map(|(k, v)| ListRow {
                tone: if v.starts_with("EXPIRED") {
                    InfoTone::Bad
                } else {
                    InfoTone::Accent
                },
                cells: vec![(k.clone(), 2), (v.chars().take(80).collect(), 9)],
            })
            .collect()
    })
}

/// Command ids of this module.
pub mod id {
    pub const TOGGLE: &str = "cliptools.toggle";
    pub const PANEL: &str = "cliptools.panel";
}

/// Module registration.
pub struct ClipboardModule;

impl Module for ClipboardModule {
    fn manifest(&self) -> ModuleManifest {
        ModuleManifest {
            id: "cliptools",
            name: "Clipboard",
            version: env!("CARGO_PKG_VERSION"),
            capabilities: vec![Capability::ProcessSpawn],
        }
    }

    fn commands(&self) -> Vec<CommandSpec> {
        vec![
            CommandSpec::new(id::TOGGLE, "Widgets: Clipboard", "Widgets"),
            CommandSpec::new(id::PANEL, "Clipboard: Decode", "Clipboard").key("Ctrl+Alt+V"),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_jwt_says_whether_it_expired() {
        let part = |s: &str| URL_SAFE_NO_PAD.encode(s);
        let token = format!(
            "{}.{}.sig",
            part(r#"{"alg":"HS256"}"#),
            part(r#"{"sub":"ada","exp":1000}"#)
        );
        let d = decode(&format!("Bearer {token}"), 5000).unwrap();
        assert_eq!(d.kind, "JWT");
        assert_eq!(d.fields[0].1, "EXPIRED, 66 min ago");
        assert!(d.result.contains("ada") && !d.result.contains("sig"));
    }

    #[test]
    fn other_kinds_are_recognised() {
        assert_eq!(decode("{\"a\":1}", 0).unwrap().result, "{\n  \"a\": 1\n}");
        assert_eq!(
            decode("1700000000", 0).unwrap().result,
            "2023-11-14 22:13:20 UTC"
        );
        assert_eq!(decode("a%20b", 0).unwrap().result, "a b");
        assert_eq!(decode("aGVsbG8gd29ybGQ=", 0).unwrap().result, "hello world");
        assert!(decode("just some words", 0).is_none());
    }

    #[test]
    fn module_is_valid() {
        mahzenterm_core::module::validate(&ClipboardModule).unwrap();
    }
}
