// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 MDO and Claude. See the LICENSE and NOTICE files.
use iced::widget::{button, column, container, row, text};
use iced::{Alignment, Element, Length, Padding};
use mailcore::render::{AttachmentRisk, RenderedMessage, Severity};
use mailcore::store::MessageRow;

use super::marks::Marks;
use super::richtext;
use super::ui::{
    BOLD, SEMIBOLD, account_avatar, at_start, banner, clipped, danger_tool_button, hinted, hline,
    is_rtl, muted, one_line, secondary_button, tool_button, wrapped,
};
use crate::actions::{Slot, Tool, hint, plan};
use crate::app::{Action, App, BodyState, Message, Reader};
use crate::compose_flow::ComposeMsg;
use crate::icons::{Icon, icon};
use crate::theme::{self, Tone};
use crate::util::{clip, display_sender, initial, long_when, short_when, size_text};
use mailcore::replies::ReplyKind;

fn empty<'a>() -> Element<'a, Message> {
    container(
        column![
            icon(Icon::Mail, 56.0, theme::c().border),
            text("Select a message to read")
                .size(16)
                .color(theme::c().muted)
        ]
        .spacing(12)
        .align_x(Alignment::Center),
    )
    .center(Length::Fill)
    .into()
}

/// What pressing the button does. Read and star say exactly what they do (never "toggle"), so a
/// click always does what the label promised.
fn press_of(slot: &Slot) -> Message {
    match slot.tool {
        Tool::MoveToInbox => Message::Act(Action::MoveToInbox),
        Tool::Archive => Message::Act(Action::Archive),
        Tool::Delete => Message::Act(Action::Delete),
        Tool::Junk => Message::Act(Action::Spam),
        Tool::NotJunk => Message::Act(Action::NotSpam),
        Tool::Block => Message::Data(crate::userdata_flow::DataMsg::BlockSender),
        Tool::Read if slot.label == "Mark unread" => Message::Act(Action::MarkUnread),
        Tool::Read => Message::Act(Action::MarkRead),
        Tool::Star if slot.label == "Unstar" => Message::Act(Action::Unstar),
        Tool::Star => Message::Act(Action::Star),
    }
}

fn toolbar<'a>(app: &'a App, r: &'a Reader, back: bool) -> Element<'a, Message> {
    let mut bar = row![].spacing(2).align_y(Alignment::Center);
    if back {
        bar = bar.push(tool_button(
            Icon::ChevronLeft,
            "Back",
            Some(Message::CloseReader),
        ));
    }
    match app.reader_ctx(r) {
        Some(ctx) => {
            // The slots live as long as the view is drawn.
            for slot in plan(&ctx) {
                let press = press_of(&slot);
                bar = bar.push(slot_button(slot, press));
            }
        }
        // Nothing in the open folder to act on (the conversation only has mail elsewhere).
        None => {
            bar = bar.push(muted("Nothing here to act on.").size(13));
        }
    }
    container(
        bar.padding(Padding::from([8, 14]))
            // In a narrow window the buttons go on a second line instead of falling off the edge.
            .wrap()
            .vertical_spacing(2),
    )
    .into()
}

/// One button of the toolbar, as the folder rules (see `actions`) describe it.
fn slot_button<'a>(slot: Slot, press: Message) -> Element<'a, Message> {
    let enabled = slot.enabled.then_some(press);
    let note = slot.reason.unwrap_or_else(|| hint(&slot));
    let button = match slot.tool {
        Tool::Delete => danger_tool_button(Icon::Trash, slot.label, enabled),
        Tool::Block => danger_tool_button(Icon::Close, slot.label, enabled),
        Tool::Star => star_button(slot.label == "Unstar", slot.label, enabled),
        Tool::Archive => tool_button(Icon::Archive, slot.label, enabled),
        Tool::Junk => tool_button(Icon::Shield, slot.label, enabled),
        Tool::NotJunk | Tool::MoveToInbox => tool_button(Icon::Inbox, slot.label, enabled),
        Tool::Read => tool_button(
            if slot.label == "Mark unread" {
                Icon::Unread
            } else {
                Icon::Mail
            },
            slot.label,
            enabled,
        ),
    };
    hinted(button, note)
}

/// The star in the toolbar: larger than the other marks, and gold while the conversation is
/// starred, so that the state can be read at a glance.
fn star_button<'a>(
    starred: bool,
    label: &'static str,
    press: Option<Message>,
) -> Element<'a, Message> {
    button(
        row![
            icon(
                if starred {
                    Icon::StarFilled
                } else {
                    Icon::Star
                },
                22.0,
                if starred {
                    theme::c().star
                } else {
                    theme::c().muted
                },
            ),
            text(label).size(13),
        ]
        .spacing(6)
        .align_y(Alignment::Center),
    )
    .padding(Padding::from([5, 10]))
    .style(theme::ghost)
    .on_press_maybe(press)
    .into()
}

fn tone_of(s: Severity) -> Tone {
    match s {
        Severity::Info => Tone::Info,
        Severity::Caution => Tone::Warning,
        Severity::Warning => Tone::Danger,
    }
}

fn people(list: &[mailcore::render::Person]) -> String {
    let names: Vec<String> = list
        .iter()
        .take(3)
        .map(|p| display_sender(&p.name, &p.address))
        .collect();
    let extra = list.len().saturating_sub(3);
    let mut s = names.join(", ");
    if extra > 0 {
        s.push_str(&format!(" +{extra}"));
    }
    s
}

fn collapsed<'a>(app: &'a App, m: &'a MessageRow) -> Element<'a, Message> {
    let who = display_sender(&m.from_name, &m.from_addr);
    button(
        row![
            account_avatar(
                app,
                &m.account,
                initial(&m.from_name, &m.from_addr),
                &m.from_addr,
                32.0
            ),
            column![
                clipped(one_line(clip(&who, 60)).size(14).font(SEMIBOLD)),
                clipped(
                    one_line(clip(
                        if m.preview.is_empty() {
                            &m.subject
                        } else {
                            &m.preview
                        },
                        120
                    ))
                    .size(13)
                    .color(theme::c().muted)
                ),
            ]
            .spacing(2)
            .width(Length::Fill),
            text(short_when(m.date, app.now, app.tz))
                .size(12)
                .color(theme::c().muted),
        ]
        .spacing(12)
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .padding(Padding::from([10, 14]))
    .style(theme::row(false))
    .on_press(Message::ToggleExpand(m.id))
    .into()
}

fn attachments<'a>(rm: &'a RenderedMessage, message: i64) -> Option<Element<'a, Message>> {
    if rm.attachments.is_empty() {
        return None;
    }
    let mut col = column![].spacing(6);
    for a in &rm.attachments {
        let (note, tone) = match a.risk {
            AttachmentRisk::Normal => (None, Tone::Info),
            AttachmentRisk::Executable => (
                Some("This kind of file can run programs on your computer."),
                Tone::Warning,
            ),
            AttachmentRisk::DisguisedExecutable => (
                Some("The name hides what this file really is. Do not open it."),
                Tone::Danger,
            ),
        };
        // The whole tag is one button: pressing anywhere on it saves the file. The download
        // mark sits at the end and the name takes whatever room is left, so narrowing the
        // window wraps the name and never pushes the way to save out of sight.
        let mut details = row![muted(size_text(a.size))]
            .spacing(8)
            .align_y(Alignment::Center);
        // The real ending of the name, spelled out on its own, so that a long name or a
        // double extension such as "invoice.pdf.exe" cannot hide what the file is.
        let kind = match crate::util::extension_of(&a.filename) {
            Some(ext) => format!("File type {ext}"),
            None => "No file type".to_owned(),
        };
        let kind_color = match a.risk {
            AttachmentRisk::Normal => theme::c().muted,
            _ => theme::tone_color(tone),
        };
        details = details.push(text(kind).size(12).font(SEMIBOLD).color(kind_color));
        if let Some(n) = note {
            details = details.push(text(n).size(12).color(theme::tone_color(tone)));
        }
        let name_and_details = column![
            wrapped(a.filename.as_str()).size(13).font(SEMIBOLD),
            details.wrap(),
        ]
        .spacing(2)
        .width(Length::Fill);
        let line = row![
            icon(Icon::Paperclip, 16.0, theme::c().muted),
            name_and_details,
            icon(Icon::Download, 18.0, theme::c().accent),
        ]
        .spacing(10)
        .align_y(Alignment::Center);
        col = col.push(
            button(line)
                .width(Length::Fill)
                .padding(Padding::from([8, 12]))
                .style(theme::attachment_tag)
                .on_press(Message::SaveAttachment(message, a.index)),
        );
    }
    Some(col.into())
}

fn secondary_icon_button<'a>(
    ic: Icon,
    label: &'a str,
    kind: ReplyKind,
    main: bool,
) -> Element<'a, Message> {
    let tint = if main {
        iced::Color::WHITE
    } else {
        theme::c().text
    };
    button(
        row![icon(ic, 16.0, tint), text(label).size(14)]
            .spacing(8)
            .align_y(Alignment::Center),
    )
    .padding(Padding::from([9, 16]))
    .style(if main {
        theme::primary
    } else {
        theme::secondary
    })
    .on_press(Message::Compose(ComposeMsg::Reply(kind)))
    .into()
}

fn expanded<'a>(app: &'a App, m: &'a MessageRow, marks: &Marks) -> Element<'a, Message> {
    let state = app.bodies.get(&m.id);
    let rm = match state {
        Some(BodyState::Ready(rm)) => Some(rm.as_ref()),
        _ => None,
    };
    let (name, addr) = match rm.and_then(|r| r.headers.from.as_ref()) {
        Some(p) => (p.name.clone(), p.address.clone()),
        None => (m.from_name.clone(), m.from_addr.clone()),
    };
    let to_line = match rm {
        Some(r) if !r.headers.to.is_empty() => format!("to {}", people(&r.headers.to)),
        _ => clip(&format!("to {}", m.to), 80),
    };
    let when = match rm.and_then(|r| r.headers.date) {
        Some(d) => long_when(d, app.tz),
        None => long_when(m.date, app.tz),
    };
    // Who it is from, and when, are the first thing; the address and the recipients are
    // there for checking but quieter.
    let sender_line = if name.is_empty() {
        to_line
    } else {
        format!("{addr}  ·  {to_line}")
    };
    let head = button(
        row![
            account_avatar(app, &m.account, initial(&name, &addr), &addr, 40.0),
            column![
                row![
                    clipped(
                        one_line(display_sender(&name, &addr))
                            .size(15)
                            .font(SEMIBOLD)
                            .color(theme::c().text)
                    ),
                    text(when).size(12).color(theme::c().muted),
                ]
                .spacing(12)
                .align_y(Alignment::Center),
                clipped(one_line(sender_line).size(12).color(theme::c().muted)),
            ]
            .spacing(3)
            .width(Length::Fill),
        ]
        .spacing(12)
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .padding(0)
    .style(|_, _| button::Style::default())
    .on_press(Message::ToggleExpand(m.id));
    // Copying the text is a small icon at the end of the header, not a block under the message.
    let copy: Element<'_, Message> = match rm {
        Some(r) => iced::widget::tooltip(
            button(icon(Icon::Draft, 16.0, theme::c().muted))
                .padding(Padding::from([7, 8]))
                .style(theme::ghost)
                .on_press(Message::CopyText(r.plain_text.clone())),
            container(text("Copy the text of this message").size(12))
                .padding(8)
                .style(theme::card),
            iced::widget::tooltip::Position::Left,
        )
        .into(),
        None => iced::widget::space().width(0).into(),
    };
    // Notes about the message (what was kept out, signature checks) stay out of sight until
    // asked for with this small icon. It appears only when there is something to show.
    let details_open = app
        .reader
        .as_ref()
        .is_some_and(|r| r.details_open.contains(&m.id));
    let quotes_open = app
        .reader
        .as_ref()
        .is_some_and(|r| r.quotes_open.contains(&m.id));
    let notes = rm.and_then(footer);
    let details: Element<'_, Message> = if notes.is_some() {
        iced::widget::tooltip(
            button(icon(
                Icon::Shield,
                16.0,
                if details_open {
                    theme::c().accent
                } else {
                    theme::c().muted
                },
            ))
            .padding(Padding::from([7, 8]))
            .style(theme::ghost)
            .on_press(Message::ToggleDetails(m.id)),
            container(
                text(if details_open {
                    "Hide the details"
                } else {
                    "Details about this message"
                })
                .size(12),
            )
            .padding(8)
            .style(theme::card),
            iced::widget::tooltip::Position::Left,
        )
        .into()
    } else {
        iced::widget::space().width(0).into()
    };
    let head = row![head, details, copy]
        .spacing(8)
        .align_y(Alignment::Center);

    let mut col = column![head, hline()].spacing(16);
    match state {
        None | Some(BodyState::Loading) => col = col.push(muted("Opening…")),
        Some(BodyState::Failed(e)) => {
            col = col.push(banner(
                Tone::Danger,
                Icon::Warning,
                text(e.clone()).size(14).into(),
            ))
        }
        Some(BodyState::Ready(rm)) => {
            // Only things that should make the person stop and think are shown above the
            // message. Everything that is merely good to know goes quietly below it.
            let mut warnings: Vec<_> = rm
                .notices
                .iter()
                .filter(|n| n.severity != Severity::Info)
                .collect();
            warnings.sort_by_key(|n| std::cmp::Reverse(n.severity));
            for n in warnings {
                col = col.push(banner(
                    tone_of(n.severity),
                    Icon::Warning,
                    wrapped(n.text.clone()).size(13).width(Length::Fill).into(),
                ));
            }
            if details_open && let Some(f) = notes {
                col = col.push(f);
            }
            col = col.push(richtext::body(rm, m.id, quotes_open, marks));
            if let Some(a) = attachments(rm, m.id) {
                col = col.push(a);
            }
        }
    }
    container(col)
        .padding(Padding::from([20, 24]))
        .width(Length::Fill)
        .style(theme::card)
        .into()
}

/// The bar of Ctrl+F: the words to find, which of the found places is shown, and the buttons
/// to go to the next and the previous one.
fn find_bar(f: &crate::find_flow::Find, total: usize) -> Element<'_, Message> {
    use crate::find_flow::FindMsg;
    let label = if f.query.trim().is_empty() {
        String::new()
    } else if total == 0 {
        "No matches".to_owned()
    } else {
        format!("{} of {}", f.current.min(total - 1) + 1, total)
    };
    let step = |ic: Icon, note: &'static str, msg: FindMsg| {
        hinted(
            button(icon(ic, 16.0, theme::c().muted))
                .padding(Padding::from([6, 8]))
                .style(theme::ghost)
                .on_press_maybe((total > 0).then_some(Message::Find(msg)))
                .into(),
            note,
        )
    };
    container(
        row![
            icon(Icon::Search, 16.0, theme::c().muted),
            iced::widget::text_input("Find in this message", &f.query)
                .id(iced::widget::Id::new(crate::app::FIND_INPUT))
                .on_input(|t| Message::Find(FindMsg::Query(t)))
                .on_submit(Message::Find(FindMsg::Next))
                .padding(7)
                .size(14)
                .style(theme::search_input)
                .width(Length::Fill),
            text(label).size(13).color(theme::c().muted),
            step(Icon::ChevronUp, "Previous (Shift+F3)", FindMsg::Prev),
            step(Icon::ChevronDown, "Next (Enter or F3)", FindMsg::Next),
            hinted(
                button(icon(Icon::Close, 16.0, theme::c().muted))
                    .padding(Padding::from([6, 8]))
                    .style(theme::ghost)
                    .on_press(Message::Find(FindMsg::Close))
                    .into(),
                "Close (Esc)",
            ),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    )
    .padding(Padding::from([8, 14]))
    .width(Length::Fill)
    .style(theme::card)
    .into()
}

pub fn view(app: &App) -> Element<'_, Message> {
    let Some(r) = &app.reader else {
        return container(empty())
            .width(Length::Fill)
            .height(Length::Fill)
            .style(theme::page)
            .into();
    };
    let subject = r
        .messages
        .iter()
        .rev()
        .map(|m| m.subject.trim())
        .find(|s| !s.is_empty())
        .unwrap_or("(no subject)")
        .to_owned();
    let marks = app.reader_marks();
    let mut cards = column![].spacing(12);
    // The newest message comes first; older ones follow below it.
    for m in r.messages.iter().rev() {
        let card = || -> Element<'_, Message> {
            if r.expanded.contains(&m.id) {
                expanded(app, m, &marks)
            } else {
                container(collapsed(app, m)).style(theme::card).into()
            }
        };
        // Optionally each message is a white page with dark text, whatever the theme is; the
        // rest of the screen keeps the theme and colours that were chosen.
        cards = cards.push(if app.prefs.look.paper {
            super::scoped::scoped(theme::Colors::paper(app.prefs.look.accent), card)
        } else {
            card()
        });
    }
    let mut chips = row![].spacing(8).align_y(Alignment::Center);
    if r.messages.len() > 1 {
        chips = chips.push(
            container(
                row![
                    icon(Icon::Thread, 16.0, iced::Color::WHITE),
                    text(format!("Conversation · {} messages", r.messages.len()))
                        .size(13)
                        .font(BOLD)
                        .color(iced::Color::WHITE),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .padding(Padding::from([4, 12]))
            .style(theme::thread_badge),
        );
    }
    if app.accounts.len() > 1
        && let Some(m) = r.messages.first()
        && let Some(a) = app.account_state(&m.account)
    {
        chips = chips.push(chip(clip(&a.account.email.to_string(), 40)));
    }
    let rtl = is_rtl(&subject);
    let title = wrapped(subject)
        .size(24)
        .font(SEMIBOLD)
        .color(theme::c().text);
    let head = column![
        at_start(
            rtl,
            if rtl {
                title
            } else {
                title.width(Length::Fill)
            }
        ),
        chips,
    ]
    .spacing(10)
    .width(Length::Fill);
    let reply_bar = container(
        row![
            secondary_icon_button(Icon::Reply, "Reply", ReplyKind::Reply, true),
            secondary_icon_button(Icon::ReplyAll, "Reply all", ReplyKind::ReplyAll, false),
            secondary_icon_button(Icon::Forward, "Forward", ReplyKind::Forward, false),
        ]
        .spacing(8)
        .wrap(),
    )
    .padding(Padding::from([10, 28]))
    .width(Length::Fill);
    let mut content = column![]
        .spacing(18)
        .padding(Padding::from([24, 28]))
        .max_width(1400);
    if in_junk(app, r) {
        content = content.push(junk_banner(app, r));
    }
    let content = content.push(head).push(cards);
    let find_bar: Element<'_, Message> = match &app.find {
        Some(f) => find_bar(f, marks.seen()),
        None => iced::widget::space().height(0).into(),
    };
    container(column![
        toolbar(app, r, app.narrow()),
        hline(),
        find_bar,
        crate::theme::scrolling(container(content).center_x(Length::Fill))
            .id(iced::widget::Id::new(crate::app::READER_SCROLL))
            .height(Length::Fill),
        hline(),
        reply_bar,
    ])
    .width(Length::Fill)
    .height(Length::Fill)
    .style(theme::page)
    .into()
}

/// True when the open conversation is being read in a Junk folder.
fn in_junk(app: &App, r: &Reader) -> bool {
    app.reader_targets(r)
        .first()
        .is_some_and(|m| app.role_of(m) == Some(mailcore::imap::FolderRole::Junk))
}

/// The note above a message in Spam. For mail from a blocked sender it says so, and how to undo
/// it: a button when the block is for this exact address, otherwise a way to the filter list.
fn junk_banner<'a>(app: &'a App, r: &'a Reader) -> Element<'a, Message> {
    let targets = app.reader_targets(r);
    let blocked = targets
        .iter()
        .find_map(|m| app.block_rule_for(m).map(|rule| (*m, rule)));
    if let Some((m, rule)) = blocked {
        let exact = rule.needle == m.from_addr.trim().to_lowercase();
        let who = clip(&m.from_addr, 60);
        let (what, action): (String, Element<'a, Message>) = if exact {
            (
                format!(
                    "You blocked {who}, so their mail goes to Spam. Unblock here or in Settings > Filters."
                ),
                secondary_button(
                    "Unblock",
                    Some(Message::Data(crate::userdata_flow::DataMsg::Unblock(
                        rule.id.clone(),
                    ))),
                ),
            )
        } else {
            (
                format!(
                    "A block rule (“{}”) sends mail from {who} to Spam. To change it, open \
                     Settings > Filters.",
                    clip(&rule.needle, 40)
                ),
                secondary_button(
                    "Open filters",
                    Some(Message::Data(crate::userdata_flow::DataMsg::ShowFilters)),
                ),
            )
        };
        return banner(
            Tone::Danger,
            Icon::Close,
            column![wrapped(what).size(13), action]
                .spacing(8)
                .width(Length::Fill)
                .into(),
        );
    }
    if targets.iter().any(|m| app.held_by(m).is_some()) {
        return banner(
            Tone::Warning,
            Icon::Shield,
            column![
                wrapped("A filter rule sends this kind of mail to Spam. To change it, open Settings > Filters.")
                    .size(13),
                secondary_button(
                    "Open filters",
                    Some(Message::Data(crate::userdata_flow::DataMsg::ShowFilters)),
                ),
            ]
            .spacing(8)
            .width(Length::Fill)
            .into(),
        );
    }
    banner(
        Tone::Warning,
        Icon::Shield,
        wrapped("This message is in Spam: your provider thinks it may be unwanted or unsafe. Do not open unexpected links or attachments. If it is fine, press “Not junk”.")
            .size(13)
            .into(),
    )
}

fn chip<'a>(label: String) -> Element<'a, Message> {
    container(text(label).size(12))
        .padding(Padding::from([3, 10]))
        .style(theme::chip)
        .into()
}

/// What sits under a message: quiet notes (privacy, signed or encrypted mail), so that none
/// of it competes with the message itself. `None` when there is nothing to say.
fn footer(rm: &RenderedMessage) -> Option<Element<'_, Message>> {
    let note = |ic: Icon, tint: iced::Color, t: String| -> Element<'_, Message> {
        row![
            icon(ic, 13.0, tint),
            wrapped(t)
                .size(12)
                .color(theme::c().muted)
                .width(Length::Fill)
        ]
        .spacing(6)
        .align_y(Alignment::Center)
        .into()
    };
    let mut notes = column![].spacing(4).width(Length::Fill);
    let mut any = false;
    for n in rm.notices.iter().filter(|n| {
        n.severity == Severity::Info && n.kind != mailcore::render::NoticeKind::PicturesWithheld
    }) {
        notes = notes.push(note(Icon::Shield, theme::c().muted, n.text.clone()));
        any = true;
    }
    if let Some((short, long)) = privacy_note(rm) {
        notes = notes.push(iced::widget::tooltip(
            note(Icon::Shield, theme::c().ok, short),
            container(wrapped(long).size(12))
                .padding(10)
                .max_width(340)
                .style(theme::card),
            iced::widget::tooltip::Position::Top,
        ));
        any = true;
    }
    any.then(|| notes.into())
}

/// What was kept from reaching the sender: a short line to show, and the full explanation for
/// the tooltip. `None` when there was nothing.
fn privacy_note(rm: &RenderedMessage) -> Option<(String, String)> {
    let s = rm.tracker_summary();
    if s.is_empty() {
        return None;
    }
    let plural =
        |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    let mut short: Vec<String> = Vec::new();
    let mut long: Vec<String> = Vec::new();
    if s.pictures > 0 {
        short.push(format!(
            "{} not loaded",
            plural(s.pictures, "picture", "pictures")
        ));
        long.push(format!(
            "{} not loaded{}.",
            plural(s.pictures, "picture was", "pictures were"),
            if s.tracking_pictures > 0 {
                format!(" ({} looked like tracking)", s.tracking_pictures)
            } else {
                String::new()
            }
        ));
    }
    if s.tracking_links > 0 {
        short.push(format!(
            "{} cleaned",
            plural(s.tracking_links, "tracking link", "tracking links")
        ));
        long.push(format!(
            "{} with tracking codes will be cleaned when opened.",
            plural(s.tracking_links, "link", "links")
        ));
    }
    long.push("These cannot be used to tell the sender that you opened the message.".to_owned());
    if !s.hosts.is_empty() {
        long.push(format!("Would have contacted: {}.", s.hosts.join(", ")));
    }
    Some((format!("Private: {}", short.join(" · ")), long.join(" ")))
}
