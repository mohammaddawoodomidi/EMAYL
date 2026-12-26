// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 MDO and Claude. See the LICENSE and NOTICE files.
use std::time::Duration;

use iced::widget::{button, column, container, row, text};
use iced::{Alignment, Element, Length, Padding};
use mailcore::imap::FolderRole;
use mailcore::store::FolderRow;
use mailcore::syncer::{SyncProgress, SyncStatus};

use super::ui::{SEMIBOLD, clipped, fill_space, one_line};
use crate::app::{App, Message, Nav, Screen};
use crate::compose_flow::{ComposeMsg, OutboxMsg, outbox_counts};
use crate::icons::{Icon, icon};
use crate::theme;
use crate::util::initial;

fn role_icon(role: FolderRole) -> Icon {
    match role {
        FolderRole::Inbox => Icon::Inbox,
        FolderRole::Sent => Icon::Send,
        FolderRole::Drafts => Icon::Draft,
        FolderRole::Archive | FolderRole::All => Icon::Archive,
        FolderRole::Trash => Icon::Trash,
        FolderRole::Junk => Icon::Shield,
        _ => Icon::Folder,
    }
}

fn role_rank(role: FolderRole) -> u8 {
    match role {
        FolderRole::Inbox => 0,
        FolderRole::Drafts => 1,
        FolderRole::Sent => 2,
        FolderRole::Archive => 3,
        FolderRole::All => 4,
        FolderRole::Junk => 5,
        FolderRole::Trash => 6,
        _ => 7,
    }
}

/// Folders worth showing, in a familiar order.
pub fn visible_folders(folders: &[FolderRow]) -> Vec<&FolderRow> {
    let mut v: Vec<&FolderRow> = folders
        .iter()
        .filter(|f| f.selectable && !matches!(f.role, FolderRole::Flagged | FolderRole::Important))
        .collect();
    v.sort_by(|a, b| {
        role_rank(a.role).cmp(&role_rank(b.role)).then_with(|| {
            a.display_name
                .to_lowercase()
                .cmp(&b.display_name.to_lowercase())
        })
    });
    v
}

pub fn folder_label(f: &FolderRow) -> String {
    if f.role == FolderRole::Inbox {
        "Inbox".to_owned()
    } else {
        mailcore::imap::folder::pretty_name(&f.display_name)
    }
}

/// Short text and a colour for the account's connection state.
pub fn status_line(s: &SyncStatus) -> (String, iced::Color) {
    match s {
        SyncStatus::Starting | SyncStatus::Connecting => ("Connecting…".into(), theme::c().warn),
        SyncStatus::Syncing(p) => (
            match short_progress(p) {
                Some(t) => t,
                None => "Syncing…".into(),
            },
            theme::c().accent,
        ),
        SyncStatus::Online {
            pending_actions, ..
        } => {
            if *pending_actions > 0 {
                (
                    format!("Sending {pending_actions} change(s)…"),
                    theme::c().accent,
                )
            } else {
                ("Up to date".into(), theme::c().ok)
            }
        }
        SyncStatus::Offline { retry_in, .. } => (
            format!("Offline · retrying in {}", wait_text(*retry_in)),
            theme::c().faint,
        ),
        SyncStatus::NeedsAttention { .. } => ("Needs your attention".into(), theme::c().danger),
        SyncStatus::Stopped => ("Stopped".into(), theme::c().faint),
    }
}

/// "Downloading 340 of 1,000" while a folder is being filled.
fn short_progress(p: &SyncProgress) -> Option<String> {
    (p.messages_total > 0).then(|| {
        format!(
            "Downloading {} of {}",
            group(p.messages_done),
            group(p.messages_total)
        )
    })
}

/// The longer line for the empty list: which folder, how far, how many folders.
pub fn progress_text(p: &SyncProgress) -> Option<String> {
    if p.folder.is_empty() {
        return None;
    }
    let name = if p.folder.eq_ignore_ascii_case("inbox") {
        "Inbox"
    } else {
        p.folder.as_str()
    };
    let mut t = format!("Downloading {name}");
    if p.messages_total > 0 {
        t.push_str(&format!(
            ": {} of {} messages",
            group(p.messages_done),
            group(p.messages_total)
        ));
    }
    if p.folders_total > 1 {
        t.push_str(&format!(
            " · folder {} of {}",
            (p.folders_done + 1).min(p.folders_total),
            p.folders_total
        ));
    }
    Some(t)
}

/// 1234 -> "1,234".
pub fn group(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn wait_text(d: Duration) -> String {
    let s = d.as_secs();
    if s < 90 {
        format!("{s}s")
    } else {
        format!("{} min", s.div_ceil(60))
    }
}

/// The small number beside an account's name: how many different emails it holds here. Hidden
/// until the first count is known.
fn total_note<'a>(app: &App, id: &str) -> Element<'a, Message> {
    let Some(totals) = &app.totals else {
        return iced::widget::space().width(0).into();
    };
    let n = totals.get(id).copied().unwrap_or(0);
    iced::widget::tooltip(
        text(group(usize::try_from(n).unwrap_or(usize::MAX)))
            .size(11)
            .color(theme::c().muted),
        container(
            text("Emails of this account on this computer (Trash, Spam and drafts not counted)")
                .size(12),
        )
        .padding(Padding::from([4, 8]))
        .style(theme::tooltip_box),
        iced::widget::tooltip::Position::Bottom,
    )
    .into()
}

/// A small shield beside an account's name while it has unread mail in Spam: the folder may be
/// folded away, and nothing else would tell.
fn spam_note<'a>(app: &App, id: &str) -> Element<'a, Message> {
    let n = junk_unread(app.folders.get(id).map_or(&[][..], Vec::as_slice));
    if n == 0 {
        return iced::widget::space().width(0).into();
    }
    iced::widget::tooltip(
        icon(Icon::Shield, 14.0, theme::c().warn),
        container(
            text(if n == 1 {
                "1 new message in Spam".to_owned()
            } else {
                format!("{n} new messages in Spam")
            })
            .size(12),
        )
        .padding(Padding::from([4, 8]))
        .style(theme::tooltip_box),
        iced::widget::tooltip::Position::Bottom,
    )
    .into()
}

/// Unread messages in the spam folders of one account.
pub fn junk_unread(folders: &[FolderRow]) -> u32 {
    folders
        .iter()
        .filter(|f| f.role == FolderRole::Junk)
        .map(|f| f.unread)
        .sum()
}

fn badge<'a>(n: u32, warn: bool) -> Element<'a, Message> {
    if n == 0 {
        return fill_space();
    }
    container(
        text(if n > 999 {
            "999+".to_owned()
        } else {
            n.to_string()
        })
        .size(11)
        .font(SEMIBOLD)
        .color(if warn {
            theme::c().warn
        } else {
            theme::c().accent
        }),
    )
    .padding(Padding::from([1, 7]))
    .style(move |_| iced::widget::container::Style {
        background: Some(iced::Background::Color(if warn {
            theme::c().warn_soft
        } else {
            theme::c().accent_soft
        })),
        border: iced::Border {
            radius: 999.0.into(),
            ..Default::default()
        },
        ..Default::default()
    })
    .into()
}

fn nav_item<'a>(
    ic: Icon,
    label: String,
    count: u32,
    warn: bool,
    selected: bool,
    account: Option<iced::Color>,
    on_press: Message,
) -> Element<'a, Message> {
    let tint = account.unwrap_or(if selected {
        theme::c().accent
    } else {
        theme::c().muted
    });
    button(
        row![
            icon(ic, 17.0, tint),
            one_line(label).size(14).font(if selected || count > 0 {
                SEMIBOLD
            } else {
                iced::Font::DEFAULT
            }),
            fill_space(),
            badge(count, warn)
        ]
        .spacing(10)
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .padding(Padding::from([8, 10]))
    .style(theme::row(selected))
    .on_press(on_press)
    .into()
}

/// The look of an account's mark: round or square, in the account's colour.
pub fn account_mark_style(
    m: crate::util::AccountMark,
) -> Box<dyn Fn(&iced::Theme) -> container::Style> {
    if m.square {
        Box::new(theme::square_dot(m.color))
    } else {
        Box::new(theme::dot(m.color))
    }
}

/// One of the coloured entries at the bottom of the side bar: a square of the tool's own colour
/// holding a white icon, then the name, on a row that is lightly tinted in the same colour.
fn tool_item<'a>(
    tool: theme::Tool,
    ic: Icon,
    label: &'static str,
    count: u32,
    selected: bool,
    on_press: Message,
) -> Element<'a, Message> {
    let color = tool.color();
    button(
        row![
            container(icon(ic, 15.0, theme::WHITE))
                .width(26)
                .height(26)
                .center_x(26)
                .center_y(26)
                .style(theme::tool_tile(color)),
            one_line(label.to_owned()).size(14).font(SEMIBOLD),
            fill_space(),
            badge(count, false)
        ]
        .spacing(10)
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .padding(Padding::from([5, 8]))
    .style(theme::tool_row(color, selected))
    .on_press(on_press)
    .into()
}

pub fn view(app: &App) -> Element<'_, Message> {
    let mut col = column![].spacing(2).padding(Padding::from([0, 10]));
    // Home is always there, so there is always a way back to the mail.
    col = col.push(nav_item(
        if app.accounts.len() > 1 {
            Icon::Inbox
        } else {
            Icon::Home
        },
        if app.accounts.len() > 1 {
            "All inboxes".into()
        } else {
            "Home".into()
        },
        app.unread_inboxes(),
        false,
        app.nav == Nav::AllInboxes && app.screen == Screen::Mailbox,
        None,
        Message::Go(Nav::AllInboxes),
    ));
    // Every starred message of every account in one list (the same messages, not copies).
    col = col.push(nav_item(
        Icon::Star,
        if app.accounts.len() > 1 {
            "All starred".into()
        } else {
            "Starred".into()
        },
        0,
        false,
        app.nav == Nav::AllStarred && app.screen == Screen::Mailbox,
        None,
        Message::Go(Nav::AllStarred),
    ));
    let several = app.accounts.len() > 1;
    for (index, a) in app.accounts.iter().enumerate() {
        let id = a.account.id.as_str();
        let (status, color) = status_line(&a.status);
        // With several accounts each one has its own colour and a round mark with its first
        // letter; its folders carry the same colour, so it is clear whose folder is whose.
        let account_mark = crate::util::account_mark(index);
        let mark_color = account_mark.color;
        let mark: Element<'_, Message> = container(
            text(initial(
                &a.account.display_name,
                &a.account.email.to_string(),
            ))
            .size(11)
            .font(SEMIBOLD)
            .color(iced::Color::WHITE),
        )
        .width(20)
        .height(20)
        .center_x(20)
        .center_y(20)
        .style(account_mark_style(account_mark))
        .into();
        // An account takes one line. The address is a second line only where it is needed to tell
        // accounts apart (two with the same name, or no name), and the state is a line only when
        // it is not "up to date"; both are also in the hover note. The texts are cut at the edge
        // of their space: a long address never runs under the fold button on the right.
        let name = a.account.display_name.trim();
        let same_name =
            app.accounts.iter().enumerate().any(|(i, o)| {
                i != index && o.account.display_name.trim().eq_ignore_ascii_case(name)
            });
        let calm = matches!(
            &a.status,
            SyncStatus::Online {
                pending_actions: 0,
                ..
            }
        );
        let email = a.account.email.to_string();
        let shown_name = if name.is_empty() {
            email.clone()
        } else {
            name.to_owned()
        };
        let mut lines = column![
            row![
                clipped(
                    one_line(shown_name)
                        .size(13)
                        .font(SEMIBOLD)
                        .color(theme::c().text)
                ),
                spam_note(app, id),
                total_note(app, id),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        ]
        .spacing(1)
        .width(Length::Fill);
        if (!several || same_name) && !name.is_empty() {
            lines = lines.push(clipped(
                one_line(email.clone()).size(11).color(theme::c().muted),
            ));
        }
        if !calm {
            lines = lines.push(clipped(one_line(status.clone()).size(11).color(color)));
        }
        let note = format!("{email}\n{status}");
        let heading = row![
            mark,
            iced::widget::tooltip(
                lines,
                container(text(note).size(12))
                    .padding(Padding::from([4, 8]))
                    .style(theme::tooltip_box),
                iced::widget::tooltip::Position::Bottom,
            )
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        // Folded is the default. With one account there is nothing to fold.
        let open = !several || app.prefs.open_accounts.contains(id);
        if several {
            // Pressing the name opens the account (its inbox), pressing it again folds it and shows all inboxes; the arrow on
            // the right only folds and unfolds. A folded account still shows its unread count.
            let inbox_unread = app
                .folders
                .get(id)
                .and_then(|f| f.iter().find(|f| f.role == FolderRole::Inbox))
                .map_or(0, |f| f.unread);
            let holds_selection = app.screen == Screen::Mailbox
                && matches!(&app.nav, Nav::Folder { account, .. } if account == id);
            let name_button = button(
                row![
                    heading.width(Length::Fill),
                    // Nothing to show: no element at all, so the name keeps the whole width.
                    if open || inbox_unread == 0 {
                        iced::widget::space().width(0).into()
                    } else {
                        badge(inbox_unread, false)
                    },
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .padding(Padding::from([5, 8]))
            .style(theme::row(holds_selection && !open))
            .on_press(Message::ClickAccount(id.to_owned()));
            let fold_button = button(
                container(icon(
                    if open {
                        Icon::ChevronDown
                    } else {
                        Icon::ChevronRight
                    },
                    16.0,
                    theme::c().muted,
                ))
                .center_x(Length::Shrink)
                .center_y(Length::Shrink),
            )
            .padding(Padding::from([8, 8]))
            .style(theme::row(false))
            .on_press(Message::ToggleAccount(id.to_owned()));
            col = col.push(
                row![name_button, fold_button]
                    .spacing(2)
                    .align_y(Alignment::Center),
            );
        } else {
            col = col.push(heading.padding(Padding {
                top: 10.0,
                left: 10.0,
                bottom: 4.0,
                right: 4.0,
            }));
        }
        if open && let Some(folders) = app.folders.get(id) {
            for f in visible_folders(folders) {
                let selected = app.screen == Screen::Mailbox
                    && app.nav
                        == (Nav::Folder {
                            account: id.to_owned(),
                            folder_id: f.id,
                        });
                let count = if matches!(f.role, FolderRole::Sent | FolderRole::Trash) {
                    0
                } else {
                    f.unread
                };
                // New mail in Spam is flagged in the warning colour, so it is not overlooked.
                let warn = f.role == FolderRole::Junk;
                col = col.push(nav_item(
                    role_icon(f.role),
                    folder_label(f),
                    count,
                    warn,
                    selected,
                    several.then_some(mark_color),
                    Message::Go(Nav::Folder {
                        account: id.to_owned(),
                        folder_id: f.id,
                    }),
                ));
            }
        }
    }

    let top = row![
        icon(Icon::Mail, 22.0, theme::c().accent),
        text("EMAYL").size(18).font(SEMIBOLD).color(theme::c().text)
    ]
    .spacing(10)
    .align_y(Alignment::Center)
    .padding(Padding {
        top: 18.0,
        left: 20.0,
        bottom: 14.0,
        right: 10.0,
    });

    let (waiting, problems) = outbox_counts(&app.outbox);
    let outbox_count = u32::try_from(waiting + problems + app.drafts.len()).unwrap_or(u32::MAX);
    let writing: Element<'_, Message> = match &app.compose {
        Some(c) if app.screen != Screen::Compose => nav_item(
            Icon::Draft,
            if c.subject.trim().is_empty() {
                "Message being written".to_owned()
            } else {
                crate::util::clip(&c.subject, 24)
            },
            0,
            false,
            false,
            None,
            Message::Compose(ComposeMsg::Show),
        ),
        _ => iced::widget::space().height(0).into(),
    };
    let write_button = container(
        button(
            row![
                icon(Icon::Compose, 16.0, theme::WHITE),
                text("Write").size(14).font(SEMIBOLD)
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .padding(Padding::from([10, 14]))
        .style(theme::primary)
        .on_press_maybe((!app.accounts.is_empty()).then_some(Message::Compose(ComposeMsg::New))),
    )
    .padding(Padding {
        top: 0.0,
        right: 10.0,
        bottom: 8.0,
        left: 10.0,
    });

    let bottom = column![
        writing,
        tool_item(
            theme::Tool::Outbox,
            if problems > 0 {
                Icon::Warning
            } else {
                Icon::Send
            },
            "Outbox",
            outbox_count,
            app.screen == Screen::Outbox,
            Message::Outbox(OutboxMsg::Show),
        ),
        tool_item(
            theme::Tool::Stats,
            Icon::Chart,
            "Statistics",
            0,
            app.screen == Screen::Stats,
            Message::ShowStats,
        ),
        tool_item(
            theme::Tool::Accounts,
            Icon::User,
            "Accounts",
            0,
            matches!(app.screen, Screen::Accounts | Screen::AddAccount { .. }),
            Message::ShowAccounts,
        ),
        tool_item(
            theme::Tool::Settings,
            Icon::Settings,
            "Settings",
            0,
            app.screen == Screen::Settings,
            Message::ShowSettings,
        ),
    ]
    .spacing(4)
    .padding(Padding::from([10, 10]));

    container(column![
        top,
        write_button,
        crate::theme::scrolling(col)
            .id(iced::widget::Id::new(crate::app::SIDE_SCROLL))
            .height(Length::Fill),
        bottom
    ])
    .width(app.side_px())
    .height(Length::Fill)
    .style(theme::sidebar)
    .into()
}

#[cfg(test)]
mod progress_tests {
    use super::*;

    fn p(folder: &str, done: usize, total: usize, fd: usize, ft: usize) -> SyncProgress {
        SyncProgress {
            folder: folder.into(),
            folders_done: fd,
            folders_total: ft,
            messages_done: done,
            messages_total: total,
            stored_total: done,
        }
    }

    #[test]
    fn numbers_get_thousands_separators() {
        assert_eq!(group(0), "0");
        assert_eq!(group(999), "999");
        assert_eq!(group(1000), "1,000");
        assert_eq!(group(1234567), "1,234,567");
    }

    #[test]
    fn progress_lines_read_naturally() {
        assert_eq!(
            progress_text(&p("INBOX", 340, 1000, 0, 4)).as_deref(),
            Some("Downloading Inbox: 340 of 1,000 messages · folder 1 of 4")
        );
        assert_eq!(progress_text(&SyncProgress::default()), None);
        assert_eq!(
            short_progress(&p("INBOX", 5, 10, 0, 1)).as_deref(),
            Some("Downloading 5 of 10")
        );
        assert_eq!(short_progress(&p("INBOX", 0, 0, 0, 1)), None);
        // Never "folder 5 of 4".
        assert_eq!(
            progress_text(&p("Sent", 1, 2, 4, 4)).as_deref(),
            Some("Downloading Sent: 1 of 2 messages · folder 4 of 4")
        );
    }
}
