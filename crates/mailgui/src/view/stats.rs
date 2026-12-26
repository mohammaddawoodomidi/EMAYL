// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 MDO and Claude. See the LICENSE and NOTICE files.
//! The Statistics page: figures about the mail kept on this computer, for all accounts.

use iced::widget::{column, container, row, text};
use iced::{Alignment, Color, Element, Length, Padding};
use mailcore::store::{AccountStats, Stats};

use super::sidebar::group;
use super::ui::{SEMIBOLD, muted, secondary_button, title, wrapped};
use crate::app::{App, Message};
use crate::icons::{Icon, icon};
use crate::theme;
use crate::util::{day_month, day_month_year, weekday_day_month, weekday_index};

fn n(v: u64) -> String {
    group(usize::try_from(v).unwrap_or(usize::MAX))
}

/// A rounded square in a strong colour with a white picture in it.
fn chip<'a>(what: Icon, color: Color) -> Element<'a, Message> {
    container(icon(what, 18.0, Color::WHITE))
        .width(36)
        .height(36)
        .center_x(36)
        .center_y(36)
        .style(move |_| rounded(color, 10.0))
        .into()
}

/// One headline figure: a coloured picture, the number, what it counts and a short note.
fn kpi<'a>(
    what: Icon,
    color: Color,
    label: &'static str,
    value: u64,
    note: String,
) -> Element<'a, Message> {
    container(
        row![
            chip(what, color),
            column![
                muted(label).size(12),
                text(n(value))
                    .size(24)
                    .font(SEMIBOLD)
                    .color(theme::c().text),
                wrapped(note).size(11).color(theme::c().muted),
            ]
            .spacing(1)
            .width(Length::Fill),
        ]
        .spacing(12)
        .align_y(Alignment::Center),
    )
    .padding(14)
    .width(Length::FillPortion(1))
    .height(KPI_H)
    .align_y(Alignment::Center)
    .style(theme::card)
    .into()
}

/// Every headline card is this tall, whatever its note says, so that they stand in a line.
const KPI_H: f32 = 98.0;

/// A quiet band behind a few facts, so that they read as one strip.
fn band(_: &iced::Theme) -> container::Style {
    container::Style {
        background: Some(iced::Background::Color(theme::c().panel)),
        border: iced::Border {
            color: theme::c().border,
            width: 1.0,
            radius: 10.0.into(),
        },
        ..Default::default()
    }
}

/// Two blocks side by side when the page is wide, one above the other when it is not.
fn pair<'a>(
    wide: bool,
    left: (u16, Element<'a, Message>),
    right: (u16, Element<'a, Message>),
) -> Element<'a, Message> {
    if wide {
        row![
            container(left.1).width(Length::FillPortion(left.0)),
            container(right.1).width(Length::FillPortion(right.0)),
        ]
        .spacing(12)
        .align_y(Alignment::Start)
        .into()
    } else {
        column![left.1, right.1].spacing(12).into()
    }
}

/// A flat bar `share` (0..=1) of the width it is given.
fn hbar<'a>(share: f32, color: iced::Color) -> Element<'a, Message> {
    let units = (share.clamp(0.0, 1.0) * 1000.0).round() as u16;
    row![
        container(iced::widget::space())
            .width(Length::FillPortion(units.max(1)))
            .height(8)
            .style(move |_| rounded(color, 4.0)),
        iced::widget::space().width(Length::FillPortion(1000u16.saturating_sub(units).max(1))),
    ]
    .into()
}

fn rounded(color: iced::Color, radius: f32) -> container::Style {
    container::Style {
        background: Some(iced::Background::Color(color)),
        border: iced::Border {
            radius: radius.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

/// How tall the daily chart is, in pixels, and the room kept above and below the plot so that
/// the numbers on the left line up with the lines.
const CHART_H: f32 = 150.0;
const PAD: f32 = 7.0;

/// The top of a chart's scale: the smallest of 2, 4, 6, 8, 10, 20, 40, 60, 80, 100, 200 ... that
/// is not below the largest value, so that the middle of the scale is a whole number too.
pub fn axis_max(largest: u32) -> u32 {
    let mut step = 1u32;
    loop {
        for k in [2u32, 4, 6, 8, 10] {
            let candidate = k.saturating_mul(step);
            if candidate >= largest || candidate == u32::MAX {
                return candidate;
            }
        }
        step = step.saturating_mul(10);
    }
}

/// What the thirty days say, in numbers a person can read at a glance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Highlights {
    /// Index (0 = oldest) and count of the day with most received mail, if any mail came.
    pub busiest: Option<(usize, u32)>,
    /// Days on which nothing was received.
    pub quiet_days: usize,
    /// Received in the last seven days, and in the seven before those.
    pub this_week: u32,
    pub week_before: u32,
}

pub fn highlights(received: &[u32]) -> Highlights {
    let busiest = received
        .iter()
        .copied()
        .enumerate()
        // The latest day wins a tie: it is the one the person is more likely to remember.
        .max_by_key(|&(i, v)| (v, i))
        .filter(|&(_, v)| v > 0);
    let len = received.len();
    let sum = |from: usize, to: usize| -> u32 {
        received[from.min(len)..to.min(len)]
            .iter()
            .fold(0u32, |a, b| a.saturating_add(*b))
    };
    Highlights {
        busiest,
        quiet_days: received.iter().filter(|v| **v == 0).count(),
        this_week: sum(len.saturating_sub(7), len),
        week_before: sum(len.saturating_sub(14), len.saturating_sub(7)),
    }
}

/// Average number of messages received on each weekday (Monday first), over the days covered.
/// `today` is today's weekday (0 = Monday); the last entry of `received` is today.
pub fn weekday_averages(received: &[u32], today: u32) -> [f32; 7] {
    let mut total = [0u64; 7];
    let mut days = [0u32; 7];
    let len = received.len() as i64;
    for (i, v) in received.iter().enumerate() {
        let ago = len - 1 - i as i64;
        let wd = (i64::from(today) - ago).rem_euclid(7) as usize;
        total[wd] += u64::from(*v);
        days[wd] += 1;
    }
    let mut out = [0.0f32; 7];
    for wd in 0..7 {
        if days[wd] > 0 {
            out[wd] = total[wd] as f32 / days[wd] as f32;
        }
    }
    out
}

const WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
const WEEKDAYS_LONG: [&str; 7] = [
    "Mondays",
    "Tuesdays",
    "Wednesdays",
    "Thursdays",
    "Fridays",
    "Saturdays",
    "Sundays",
];

fn one_decimal(v: f32) -> String {
    if v.fract().abs() < 0.05 {
        format!("{}", v.round() as u32)
    } else {
        format!("{v:.1}")
    }
}

fn swatch<'a>(color: iced::Color) -> Element<'a, Message> {
    container(iced::widget::space())
        .width(12)
        .height(12)
        .style(move |_| rounded(color, 3.0))
        .into()
}

fn legend_item<'a>(color: iced::Color, label: String) -> Element<'a, Message> {
    row![swatch(color), text(label).size(13).color(theme::c().text)]
        .spacing(6)
        .align_y(Alignment::Center)
        .into()
}

fn hairline<'a>() -> Element<'a, Message> {
    container(iced::widget::space())
        .width(Length::Fill)
        .height(1)
        .style(|_| container::Style {
            background: Some(iced::Background::Color(theme::c().border)),
            ..Default::default()
        })
        .into()
}

fn axis_label<'a>(v: u32) -> Element<'a, Message> {
    container(muted(n(u64::from(v))).size(11))
        .height(PAD * 2.0)
        .align_y(Alignment::Center)
        .align_x(iced::alignment::Horizontal::Right)
        .width(Length::Fill)
        .into()
}

/// A bar `value` of `top` tall, standing on the line; nothing at all for zero.
fn up_bar<'a>(value: u32, top: u32, plot_h: f32, color: iced::Color) -> Element<'a, Message> {
    if value == 0 {
        return iced::widget::space().width(Length::Fill).into();
    }
    let h = (value as f32 / top.max(1) as f32 * plot_h).clamp(2.0, plot_h);
    container(iced::widget::space())
        .width(Length::Fill)
        .height(h)
        .style(move |_| rounded(color, 2.0))
        .into()
}

/// One chart for both kinds of mail: for every day a pair of bars (received, then sent), a scale
/// on the left, and the first, middle and last dates underneath.
fn day_chart<'a>(received: &[u32], sent: &[u32], now: i64, offset: i32) -> Element<'a, Message> {
    let largest = received
        .iter()
        .chain(sent.iter())
        .copied()
        .max()
        .unwrap_or(0);
    let top = axis_max(largest);
    let plot_h = CHART_H - PAD * 2.0 - 1.0;

    let lines = column![
        iced::widget::space().height(PAD),
        hairline(),
        iced::widget::space().height(Length::Fill),
        hairline(),
        iced::widget::space().height(Length::Fill),
        hairline(),
        iced::widget::space().height(PAD),
    ]
    .height(CHART_H);

    let mut days = row![]
        .spacing(3)
        .align_y(Alignment::End)
        .width(Length::Fill);
    for (i, r) in received.iter().enumerate() {
        let s = sent.get(i).copied().unwrap_or(0);
        days = days.push(
            row![
                up_bar(*r, top, plot_h, theme::c().accent),
                up_bar(s, top, plot_h, theme::c().ok),
            ]
            .spacing(1)
            .align_y(Alignment::End)
            .width(Length::FillPortion(1)),
        );
    }
    let bars = container(days)
        .padding(Padding {
            top: PAD,
            bottom: PAD + 1.0,
            ..Padding::ZERO
        })
        .height(CHART_H)
        .align_y(Alignment::End)
        .width(Length::Fill);

    let scale = column![
        axis_label(top),
        iced::widget::space().height(Length::Fill),
        axis_label(top / 2),
        iced::widget::space().height(Length::Fill),
        axis_label(0),
    ]
    .height(CHART_H)
    .width(34);

    let plot = row![
        scale,
        iced::widget::space().width(8),
        iced::widget::stack![lines, bars]
            .width(Length::Fill)
            .height(CHART_H),
    ];

    let days_n = received.len().max(1) as i64;
    let label_of = |ago: i64| day_month(now - ago * 86_400, offset);
    let dates = row![
        iced::widget::space().width(42),
        muted(label_of(days_n - 1)).size(11),
        iced::widget::space().width(Length::Fill),
        muted(label_of((days_n - 1) / 2)).size(11),
        iced::widget::space().width(Length::Fill),
        muted("Today").size(11),
    ];
    column![plot, dates].spacing(4).into()
}

/// Seven columns, Monday first, each with its average above it. The busiest weekday is the
/// strong colour.
fn weekday_chart<'a>(averages: &[f32; 7]) -> Element<'a, Message> {
    const H: f32 = 70.0;
    let largest = averages.iter().copied().fold(0.0f32, f32::max);
    let strong = theme::c().accent;
    let soft = iced::Color {
        a: 0.4,
        ..theme::c().accent
    };
    let mut cols = row![].spacing(10).width(Length::Fill);
    for (wd, v) in averages.iter().enumerate() {
        let h = if largest <= 0.0 || *v <= 0.0 {
            0.0
        } else {
            (v / largest * H).clamp(2.0, H)
        };
        let is_top = largest > 0.0 && (*v - largest).abs() < f32::EPSILON;
        let bar: Element<'a, Message> = if h == 0.0 {
            iced::widget::space().height(0).into()
        } else {
            container(iced::widget::space())
                .width(Length::Fill)
                .height(h)
                .style(move |_| rounded(if is_top { strong } else { soft }, 3.0))
                .into()
        };
        cols = cols.push(
            column![
                text(one_decimal(*v))
                    .size(12)
                    .font(if is_top {
                        SEMIBOLD
                    } else {
                        iced::Font::DEFAULT
                    })
                    .color(theme::c().text),
                container(bar)
                    .height(H)
                    .align_y(Alignment::End)
                    .width(Length::Fill),
                muted(WEEKDAYS[wd]).size(12),
            ]
            .spacing(3)
            .align_x(Alignment::Center)
            .width(Length::FillPortion(1)),
        );
    }
    cols.into()
}

/// One horizontal bar made of parts, with the parts named underneath.
fn parts_bar<'a>(parts: &[(String, u64, iced::Color)]) -> Element<'a, Message> {
    let total: u64 = parts.iter().map(|p| p.1).sum();
    let mut bar = row![].width(Length::Fill).height(14);
    let mut legend = row![].spacing(18);
    for (label, value, color) in parts {
        if total > 0 && *value > 0 {
            let units = ((*value as f64 / total as f64) * 1000.0).round().max(1.0) as u16;
            bar = bar.push(
                container(iced::widget::space())
                    .width(Length::FillPortion(units))
                    .height(14)
                    .style({
                        let c = *color;
                        move |_| rounded(c, 3.0)
                    }),
            );
        }
        let pct = if total == 0 {
            0.0
        } else {
            *value as f64 / total as f64 * 100.0
        };
        legend = legend.push(legend_item(
            *color,
            format!("{label} {} ({})", n(*value), percent(pct)),
        ));
    }
    if total == 0 {
        bar = bar.push(
            container(iced::widget::space())
                .width(Length::Fill)
                .height(14)
                .style(|_| rounded(theme::c().border, 3.0)),
        );
    }
    column![bar.spacing(2), legend.wrap()].spacing(8).into()
}

/// "42%", "3.5%", or "under 1%" for something small but not zero.
fn percent(p: f64) -> String {
    if p <= 0.0 {
        "0%".to_owned()
    } else if p < 1.0 {
        "under 1%".to_owned()
    } else if p < 10.0 {
        format!("{p:.1}%")
    } else if (99.0..100.0).contains(&p) {
        // Never "100%" while something is left over.
        "99%".to_owned()
    } else {
        format!("{}%", p.round() as u32)
    }
}

/// What the thirty days say, as (what, how it reads) pairs for the strip under the chart.
pub fn insights(h: &Highlights, now: i64, offset: i32, days: usize) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    out.push((
        "Busiest day",
        match h.busiest {
            Some((i, v)) => {
                let ago = (days.saturating_sub(1 + i)) as i64;
                let when = if ago == 0 {
                    "today".to_owned()
                } else {
                    weekday_day_month(now - ago * 86_400, offset)
                };
                format!("{when}, with {} received", n(u64::from(v)))
            }
            None => "No mail was received in these days".to_owned(),
        },
    ));
    let (a, b) = (h.this_week, h.week_before);
    let trend = match a.cmp(&b) {
        std::cmp::Ordering::Greater => format!(
            "{} more than the 7 days before ({})",
            n(u64::from(a - b)),
            n(u64::from(b))
        ),
        std::cmp::Ordering::Less => format!(
            "{} fewer than the 7 days before ({})",
            n(u64::from(b - a)),
            n(u64::from(b))
        ),
        std::cmp::Ordering::Equal => {
            format!("the same as the 7 days before ({})", n(u64::from(b)))
        }
    };
    out.push((
        "Last 7 days",
        format!("{} received, {trend}", n(u64::from(a))),
    ));
    out.push((
        "Quiet days",
        format!("{} of {days} without any mail received", h.quiet_days),
    ));
    out
}

/// A card with a heading, a line saying what it shows, and its content.
fn section<'a>(
    heading: &'static str,
    note: &'static str,
    body: Element<'a, Message>,
) -> Element<'a, Message> {
    container(
        column![
            column![
                text(heading).size(16).font(SEMIBOLD).color(theme::c().text),
                wrapped(note).size(12).color(theme::c().muted),
            ]
            .spacing(2),
            body
        ]
        .spacing(14),
    )
    .padding(18)
    .width(Length::Fill)
    .style(theme::card)
    .into()
}

fn fact<'a>(label: &'static str, value: u64) -> Element<'a, Message> {
    column![
        text(n(value))
            .size(15)
            .font(SEMIBOLD)
            .color(theme::c().text),
        muted(label).size(11),
    ]
    .spacing(0)
    .width(Length::FillPortion(1))
    .into()
}

fn account_row<'a>(
    app: &'a App,
    a: &'a AccountStats,
    biggest: u64,
    index: usize,
    wide: bool,
) -> Element<'a, Message> {
    let name = app
        .account_state(&a.account)
        .map(|s| s.account.display_name.clone())
        .unwrap_or_else(|| a.account.clone());
    let email = app
        .account_state(&a.account)
        .map(|s| s.account.email.to_string())
        .unwrap_or_default();
    let share = if biggest == 0 {
        0.0
    } else {
        a.messages as f32 / biggest as f32
    };
    let color = crate::util::account_color(index);
    let facts_a = row![
        fact("Unread", a.unread),
        fact("Sent", a.sent),
        fact("Starred", a.starred),
    ]
    .spacing(8);
    let facts_b = row![
        fact("With attachments", a.with_attachments),
        fact("In Spam", a.spam),
        fact("In Trash", a.trash),
    ]
    .spacing(8);
    let facts: Element<'a, Message> = if wide {
        row![
            facts_a.width(Length::FillPortion(1)),
            facts_b.width(Length::FillPortion(1))
        ]
        .spacing(8)
        .into()
    } else {
        column![facts_a, facts_b].spacing(8).into()
    };
    container(
        column![
            row![
                container(iced::widget::space())
                    .width(10)
                    .height(10)
                    .style(move |_| rounded(color, 5.0)),
                text(name).size(14).font(SEMIBOLD).color(theme::c().text),
                muted(email).size(12),
                iced::widget::space().width(Length::Fill),
                text(n(a.messages))
                    .size(16)
                    .font(SEMIBOLD)
                    .color(theme::c().text),
                muted("emails").size(12),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            hbar(share, color),
            facts,
        ]
        .spacing(10),
    )
    .padding(14)
    .width(Length::Fill)
    .style(band)
    .into()
}

/// The widest the page is drawn, and the width from which blocks stand side by side.
const PAGE_MAX: f32 = 980.0;
/// The widths (of the page's content) from which blocks stand side by side: the account facts
/// in two groups, the weekdays beside the senders, the total beside the bar, four headline
/// cards in one line.
const PAIR_FROM: f32 = 680.0;
const HERO_FROM: f32 = 760.0;
const FOUR_UP_FROM: f32 = 800.0;

/// A person's initial in a round picture, for the list of who writes most.
fn initial_circle<'a>(label: &str, addr: &str) -> Element<'a, Message> {
    let letter = label
        .chars()
        .find(|c| c.is_alphanumeric())
        .map_or_else(|| "?".to_owned(), |c| c.to_uppercase().collect());
    let color = crate::util::avatar_color(addr);
    container(text(letter).size(14).font(SEMIBOLD).color(Color::WHITE))
        .width(32)
        .height(32)
        .center_x(32)
        .center_y(32)
        .style(move |_| rounded(color, 16.0))
        .into()
}

fn body<'a>(app: &'a App, s: &'a Stats) -> Element<'a, Message> {
    let t = s.totals();
    let room = (app.page_width() - 64.0).min(PAGE_MAX);
    let wide = room >= PAIR_FROM;
    let hero_wide = room >= HERO_FROM;
    let four_up = room >= FOUR_UP_FROM;
    let received: u32 = s.received_per_day.iter().sum();
    let sent: u32 = s.sent_per_day.iter().sum();
    let days = s.received_per_day.len().max(1);

    // ---- The whole, and where it sits
    let span = match (t.oldest, t.newest) {
        (Some(a), Some(b)) => format!(
            "Stored mail reaches from {} to {}.",
            day_month_year(a, app.tz),
            day_month_year(b, app.tz)
        ),
        _ => String::new(),
    };
    let total_block = row![
        chip(Icon::Mail, theme::c().accent),
        column![
            muted("Emails on this computer").size(13),
            text(n(t.messages))
                .size(40)
                .font(SEMIBOLD)
                .color(theme::c().text),
            wrapped(span).size(12).color(theme::c().muted),
        ]
        .spacing(2),
    ]
    .spacing(14)
    .align_y(Alignment::Start);
    let place_block = column![
        parts_bar(&[
            ("Kept".to_owned(), t.messages, theme::c().accent),
            ("Spam".to_owned(), t.spam, theme::c().warn),
            ("Trash".to_owned(), t.trash, theme::c().muted),
        ]),
        wrapped("Spam and Trash are kept by your provider and may be mail you can clear.")
            .size(12)
            .color(theme::c().muted),
    ]
    .spacing(8);
    let hero: Element<'a, Message> = container(if hero_wide {
        row![
            container(total_block).width(Length::FillPortion(2)),
            container(place_block)
                .width(Length::FillPortion(3))
                .align_y(Alignment::Center),
        ]
        .spacing(24)
        .align_y(Alignment::Center)
        .into()
    } else {
        Element::from(column![total_block, place_block].spacing(16))
    })
    .padding(20)
    .width(Length::Fill)
    .style(theme::card)
    .into();

    // ---- Four headline figures
    let unread_share = if t.messages == 0 {
        0.0
    } else {
        t.unread as f64 / t.messages as f64 * 100.0
    };
    let tiles = [
        kpi(
            Icon::Unread,
            theme::c().accent,
            "Unread",
            t.unread,
            format!("{} of your mail", percent(unread_share)),
        ),
        kpi(
            Icon::Send,
            theme::c().ok,
            "Sent",
            t.sent,
            format!(
                "written by you, {} in the last {days} days",
                n(u64::from(sent))
            ),
        ),
        kpi(
            Icon::StarFilled,
            Color::from_rgb8(0xB4, 0x53, 0x09),
            "Starred",
            t.starred,
            "marked to find again".to_owned(),
        ),
        kpi(
            Icon::Paperclip,
            Color::from_rgb8(0x7C, 0x3A, 0xED),
            "Attachments",
            t.with_attachments,
            "judged from headers".to_owned(),
        ),
    ];
    let [k1, k2, k3, k4] = tiles;
    let kpis: Element<'a, Message> = if four_up {
        row![k1, k2, k3, k4].spacing(12).into()
    } else {
        column![row![k1, k2].spacing(12), row![k3, k4].spacing(12)]
            .spacing(12)
            .into()
    };

    // ---- Mail per day
    let per_day = received as f32 / days as f32;
    let figure = |color: Color, label: &'static str, value: u32, note: String| {
        row![
            container(iced::widget::space())
                .width(4)
                .height(38)
                .style(move |_| rounded(color, 2.0)),
            column![
                muted(label).size(12),
                text(group(value as usize))
                    .size(24)
                    .font(SEMIBOLD)
                    .color(theme::c().text),
                muted(note).size(11),
            ]
            .spacing(0),
        ]
        .spacing(10)
        .align_y(Alignment::Center)
    };
    let hl = highlights(&s.received_per_day);
    let mut strip = row![].spacing(16).width(Length::Fill);
    for (what, how) in insights(&hl, app.now, app.tz, days) {
        strip = strip.push(
            column![
                muted(what).size(11),
                wrapped(how).size(13).color(theme::c().text),
            ]
            .spacing(2)
            .width(Length::FillPortion(1)),
        );
    }
    let strip: Element<'a, Message> = if wide {
        container(strip)
            .padding(14)
            .width(Length::Fill)
            .style(band)
            .into()
    } else {
        let mut c = column![].spacing(10);
        for (what, how) in insights(&hl, app.now, app.tz, days) {
            c = c.push(column![
                muted(what).size(11),
                wrapped(how).size(13).color(theme::c().text),
            ]);
        }
        container(c)
            .padding(14)
            .width(Length::Fill)
            .style(band)
            .into()
    };
    let activity = section(
        "Mail per day",
        "The last 30 days. Each day has two bars: received (left) and sent (right).",
        column![
            row![
                figure(
                    theme::c().accent,
                    "Received",
                    received,
                    format!("{} a day", one_decimal(per_day)),
                ),
                figure(
                    theme::c().ok,
                    "Sent",
                    sent,
                    format!("{} a day", one_decimal(sent as f32 / days as f32)),
                ),
            ]
            .spacing(32),
            day_chart(&s.received_per_day, &s.sent_per_day, app.now, app.tz),
            strip,
        ]
        .spacing(16)
        .into(),
    );

    // ---- Weekdays
    let averages = weekday_averages(&s.received_per_day, weekday_index(app.now, app.tz));
    let top_day = averages
        .iter()
        .enumerate()
        .filter(|(_, v)| **v > 0.0)
        .max_by(|a, b| a.1.total_cmp(b.1));
    let week_note = match top_day {
        Some((wd, v)) => format!(
            "Most mail arrives on {} (about {} a day).",
            WEEKDAYS_LONG[wd],
            one_decimal(*v)
        ),
        None => "No mail was received in these days.".to_owned(),
    };
    let weekdays = section(
        "Busiest weekdays",
        "Average mail received per weekday, last 30 days.",
        column![
            weekday_chart(&averages),
            wrapped(week_note).size(13).color(theme::c().text),
        ]
        .spacing(12)
        .into(),
    );

    // ---- Who writes most
    let mut people = column![].spacing(12);
    if s.top_senders.is_empty() {
        people = people.push(muted("Nobody yet."));
    }
    let most = s.top_senders.iter().map(|w| w.messages).max().unwrap_or(0);
    for who in &s.top_senders {
        let name = who.name.trim();
        let shown = if name.is_empty() {
            who.address.as_str()
        } else {
            name
        };
        let share = if most == 0 {
            0.0
        } else {
            who.messages as f32 / most as f32
        };
        let mut lines = column![
            text(crate::util::clip(shown, 40))
                .size(14)
                .font(SEMIBOLD)
                .color(theme::c().text)
        ]
        .spacing(0);
        if !name.is_empty() {
            lines = lines.push(muted(crate::util::clip(&who.address, 44)).size(12));
        }
        people = people.push(
            row![
                initial_circle(shown, &who.address),
                column![
                    row![
                        container(lines).width(Length::Fill).clip(true),
                        text(n(who.messages))
                            .size(15)
                            .font(SEMIBOLD)
                            .color(theme::c().text),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                    hbar(share, theme::c().accent),
                ]
                .spacing(6)
                .width(Length::Fill),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
        );
    }
    let senders = section(
        "Who writes to you most",
        "Senders with the most messages (you are left out).",
        people.into(),
    );

    // ---- By account
    let biggest = s.accounts.iter().map(|a| a.messages).max().unwrap_or(0);
    let mut per = column![].spacing(10);
    for (i, a) in s.accounts.iter().enumerate() {
        per = per.push(account_row(app, a, biggest, i, wide));
    }
    let accounts = section(
        "By account",
        "Stored emails in each account, and what is in them.",
        per.into(),
    );

    column![
        hero,
        kpis,
        activity,
        pair(wide, (2, weekdays), (3, senders)),
        accounts,
        wrapped("Counted from mail stored here, one copy per message (labels and “All Mail” count once). Trash, Spam and drafts are left out of the main figures. “With attachments” is a good guess from headers, not certain. Nothing leaves your computer.")
            .size(12)
            .color(theme::c().muted),
    ]
    .spacing(12)
    .into()
}

pub fn view(app: &App) -> Element<'_, Message> {
    let mut col = column![
        row![
            column![
                title("Statistics"),
                muted("All your accounts together, counted from the mail stored on this computer."),
            ]
            .spacing(4)
            .width(Length::Fill),
            secondary_button("Count again", Some(Message::ShowStats)),
        ]
        .spacing(12)
        .align_y(Alignment::Center),
    ]
    .spacing(10);
    match &app.stats {
        Some(s) if !s.accounts.is_empty() => col = col.push(body(app, s)),
        Some(_) => {
            col = col.push(
                container(muted("No mail has been downloaded yet."))
                    .padding(Padding::from([30, 0])),
            );
        }
        None if app.stats_failed => {
            col = col.push(muted(
                "The figures could not be counted. Try \"Count again\".",
            ));
        }
        None => col = col.push(muted("Counting…")),
    }
    container(crate::theme::page_scroll(
        container(col.spacing(16).max_width(PAGE_MAX)).padding(Padding::from([28, 32])),
    ))
    .width(Length::Fill)
    .height(Length::Fill)
    .style(theme::page)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_scale_tops_out_at_a_round_number_with_a_whole_middle() {
        assert_eq!(axis_max(0), 2);
        assert_eq!(axis_max(1), 2);
        assert_eq!(axis_max(3), 4);
        assert_eq!(axis_max(7), 8);
        assert_eq!(axis_max(10), 10);
        assert_eq!(axis_max(11), 20);
        assert_eq!(axis_max(41), 60);
        assert_eq!(axis_max(101), 200);
        assert_eq!(axis_max(u32::MAX), u32::MAX);
        for v in [0, 1, 5, 9, 33, 99, 450, 12_345] {
            assert_eq!(axis_max(v) % 2, 0, "{v}");
            assert!(axis_max(v) >= v);
        }
    }

    #[test]
    fn the_highlights_name_the_busiest_day_and_compare_the_weeks() {
        let mut days = vec![0u32; 30];
        days[29] = 5; // today
        days[25] = 9; // busiest
        days[10] = 9; // an equally busy day, long ago: the later one is named
        days[20] = 2; // in the week before the last
        let h = highlights(&days);
        assert_eq!(h.busiest, Some((25, 9)));
        assert_eq!(h.this_week, 5 + 9);
        assert_eq!(h.week_before, 2);
        assert_eq!(h.quiet_days, 26);
        let none = highlights(&[0; 30]);
        assert_eq!(none.busiest, None);
        assert_eq!(none.quiet_days, 30);
        // Short input is fine.
        assert_eq!(highlights(&[]).busiest, None);
        assert_eq!(highlights(&[3]).this_week, 3);
    }

    #[test]
    fn weekday_averages_put_each_day_under_its_weekday() {
        // Today is a Wednesday (2). Thirty days: today is index 29, and 7 days earlier (index 22)
        // is also a Wednesday.
        let mut days = vec![0u32; 30];
        days[29] = 10;
        days[22] = 20;
        let a = weekday_averages(&days, 2);
        // Wednesdays seen: indices 29, 22, 15, 8, 1 = 5 days, total 30.
        assert!((a[2] - 6.0).abs() < 0.001, "{a:?}");
        assert_eq!(a[0], 0.0);
        // Thursday of the day after index 22 is index 23.
        days[23] = 4; // a Thursday
        let b = weekday_averages(&days, 2);
        // Thursdays: indices 23, 16, 9, 2 = 4 days, total 4.
        assert!((b[3] - 1.0).abs() < 0.001, "{b:?}");
    }

    #[test]
    fn the_strip_says_what_the_chart_shows() {
        let mut days = vec![0u32; 30];
        days[29] = 4;
        days[28] = 8;
        days[20] = 1;
        let now = 1_800_000_000;
        let lines = insights(&highlights(&days), now, 0, 30);
        assert_eq!(lines[0].0, "Busiest day");
        assert!(lines[0].1.contains("8 received"), "{lines:?}");
        assert!(lines[1].1.contains("12 received"), "{lines:?}");
        assert!(
            lines[1].1.contains("11 more than the 7 days before (1)"),
            "{lines:?}"
        );
        assert!(lines[2].1.contains("27 of 30"), "{lines:?}");
        let quiet = insights(&highlights(&[0; 30]), now, 0, 30);
        assert_eq!(quiet[0].1, "No mail was received in these days");
        // Busiest today says "today".
        let mut only_today = vec![0u32; 30];
        only_today[29] = 3;
        let l = insights(&highlights(&only_today), now, 0, 30);
        assert!(l[0].1.contains("today"), "{l:?}");
    }

    #[test]
    fn small_shares_are_not_rounded_to_nothing() {
        assert_eq!(percent(0.0), "0%");
        assert_eq!(percent(0.2), "under 1%");
        assert_eq!(percent(3.46), "3.5%");
        assert_eq!(percent(42.4), "42%");
        assert_eq!(percent(99.7), "99%");
        assert_eq!(one_decimal(12.0), "12");
        assert_eq!(one_decimal(12.34), "12.3");
    }
}
