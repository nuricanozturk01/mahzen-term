//! A centred overlay with a selectable list, a prompt line and a key hint: the shape of the small tool panels.

use iced::widget::{column, container, mouse_area, row, stack, text, Space};
use iced::{Background, Border, Element, Length, Padding};

use crate::infocard::Tone;
use crate::{fonts, Tokens};

const VISIBLE: usize = 12;

/// One row: a toned dot, then cells of relative width.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListRow {
    pub tone: Tone,
    pub cells: Vec<(String, u16)>,
}

/// What the panel shows.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ListPanel {
    pub title: String,
    pub badge: String,
    pub rows: Vec<ListRow>,
    pub selected: usize,
    /// Shown instead of rows when there are none.
    pub empty: String,
    /// A question or a result, with its tone.
    pub prompt: Option<(String, Tone)>,
    pub hint: String,
}

/// The overlay; a click on the backdrop sends `on_close`.
pub fn view<'a, M: Clone + 'a>(p: ListPanel, t: Tokens, on_close: M) -> Element<'a, M> {
    let color = move |tone: Tone| match tone {
        Tone::Normal => t.text,
        Tone::Dim => t.text_dim,
        Tone::Good => t.ok,
        Tone::Warn => t.warn,
        Tone::Bad => t.danger,
        Tone::Accent => t.accent,
    };
    let header = row![
        text(p.title)
            .size(10)
            .font(fonts::MONO_BOLD)
            .color(t.text_dim),
        Space::new().width(Length::Fill),
        text(p.badge).size(11).color(t.text_dim),
    ];
    let mut list = column![].spacing(1);
    let empty = p.rows.is_empty();
    let first = p.selected.saturating_sub(VISIBLE - 1);
    for (i, r) in p.rows.into_iter().enumerate().skip(first).take(VISIBLE) {
        let selected = i == p.selected;
        let mut line = row![text("\u{25cf}").size(10).color(color(r.tone))]
            .spacing(10)
            .align_y(iced::Alignment::Center);
        for (n, (cell, portion)) in r.cells.into_iter().enumerate() {
            line = line.push(
                text(cell)
                    .size(if n == 0 { 13 } else { 12 })
                    .color(if n == 0 || selected {
                        t.text
                    } else {
                        t.text_dim
                    })
                    .width(Length::FillPortion(portion)),
            );
        }
        list = list.push(
            container(line)
                .width(Length::Fill)
                .padding(Padding::from([5.0, 12.0]))
                .style(move |_| container::Style {
                    background: selected.then_some(Background::Color(t.surface_hi)),
                    border: Border::default().rounded(6.0),
                    ..container::Style::default()
                }),
        );
    }
    if empty {
        list = list.push(
            container(text(p.empty).size(13).color(t.text_dim))
                .padding(Padding::from([10.0, 14.0])),
        );
    }
    let prompt: Element<'a, M> = match p.prompt {
        Some((m, tone)) => container(text(m).size(13).color(color(tone)))
            .padding(Padding::from([4.0, 8.0]))
            .into(),
        None => Space::new().height(Length::Fixed(0.0)).into(),
    };
    let card = container(
        column![
            container(header).padding(Padding::from([2.0, 8.0])),
            container(Space::new())
                .width(Length::Fill)
                .height(Length::Fixed(1.0))
                .style(move |_| container::background(t.border)),
            list,
            prompt,
            container(text(p.hint).size(10).color(t.text_dim)).padding(Padding::from([4.0, 8.0])),
        ]
        .spacing(8),
    )
    .width(Length::Fixed(760.0))
    .padding(10)
    .style(move |_| container::Style {
        background: Some(Background::Color(t.surface)),
        border: Border {
            color: t.border,
            width: 1.0,
            radius: 12.0.into(),
        },
        ..container::Style::default()
    });
    let backdrop = mouse_area(
        container(Space::new())
            .width(Length::Fill)
            .height(Length::Fill),
    )
    .on_press(on_close);
    stack![
        backdrop,
        container(card)
            .width(Length::Fill)
            .align_x(iced::Alignment::Center)
            .padding(Padding {
                top: 64.0,
                ..Padding::ZERO
            })
    ]
    .into()
}
