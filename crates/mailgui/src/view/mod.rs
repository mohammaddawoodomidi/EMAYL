// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 MDO and Claude. See the LICENSE and NOTICE files.
//! Drawing the window from the application state.

mod accounts;
mod compose;
mod dialogs;
mod filters;
pub mod list;
mod lock;
pub mod marks;
mod outbox;
mod reader;
pub mod richtext;
pub mod scoped;
pub(super) mod settings;
pub(crate) mod sidebar;
mod stats;
mod templates;
mod ui;
pub mod wheel;
mod wizard;

pub use sidebar::status_line;

/// Width of the handle between two panes (a thin line in its middle).
pub const DIVIDER_PX: f32 = 7.0;

use iced::widget::{button, column, container, row, stack, text};
use iced::{Alignment, Element, Length};

use crate::app::{App, Message, Pane, Screen};
use crate::theme;

fn mailbox(app: &App) -> Element<'_, Message> {
    if app.narrow() {
        // One pane at a time next to the side bar: the list, or the open message with a way
        // back. The side bar stays where it is; only when the window is too small to hold it
        // and a readable message does the message take the whole window.
        return match (&app.reader, app.room_for_sidebar_and_message()) {
            (Some(_), false) => reader::view(app),
            (Some(_), true) => row![
                over(Pane::Side, sidebar::view(app)),
                side_divider(app),
                over(Pane::Reader, reader::view(app))
            ]
            .height(Length::Fill)
            .into(),
            (None, _) => row![
                over(Pane::Side, sidebar::view(app)),
                side_divider(app),
                over(Pane::List, list::view(app))
            ]
            .height(Length::Fill)
            .into(),
        };
    }
    row![
        over(Pane::Side, sidebar::view(app)),
        side_divider(app),
        over(Pane::List, list::view(app)),
        divider(app),
        over(Pane::Reader, reader::view(app))
    ]
    .height(Length::Fill)
    .into()
}

/// Notes which part of the window the pointer is over, so that Page Up/Down, Home and End scroll
/// that part.
fn over<'a>(pane: Pane, content: Element<'a, Message>) -> Element<'a, Message> {
    // Entering, pressing in and scrolling over a part all mark it, so the keys follow what the
    // person is working with even when the pointer has been resting there since before.
    iced::widget::mouse_area(content)
        .on_enter(Message::PaneEntered(pane))
        .on_press(Message::PaneEntered(pane))
        .on_scroll(move |_| Message::PaneEntered(pane))
        .into()
}

/// The line between the list and the message. Dragging it sideways changes how wide the list
/// is (so how wide the message is); a double-click puts the width back to the one chosen in
/// Settings. The handle is 7 px wide with the line in the middle, so it is easy to catch.
fn divider(app: &App) -> Element<'_, Message> {
    let line = container(iced::widget::space())
        .width(1)
        .height(Length::Fill)
        .style(if app.pane_drag {
            theme::drag_line
        } else {
            theme::pane_edge
        });
    let pill = container(iced::widget::space())
        .width(3)
        .height(36)
        .style(theme::grip_pill);
    iced::widget::mouse_area(
        container(iced::widget::stack![
            container(line).center_x(Length::Fill),
            container(pill).center(Length::Fill)
        ])
        .width(DIVIDER_PX)
        .height(Length::Fill),
    )
    .on_press(Message::PaneDragStart)
    .on_double_click(Message::PaneReset)
    .interaction(iced::mouse::Interaction::ResizingHorizontally)
    .into()
}

/// The line between the side bar and the rest. Dragging it sideways changes the side bar's
/// width; a double-click puts it back to the usual width.
fn side_divider(app: &App) -> Element<'_, Message> {
    let line = container(iced::widget::space())
        .width(1)
        .height(Length::Fill)
        .style(if app.side_drag {
            theme::drag_line
        } else {
            theme::pane_edge
        });
    iced::widget::mouse_area(
        container(line)
            .center_x(Length::Fill)
            .width(DIVIDER_PX)
            .height(Length::Fill),
    )
    .on_press(Message::SideDragStart)
    .on_double_click(Message::SideReset)
    .interaction(iced::mouse::Interaction::ResizingHorizontally)
    .into()
}

fn with_sidebar<'a>(app: &'a App, content: Element<'a, Message>) -> Element<'a, Message> {
    row![
        sidebar::view(app),
        side_divider(app),
        column![back_bar(app), ui::hline(), content]
            .width(Length::Fill)
            .height(Length::Fill)
    ]
    .height(Length::Fill)
    .into()
}

/// The way home, on every screen that is not the mail list itself.
fn back_bar(app: &App) -> Element<'_, Message> {
    let (label, go) = match app.screen {
        Screen::AddAccount { .. } if !app.accounts.is_empty() => {
            ("Back to accounts", Message::BackToAccounts)
        }
        Screen::Filters | Screen::Templates => ("Back to settings", Message::ShowSettings),
        _ => ("Back to mail", Message::ShowMailbox),
    };
    container(
        button(
            row![
                crate::icons::icon(crate::icons::Icon::ChevronLeft, 16.0, theme::c().accent),
                text(label)
                    .size(14)
                    .font(ui::SEMIBOLD)
                    .color(theme::c().accent)
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .padding(iced::Padding::from([6, 12]))
        .style(theme::ghost)
        .on_press(go),
    )
    .padding(iced::Padding::from([6, 12]))
    .width(Length::Fill)
    .into()
}

fn fatal(text_: &str) -> Element<'_, Message> {
    container(
        container(
            column![
                text("EMAYL cannot start").size(24).font(ui::SEMIBOLD),
                text(text_).size(14).color(theme::c().muted),
                text("Your server mail is unaffected. Reopen EMAYL; if it persists, check that your user folder is writable and the disk is not full.").size(14).color(theme::c().muted),
            ]
            .spacing(14)
            .align_x(Alignment::Start),
        )
        .padding(32)
        .width(520)
        .style(theme::card),
    )
    .center(Length::Fill)
    .style(theme::ground)
    .into()
}

/// A thin line at the top when a newer version exists. It only tells; "Download" opens the
/// release page in the web browser.
fn update_bar(app: &App) -> Option<Element<'_, Message>> {
    let r = app.update.as_ref()?;
    if app.update_dismissed || !app.prefs.check_updates || matches!(app.screen, Screen::Locked) {
        return None;
    }
    Some(
        container(
            row![
                crate::icons::icon(crate::icons::Icon::Check, 16.0, theme::c().accent),
                text(format!("EMAYL {} is available.", r.version)).size(14),
                ui::primary_button("Download", Some(Message::OpenLink(r.url.clone()))),
                ui::secondary_button("Later", Some(Message::DismissUpdate)),
            ]
            .spacing(12)
            .align_y(Alignment::Center)
            .wrap(),
        )
        .padding(iced::Padding::from([6, 14]))
        .width(Length::Fill)
        .style(theme::tooltip_box)
        .into(),
    )
}

pub fn view(app: &App) -> Element<'_, Message> {
    // Every frame starts by choosing the colours, so a change of theme shows at once.
    theme::use_colors(app.colors());
    if let Some(f) = &app.fatal {
        return fatal(f);
    }
    let base: Element<'_, Message> = match &app.screen {
        Screen::Mailbox => mailbox(app),
        Screen::AddAccount { first: true } => wizard::view(app, true),
        Screen::AddAccount { first: false } => with_sidebar(app, wizard::view(app, false)),
        Screen::Accounts => with_sidebar(app, accounts::view(app)),
        Screen::Compose => with_sidebar(app, compose::view(app)),
        Screen::Outbox => with_sidebar(app, outbox::view(app)),
        Screen::Stats => with_sidebar(app, stats::view(app)),
        Screen::Settings => with_sidebar(app, settings::view(app)),
        Screen::Filters => with_sidebar(app, filters::view(app)),
        Screen::Templates => with_sidebar(app, templates::view(app)),
        Screen::Locked => lock::view(app),
    };
    let base = match update_bar(app) {
        Some(bar) => column![bar, base].height(Length::Fill).into(),
        None => base,
    };
    // Only the screen itself scrolls faster; pop-ups and messages on top keep the plain speed.
    let base = wheel::faster(base);
    let mut layers = stack![
        container(base)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(theme::ground)
    ];
    if let Some(d) = &app.dialog {
        layers = layers.push(dialogs::overlay(app, d));
    }
    if let Some(u) = &app.undo {
        layers = layers.push(dialogs::undo_bar(u, app.now));
    }
    if let Some(t) = &app.toast {
        layers = layers.push(dialogs::toast(t));
    }
    layers.into()
}
