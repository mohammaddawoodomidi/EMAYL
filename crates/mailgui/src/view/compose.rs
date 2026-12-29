// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 MDO and Claude. See the LICENSE and NOTICE files.
use iced::widget::{button, column, container, pick_list, row, text, text_editor, text_input};
use iced::{Alignment, Element, Length, Padding};

use super::ui::{
    SEMIBOLD, banner, danger_tool_button, fill_space, hinted, hline, icon_only, muted,
    primary_button, tool_button,
};
use crate::app::{App, Message};
use crate::compose_flow::{
    AddrField, ComposeMsg, ComposeState, ContactFix, current_token, looks_complete,
};
use crate::icons::{Icon, icon};
use crate::theme::{self, Tone};
use crate::util::{clip, size_text};

/// One entry of the "From" list.
#[derive(Debug, Clone, PartialEq, Eq)]
struct FromChoice {
    id: String,
    label: String,
}

impl std::fmt::Display for FromChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.label)
    }
}

fn c(m: ComposeMsg) -> Message {
    Message::Compose(m)
}

fn heading(s: &ComposeState) -> &'static str {
    if s.subject.starts_with("Fwd:") {
        "Forward"
    } else if s.in_reply_to.is_some() {
        "Reply"
    } else {
        "New message"
    }
}

fn line<'a>(
    label: &'a str,
    input: Element<'a, Message>,
    extra: Option<Element<'a, Message>>,
) -> Element<'a, Message> {
    let mut r = row![
        container(muted(label)).width(64),
        container(input).width(Length::Fill)
    ]
    .align_y(Alignment::Center)
    .padding(Padding::from([2, 16]));
    if let Some(e) = extra {
        r = r.push(e);
    }
    r.into()
}

fn address_input<'a>(
    placeholder: &'a str,
    value: &'a str,
    field: AddrField,
    on_input: fn(String) -> ComposeMsg,
) -> text_input::TextInput<'a, Message> {
    text_input(placeholder, value)
        .id(field.id())
        .on_input(move |t| c(on_input(t)))
        // Enter takes the best suggestion, when there is one.
        .on_submit(c(ComposeMsg::PickFirstSuggestion))
        .padding(8)
        .size(15)
        .style(theme::bare_input)
}

/// The people offered for the address being typed, one row each: pressing a row uses that
/// address; the cross on its right stops offering that person.
fn suggestion_list<'a>(s: &'a ComposeState, field: AddrField) -> Option<Element<'a, Message>> {
    let list = s.suggestions.as_ref().filter(|x| x.field == field)?;
    if let Some(f) = &s.fix {
        return Some(fix_editor(f));
    }
    let mut rows = column![].spacing(2);
    // Enter takes the first suggestion, but only when no whole address has been typed.
    let typed = match field {
        AddrField::To => &s.to,
        AddrField::Cc => &s.cc,
        AddrField::Bcc => &s.bcc,
    };
    let enter_picks = !looks_complete(current_token(typed));
    for (i, p) in list.items.iter().enumerate() {
        let who: Element<'a, Message> = if p.name.is_empty() {
            text(p.email.as_str()).size(14).into()
        } else {
            row![
                text(clip(&p.name, 40)).size(14).font(SEMIBOLD),
                text(p.email.as_str()).size(13).color(theme::c().muted),
            ]
            .spacing(10)
            .align_y(Alignment::Center)
            .wrap()
            .into()
        };
        let hint: Element<'a, Message> = if i == 0 && enter_picks {
            text("Enter").size(12).color(theme::c().muted).into()
        } else {
            iced::widget::space().width(0).into()
        };
        rows = rows.push(
            row![
                button(who)
                    .width(Length::Fill)
                    .padding(Padding::from([6, 10]))
                    .style(theme::ghost)
                    .on_press(c(ComposeMsg::PickSuggestion(p.email.clone()))),
                hint,
                hinted(
                    button(text("Edit").size(12).color(theme::c().muted))
                        .padding(Padding::from([4, 8]))
                        .style(theme::ghost)
                        .on_press(c(ComposeMsg::FixSuggestion(p.email.clone())))
                        .into(),
                    "Wrong address or name? Correct it and the right one is suggested next time.",
                ),
                hinted(
                    icon_only(
                        Icon::Close,
                        theme::c().muted,
                        Some(c(ComposeMsg::ForgetSuggestion(p.email.clone()))),
                    ),
                    "Stop suggesting this person.",
                ),
            ]
            .align_y(Alignment::Center),
        );
    }
    Some(
        container(
            container(rows.padding(4))
                .width(Length::Fill)
                .style(theme::tooltip_box),
        )
        .padding(Padding {
            top: 0.0,
            right: 16.0,
            bottom: 8.0,
            left: 80.0,
        })
        .into(),
    )
}

fn attachment_row<'a>(s: &'a ComposeState) -> Option<Element<'a, Message>> {
    if s.attachments.is_empty() {
        return None;
    }
    let mut chips: Vec<Element<'a, Message>> = Vec::new();
    for (i, a) in s.attachments.iter().enumerate() {
        chips.push(
            container(
                row![
                    icon(Icon::Paperclip, 14.0, theme::c().muted),
                    iced::widget::tooltip(
                        text(crate::util::elide_name(&a.filename, 40)).size(13),
                        container(text(a.filename.as_str()).size(12))
                            .padding(6)
                            .style(theme::card),
                        iced::widget::tooltip::Position::Top,
                    ),
                    muted(size_text(a.data.len())),
                    icon_only(
                        Icon::Close,
                        theme::c().muted,
                        Some(c(ComposeMsg::RemoveAttachment(i)))
                    ),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .padding(Padding {
                top: 2.0,
                right: 4.0,
                bottom: 2.0,
                left: 10.0,
            })
            .style(theme::chip)
            .into(),
        );
    }
    let chips = row(chips).spacing(8).align_y(Alignment::Center).wrap();
    Some(container(chips).padding(Padding::from([8, 16])).into())
}

#[derive(Clone, PartialEq, Eq)]
struct TemplateChoice {
    id: String,
    name: String,
}

impl std::fmt::Display for TemplateChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.name)
    }
}

/// "Insert template" list; nothing is shown until at least one template exists.
fn templates_menu(app: &App) -> Element<'_, Message> {
    if app.templates.is_empty() {
        return iced::widget::space().width(0).into();
    }
    let choices: Vec<TemplateChoice> = app
        .templates
        .iter()
        .map(|t| TemplateChoice {
            id: t.id.clone(),
            name: crate::util::clip(&t.name, 30),
        })
        .collect();
    pick_list(choices, None::<TemplateChoice>, |t| {
        c(ComposeMsg::InsertTemplate(t.id))
    })
    .placeholder("Insert template")
    .style(theme::pick)
    .padding(7)
    .text_size(13)
    .into()
}

/// The writing page: the address lines, the subject, the text and the attached files.
///
/// With the white page option on, all of it (new message, reply, forward, draft) is built and
/// drawn with the paper colours, as the messages in the reader are; the buttons and notes around
/// it keep the theme.
fn writing_card<'a>(app: &'a App, s: &'a ComposeState) -> Element<'a, Message> {
    let from: Element<'_, Message> = if app.accounts.len() > 1 {
        let choices: Vec<FromChoice> = app
            .accounts
            .iter()
            .map(|a| FromChoice {
                id: a.account.id.as_str().to_owned(),
                label: format!("{} <{}>", a.account.display_name, a.account.email),
            })
            .collect();
        let selected = choices.iter().find(|x| x.id == s.account).cloned();
        pick_list(choices, selected, |x| c(ComposeMsg::Account(x.id)))
            .style(theme::pick)
            .padding(8)
            .width(Length::Fill)
            .into()
    } else {
        let label = app
            .accounts
            .first()
            .map(|a| format!("{} <{}>", a.account.display_name, a.account.email))
            .unwrap_or_default();
        container(text(label).size(15))
            .padding(Padding::from([8, 8]))
            .into()
    };

    let cc_toggle = (!s.show_cc).then(|| {
        button(text("Cc / Bcc").size(13))
            .style(theme::ghost)
            .padding(Padding::from([6, 10]))
            .on_press(c(ComposeMsg::ToggleCc))
            .into()
    });

    let mut fields = column![
        line("From", from, None),
        hline(),
        line(
            "To",
            address_input(
                "Name or email address, separated by commas",
                &s.to,
                AddrField::To,
                ComposeMsg::To
            )
            .into(),
            cc_toggle
        ),
    ];
    if let Some(list) = suggestion_list(s, AddrField::To) {
        fields = fields.push(list);
    }
    fields = fields.push(hline());
    if s.show_cc {
        fields = fields.push(line(
            "Cc",
            address_input("", &s.cc, AddrField::Cc, ComposeMsg::Cc).into(),
            None,
        ));
        if let Some(list) = suggestion_list(s, AddrField::Cc) {
            fields = fields.push(list);
        }
        fields = fields.push(hline()).push(line(
            "Bcc",
            address_input(
                "People here are hidden from the others",
                &s.bcc,
                AddrField::Bcc,
                ComposeMsg::Bcc,
            )
            .into(),
            None,
        ));
        if let Some(list) = suggestion_list(s, AddrField::Bcc) {
            fields = fields.push(list);
        }
        fields = fields.push(hline());
    }
    fields = fields.push(line(
        "Subject",
        text_input("What is this about?", &s.subject)
            .on_input(|t| c(ComposeMsg::Subject(t)))
            .padding(8)
            .size(15)
            .style(theme::bare_input)
            .into(),
        None,
    ));
    fields = fields.push(hline());

    let editor = text_editor(&s.body)
        .id("compose-body")
        .placeholder("Write your message…")
        .on_action(|a| c(ComposeMsg::Body(a)))
        .padding(Padding::from([14, 18]))
        .size(15)
        // A long link or a line of text without spaces is broken wherever it reaches the edge,
        // instead of running past it or drawing over the next line.
        .wrapping(iced::widget::text::Wrapping::WordOrGlyph)
        .height(Length::Fill)
        .style(theme::editor);

    let mut card = column![fields, editor];
    if let Some(a) = attachment_row(s) {
        card = card.push(hline()).push(a);
    }
    container(card)
        .height(Length::Fill)
        .style(theme::card)
        .into()
}

pub fn view(app: &App) -> Element<'_, Message> {
    let Some(s) = &app.compose else {
        return fill_space();
    };

    let card = if app.prefs.look.paper {
        super::scoped::scoped(theme::Colors::paper(app.prefs.look.accent), || {
            writing_card(app, s)
        })
    } else {
        writing_card(app, s)
    };

    let mut notes = column![].spacing(8);
    if s.loading_attachments {
        notes = notes.push(muted("Adding the attachments of the original message…"));
    }
    if let Some(n) = &s.notice {
        notes = notes.push(banner(
            Tone::Info,
            Icon::Shield,
            text(n.clone()).size(13).into(),
        ));
    }
    if let Some(e) = &s.error {
        notes = notes.push(banner(
            Tone::Danger,
            Icon::Warning,
            text(e.clone()).size(13).into(),
        ));
    }

    let busy = s.sending || s.loading_attachments;
    let files = if s.attachments.is_empty() {
        String::new()
    } else {
        format!(
            "{} file{} · {}",
            s.attachments.len(),
            if s.attachments.len() == 1 { "" } else { "s" },
            size_text(s.attachment_bytes())
        )
    };
    let bar = row![
        primary_button(
            if s.sending { "Sending…" } else { "Send" },
            (!busy).then(|| c(ComposeMsg::Send))
        ),
        tool_button(
            Icon::Paperclip,
            "Attach files",
            (!s.sending).then(|| c(ComposeMsg::Attach))
        ),
        templates_menu(app),
        muted(files),
        fill_space(),
        danger_tool_button(
            Icon::Trash,
            "Discard",
            (!s.sending).then(|| c(ComposeMsg::AskDiscard))
        ),
    ]
    .spacing(10)
    .align_y(Alignment::Center);

    let top = row![
        text(heading(s))
            .size(22)
            .font(SEMIBOLD)
            .color(theme::c().text),
        fill_space(),
        tool_button(
            Icon::Close,
            "Save and close",
            (!s.sending).then(|| c(ComposeMsg::Close))
        ),
    ]
    .align_y(Alignment::Center);

    let offline: Option<Element<'_, Message>> = app
        .offline()
        .then(|| muted("You are offline. Sending starts when the connection is back.").into());
    let page = column![
        top,
        card,
        notes,
        offline.unwrap_or_else(|| column![].into()),
        bar
    ]
    .spacing(14)
    .padding(Padding::from([22, 28]))
    .max_width(980)
    .height(Length::Fill);

    container(container(page).center_x(Length::Fill).height(Length::Fill))
        .width(Length::Fill)
        .height(Length::Fill)
        .style(theme::page)
        .into()
}

/// The small form that replaces the suggestions while one person is being corrected.
fn fix_editor<'a>(f: &'a ContactFix) -> Element<'a, Message> {
    let mut form = column![
        text("Correct this person").size(13).font(SEMIBOLD),
        text_input("name@example.com", &f.email)
            .on_input(|t| c(ComposeMsg::FixEmail(t)))
            .on_submit(c(ComposeMsg::FixSave))
            .padding(8)
            .size(14),
        text_input("Name (optional)", &f.name)
            .on_input(|t| c(ComposeMsg::FixName(t)))
            .on_submit(c(ComposeMsg::FixSave))
            .padding(8)
            .size(14),
    ]
    .spacing(6);
    if let Some(e) = &f.error {
        form = form.push(text(e.as_str()).size(12).color(theme::c().danger));
    }
    form = form
        .push(
            row![
                primary_button("Save", Some(c(ComposeMsg::FixSave))),
                tool_button(Icon::Close, "Cancel", Some(c(ComposeMsg::FixCancel))),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .push(muted("The old address is no longer suggested. Written mail is unchanged.").size(12));
    container(
        container(form.padding(10))
            .width(Length::Fill)
            .style(theme::tooltip_box),
    )
    .padding(Padding {
        top: 0.0,
        right: 16.0,
        bottom: 8.0,
        left: 80.0,
    })
    .into()
}
