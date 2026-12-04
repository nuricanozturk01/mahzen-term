//! The tab bar and status bar: both are rows of widgets chosen by the user's config.

use std::collections::{BTreeMap, VecDeque};
use std::fmt::Write as _;
use std::sync::OnceLock;

use iced::widget::image;
use iced::widget::{button, column, container, mouse_area, pin, row, stack, text, Space};
use iced::{border, mouse, window, Alignment, Background, Border, Color, Element, Length, Padding};
use mahzenterm_core::bars::{StatusbarConfig, TabbarConfig, WidgetDef, WidgetKind, WidgetStyle};
use mahzenterm_core::config::Config;
use mahzenterm_ui_kit::fonts;
use mahzenterm_ui_kit::Tokens;

use super::{truncate, Message, PaneRuntime, Shell, STATUS_H, TAB_BAR_H};
use crate::chrome;

/// Height of a tab, sitting on the bottom edge of the bar.
const TAB_H: f32 = 33.0;
/// Text size in bars.
const BAR_TEXT: f32 = 12.0;

/// `content` in a box `chars` monospace characters wide, aligned to the right edge.
fn fixed_width<'a>(content: impl Into<Element<'a, Message>>, chars: usize) -> Element<'a, Message> {
    container(content)
        .width(Length::Fixed(
            fonts::ADVANCE_EM * BAR_TEXT * chars as f32 + 1.0,
        ))
        .align_x(Alignment::End)
        .into()
}
/// Thickness of the invisible window-resize border.
const EDGE: f32 = 4.0;
const CORNER: f32 = 12.0;
const NOWRAP: iced::widget::text::Wrapping = iced::widget::text::Wrapping::None;

/// Bar layout and widget definitions taken from the config.
pub(super) struct Bars {
    pub tabbar: TabbarConfig,
    pub statusbar: StatusbarConfig,
    pub widgets: BTreeMap<String, WidgetDef>,
    /// The tab bar doubles as the window's title bar.
    pub custom_titlebar: bool,
    /// The terminal avoids the floating cards (`[window] fit_terminal_around_widgets`).
    pub fit_terminal: bool,
}

/// With reduced motion, scrolling text stands still, cut to the same width.
fn still_if_reduced(
    mut widgets: BTreeMap<String, WidgetDef>,
    reduced: bool,
) -> BTreeMap<String, WidgetDef> {
    if reduced {
        for def in widgets.values_mut().filter(|d| d.marquee) {
            def.marquee = false;
            def.width.get_or_insert(crate::feed::DEFAULT_MARQUEE_COLS);
        }
    }
    widgets
}

impl Bars {
    pub fn from_config(c: &Config) -> Self {
        Self {
            tabbar: c.tabbar.clone(),
            statusbar: c.statusbar.clone(),
            widgets: still_if_reduced(c.widgets.clone(), c.appearance.reduced_motion),
            custom_titlebar: c.window.custom_titlebar,
            fit_terminal: c.window.fit_terminal_around_widgets,
        }
    }

    /// Whether a visible bar shows a widget of this kind (so its data source must run).
    pub fn uses(&self, kind: WidgetKind) -> bool {
        let sb = &self.statusbar;
        let mut ids: Vec<&String> = self.tabbar.left.iter().chain(&self.tabbar.right).collect();
        if sb.visible {
            ids.extend(sb.left.iter().chain(&sb.center).chain(&sb.right));
        }
        ids.into_iter()
            .any(|id| self.def(id).is_some_and(|d| d.kind == kind))
    }

    /// The definition behind `id`: a user definition, else the built-in of that name.
    fn def(&self, id: &str) -> Option<WidgetDef> {
        self.widgets
            .get(id)
            .cloned()
            .or_else(|| WidgetKind::builtin(id).map(WidgetDef::of))
    }
}

fn human_bytes(b: u64) -> String {
    const GIB: f64 = 1_073_741_824.0;
    const MIB: f64 = 1_048_576.0;
    let v = b as f64;
    if v >= GIB {
        format!("{:.1} GB", v / GIB)
    } else {
        format!("{:.0} MB", v / MIB)
    }
}

fn human_uptime(secs: u64) -> String {
    let (d, h, m) = (secs / 86_400, secs / 3600 % 24, secs / 60 % 60);
    if d > 0 {
        format!("{d}d {h}h")
    } else if h > 0 {
        format!("{h}h {m}m")
    } else {
        format!("{m}m")
    }
}

/// Format a time with a user-supplied `strftime` pattern; a bad pattern shows a hint instead of failing.
fn clock_text(pattern: &str) -> String {
    let mut out = String::new();
    if write!(out, "{}", chrono::Local::now().format(pattern)).is_err() {
        return "bad clock format".into();
    }
    out
}

/// A small horizontal gauge, `pct` in 0..=100.
fn gauge<'a>(pct: f32, fill: Color, t: Tokens) -> Element<'a, Message> {
    const W: f32 = 40.0;
    let pct = pct.clamp(0.0, 100.0);
    let filled = if pct < 0.5 {
        0.0
    } else {
        (W * pct / 100.0).max(2.0)
    };
    container(
        container(Space::new())
            .width(Length::Fixed(filled))
            .height(Length::Fixed(4.0))
            .style(move |_| container::Style {
                background: Some(Background::Color(fill)),
                border: Border::default().rounded(2.0),
                ..container::Style::default()
            }),
    )
    .width(Length::Fixed(W))
    .height(Length::Fixed(4.0))
    .style(move |_| container::Style {
        background: Some(Background::Color(t.surface_hi)),
        border: Border::default().rounded(2.0),
        ..container::Style::default()
    })
    .into()
}

/// Side of the title bar logo, in logical pixels.
const BRAND_ICON: f32 = 24.0;

/// The application icon for the title bar. Made once: a new handle every frame would repaint it every frame.
fn brand_icon() -> image::Handle {
    static ICON: OnceLock<image::Handle> = OnceLock::new();
    ICON.get_or_init(|| {
        // Twice the drawn size, so it stays sharp on dense screens; averaged here because the renderer's
        // bilinear filter alone would alias when shrinking the 128 px original this far.
        let side = 2 * BRAND_ICON as u32;
        let pixels = shrink(crate::ICON_RGBA, crate::ICON_SIZE, side);
        image::Handle::from_rgba(side, side, pixels)
    })
    .clone()
}

/// Area-average a square RGBA picture from `from` to `to` pixels a side, weighting colour by alpha.
fn shrink(rgba: &[u8], from: u32, to: u32) -> Vec<u8> {
    let (from, to) = (from as usize, to as usize);
    let mut out = Vec::with_capacity(to * to * 4);
    for y in 0..to {
        for x in 0..to {
            let (mut sum, mut alpha, mut count) = ([0u32; 3], 0u32, 0u32);
            for sy in y * from / to..((y + 1) * from).div_ceil(to) {
                for sx in x * from / to..((x + 1) * from).div_ceil(to) {
                    let p = &rgba[(sy * from + sx) * 4..][..4];
                    let a = u32::from(p[3]);
                    for (s, c) in sum.iter_mut().zip(p) {
                        *s += u32::from(*c) * a;
                    }
                    alpha += a;
                    count += 1;
                }
            }
            out.extend(sum.map(|s| s.checked_div(alpha).unwrap_or(0) as u8));
            out.push((alpha / count.max(1)) as u8);
        }
    }
    out
}

/// Text that scrolls sideways through a window of `cols` characters when it is longer than that.
fn marquee<'a>(
    txt: &str,
    cols: usize,
    color: Color,
    elapsed: f32,
    speed: f32,
) -> Element<'a, Message> {
    let adv = fonts::ADVANCE_EM * BAR_TEXT;
    let width = cols as f32 * adv;
    let n = txt.chars().count();
    if n <= cols {
        return container(
            text(txt.to_owned())
                .size(BAR_TEXT)
                .wrapping(NOWRAP)
                .color(color),
        )
        .width(Length::Fixed(width))
        .into();
    }
    const GAP: usize = 5;
    let cycle = (n + GAP) as f32 * adv;
    // Whole columns only: the text then changes `speed` times a second, which is all the redraws it needs.
    let offset = ((elapsed * speed).floor() * adv) % cycle;
    let gap = " ".repeat(GAP);
    let doubled = format!("{txt}{gap}{txt}{gap}");
    container(pin(text(doubled).size(BAR_TEXT).wrapping(NOWRAP).color(color)).x(-offset))
        .width(Length::Fixed(width))
        .height(Length::Fixed(BAR_TEXT * 1.3))
        .clip(true)
        .into()
}

impl Shell {
    fn token(&self, name: &str) -> Color {
        let t = self.tokens;
        match name {
            "accent" => t.accent,
            "text_dim" => t.text_dim,
            "ok" => t.ok,
            "warn" => t.warn,
            "danger" => t.danger,
            _ => t.text,
        }
    }

    /// Prefix a value with the widget's icon and label.
    fn compose<'a>(
        &self,
        def: &WidgetDef,
        default_label: &str,
        value: Element<'a, Message>,
    ) -> Element<'a, Message> {
        let t = self.tokens;
        let mut r = row![].spacing(7).align_y(Alignment::Center);
        if let Some(icon) = &def.icon {
            r = r.push(text(icon.clone()).size(BAR_TEXT + 1.0).color(t.accent));
        }
        let label = def
            .label
            .clone()
            .unwrap_or_else(|| default_label.to_owned());
        if !label.is_empty() {
            r = r.push(
                text(label)
                    .size(10)
                    .font(fonts::MONO_BOLD)
                    .color(t.text_dim),
            );
        }
        r.push(value).into()
    }

    /// Plain text of a widget, optionally fixed-width or scrolling.
    fn text_area<'a>(&self, txt: &str, def: &WidgetDef, color: Color) -> Element<'a, Message> {
        if def.marquee {
            let cols = usize::from(def.width.unwrap_or(crate::feed::DEFAULT_MARQUEE_COLS));
            let elapsed = self.started.elapsed().as_secs_f32();
            return marquee(
                txt,
                cols,
                color,
                elapsed,
                def.speed.unwrap_or(crate::feed::DEFAULT_MARQUEE_SPEED),
            );
        }
        let shown = def
            .width
            .map_or_else(|| txt.to_owned(), |w| truncate(txt, usize::from(w)));
        let t = text(shown).size(BAR_TEXT).wrapping(NOWRAP).color(color);
        match def.width {
            Some(w) => container(t)
                .width(Length::Fixed(f32::from(w) * fonts::ADVANCE_EM * BAR_TEXT))
                .into(),
            None => t.into(),
        }
    }

    fn meter<'a>(
        &self,
        def: &WidgetDef,
        label: &str,
        pct: f32,
        shown: String,
    ) -> Element<'a, Message> {
        let t = self.tokens;
        let color = def.color.as_deref().map(|c| self.token(c));
        let tone = color.unwrap_or(if pct >= 90.0 {
            t.danger
        } else if pct >= 70.0 {
            t.warn
        } else {
            t.accent
        });
        // The value sits in a box as wide as its longest form, right-aligned, so a change from "9%" to "10%" or
        // "999 MB" to "1.2 GB" does not push the widgets beside it.
        let widest = match (label, def.style) {
            ("CPU", _) => 4,
            ("MEM", WidgetStyle::Text | WidgetStyle::Chip) => 19,
            ("MEM", _) => 8,
            _ => shown.chars().count(),
        };
        let value = fixed_width(
            text(shown)
                .size(BAR_TEXT)
                .wrapping(NOWRAP)
                .color(color.unwrap_or(t.text)),
            widest,
        );
        if def.style == WidgetStyle::Graph {
            let samples = match label {
                "CPU" => &self.history.cpu,
                _ => &self.history.mem,
            };
            let graph = text(sparkline(samples))
                .size(BAR_TEXT)
                .wrapping(NOWRAP)
                .color(tone);
            let inner = row![graph, value].spacing(7).align_y(Alignment::Center);
            return self.compose(def, label, inner.into());
        }
        let inner: Element<'a, Message> =
            if matches!(def.style, WidgetStyle::Text | WidgetStyle::Chip) {
                value
            } else {
                row![gauge(pct, tone, t), value]
                    .spacing(7)
                    .align_y(Alignment::Center)
                    .into()
            };
        self.compose(def, label, inner)
    }

    fn brand<'a>(&self) -> Element<'a, Message> {
        let t = self.tokens;
        let logo = image(brand_icon())
            .width(Length::Fixed(BRAND_ICON))
            .height(Length::Fixed(BRAND_ICON));
        row![
            logo,
            text(chrome::spaced("MAHZENTERM"))
                .size(10)
                .font(fonts::MONO_BOLD)
                .color(t.text_dim)
        ]
        .spacing(10)
        .align_y(Alignment::Center)
        .into()
    }

    fn controls<'a>(&self) -> Option<Element<'a, Message>> {
        if !self.bars.custom_titlebar {
            return None;
        }
        let t = self.tokens;
        let shape = move |w: f32, h: f32, border_w: f32| -> Element<'a, Message> {
            container(Space::new())
                .width(Length::Fixed(w))
                .height(Length::Fixed(h))
                .style(move |_| container::Style {
                    background: (border_w == 0.0).then_some(Background::Color(t.text_dim)),
                    border: Border {
                        color: t.text_dim,
                        width: border_w,
                        radius: 1.5.into(),
                    },
                    ..container::Style::default()
                })
                .into()
        };
        let ctl =
            move |icon: Element<'a, Message>, msg: Message, danger: bool| -> Element<'a, Message> {
                button(
                    container(icon)
                        .width(Length::Fixed(40.0))
                        .height(Length::Fixed(28.0))
                        .align_x(Alignment::Center)
                        .align_y(Alignment::Center),
                )
                .padding(0)
                .on_press(msg)
                .style(move |_, status| {
                    let hot = matches!(status, button::Status::Hovered | button::Status::Pressed);
                    button::Style {
                        background: hot.then_some(Background::Color(if danger {
                            t.danger
                        } else {
                            t.surface_hi
                        })),
                        text_color: if hot && danger { t.bg } else { t.text_dim },
                        border: Border::default().rounded(6.0),
                        ..button::Style::default()
                    }
                })
                .into()
            };
        Some(
            row![
                ctl(shape(10.0, 1.0, 0.0), Message::Minimize, false),
                ctl(shape(10.0, 10.0, 1.0), Message::ToggleMaximize, false),
                ctl(text("×").size(17).into(), Message::CloseWindow, true),
            ]
            .spacing(2)
            .align_y(Alignment::Center)
            .into(),
        )
    }

    /// One widget by id; `None` when it has nothing to show right now (or the id is unknown).
    pub(super) fn widget<'a>(&'a self, id: &str) -> Option<Element<'a, Message>> {
        let def = self.bars.def(id)?;
        let t = self.tokens;
        let tab = self.window.active_tab();
        let tint = def.color.as_deref().map(|c| self.token(c));
        let body: Element<'a, Message> = match def.kind {
            WidgetKind::Brand => self.brand(),
            WidgetKind::Status => {
                let rt = self.focused_runtime()?;
                let alive = rt.session().is_some_and(|s| !s.exited());
                row![
                    chrome::dot(if alive { t.ok } else { t.danger }),
                    text(truncate(rt.display_title(), 40))
                        .size(BAR_TEXT)
                        .wrapping(NOWRAP)
                        .color(tint.unwrap_or(t.text))
                ]
                .spacing(8)
                .align_y(Alignment::Center)
                .into()
            }
            WidgetKind::Pane => {
                let panes = tab.pane_ids();
                if panes.len() < 2 {
                    return None;
                }
                let at = panes
                    .iter()
                    .position(|p| *p == tab.focus)
                    .map_or(1, |i| i + 1);
                chrome::tag(format!("PANE {at}/{}", panes.len()), t, false)
            }
            WidgetKind::Tab => {
                let n = self.window.tabs.len();
                if n < 2 {
                    return None;
                }
                let at = self
                    .window
                    .tabs
                    .iter()
                    .position(|x| x.id == tab.id)
                    .map_or(1, |i| i + 1);
                chrome::tag(format!("TAB {at}/{n}"), t, false)
            }
            WidgetKind::Zoom => {
                tab.zoomed?;
                chrome::tag("ZOOM", t, true)
            }
            WidgetKind::Exit => {
                let code = self
                    .focused_runtime()
                    .and_then(PaneRuntime::session)
                    .and_then(mahzenterm_term::Session::last_exit)
                    .filter(|c| *c != 0)?;
                container(
                    text(format!("EXIT {code}"))
                        .size(10)
                        .font(fonts::MONO_BOLD)
                        .color(tint.unwrap_or(t.bg)),
                )
                .padding(Padding::from([1.0, 6.0]))
                .style(move |_| container::Style {
                    background: Some(Background::Color(t.danger)),
                    border: Border::default().rounded(3.0),
                    ..container::Style::default()
                })
                .into()
            }
            WidgetKind::Problem => problem_chip(truncate(self.problem.as_ref()?, 80), t),
            WidgetKind::Cpu => {
                let pct = self.stats.cpu;
                self.meter(&def, "CPU", pct, format!("{pct:>3.0}%"))
            }
            WidgetKind::Memory => {
                let pct = self.stats.mem_percent();
                let shown = if matches!(def.style, WidgetStyle::Text | WidgetStyle::Chip) {
                    format!(
                        "{} / {}",
                        human_bytes(self.stats.mem_used),
                        human_bytes(self.stats.mem_total)
                    )
                } else {
                    human_bytes(self.stats.mem_used)
                };
                self.meter(&def, "MEM", pct, shown)
            }
            WidgetKind::App => {
                let v = fixed_width(
                    text(format!(
                        "{}  {:.0}%",
                        human_bytes(self.stats.app_mem),
                        self.stats.app_cpu
                    ))
                    .size(BAR_TEXT)
                    .wrapping(NOWRAP)
                    .color(tint.unwrap_or(t.text)),
                    14,
                );
                self.compose(&def, "APP", v)
            }
            WidgetKind::Load => {
                let v = fixed_width(
                    text(format!("{:.2}", self.stats.load))
                        .size(BAR_TEXT)
                        .wrapping(NOWRAP)
                        .color(tint.unwrap_or(t.text)),
                    5,
                );
                self.compose(&def, "LOAD", v)
            }
            WidgetKind::Uptime => {
                let v = fixed_width(
                    text(human_uptime(self.stats.uptime_secs))
                        .size(BAR_TEXT)
                        .wrapping(NOWRAP)
                        .color(tint.unwrap_or(t.text)),
                    9,
                );
                self.compose(&def, "UP", v)
            }
            WidgetKind::Clock => {
                let pattern = def.format.as_deref().unwrap_or("%H:%M");
                let v = text(clock_text(pattern))
                    .size(BAR_TEXT)
                    .wrapping(NOWRAP)
                    .color(tint.unwrap_or(t.text));
                self.compose(&def, "", v.into())
            }
            WidgetKind::Theme => row![
                chrome::dot(t.accent),
                text(self.theme.name.clone())
                    .size(BAR_TEXT)
                    .wrapping(NOWRAP)
                    .color(tint.unwrap_or(t.text))
            ]
            .spacing(8)
            .align_y(Alignment::Center)
            .into(),
            WidgetKind::Profile => {
                let p = self.active_profile_ref()?;
                row![
                    chrome::dot(t.warn),
                    text(truncate(&p.name, 24))
                        .size(BAR_TEXT)
                        .wrapping(NOWRAP)
                        .color(tint.unwrap_or(t.text))
                ]
                .spacing(8)
                .align_y(Alignment::Center)
                .into()
            }
            WidgetKind::Kube => {
                let (label, prod) = self.kube_label()?;
                let color = if prod {
                    t.danger
                } else {
                    tint.unwrap_or(t.text)
                };
                let mut r = row![
                    chrome::dot(if prod { t.danger } else { t.accent }),
                    text(truncate(&label, 36))
                        .size(BAR_TEXT)
                        .wrapping(NOWRAP)
                        .color(color)
                ]
                .spacing(8)
                .align_y(Alignment::Center);
                if prod {
                    r = r.push(chrome::tag("PROD", t, true));
                }
                r.into()
            }
            WidgetKind::Tokens => {
                let (c, x) = (&self.usage_snap.claude, &self.usage_snap.codex);
                let total = c.today.billable() + x.today.billable();
                let live = c.per_min + x.per_min > 0.0;
                let r = row![
                    chrome::dot(if live { t.ok } else { t.text_dim }),
                    text(mahzenterm_ai_usage::fmt_tokens(total))
                        .size(BAR_TEXT)
                        .wrapping(NOWRAP)
                        .color(tint.unwrap_or(t.text)),
                ]
                .spacing(8)
                .align_y(Alignment::Center);
                self.compose(&def, "TOKENS", r.into())
            }
            WidgetKind::Ai => {
                let sum = mahzenterm_ai_sessions::summarize(&self.sessions);
                if self.sessions.is_empty() {
                    return None;
                }
                let (label, color) = if sum.waiting > 0 {
                    (format!("{} need you", sum.waiting), t.warn)
                } else {
                    (
                        format!("{} busy \u{b7} {} idle", sum.busy, sum.idle),
                        tint.unwrap_or(t.text),
                    )
                };
                let r = row![
                    chrome::dot(if sum.waiting > 0 {
                        t.warn
                    } else if sum.busy > 0 {
                        t.accent
                    } else {
                        t.ok
                    }),
                    text(label).size(BAR_TEXT).wrapping(NOWRAP).color(color),
                ]
                .spacing(8)
                .align_y(Alignment::Center);
                self.compose(&def, "AI", r.into())
            }
            WidgetKind::Slogan => text(mahzenterm_core::SLOGAN)
                .size(BAR_TEXT)
                .wrapping(NOWRAP)
                .color(tint.unwrap_or(t.text_dim))
                .into(),
            WidgetKind::Spacer => Space::new().width(Length::Fixed(16.0)).into(),
            WidgetKind::Separator => container(Space::new())
                .width(Length::Fixed(1.0))
                .height(Length::Fixed(14.0))
                .style(move |_| container::background(t.border))
                .into(),
            WidgetKind::Controls => self.controls()?,
            WidgetKind::Text => {
                let v = self.text_area(
                    def.text.as_deref().unwrap_or(""),
                    &def,
                    tint.unwrap_or(t.text),
                );
                self.compose(&def, "", v)
            }
            WidgetKind::Command => {
                let out = self.outputs.get(id).map_or("…", String::as_str);
                let v = self.text_area(out, &def, tint.unwrap_or(t.text));
                self.compose(&def, "", v)
            }
        };
        let body: Element<'a, Message> = if def.style == WidgetStyle::Chip {
            container(body)
                .padding(Padding::from([2.0, 8.0]))
                .style(move |_| container::Style {
                    border: Border {
                        color: t.border,
                        width: 1.0,
                        radius: 6.0.into(),
                    },
                    ..container::Style::default()
                })
                .into()
        } else {
            body
        };
        // Built-in defaults: the tokens widget opens the token card, the AI widget jumps to the session that needs you.
        let default_click = match def.kind {
            WidgetKind::Tokens => Some("ai_usage.toggle".to_owned()),
            WidgetKind::Ai
                if self
                    .sessions
                    .iter()
                    .any(|s| s.status == mahzenterm_ai_sessions::Status::Waiting) =>
            {
                Some("ai_sessions.focus_waiting".to_owned())
            }
            WidgetKind::Ai => Some("ai_sessions.toggle".to_owned()),
            _ => None,
        };
        Some(match def.on_click.clone().or(default_click) {
            Some(cmd) => mouse_area(body)
                .on_press(Message::RunCommand(cmd))
                .interaction(mouse::Interaction::Pointer)
                .into(),
            None => body,
        })
    }

    fn group<'a>(&'a self, ids: &[String], gap: f32) -> Element<'a, Message> {
        let mut r = row![].spacing(gap).align_y(Alignment::Center);
        for id in ids {
            if let Some(w) = self.widget(id) {
                r = r.push(w);
            }
        }
        r.into()
    }

    /// Bottom bar: three widget groups, the middle one centred.
    pub(super) fn status_bar(&self) -> Element<'_, Message> {
        let t = self.tokens;
        let sb = &self.bars.statusbar;
        // The sides keep their natural width. The centre group takes what is left, is centred in it and is clipped to
        // it, so on a narrow window it shrinks (and may vanish) instead of running over the groups beside it.
        let centre = container(self.group(&sb.center, 14.0))
            .width(Length::Fill)
            .align_x(Alignment::Center)
            .clip(true);
        let bar = row![
            self.group(&sb.left, 14.0),
            centre,
            self.group(&sb.right, 14.0)
        ]
        .spacing(14.0)
        .align_y(Alignment::Center);
        column![
            chrome::hairline(Length::Fill, t.border),
            container(bar)
                .width(Length::Fill)
                .height(Length::Fixed(STATUS_H - 1.0))
                .padding(Padding::from([0.0, 14.0]))
                .align_y(Alignment::Center)
                .style(move |_| container::background(t.surface)),
        ]
        .into()
    }

    /// Top bar: widgets, tabs, a drag area, widgets. Doubles as the title bar.
    pub(super) fn tab_bar(&self) -> Element<'_, Message> {
        let t = self.tokens;
        let cfg = &self.bars.tabbar;
        let label_chars = ((cfg.tab_width - 78.0) / (fonts::ADVANCE_EM * 13.0)).max(4.0) as usize;
        let mut tabs = row![].spacing(3).align_y(Alignment::End);
        for (i, tab) in self.window.tabs.iter().enumerate() {
            let active = tab.id == self.window.active;
            // A panel tab has no shell to be alive or dead: it counts as alive.
            let is_panel = tab.pane(tab.focus).is_some_and(|p| {
                matches!(p.kind, mahzenterm_core::workspace::PaneKind::Panel { .. })
            });
            let alive = is_panel
                || self
                    .runtimes
                    .get(&(tab.id, tab.focus))
                    .and_then(PaneRuntime::session)
                    .is_some_and(|s| !s.exited());
            let dot = if !alive {
                t.danger
            } else if active {
                t.accent
            } else {
                t.text_dim
            };
            let label = button(
                container(
                    row![
                        chrome::dot(dot),
                        text(truncate(&self.tab_label(tab, i), label_chars))
                            .size(13)
                            .wrapping(NOWRAP)
                            .color(if active { t.text } else { t.text_dim })
                    ]
                    .spacing(9)
                    .align_y(Alignment::Center),
                )
                .height(Length::Fill)
                .align_y(Alignment::Center),
            )
            .on_press(Message::SelectTab(tab.id))
            .padding(Padding::from([0.0, 12.0]))
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_, status| {
                if active {
                    button::Style {
                        text_color: t.text,
                        ..button::Style::default()
                    }
                } else {
                    super::flat_button(t, status, false, false)
                }
            });
            let mut line = row![label].align_y(Alignment::Center).height(Length::Fill);
            if cfg.close_buttons {
                line = line.push(super::icon_button("×", t, true, Message::CloseTab(tab.id)));
            }
            // The active tab takes the terminal's background, so it flows into the content, and carries an
            // accent line on top.
            // The line of the tab just chosen grows from its middle (a fixed full line when nothing moves).
            let grown = self.motion.tab_line(tab.id, std::time::Instant::now());
            let bar_line = container(Space::new())
                .width(Length::Fill)
                .height(Length::Fixed(2.0))
                .style(move |_| {
                    container::background(if active { t.accent } else { Color::TRANSPARENT })
                });
            let accent: Element<'_, Message> = if active && grown < 1.0 {
                let side = (((1.0 - grown) * 50.0).round() as u16).max(1);
                let mid = (grown * 100.0).round().max(1.0) as u16;
                row![
                    Space::new().width(Length::FillPortion(side)),
                    container(bar_line).width(Length::FillPortion(mid)),
                    Space::new().width(Length::FillPortion(side)),
                ]
                .into()
            } else {
                bar_line.into()
            };
            tabs = tabs.push(
                container(column![accent, line])
                    .width(Length::Fixed(cfg.tab_width))
                    .height(Length::Fixed(TAB_H))
                    .padding(Padding {
                        right: 4.0,
                        ..Padding::ZERO
                    })
                    .style(move |_| container::Style {
                        background: active.then_some(Background::Color(t.bg)),
                        border: Border::default().rounded(border::top(8.0)),
                        ..container::Style::default()
                    }),
            );
        }
        if cfg.new_tab_button {
            tabs = tabs.push(
                container(super::icon_button("+", t, false, Message::NewTab))
                    .height(Length::Fixed(TAB_H))
                    .align_y(Alignment::Center),
            );
        }
        // With several workspaces a chip names the shown one; a click goes to the next.
        let chip: Element<'_, Message> = match self.workspace_label() {
            Some(label) => container(
                button(
                    text(format!("\u{25a3} {label}"))
                        .size(12)
                        .wrapping(NOWRAP)
                        .color(t.accent),
                )
                .on_press(Message::RunCommand("workspace.next".into()))
                .padding(Padding::from([3.0, 9.0]))
                .style(move |_, status| super::flat_button(t, status, false, false)),
            )
            .height(Length::Fill)
            .align_y(Alignment::Center)
            .padding(Padding {
                right: 10.0,
                ..Padding::ZERO
            })
            .into(),
            None => Space::new().into(),
        };
        let bar = row![
            container(self.group(&cfg.left, 12.0))
                .height(Length::Fill)
                .align_y(Alignment::Center)
                .padding(Padding {
                    right: 14.0,
                    ..Padding::ZERO
                }),
            chip,
            container(tabs).height(Length::Fill).align_y(Alignment::End),
            Space::new().width(Length::Fill),
            container(self.group(&cfg.right, 12.0))
                .height(Length::Fill)
                .align_y(Alignment::Center),
        ]
        .align_y(Alignment::Center);
        let bar = container(bar)
            .width(Length::Fill)
            .height(Length::Fixed(TAB_BAR_H - 1.0))
            .padding(Padding {
                left: 14.0,
                right: 8.0,
                ..Padding::ZERO
            })
            .style(move |_| container::background(t.surface));
        let bar: Element<'_, Message> = if self.bars.custom_titlebar {
            mouse_area(bar)
                .on_press(Message::DragWindow)
                .on_double_click(Message::ToggleMaximize)
                .into()
        } else {
            bar.into()
        };
        column![bar, chrome::hairline(Length::Fill, t.border)].into()
    }

    /// Invisible grips along the window edge so a title-bar-less window can still be resized.
    pub(super) fn resize_grips(&self) -> Option<Element<'_, Message>> {
        if !self.bars.custom_titlebar || self.fullscreen {
            return None;
        }
        let (w, h) = (self.win_size.width, self.win_size.height);
        let (e, c) = (EDGE, CORNER);
        let grip =
            |x: f32, y: f32, gw: f32, gh: f32, dir: window::Direction, cur: mouse::Interaction| {
                pin(mouse_area(
                    Space::new()
                        .width(Length::Fixed(gw.max(1.0)))
                        .height(Length::Fixed(gh.max(1.0))),
                )
                .on_press(Message::ResizeEdge(dir))
                .interaction(cur))
                .x(x)
                .y(y)
                .into()
            };
        use mouse::Interaction as I;
        use window::Direction as D;
        let grips: Vec<Element<'_, Message>> = vec![
            grip(c, 0.0, w - 2.0 * c, e, D::North, I::ResizingVertically),
            grip(c, h - e, w - 2.0 * c, e, D::South, I::ResizingVertically),
            grip(0.0, c, e, h - 2.0 * c, D::West, I::ResizingHorizontally),
            grip(w - e, c, e, h - 2.0 * c, D::East, I::ResizingHorizontally),
            grip(0.0, 0.0, c, c, D::NorthWest, I::ResizingDiagonallyDown),
            grip(w - c, 0.0, c, c, D::NorthEast, I::ResizingDiagonallyUp),
            grip(0.0, h - c, c, c, D::SouthWest, I::ResizingDiagonallyUp),
            grip(w - c, h - c, c, c, D::SouthEast, I::ResizingDiagonallyDown),
        ];
        Some(stack(grips).width(Length::Fill).height(Length::Fill).into())
    }
}

/// Status-line warning: what is wrong and where, in the danger colour.
pub(super) fn problem_chip<'a>(label: String, t: Tokens) -> Element<'a, Message> {
    container(text(label).size(10).color(t.danger))
        .padding(Padding::from([1.0, 6.0]))
        .style(move |_| container::Style {
            border: Border {
                color: t.danger,
                width: 1.0,
                radius: 4.0.into(),
            },
            ..container::Style::default()
        })
        .into()
}

/// Samples shown by a graph widget.
const GRAPH_SAMPLES: usize = 20;

/// Recent system load, kept by the program so that no script has to be run for a graph.
#[derive(Debug, Default)]
pub struct History {
    cpu: VecDeque<f32>,
    mem: VecDeque<f32>,
}

impl History {
    pub fn push(&mut self, cpu: f32, mem: f32) {
        for (ring, value) in [(&mut self.cpu, cpu), (&mut self.mem, mem)] {
            if ring.len() == GRAPH_SAMPLES {
                ring.pop_front();
            }
            ring.push_back(value);
        }
    }
}

/// Percentages as block characters, always `GRAPH_SAMPLES` wide so the widgets beside it do not move.
fn sparkline(samples: &VecDeque<f32>) -> String {
    const LEVELS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    let missing = GRAPH_SAMPLES.saturating_sub(samples.len());
    std::iter::repeat_n(' ', missing)
        .chain(samples.iter().map(|v| {
            let level = (v.clamp(0.0, 100.0) / 100.0 * 7.0).round() as usize;
            LEVELS.get(level).copied().unwrap_or('█')
        }))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_graph_keeps_a_fixed_width_and_only_the_latest_samples() {
        let mut h = History::default();
        h.push(0.0, 50.0);
        h.push(100.0, 50.0);
        let line = sparkline(&h.cpu);
        assert_eq!(line.chars().count(), GRAPH_SAMPLES);
        assert!(line.ends_with("▁█"));
        for _ in 0..GRAPH_SAMPLES * 2 {
            h.push(100.0, 0.0);
        }
        assert_eq!(h.cpu.len(), GRAPH_SAMPLES);
        assert_eq!(sparkline(&h.cpu), "█".repeat(GRAPH_SAMPLES));
    }

    #[test]
    fn reduced_motion_stops_scrolling_text_and_its_redraws() {
        let mut config = Config::default();
        let mut news = WidgetDef::of(WidgetKind::Text);
        news.text = Some("a headline far longer than the space it is given in the bar".into());
        news.marquee = true;
        config.widgets.insert("news".into(), news);
        config.statusbar.left = vec!["news".into()];
        config.statusbar.center = Vec::new();
        config.statusbar.right = Vec::new();
        let moving = Bars::from_config(&config);
        let plan = |b: &Bars| crate::feed::plan(&b.tabbar, &b.statusbar, &b.widgets).redraw;
        assert!(plan(&moving).is_some());

        config.appearance.reduced_motion = true;
        let still = Bars::from_config(&config);
        assert!(!still.widgets["news"].marquee);
        assert_eq!(still.widgets["news"].width, Some(24));
        assert_eq!(plan(&still), None);
    }

    #[test]
    fn sizes_read_naturally() {
        assert_eq!(human_bytes(512 * 1_048_576), "512 MB");
        assert_eq!(human_bytes(3 * 1_073_741_824 / 2), "1.5 GB");
        assert_eq!(human_uptime(90), "1m");
        assert_eq!(human_uptime(3 * 3600 + 120), "3h 2m");
        assert_eq!(human_uptime(2 * 86_400 + 5 * 3600), "2d 5h");
    }

    #[test]
    fn clock_survives_a_bad_pattern() {
        assert_eq!(clock_text("%H").len(), 2);
        assert_eq!(clock_text("%Q%"), "bad clock format");
    }

    #[test]
    fn shrinking_the_icon_ignores_the_colour_of_transparent_pixels() {
        let px = [
            [200, 100, 50, 255],
            [0, 0, 0, 0],
            [200, 100, 50, 255],
            [0, 0, 0, 0],
        ]
        .concat();
        assert_eq!(super::shrink(&px, 2, 1), [200, 100, 50, 127]);
    }
}
