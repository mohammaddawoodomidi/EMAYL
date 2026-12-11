//! The Statistics page: figures about the mail kept on this computer, for all accounts.

use iced::widget::{column, container, row, text};
use iced::{Alignment, Element, Length, Padding};
use mailcore::store::{AccountStats, Stats};

use super::sidebar::group;
use super::ui::{SEMIBOLD, muted, secondary_button, title, wrapped};
use crate::app::{App, Message};
use crate::theme;
use crate::util::{day_month, long_when, weekday_day_month, weekday_index};

fn n(v: u64) -> String {
    group(usize::try_from(v).unwrap_or(usize::MAX))
}

/// One big figure with its label.
fn tile<'a>(label: &'static str, value: u64, hint: &'static str) -> Element<'a, Message> {
    container(
        column![
            text(n(value))
                .size(26)
                .font(SEMIBOLD)
                .color(theme::c().text),
            text(label).size(13).font(SEMIBOLD).color(theme::c().text),
            muted(hint).size(12),
        ]
        .spacing(2),
    )
    .padding(14)
    .width(Length::FillPortion(1))
    .style(theme::card)
    .into()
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
const CHART_H: f32 = 132.0;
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

/// The words under the daily chart: what the shape means.
pub fn day_sentences(h: &Highlights, now: i64, offset: i32, days: usize) -> Vec<String> {
    let mut out = Vec::new();
    match h.busiest {
        Some((i, v)) => {
            let ago = (days.saturating_sub(1 + i)) as i64;
            let when = if ago == 0 {
                "today".to_owned()
            } else {
                weekday_day_month(now - ago * 86_400, offset)
            };
            out.push(format!(
                "Busiest day: {when}, with {} received.",
                n(u64::from(v))
            ));
        }
        None => out.push("No mail was received in these days.".to_owned()),
    }
    let (a, b) = (h.this_week, h.week_before);
    let trend = match a.cmp(&b) {
        std::cmp::Ordering::Greater => format!(
            "{} more than the 7 days before ({}).",
            n(u64::from(a - b)),
            n(u64::from(b))
        ),
        std::cmp::Ordering::Less => format!(
            "{} fewer than the 7 days before ({}).",
            n(u64::from(b - a)),
            n(u64::from(b))
        ),
        std::cmp::Ordering::Equal => {
            format!("the same as the 7 days before ({}).", n(u64::from(b)))
        }
    };
    out.push(format!(
        "Last 7 days: {} received, {trend}",
        n(u64::from(a))
    ));
    out.push(format!(
        "Days with no mail received: {} of {days}.",
        h.quiet_days
    ));
    out
}

fn section<'a>(heading: &'static str, body: Element<'a, Message>) -> Element<'a, Message> {
    container(
        column![
            text(heading).size(15).font(SEMIBOLD).color(theme::c().text),
            body
        ]
        .spacing(12),
    )
    .padding(16)
    .width(Length::Fill)
    .style(theme::card)
    .into()
}

fn account_row<'a>(
    app: &'a App,
    a: &'a AccountStats,
    biggest: u64,
    index: usize,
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
    column![
        row![
            text(name).size(14).font(SEMIBOLD).color(theme::c().text),
            muted(email).size(12),
            iced::widget::space().width(Length::Fill),
            text(format!("{} emails", n(a.messages)))
                .size(14)
                .font(SEMIBOLD)
                .color(theme::c().text),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
        hbar(share, crate::util::account_color(index)),
        muted(format!(
            "{} unread · {} sent · {} starred · {} with attachments · {} in Spam · {} in Trash",
            n(a.unread),
            n(a.sent),
            n(a.starred),
            n(a.with_attachments),
            n(a.spam),
            n(a.trash)
        ))
        .size(12),
    ]
    .spacing(5)
    .into()
}

fn body<'a>(app: &'a App, s: &'a Stats) -> Element<'a, Message> {
    let t = s.totals();
    let tiles = row![
        tile("Emails", t.messages, "different messages"),
        tile("Unread", t.unread, "not opened yet"),
        tile("Sent", t.sent, "written by you"),
        tile("In Spam", t.spam, "kept by your provider"),
    ]
    .spacing(12);

    let received: u32 = s.received_per_day.iter().sum();
    let sent: u32 = s.sent_per_day.iter().sum();
    let days = s.received_per_day.len().max(1);
    let per_day = received as f32 / days as f32;
    let hl = highlights(&s.received_per_day);
    let mut notes = column![].spacing(3);
    for line in day_sentences(&hl, app.now, app.tz, days) {
        notes = notes.push(wrapped(line).size(13).color(theme::c().text));
    }
    let activity = section(
        "Mail per day, last 30 days",
        column![
            wrapped(
                "Each day has two bars: received (left), sent (right). Taller means more messages."
            )
            .size(12)
            .color(theme::c().muted),
            row![
                legend_item(
                    theme::c().accent,
                    format!(
                        "Received {} ({} a day)",
                        group(received as usize),
                        one_decimal(per_day)
                    )
                ),
                legend_item(theme::c().ok, format!("Sent {}", group(sent as usize))),
            ]
            .spacing(18)
            .wrap(),
            day_chart(&s.received_per_day, &s.sent_per_day, app.now, app.tz),
            notes,
        ]
        .spacing(10)
        .into(),
    );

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
        "Which days bring the most mail",
        column![
            wrapped("Average messages received per weekday over the last 30 days.")
                .size(12)
                .color(theme::c().muted),
            weekday_chart(&averages),
            wrapped(week_note).size(13).color(theme::c().text),
        ]
        .spacing(10)
        .into(),
    );

    let placement = section(
        "Where your mail is",
        column![
            wrapped("Everything stored here, by folder. Spam and Trash may be mail you can clear.")
                .size(12)
                .color(theme::c().muted),
            parts_bar(&[
                ("Kept".to_owned(), t.messages, theme::c().accent),
                ("Spam".to_owned(), t.spam, theme::c().warn),
                ("Trash".to_owned(), t.trash, theme::c().muted),
            ]),
        ]
        .spacing(10)
        .into(),
    );

    let biggest = s.accounts.iter().map(|a| a.messages).max().unwrap_or(0);
    let mut per = column![].spacing(14);
    for (i, a) in s.accounts.iter().enumerate() {
        per = per.push(account_row(app, a, biggest, i));
    }
    let accounts = section(
        "By account",
        column![
            wrapped("Bars compare stored emails per account; the line below breaks one down.")
                .size(12)
                .color(theme::c().muted),
            per,
        ]
        .spacing(12)
        .into(),
    );

    let mut people = column![
        wrapped("Who sent you the most messages (you are excluded). Bars compare them with the top sender.")
            .size(12)
            .color(theme::c().muted)
    ]
    .spacing(8);
    if s.top_senders.is_empty() {
        people = people.push(muted("Nobody yet."));
    }
    let most = s.top_senders.iter().map(|w| w.messages).max().unwrap_or(0);
    for who in &s.top_senders {
        let label = if who.name.trim().is_empty() {
            who.address.clone()
        } else {
            format!("{} <{}>", who.name.trim(), who.address)
        };
        let share = if most == 0 {
            0.0
        } else {
            who.messages as f32 / most as f32
        };
        people = people.push(
            column![
                row![
                    text(crate::util::clip(&label, 60))
                        .size(14)
                        .color(theme::c().text),
                    iced::widget::space().width(Length::Fill),
                    text(n(who.messages))
                        .size(14)
                        .font(SEMIBOLD)
                        .color(theme::c().text),
                ]
                .align_y(Alignment::Center),
                hbar(share, theme::c().accent),
            ]
            .spacing(4),
        );
    }
    let senders = section("Who writes to you most", people.into());

    let span = match (t.oldest, t.newest) {
        (Some(a), Some(b)) => format!(
            "The stored mail reaches from {} to {}.",
            long_when(a, app.tz),
            long_when(b, app.tz)
        ),
        _ => String::new(),
    };
    column![
        tiles,
        activity,
        weekdays,
        placement,
        accounts,
        senders,
        wrapped(span).size(12).color(theme::c().muted),
        wrapped("Counted from mail stored here, one copy per message (labels and “All Mail” count once). Trash, Spam and drafts are left out of the first figures. “With attachments” is a good guess from headers, not certain. Nothing leaves your computer.")
            .size(12)
            .color(theme::c().muted),
    ]
    .spacing(12)
    .into()
}

pub fn view(app: &App) -> Element<'_, Message> {
    let mut col = column![
        row![
            title("Statistics"),
            iced::widget::space().width(Length::Fill),
            secondary_button("Count again", Some(Message::ShowStats)),
        ]
        .align_y(Alignment::Center),
        muted("All your accounts together, counted from the mail stored on this computer."),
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
        container(col.spacing(14).max_width(900)).padding(Padding::from([28, 32])),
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
    fn the_sentences_say_what_the_chart_shows() {
        let mut days = vec![0u32; 30];
        days[29] = 4;
        days[28] = 8;
        days[20] = 1;
        let now = 1_800_000_000;
        let lines = day_sentences(&highlights(&days), now, 0, 30);
        assert!(lines[0].starts_with("Busiest day: "), "{lines:?}");
        assert!(lines[0].contains("8 received"), "{lines:?}");
        assert!(lines[1].contains("12 received"), "{lines:?}");
        assert!(
            lines[1].contains("11 more than the 7 days before (1)"),
            "{lines:?}"
        );
        assert!(lines[2].contains("27 of 30"), "{lines:?}");
        let quiet = day_sentences(&highlights(&[0; 30]), now, 0, 30);
        assert_eq!(quiet[0], "No mail was received in these days.");
        // Busiest today says "today".
        let mut only_today = vec![0u32; 30];
        only_today[29] = 3;
        let l = day_sentences(&highlights(&only_today), now, 0, 30);
        assert!(l[0].contains("today"), "{l:?}");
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
