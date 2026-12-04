use iced::widget::{column, container, row, text, text_input};
use iced::{Alignment, Element, Length, Padding};

use super::ui::{SEMIBOLD, fill_space, muted, primary_button, title, tool_button};
use crate::about::{self, Facts};
use crate::app::{App, Message};
use crate::icons::Icon;
use crate::theme;
use crate::tracking_flow::TrackMsg;

fn section(heading: &'static str, body: Element<'static, Message>) -> Element<'static, Message> {
    container(column![text(heading).size(16).font(SEMIBOLD), body].spacing(10))
        .padding(18)
        .width(Length::Fill)
        .style(theme::card)
        .into()
}

fn line(label: &'static str, value: String) -> Element<'static, Message> {
    row![
        container(text(label).size(13).color(theme::c().muted)).width(150),
        text(value).size(13),
    ]
    .spacing(8)
    .into()
}

fn path_line(label: &'static str, value: String) -> Element<'static, Message> {
    row![
        container(text(label).size(13).color(theme::c().muted)).width(150),
        text(value.clone()).size(13).width(Length::Fill),
        tool_button(Icon::Draft, "Copy", Some(Message::CopyText(value))),
    ]
    .spacing(8)
    .align_y(Alignment::Center)
    .into()
}

fn availability(on: bool) -> String {
    if on {
        "Available".to_owned()
    } else {
        "Not set up in this copy of the program".to_owned()
    }
}

fn facts_sections(f: &Facts) -> Vec<Element<'static, Message>> {
    vec![
        section(
            "About",
            column![
                line("Version", f.version.to_owned()),
                line("System", f.system.clone()),
            ]
            .spacing(6)
            .into(),
        ),
        section(
            "Where your files are",
            column![
                path_line("Mail on this computer", f.data_folder.clone()),
                path_line("Account list", f.settings_folder.clone()),
            ]
            .spacing(6)
            .into(),
        ),
        section(
            "Tip",
            muted("Turn on your computer's own disk protection (BitLocker on Windows) so your mail stays private if the computer is lost.").into(),
        ),
        section(
            "Signing in through a website",
            column![
                line("Google", availability(f.google_sign_in)),
                line("Microsoft", availability(f.microsoft_sign_in)),
            ]
            .spacing(6)
            .into(),
        ),
    ]
}

pub(super) fn choice(
    label: String,
    selected: bool,
    on_press: Message,
) -> Element<'static, Message> {
    iced::widget::button(text(label).size(13).font(SEMIBOLD))
        .padding(Padding::from([7, 14]))
        .style(if selected {
            theme::primary
        } else {
            theme::secondary
        })
        .on_press(on_press)
        .into()
}

fn swatch(accent: theme::Accent, dark: bool, selected: bool) -> Element<'static, Message> {
    let color = theme::Colors::build(dark, accent).accent;
    iced::widget::button(
        container(iced::widget::space())
            .width(22)
            .height(22)
            .style(theme::dot(color)),
    )
    .padding(4)
    .style(move |_, status| {
        let ring = if selected {
            theme::c().text
        } else if matches!(status, iced::widget::button::Status::Hovered) {
            theme::c().faint
        } else {
            iced::Color::TRANSPARENT
        };
        iced::widget::button::Style {
            background: None,
            border: iced::Border {
                color: ring,
                width: 2.0,
                radius: 999.0.into(),
            },
            ..Default::default()
        }
    })
    .on_press(Message::SetAccent(accent))
    .into()
}

fn backdrop_swatch(
    backdrop: theme::Backdrop,
    look: crate::prefs::Look,
    dark: bool,
) -> Element<'static, Message> {
    let selected = look.backdrop == backdrop;
    let k = theme::Colors::build_with(dark, look.accent, backdrop);
    let (fill, edge) = (k.surface, k.border);
    iced::widget::button(
        column![
            container(iced::widget::space())
                .width(46)
                .height(30)
                .style(move |_| iced::widget::container::Style {
                    background: Some(iced::Background::Color(fill)),
                    border: iced::Border {
                        color: edge,
                        width: 1.0,
                        radius: 8.0.into(),
                    },
                    ..Default::default()
                }),
            text(backdrop.name()).size(11).color(theme::c().muted),
        ]
        .spacing(3)
        .align_x(Alignment::Center),
    )
    .padding(4)
    .style(move |_, status| {
        let ring = if selected {
            theme::c().text
        } else if matches!(status, iced::widget::button::Status::Hovered) {
            theme::c().faint
        } else {
            iced::Color::TRANSPARENT
        };
        iced::widget::button::Style {
            background: None,
            border: iced::Border {
                color: ring,
                width: 2.0,
                radius: 10.0.into(),
            },
            ..Default::default()
        }
    })
    .on_press(Message::SetBackdrop(backdrop))
    .into()
}

fn labelled(label: &'static str, control: Element<'static, Message>) -> Element<'static, Message> {
    column![text(label).size(13).color(theme::c().muted), control]
        .spacing(6)
        .into()
}

fn appearance(look: crate::prefs::Look, dark: bool) -> Element<'static, Message> {
    let themes = row(theme::ThemeChoice::ALL
        .map(|t| choice(t.label().to_owned(), look.theme == t, Message::SetTheme(t))))
    .spacing(8);
    let accents = row(theme::Accent::ALL.map(|a| swatch(a, dark, look.accent == a))).spacing(6);
    let backdrops = row(theme::Backdrop::ALL.map(|b| backdrop_swatch(b, look, dark)))
        .spacing(4)
        .wrap();
    let sizes = row(crate::prefs::SCALES
        .map(|s| choice(format!("{s}%"), look.scale == s, Message::SetScale(s))))
    .spacing(8);
    let density = row![
        choice(
            "Roomy".to_owned(),
            !look.compact,
            Message::SetCompact(false)
        ),
        choice(
            "Compact".to_owned(),
            look.compact,
            Message::SetCompact(true)
        ),
    ]
    .spacing(8);
    let previews = row![
        choice("Show".to_owned(), look.previews, Message::SetPreviews(true)),
        choice(
            "Hide".to_owned(),
            !look.previews,
            Message::SetPreviews(false)
        ),
    ]
    .spacing(8);
    let pane = row![
        choice(
            "Beside the list".to_owned(),
            look.side_by_side,
            Message::SetSideBySide(true)
        ),
        choice(
            "On its own page".to_owned(),
            !look.side_by_side,
            Message::SetSideBySide(false)
        ),
    ]
    .spacing(8)
    .wrap();
    let widths = row(crate::prefs::ListWidth::ALL.map(|w| {
        choice(
            w.label().to_owned(),
            look.list_px.is_none() && look.list_width == w,
            Message::SetListWidth(w),
        )
    }))
    .spacing(8);
    section(
        "Appearance",
        column![
            labelled("Theme", themes.into()),
            labelled("Accent colour", accents.into()),
            labelled("Soft background colour", backdrops.into()),
            labelled("Interface size", sizes.into()),
            labelled("Message list rows", density.into()),
            labelled("First words of each message in the list", previews.into()),
            labelled("Where a message opens", pane.into()),
            labelled("Width of the message list", widths.into()),
            muted("You can also drag the thin line between the list and the message to make either one wider; double-click the line to go back to the width chosen here."),
            muted("Small windows always show the list and the message one at a time. A wider list needs a wider window to sit beside a message."),
            muted("These choices are remembered on this computer."),
        ]
        .spacing(14)
        .into(),
    )
}

/// What the close button of the window does.
fn closing_section(app: &App) -> Element<'static, Message> {
    let on = app.prefs.background;
    section(
        "When I close the window",
        column![
            labelled(
                "The close button",
                row![
                    choice("Ends EMAYL".to_owned(), !on, Message::SetBackground(false)),
                    choice(
                        "Keeps EMAYL running in the background".to_owned(),
                        on,
                        Message::SetBackground(true)
                    ),
                ]
                .spacing(8)
                .wrap()
                .into(),
            ),
            muted(if on {
                "On Windows the close button hides EMAYL and leaves its icon in the notification area (click the icon to open it, right-click for \"Quit EMAYL\"). Windows may put a new icon under the small arrow; drag it out to keep it visible. If the icon cannot be shown, or on other systems, the close button only minimises EMAYL to the taskbar. EMAYL keeps checking for mail, sends queued messages and shows the unread number. While it runs, your mail stays unlocked in memory unless you use a passcode lock (above), which still locks it after the time you chose. A locked EMAYL ends when closed. \"Quit EMAYL\" below ends it for good."
            } else {
                "The close button ends EMAYL. Nothing runs afterwards, nothing stays unlocked in memory, and no new mail is fetched until you open it again. This is the most private choice."
            }),
            row![super::ui::secondary_button("Quit EMAYL now", Some(Message::QuitNow))],
        ]
        .spacing(12)
        .into(),
    )
}

/// The optional "tell me when it is opened" feature: the address of the person's own relay.
fn tracking_section(app: &App) -> Element<'static, Message> {
    let t = &app.track;
    let mut col = column![
        muted("Lets you see when a message you send is opened. It is off for every message unless you switch it on in the writing window. The message then carries a tiny picture and a visible sentence telling the reader about it."),
        muted("It needs a small web page of your own that receives the notices (free to run; the steps are in the project's relay folder). EMAYL has no server and the makers of EMAYL receive nothing."),
        muted("It does not get around anything: mail programs that block pictures report nothing, and some providers load pictures for the reader, which looks like an opening although nobody looked. Treat it as a hint. People in some countries must agree to such tracking beforehand; that is the sender's responsibility."),
    ]
    .spacing(10);
    col = col.push(
        text_input("https://your-relay.example.workers.dev", &t.base_input)
            .on_input(|s| Message::Track(TrackMsg::BaseInput(s)))
            .on_submit(Message::Track(TrackMsg::Save))
            .padding(10)
            .size(14)
            .style(theme::input),
    );
    let mut buttons: Vec<Element<'static, Message>> = vec![primary_button(
        "Save address",
        (!t.busy).then_some(Message::Track(TrackMsg::Save)),
    )];
    if t.ready {
        buttons.push(super::ui::secondary_button(
            "Copy secret",
            Some(Message::Track(TrackMsg::CopySecret)),
        ));
        buttons.push(super::ui::secondary_button(
            "Remove",
            Some(Message::Track(TrackMsg::Remove)),
        ));
    }
    let buttons = row(buttons).spacing(8).align_y(Alignment::Center).wrap();
    col = col.push(buttons);
    if let Some((text_, bad)) = &t.note {
        col = col.push(text(text_.clone()).size(13).color(if *bad {
            theme::c().danger
        } else {
            theme::c().muted
        }));
    }
    section("Open notices (optional)", col.into())
}

fn updates_section(app: &App) -> Element<'static, Message> {
    let on = app.prefs.check_updates;
    let state: Element<'static, Message> = match (&app.update, on) {
        (Some(r), true) => row![
            text(format!("Version {} is available.", r.version)).size(14),
            primary_button("Download", Some(Message::OpenLink(r.url.clone()))),
        ]
        .spacing(12)
        .align_y(Alignment::Center)
        .wrap()
        .into(),
        _ => muted(format!("This is version {}.", about::VERSION)).into(),
    };
    section(
        "Updates",
        column![
            labelled(
                "Tell me when a new version is available",
                row![
                    choice("On".to_owned(), on, Message::SetCheckUpdates(true)),
                    choice("Off".to_owned(), !on, Message::SetCheckUpdates(false)),
                ]
                .spacing(8)
                .into(),
            ),
            state,
            muted("Each time EMAYL starts it asks the project's public release page on github.com whether a newer version exists. GitHub sees your internet address and the version number, as with any web page; no mail or account information is sent. Nothing is downloaded or installed by itself."),
        ]
        .spacing(12)
        .into(),
    )
}

pub fn view(app: &App) -> Element<'_, Message> {
    let facts = app.facts(app.sqlite.as_deref());
    let report = about::report(&facts);
    let mut col = column![
        row![
            title("Settings"),
            fill_space(),
            primary_button("Copy report for support", Some(Message::CopyText(report)))
        ]
        .align_y(Alignment::Center),
        muted("The report lists the version, folders, server names and how each account is doing. It never contains passwords, message text or email addresses."),
    ]
    .spacing(10);
    col = col.push(appearance(app.prefs.look, app.colors().dark));
    col = col.push(super::lock::settings_section(app));
    col = col.push(closing_section(app));
    col = col.push(tracking_section(app));
    if app.update_repo.is_some() {
        col = col.push(updates_section(app));
    }
    col = col.push(section(
        "Sending",
        column![
            labelled(
                "Time to take a message back after pressing Send",
                row(crate::prefs::SEND_DELAYS.map(|s| choice(
                    if s == 0 { "Off".to_owned() } else { format!("{s} s") },
                    app.prefs.send_delay == s,
                    Message::SetSendDelay(s)
                )))
                .spacing(8)
                .wrap()
                .into(),
            ),
            muted("During this time an Undo button is shown and the message is not sent yet. If you close the program in that time, it is sent when you open it again."),
        ]
        .spacing(10)
        .into(),
    ));
    col = col.push(section(
        "Filters and templates",
        column![
            muted("Block senders, send mail from chosen senders to Junk or the archive, and keep saved replies."),
            row![
                super::ui::secondary_button(
                    "Filters and blocked senders",
                    Some(Message::Data(crate::userdata_flow::DataMsg::ShowFilters))
                ),
                super::ui::secondary_button(
                    "Templates",
                    Some(Message::Data(crate::userdata_flow::DataMsg::ShowTemplates))
                ),
            ]
            .spacing(8)
            .wrap(),
        ]
        .spacing(10)
        .into(),
    ));
    for s in facts_sections(&facts) {
        col = col.push(s);
    }
    container(crate::theme::scrolling(
        container(col.spacing(14).max_width(760)).padding(Padding::from([28, 32])),
    ))
    .width(Length::Fill)
    .height(Length::Fill)
    .style(theme::page)
    .into()
}
