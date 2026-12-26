// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 MDO and Claude. See the LICENSE and NOTICE files.
use iced::widget::{button, column, container, row, text, text_input, toggler};
use iced::{Alignment, Element, Length, Padding};
use mailcore::store::{ListScope, SearchHit, ThreadRow};
use mailcore::syncer::SyncStatus;

use super::sidebar::{folder_label, status_line};
use super::ui::{
    BOLD, SEMIBOLD, account_avatar, banner, danger_tool_button, fill_space, hinted, hline,
    icon_only, muted, one_line, secondary_button, title, tool_button,
};
use crate::actions::{Tool, bulk_plan, hint};
use crate::app::{Action, App, Message, Nav, RemoteState};
use crate::icons::{Icon, icon};
use crate::theme::{self, Tone};
use crate::util::{clip, display_sender, initial, short_when};

fn heading(app: &App) -> String {
    match &app.nav {
        Nav::AllInboxes => "All inboxes".to_owned(),
        Nav::AllStarred => "All starred".to_owned(),
        Nav::Folder { .. } => app
            .current_folder()
            .map_or_else(|| "Mail".to_owned(), folder_label),
    }
}

/// Space between two rows of the list.
const ROW_GAP: f32 = 4.0;

/// Every conversation row has the same height, which is what lets the list draw only the rows
/// that can be seen. The numbers leave a little room above the text, which is at most
/// 56 px high with previews and 37 px without (three lines at 14/13/13 px, or two).
fn row_height(app: &App) -> f32 {
    match (app.prefs.look.previews, app.prefs.look.compact) {
        (true, false) => 78.0,
        (true, true) => 68.0,
        (false, false) => 60.0,
        (false, true) => 50.0,
    }
}

fn centered<'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    container(content)
        .width(Length::Fill)
        .center_y(Length::Fill)
        .into()
}

/// Rows that are drawn above and below what is on screen, so a quick scroll never shows a gap.
const OVERSCAN: usize = 8;
/// A window is never assumed to be shorter than this many logical pixels, because the real
/// height is only learned from the first scroll.
const MIN_VIEWPORT: f32 = 2000.0;

/// The part of `total` rows to draw for the given scroll position: `(first, end)`.
pub fn visible_rows(total: usize, row: f32, scroll: f32, viewport: f32) -> (usize, usize) {
    if total == 0 || row <= 0.0 {
        return (0, 0);
    }
    let stride = row + ROW_GAP;
    let top = scroll.max(0.0);
    let first = ((top / stride).floor() as usize).saturating_sub(OVERSCAN);
    let seen = viewport.max(MIN_VIEWPORT);
    let end = (((top + seen) / stride).ceil() as usize)
        .saturating_add(OVERSCAN)
        .min(total);
    (first.min(end), end)
}

/// A blank block that stands in for `rows` rows that are not drawn.
fn gap<'a>(rows: usize, row: f32) -> Element<'a, Message> {
    let h = rows as f32 * (row + ROW_GAP) - ROW_GAP;
    iced::widget::space().height(h).into()
}

/// Width of the blue mark in front of a conversation that has unread mail.
pub const UNREAD_DOT: f32 = 13.0;

/// The sender's picture. A starred conversation carries a small gold star at the top right,
/// *outside* the round picture: it sits in the corner of the square the picture is in, where
/// the circle is not. Every picture takes the same room, starred or not, so the rows line up.
fn thread_avatar<'a>(app: &'a App, t: &ThreadRow, first: &str) -> Element<'a, Message> {
    let avatar = account_avatar(app, &t.account, initial(first, first), first, AVATAR_PX);
    let below = container(avatar)
        .padding(Padding {
            top: STAR_PX / 2.0,
            ..Padding::ZERO
        })
        .width(AVATAR_BOX_W)
        .height(AVATAR_BOX_H);
    if !t.flagged {
        return below.into();
    }
    iced::widget::stack![
        below,
        container(star_badge())
            .width(AVATAR_BOX_W)
            .height(AVATAR_BOX_H)
            .align_x(iced::alignment::Horizontal::Right)
            .align_y(iced::alignment::Vertical::Top),
    ]
    .width(AVATAR_BOX_W)
    .height(AVATAR_BOX_H)
    .into()
}

/// The sender's round picture, the star's disc, and the room both take together. The star
/// sits in the top right corner of the box, and the picture in the bottom left, so that the
/// disc is just clear of the circle (see the test).
const AVATAR_PX: f32 = 36.0;
const STAR_PX: f32 = 19.0;
const AVATAR_BOX_W: f32 = 50.0;
const AVATAR_BOX_H: f32 = AVATAR_PX + STAR_PX / 2.0;

/// A small gold disc with a dark star in it and a ring in the colour of the row.
pub fn star_badge<'a>() -> Element<'a, Message> {
    container(icon(Icon::StarFilled, 11.0, theme::STAR_ON_GOLD))
        .width(STAR_PX)
        .height(STAR_PX)
        .center_x(STAR_PX)
        .center_y(STAR_PX)
        .style(theme::star_badge)
        .into()
}

fn thread_row<'a>(app: &'a App, t: &'a ThreadRow) -> Element<'a, Message> {
    let selected = app
        .reader
        .as_ref()
        .is_some_and(|r| r.thread_key == t.thread_key);
    let unread = t.unread > 0;
    let who = if t.participants.is_empty() {
        "(unknown)".to_owned()
    } else {
        t.participants.join(", ")
    };
    let first = t.participants.first().cloned().unwrap_or_default();
    let name_font = if unread {
        SEMIBOLD
    } else {
        iced::Font::DEFAULT
    };
    // A conversation of several messages carries a badge: two speech bubbles and the number.
    let has_badge = t.count > 1;
    let badge: Option<Element<'_, Message>> = has_badge.then(|| {
        container(
            row![
                icon(Icon::Thread, 16.0, iced::Color::WHITE),
                text(t.count.to_string())
                    .size(13)
                    .font(BOLD)
                    .color(iced::Color::WHITE),
            ]
            .spacing(4)
            .align_y(Alignment::Center),
        )
        .padding(Padding::from([2, 8]))
        .style(theme::thread_badge)
        .into()
    });
    // On the right, beside the date: the thread badge (a conversation of several messages) and
    // the paperclip. They keep to the right so that the names always have the room that is left.
    // A star is not here: it sits on the sender's picture.
    let mut meta = row![].spacing(8).align_y(Alignment::Center);
    if let Some(badge) = badge {
        meta = meta.push(badge);
    }
    if t.maybe_attachments {
        meta = meta.push(icon(Icon::Paperclip, 16.0, theme::c().faint));
    }
    meta = meta.push(
        text(short_when(t.newest_date, app.now, app.tz))
            .size(12)
            .color(if unread {
                theme::c().accent
            } else {
                theme::c().muted
            }),
    );
    let subject = if t.subject.trim().is_empty() {
        "(no subject)".to_owned()
    } else {
        t.subject.clone()
    };
    // With several accounts, "All inboxes" says which account each conversation belongs to.
    let account_tag: Option<Element<'_, Message>> = (app.accounts.len() > 1
        && matches!(app.nav, Nav::AllInboxes | Nav::AllStarred))
    .then(|| {
        app.accounts
            .iter()
            .position(|a| a.account.id.as_str() == t.account)
            .map(|index| {
                let mark = crate::util::account_mark(index);
                let email = app.accounts[index].account.email.to_string();
                row![
                    container(iced::widget::space())
                        .width(8)
                        .height(8)
                        .style(super::sidebar::account_mark_style(mark)),
                    one_line(clip(&email, 18)).size(11).color(theme::c().muted),
                ]
                .spacing(4)
                .align_y(Alignment::Center)
                .into()
            })
    })
    .flatten();
    let body = column![
        row![
            container(
                one_line(clip(
                    &who,
                    match (app.selecting, has_badge) {
                        (false, false) => 34,
                        (true, false) => 28,
                        (false, true) => 22,
                        (true, true) => 17,
                    }
                ))
                .size(14)
                .font(name_font)
                .color(theme::c().text)
            )
            .width(Length::Fill)
            .clip(true),
            meta
        ]
        .spacing(10)
        .align_y(Alignment::Center),
        row![
            container(
                one_line(clip(
                    &subject,
                    match (app.selecting, account_tag.is_some()) {
                        (false, false) => 44,
                        (true, false) => 38,
                        (false, true) => 30,
                        (true, true) => 24,
                    }
                ))
                .size(13)
                .font(if unread {
                    SEMIBOLD
                } else {
                    iced::Font::DEFAULT
                })
                .color(theme::c().text)
            )
            .width(Length::Fill)
            .clip(true),
        ]
        .push(account_tag.unwrap_or_else(|| iced::widget::space().width(0).into()))
        .spacing(6)
        .align_y(Alignment::Center),
    ]
    .extend(
        (app.prefs.look.previews && !t.preview.trim().is_empty()).then(
            || -> Element<'_, Message> {
                container(
                    one_line(clip(&t.preview, if app.selecting { 42 } else { 50 }))
                        .size(13)
                        .color(theme::c().muted),
                )
                .width(Length::Fill)
                .clip(true)
                .into()
            },
        ),
    )
    .spacing(2)
    .width(Length::Fill);
    if app.selecting {
        let ticked = app.selected.contains(&t.thread_key);
        let row_button = button(centered(
            row![tick_box(ticked), thread_avatar(app, t, &first), body]
                .spacing(10)
                .align_y(Alignment::Center),
        ))
        .width(Length::Fill)
        .height(Length::Fixed(row_height(app)))
        .padding(Padding::from([0, 10]))
        .style(theme::mail_row(ticked))
        .on_press(Message::ToggleSelect(t.thread_key.clone()));
        return right_click_select(t, row_button);
    }
    let dot: Element<'_, Message> = if unread {
        container(iced::widget::space())
            .width(UNREAD_DOT)
            .height(UNREAD_DOT)
            .style(theme::dot(theme::c().accent))
            .into()
    } else {
        container(iced::widget::space())
            .width(UNREAD_DOT)
            .height(UNREAD_DOT)
            .into()
    };
    let row_button = button(centered(
        row![dot, thread_avatar(app, t, &first), body]
            .spacing(10)
            .align_y(Alignment::Center),
    ))
    .width(Length::Fill)
    .height(Length::Fixed(row_height(app)))
    .padding(Padding::from([0, 10]))
    .style(theme::mail_row(selected))
    .on_press(Message::OpenThread(t.thread_key.clone(), scope_for(app)));
    right_click_select(t, row_button)
}

/// A right-click on a conversation starts choosing conversations (or ticks / unticks this one
/// when choosing has already started). The left button still opens or ticks as before.
fn right_click_select<'a>(
    t: &ThreadRow,
    row_button: iced::widget::Button<'a, Message>,
) -> Element<'a, Message> {
    iced::widget::mouse_area(row_button)
        .on_right_press(Message::RightSelect(t.thread_key.clone()))
        .into()
}

fn tick_box<'a>(on: bool) -> Element<'a, Message> {
    container(if on {
        Element::from(icon(Icon::Check, 14.0, iced::Color::WHITE))
    } else {
        iced::widget::space().into()
    })
    .width(22)
    .height(22)
    .center(22)
    .style(theme::tick_box(on))
    .into()
}

/// The top of the list while conversations are being chosen: what is chosen, and what to do.
fn selection_head(app: &App) -> Element<'_, Message> {
    let n = app.selected.len();
    let none = n == 0;
    let count = if none {
        "Choose conversations".to_owned()
    } else if n == 1 {
        "1 selected".to_owned()
    } else {
        format!("{n} selected")
    };
    let all_picked = !app.threads.is_empty() && n >= app.threads.len();
    column![
        row![
            tool_button(Icon::Close, "Done", Some(Message::SelectMode(false))),
            fill_space(),
            text(count).size(14).font(SEMIBOLD).color(theme::c().text),
            fill_space(),
            tool_button(
                Icon::Check,
                if all_picked { "None" } else { "All" },
                Some(if all_picked {
                    Message::SelectNone
                } else {
                    Message::SelectAll
                }),
            ),
        ]
        .align_y(Alignment::Center),
        bulk_buttons(app, none),
    ]
    .spacing(2)
    .padding(Padding {
        top: 10.0,
        right: 10.0,
        bottom: 6.0,
        left: 10.0,
    })
    .into()
}

fn scope_for(app: &App) -> ListScope {
    match &app.nav {
        Nav::AllInboxes => ListScope::AllInboxes,
        Nav::AllStarred => ListScope::AllStarred,
        Nav::Folder { folder_id, .. } => ListScope::Folder(*folder_id),
    }
}

fn hit_row<'a>(app: &'a App, h: &'a SearchHit) -> Element<'a, Message> {
    let m = &h.message;
    let selected = app
        .reader
        .as_ref()
        .is_some_and(|r| r.thread_key == m.thread_key);
    let who = display_sender(&m.from_name, &m.from_addr);
    let subject = if m.subject.trim().is_empty() {
        "(no subject)".to_owned()
    } else {
        m.subject.clone()
    };
    // The matching words are drawn on a coloured background, in the sender, the subject and the
    // text shown below them.
    let who_shown = clip(&who, 40);
    let who_marks = words_in(&who_shown, &h.sender_marks);
    let subject_shown = clip(&subject, 44);
    let subject_marks = words_in(&subject_shown, &h.subject_marks);
    let snip = &h.snippet;
    let snippet = iced::widget::rich_text(marked(&snip.text, &snip.highlights, theme::c().muted))
        .size(13)
        .wrapping(iced::widget::text::Wrapping::None);
    let who_line = iced::widget::rich_text(marked(&who_shown, &who_marks, theme::c().text))
        .size(14)
        .font(SEMIBOLD)
        .wrapping(iced::widget::text::Wrapping::None);
    let subject_line =
        iced::widget::rich_text(marked(&subject_shown, &subject_marks, theme::c().text))
            .size(13)
            .wrapping(iced::widget::text::Wrapping::None);
    let body = column![
        row![
            super::ui::clipped(who_line),
            text(short_when(m.date, app.now, app.tz))
                .size(12)
                .color(theme::c().muted)
        ],
        container(subject_line).width(Length::Fill).clip(true),
        container(snippet).width(Length::Fill).clip(true),
        hit_place(app, h),
    ]
    .spacing(2)
    .width(Length::Fill);
    button(
        row![
            account_avatar(
                app,
                &m.account,
                initial(&m.from_name, &m.from_addr),
                &m.from_addr,
                36.0
            ),
            body
        ]
        .spacing(10)
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .padding(Padding::from([10, 10]))
    .style(theme::mail_row(selected))
    .on_press(Message::OpenThread(
        m.thread_key.clone(),
        ListScope::Folder(m.folder_id),
    ))
    .into()
}

fn attention<'a>(app: &'a App) -> Option<Element<'a, Message>> {
    if app.offline() {
        return Some(banner(
            Tone::Warning,
            Icon::Warning,
            column![
                text("No internet connection")
                    .size(14)
                    .font(SEMIBOLD),
                text(
                    "You can still read your mail. Anything you write is sent when the connection is back; EMAYL retries by itself."
                )
                .size(13)
                .color(theme::c().muted),
                secondary_button("Try again", Some(Message::RetryAll)),
            ]
            .spacing(6)
            .into(),
        ));
    }
    let ids: Vec<&crate::app::AccountState> = match &app.nav {
        Nav::AllInboxes | Nav::AllStarred => app.accounts.iter().collect(),
        Nav::Folder { account, .. } => app.account_state(account).into_iter().collect(),
    };
    for a in ids {
        let who = a.account.email.to_string();
        match &a.status {
            SyncStatus::NeedsAttention { error, advice } => {
                let id = a.account.id.as_str().to_owned();
                return Some(banner(
                    Tone::Danger,
                    Icon::Warning,
                    column![
                        text(format!("Can't connect to {who}"))
                            .size(14)
                            .font(SEMIBOLD),
                        text(advice.to_string()).size(13).color(theme::c().muted),
                        text(clip(error, 160)).size(12).color(theme::c().faint),
                        row![
                            match a.account.auth {
                                mailcore::account::AuthMethod::Password => {
                                    super::ui::primary_button(
                                        "Change password",
                                        Some(Message::AskChangePassword(id.clone())),
                                    )
                                }
                                mailcore::account::AuthMethod::OAuth2 { .. } => {
                                    super::ui::primary_button(
                                        "Sign in again",
                                        Some(Message::ResignIn(id.clone())),
                                    )
                                }
                            },
                            secondary_button("Try again", Some(Message::RetryAccount(id))),
                        ]
                        .spacing(8)
                    ]
                    .spacing(6)
                    .into(),
                ));
            }
            SyncStatus::Offline { advice, .. } => {
                let (line, _) = status_line(&a.status);
                return Some(banner(
                    Tone::Warning,
                    Icon::Warning,
                    column![
                        text(format!("{who}: {line}")).size(14).font(SEMIBOLD),
                        text(clip(advice, 200)).size(13).color(theme::c().muted)
                    ]
                    .spacing(4)
                    .into(),
                ));
            }
            _ => {}
        }
    }
    None
}

fn empty_state<'a>(app: &'a App) -> Element<'a, Message> {
    let syncing = app.accounts.iter().any(|a| {
        !matches!(
            a.status,
            SyncStatus::Online { .. }
                | SyncStatus::NeedsAttention { .. }
                | SyncStatus::Offline { .. }
        )
    });
    let progress: Option<String> = app.accounts.iter().find_map(|a| match &a.status {
        SyncStatus::Syncing(p) => super::sidebar::progress_text(p),
        _ => None,
    });
    let (headline, hint) = if syncing || app.list_loading {
        (
            "Getting your mail…",
            progress.unwrap_or_else(|| "The first download can take a minute.".to_owned()),
        )
    } else if app.unread_only {
        (
            "No unread mail",
            "You are all caught up. Press Unread again to see everything.".to_owned(),
        )
    } else if app.nav == Nav::AllStarred {
        (
            "No starred mail",
            "Star a message and it will be listed here, whichever account it is in.".to_owned(),
        )
    } else {
        (
            "Nothing here",
            "Messages you receive will show up in this list.".to_owned(),
        )
    };
    container(
        column![
            icon(
                if app.nav == Nav::AllStarred {
                    Icon::Star
                } else {
                    Icon::Inbox
                },
                44.0,
                theme::c().faint
            ),
            text(headline).size(16).font(SEMIBOLD),
            muted(hint),
        ]
        .spacing(8)
        .align_x(Alignment::Center),
    )
    .center_x(Length::Fill)
    .padding(Padding {
        top: 70.0,
        ..Padding::ZERO
    })
    .into()
}

pub fn view(app: &App) -> Element<'_, Message> {
    let head: Element<'_, Message> = if app.selecting {
        selection_head(app)
    } else {
        let mut h = row![title(heading(app)), fill_space()];
        if app.hits.is_none() {
            h = h.push(
                iced::widget::button(text("Unread").size(12).font(SEMIBOLD))
                    .padding(Padding::from([5, 10]))
                    .style(if app.unread_only {
                        theme::primary
                    } else {
                        theme::ghost
                    })
                    .on_press(Message::SetUnreadOnly(!app.unread_only)),
            );
        }
        if app.hits.is_none() && !app.threads.is_empty() {
            h = h.push(icon_only(
                Icon::Select,
                theme::c().muted,
                Some(Message::SelectMode(true)),
            ));
        }
        h = h.push(icon_only(
            Icon::Refresh,
            theme::c().muted,
            Some(Message::RefreshNow),
        ));
        // The Lock button is the last one on the right, after Refresh.
        h.push(icon_only(
            Icon::Lock,
            theme::c().muted,
            Some(Message::Lock(crate::lock_flow::LockMsg::Now)),
        ))
        .align_y(Alignment::Center)
        .padding(Padding {
            top: 16.0,
            right: 12.0,
            bottom: 8.0,
            left: 18.0,
        })
        .into()
    };

    let search = row![
        container(icon(Icon::Search, 16.0, theme::c().muted)).padding(Padding {
            left: 4.0,
            ..Padding::ZERO
        }),
        text_input("Search mail", &app.search)
            .id(iced::widget::Id::new(crate::app::SEARCH_INPUT))
            .on_input(Message::SearchChanged)
            .padding(9)
            .size(14)
            .style(theme::search_input)
            .width(Length::Fill),
    ]
    .spacing(6)
    .align_y(Alignment::Center);
    let mut search_box = column![search].spacing(8);
    if !app.search.trim().is_empty() {
        // Where the search looks follows from where you are (see `App::search_scope`); the line
        // says so, with the way to end the search at its end.
        let (label, tone) = match (app.search_scope(), &app.nav) {
            (mailcore::store::SearchScope::Account(id), _) => (
                app.account_state(&id).map_or_else(
                    || "Searching one account".to_owned(),
                    |a| format!("Searching only {}", clip(&a.account.email.to_string(), 30)),
                ),
                theme::c().accent,
            ),
            (_, Nav::AllStarred) if app.accounts.len() > 1 => (
                format!(
                    "Searching starred mail in all {} accounts",
                    app.accounts.len()
                ),
                theme::c().muted,
            ),
            (_, Nav::AllStarred) => ("Searching starred mail".to_owned(), theme::c().muted),
            _ if app.accounts.len() > 1 => (
                format!("Searching all {} accounts", app.accounts.len()),
                theme::c().muted,
            ),
            _ => (String::new(), theme::c().muted),
        };
        let mut scope_row = row![].spacing(5).align_y(Alignment::Center);
        if !label.is_empty() {
            scope_row = scope_row
                .push(icon(Icon::Search, 12.0, tone))
                .push(one_line(label).size(12).color(tone));
        }
        search_box = search_box.push(
            scope_row.push(fill_space()).push(
                button(text("Clear").size(13))
                    .style(theme::ghost)
                    .padding(Padding::from([4, 8]))
                    .on_press(Message::ClearSearch),
            ),
        );
        search_box = search_box.push(hinted(
            row![
                text("Also search on the mail server")
                    .size(13)
                    .color(theme::c().muted),
                toggler(app.server_search)
                    .size(18)
                    .on_toggle(Message::SearchServer),
            ]
            .spacing(8)
            .align_y(Alignment::Center)
            .into(),
            "Searches mail not yet downloaded by asking your mail server. Search words go only to it, over the secure connection. Off: only mail stored here is searched.",
        ));
        if let Some(note) = remote_note(app) {
            search_box = search_box.push(note);
        }
    }

    let mut items = column![].spacing(ROW_GAP).padding(Padding::from([4, 8]));
    if let Some(hits) = &app.hits {
        if hits.is_empty() {
            items = items.push(
                container(
                    column![
                        icon(Icon::Search, 36.0, theme::c().faint),
                        text("No matches").size(16).font(SEMIBOLD),
                        muted("Try fewer or different words.")
                    ]
                    .spacing(8)
                    .align_x(Alignment::Center),
                )
                .center_x(Length::Fill)
                .padding(Padding {
                    top: 60.0,
                    ..Padding::ZERO
                }),
            );
        }
        for h in hits {
            items = items.push(hit_row(app, h));
        }
    } else if app.threads.is_empty() {
        items = items.push(empty_state(app));
    } else {
        // Only the conversations near the visible part are built; blank blocks of the same
        // height stand in for the rest, so a long list costs no more than a short one.
        let row = row_height(app);
        let (first, end) = visible_rows(app.threads.len(), row, app.list_scroll, app.list_height);
        if first > 0 {
            items = items.push(gap(first, row));
        }
        for t in &app.threads[first..end] {
            items = items.push(thread_row(app, t));
        }
        if end < app.threads.len() {
            items = items.push(gap(app.threads.len() - end, row));
        }
        if app.threads.len() >= app.limit {
            items = items.push(
                container(secondary_button("Show more", Some(Message::ShowMore)))
                    .center_x(Length::Fill)
                    .padding(10),
            );
        }
        if let Some(f) = app.current_folder()
            && f.floor_uid > 1
        {
            let label = if app.busy_older {
                "Loading older mail…"
            } else {
                "Load older mail from the server"
            };
            items = items.push(
                container(secondary_button(
                    label,
                    if app.busy_older {
                        None
                    } else {
                        Some(Message::LoadOlder(f.id))
                    },
                ))
                .center_x(Length::Fill)
                .padding(10),
            );
        }
    }

    let mut top = column![
        head,
        container(search_box).padding(Padding {
            left: 14.0,
            right: 14.0,
            bottom: 10.0,
            top: 0.0
        })
    ];
    if let Some(a) = attention(app) {
        top = top.push(container(a).padding(Padding {
            left: 12.0,
            right: 12.0,
            bottom: 8.0,
            top: 0.0,
        }));
    }
    if in_junk_folder(app) {
        top = top.push(container(banner(
            Tone::Warning,
            Icon::Shield,
            text("Your provider put these here as possibly unwanted or unsafe. Be careful with links and attachments. If one is fine, open it and press “Not junk”.")
                .size(13)
                .into(),
        )).padding(Padding {
            left: 12.0,
            right: 12.0,
            bottom: 8.0,
            top: 0.0,
        }));
    }
    container(column![
        top,
        hline(),
        crate::theme::scrolling(items)
            .id(iced::widget::Id::new(crate::app::LIST_SCROLL))
            .on_scroll(|v| Message::ListScrolled(v.absolute_offset().y, v.bounds().height))
            .height(Length::Fill)
    ])
    .width(if app.narrow() {
        Length::Fill
    } else {
        Length::Fixed(app.list_px())
    })
    .height(Length::Fill)
    .style(theme::page)
    .into()
}

/// True when the open folder is a spam folder.
fn in_junk_folder(app: &App) -> bool {
    match &app.nav {
        Nav::Folder { account, folder_id } => app.folders.get(account).is_some_and(|fs| {
            fs.iter()
                .any(|f| f.id == *folder_id && f.role == mailcore::imap::FolderRole::Junk)
        }),
        Nav::AllInboxes | Nav::AllStarred => false,
    }
}

/// The buttons of the selection bar: the ones that make sense in the open kind of folder. A
/// ticked set can mix read and unread, starred and plain, so those come as two buttons each.
fn bulk_buttons(app: &App, none: bool) -> Element<'_, Message> {
    let go = |a: Action| if none { None } else { Some(Message::Bulk(a)) };
    let mut line = row![].spacing(2);
    let mut second = row![].spacing(2);
    for slot in bulk_plan(&app.bulk_ctx()) {
        let (ic, label, action, danger) = match slot.tool {
            Tool::MoveToInbox => (Icon::Inbox, slot.label, Action::MoveToInbox, false),
            Tool::Archive => (Icon::Archive, slot.label, Action::Archive, false),
            Tool::Delete => (Icon::Trash, slot.label, Action::Delete, true),
            Tool::Junk => (Icon::Shield, slot.label, Action::Spam, false),
            Tool::NotJunk => (Icon::Inbox, slot.label, Action::NotSpam, false),
            Tool::Block => continue,
            Tool::Read => {
                // Only what makes a difference: Read for new mail, Unread for mail already
                // read; both only when the chosen conversations are a mix.
                let ctx = app.bulk_ctx();
                if !slot.label.eq("Mark unread") || ctx.mixed_read {
                    second = second.push(hinted(
                        tool_button(Icon::Mail, "Read", go(Action::MarkRead)),
                        "Show the chosen conversations as read.",
                    ));
                }
                if slot.label.eq("Mark unread") || ctx.mixed_read {
                    second = second.push(hinted(
                        tool_button(Icon::Unread, "Unread", go(Action::MarkUnread)),
                        "Show the chosen conversations as new again.",
                    ));
                }
                continue;
            }
            Tool::Star => {
                let ctx = app.bulk_ctx();
                if !slot.label.eq("Unstar") || ctx.mixed_starred {
                    second = second.push(hinted(
                        tool_button(Icon::Star, "Star", go(Action::Star)),
                        "Mark the chosen conversations to find them again in Starred.",
                    ));
                }
                if slot.label.eq("Unstar") || ctx.mixed_starred {
                    second = second.push(hinted(
                        tool_button(Icon::StarFilled, "Unstar", go(Action::Unstar)),
                        "Take the chosen conversations out of Starred.",
                    ));
                }
                continue;
            }
        };
        let press = if slot.enabled { go(action) } else { None };
        let button = if danger {
            danger_tool_button(ic, label, press)
        } else {
            tool_button(ic, label, press)
        };
        line = line.push(hinted(button, slot.reason.unwrap_or_else(|| hint(&slot))));
    }
    column![line.wrap(), second.wrap()].spacing(2).into()
}

/// One quiet line about how the search on the mail servers is going.
fn remote_note(app: &App) -> Option<Element<'_, Message>> {
    if !app.server_search {
        return None;
    }
    let (line, warn) = match &app.remote_state {
        RemoteState::Idle => return None,
        RemoteState::Waiting => (
            "Searching this computer. The mail server is asked next.".to_owned(),
            false,
        ),
        RemoteState::Searching => ("Searching your mail server…".to_owned(), false),
        RemoteState::Done {
            folders,
            skipped_words,
            problems,
        } => {
            let mut t = if *folders == 0 && *problems == 0 {
                "Nothing to ask the server (add a word to search for).".to_owned()
            } else {
                format!(
                    "Searched {} on the server.",
                    if *folders == 1 {
                        "1 folder".to_owned()
                    } else {
                        format!("{folders} folders")
                    }
                )
            };
            if *skipped_words > 0 {
                t.push_str(
                    " Words with accents or other alphabets were only searched on this computer.",
                );
            }
            if *problems > 0 {
                t.push_str(if *problems == 1 {
                    " One folder or account could not be searched."
                } else {
                    " Some folders or accounts could not be searched."
                });
            }
            (t, *problems > 0)
        }
        RemoteState::Failed(e) => (
            format!("The server search did not work: {}", clip(e, 120)),
            true,
        ),
    };
    Some(
        iced::widget::text(line)
            .size(12)
            .color(if warn {
                theme::c().warn
            } else {
                theme::c().muted
            })
            .into(),
    )
}

/// The text cut into pieces, the parts at `ranges` (byte positions) on a coloured background.
fn marked<'a>(
    text: &str,
    ranges: &[std::ops::Range<usize>],
    color: iced::Color,
) -> Vec<iced::widget::text::Span<'a, (), iced::Font>> {
    let mut spans = Vec::new();
    let mut at = 0;
    for r in ranges {
        if r.start >= at
            && r.end <= text.len()
            && text.is_char_boundary(r.start)
            && text.is_char_boundary(r.end)
        {
            if r.start > at {
                spans.push(iced::widget::span(text[at..r.start].to_owned()).color(color));
            }
            spans.push(
                iced::widget::span(text[r.clone()].to_owned())
                    .color(iced::Color::BLACK)
                    .background(theme::c().mark)
                    .padding(iced::Padding::from([0, 1])),
            );
            at = r.end;
        }
    }
    if at < text.len() {
        spans.push(iced::widget::span(text[at..].to_owned()).color(color));
    }
    spans
}

/// Where the words marked in `marks` (a copy of the text as it was searched) are in `shown`
/// (the text as it is drawn, perhaps shortened or put together differently).
fn words_in(shown: &str, marks: &mailcore::store::Snippet) -> Vec<std::ops::Range<usize>> {
    let mut found: Vec<std::ops::Range<usize>> = Vec::new();
    for r in &marks.highlights {
        let Some(word) = marks.text.get(r.clone()).filter(|w| !w.is_empty()) else {
            continue;
        };
        for (at, _) in shown.match_indices(word) {
            found.push(at..at + word.len());
        }
    }
    found.sort_by_key(|r| (r.start, r.end));
    let mut merged: Vec<std::ops::Range<usize>> = Vec::new();
    for r in found {
        match merged.last_mut() {
            Some(last) if r.start <= last.end => last.end = last.end.max(r.end),
            _ => merged.push(r),
        }
    }
    merged
}

/// Where a search result lives: each folder that holds it ("Inbox / All Mail"), and, with
/// several accounts, which account that is.
fn hit_place<'a>(app: &'a App, h: &'a SearchHit) -> Element<'a, Message> {
    let m = &h.message;
    let mut labels: Vec<String> = Vec::new();
    for id in &h.places {
        let label = app
            .folder(&m.account, *id)
            .map_or_else(|| "Folder".to_owned(), folder_label);
        if !labels.contains(&label) {
            labels.push(label);
        }
    }
    let mut line = row![
        icon(Icon::Folder, 12.0, theme::c().muted),
        one_line(clip(&labels.join(" / "), 36))
            .size(12)
            .font(SEMIBOLD)
            .color(theme::c().text),
    ]
    .spacing(5)
    .align_y(Alignment::Center);
    if app.accounts.len() > 1
        && let Some(index) = app
            .accounts
            .iter()
            .position(|a| a.account.id.as_str() == m.account)
    {
        let email = app.accounts[index].account.email.to_string();
        line = line.push(container(iced::widget::space()).width(8).height(8).style(
            super::sidebar::account_mark_style(crate::util::account_mark(index)),
        ));
        line = line.push(one_line(clip(&email, 28)).size(12).color(theme::c().muted));
    }
    line.into()
}

#[cfg(test)]
mod window_tests {
    use super::{ROW_GAP, visible_rows};

    const ROW: f32 = 78.0;

    #[test]
    fn nothing_to_show_builds_nothing() {
        assert_eq!(visible_rows(0, ROW, 0.0, 800.0), (0, 0));
        assert_eq!(visible_rows(0, ROW, 9_999.0, 800.0), (0, 0));
    }

    #[test]
    fn a_short_list_is_built_whole() {
        assert_eq!(visible_rows(20, ROW, 0.0, 800.0), (0, 20));
        assert_eq!(visible_rows(1, ROW, 0.0, 0.0), (0, 1));
    }

    #[test]
    fn a_long_list_builds_a_bounded_window() {
        for scroll in [0.0, 500.0, 40_000.0, 700_000.0] {
            let (first, end) = visible_rows(10_000, ROW, scroll, 800.0);
            assert!(end - first < 80, "window of {} rows", end - first);
        }
    }

    #[test]
    fn the_window_always_covers_what_can_be_seen() {
        let total = 10_000;
        let stride = ROW + ROW_GAP;
        for step in 0..2000 {
            let scroll = step as f32 * 37.3;
            for viewport in [300.0, 800.0, 1500.0, 4000.0] {
                let (first, end) = visible_rows(total, ROW, scroll, viewport);
                let want_first = (scroll / stride) as usize;
                let want_end = (((scroll + viewport) / stride).ceil() as usize).min(total);
                assert!(first <= want_first, "scroll {scroll}: starts at {first}");
                assert!(end >= want_end, "scroll {scroll}: ends at {end}");
                assert!(first <= end && end <= total);
            }
        }
    }

    #[test]
    fn scrolling_past_the_end_or_below_zero_does_not_panic() {
        for scroll in [f32::MAX, 1.0e12, -50.0, f32::NAN, f32::INFINITY] {
            let (first, end) = visible_rows(100, ROW, scroll, 800.0);
            assert!(
                first <= end && end <= 100,
                "scroll {scroll}: {first}..{end}"
            );
        }
    }
}

#[cfg(test)]
mod geometry_tests {
    use super::*;

    #[test]
    fn the_star_disc_is_outside_the_round_picture() {
        // Centre of the picture, centre of the disc, in the box (origin top left).
        let (px, py) = (AVATAR_PX / 2.0, STAR_PX / 2.0 + AVATAR_PX / 2.0);
        let (sx, sy) = (AVATAR_BOX_W - STAR_PX / 2.0, STAR_PX / 2.0);
        let apart = ((sx - px).powi(2) + (sy - py).powi(2)).sqrt();
        assert!(
            apart >= AVATAR_PX / 2.0 + STAR_PX / 2.0,
            "centres are {apart} apart"
        );
        // And the whole of it lies inside the room it is given.
        assert!(sx + STAR_PX / 2.0 <= AVATAR_BOX_W && sy - STAR_PX / 2.0 >= 0.0);
        const { assert!(AVATAR_BOX_H >= STAR_PX / 2.0 + AVATAR_PX) };
    }
}
