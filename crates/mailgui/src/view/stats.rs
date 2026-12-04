//! The Statistics page: figures about the mail kept on this computer, for all accounts.

use iced::widget::{column, container, row, text};
use iced::{Alignment, Element, Length, Padding};
use mailcore::store::{AccountStats, Stats};

use super::sidebar::group;
use super::ui::{SEMIBOLD, muted, secondary_button, title, wrapped};
use crate::app::{App, Message};
use crate::theme;
use crate::util::long_when;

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

/// A flat bar `share` (0..=1) of `full` pixels wide.
fn hbar<'a>(share: f32, color: iced::Color) -> Element<'a, Message> {
    let units = (share.clamp(0.0, 1.0) * 1000.0).round() as u16;
    row![
        container(iced::widget::space())
            .width(Length::FillPortion(units.max(1)))
            .height(8)
            .style(move |_| container::Style {
                background: Some(iced::Background::Color(color)),
                border: iced::Border {
                    radius: 4.0.into(),
                    ..Default::default()
                },
                ..Default::default()
            }),
        iced::widget::space().width(Length::FillPortion(1000u16.saturating_sub(units).max(1))),
    ]
    .into()
}

/// Thirty columns, today on the right. The tallest day fills the height.
fn day_bars<'a>(values: &[u32], color: iced::Color) -> Element<'a, Message> {
    const HEIGHT: f32 = 64.0;
    let max = values.iter().copied().max().unwrap_or(0).max(1);
    let mut cols = row![].spacing(3).align_y(Alignment::End).height(HEIGHT);
    for v in values {
        let h = if *v == 0 {
            2.0
        } else {
            (f32::from(u16::try_from(*v).unwrap_or(u16::MAX))
                / f32::from(u16::try_from(max).unwrap_or(u16::MAX))
                * HEIGHT)
                .max(4.0)
        };
        let faint = *v == 0;
        cols = cols.push(
            container(iced::widget::space())
                .width(Length::Fill)
                .height(h)
                .style(move |_| container::Style {
                    background: Some(iced::Background::Color(if faint {
                        theme::c().border
                    } else {
                        color
                    })),
                    border: iced::Border {
                        radius: 2.0.into(),
                        ..Default::default()
                    },
                    ..Default::default()
                }),
        );
    }
    cols.width(Length::Fill).into()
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
            text(n(a.messages))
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
    let activity = section(
        "The last 30 days",
        column![
            row![
                text(format!("Received: {}", group(received as usize)))
                    .size(13)
                    .font(SEMIBOLD)
                    .color(theme::c().accent),
                muted("per day, today on the right").size(12),
            ]
            .spacing(10),
            day_bars(&s.received_per_day, theme::c().accent),
            text(format!("Sent: {}", group(sent as usize)))
                .size(13)
                .font(SEMIBOLD)
                .color(theme::c().ok),
            day_bars(&s.sent_per_day, theme::c().ok),
        ]
        .spacing(8)
        .into(),
    );

    let biggest = s.accounts.iter().map(|a| a.messages).max().unwrap_or(0);
    let mut per = column![].spacing(14);
    for (i, a) in s.accounts.iter().enumerate() {
        per = per.push(account_row(app, a, biggest, i));
    }
    let accounts = section("By account", per.into());

    let mut people = column![].spacing(8);
    if s.top_senders.is_empty() {
        people = people.push(muted("Nobody yet."));
    }
    for who in &s.top_senders {
        let label = if who.name.trim().is_empty() {
            who.address.clone()
        } else {
            format!("{} <{}>", who.name.trim(), who.address)
        };
        people = people.push(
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
        accounts,
        senders,
        wrapped(span).size(12).color(theme::c().muted),
        wrapped("Counted from the mail stored on this computer, one copy of each message (labels and \"All Mail\" do not count twice). Trash, Spam and drafts are not part of the first figures. \"With attachments\" is a good guess from the message headers, not a certainty. Nothing here leaves your computer.")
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
    container(crate::theme::scrolling(
        container(col.spacing(14).max_width(900)).padding(Padding::from([28, 32])),
    ))
    .width(Length::Fill)
    .height(Length::Fill)
    .style(theme::page)
    .into()
}
