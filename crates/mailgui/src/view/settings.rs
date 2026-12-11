use iced::widget::{column, container, row, text};
use iced::{Alignment, Element, Length, Padding};

use super::ui::{SEMIBOLD, fill_space, muted, primary_button, title, tool_button};
use crate::about::{self, Facts};
use crate::app::{App, Message};
use crate::icons::Icon;
use crate::theme;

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
            muted("Turn on your computer's disk protection (BitLocker on Windows) to keep your mail private if it is lost.").into(),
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
            muted("You can also drag the line between the list and the message; double-click it to reset to this width."),
            muted("Small windows show the list and the message one at a time."),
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
                "On Windows, closing hides EMAYL in the notification area (click the icon to open; right-click for “Quit EMAYL”). If the icon is hidden, drag it out from under the small arrow. Elsewhere, closing minimises to the taskbar. EMAYL keeps fetching mail, sending queued messages and showing the unread count; your mail stays unlocked in memory unless a passcode lock is on. “Quit EMAYL” ends it for good."
            } else {
                "Closing ends EMAYL: nothing runs, nothing stays unlocked in memory, and no mail is fetched until you reopen it. The most private choice."
            }),
            row![super::ui::secondary_button("Quit EMAYL now", Some(Message::QuitNow))],
        ]
        .spacing(12)
        .into(),
    )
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
            muted("At each start, EMAYL asks the project's public GitHub release page whether a newer version exists. GitHub sees your internet address and the version number, as with any web page. No mail or account data is sent, and nothing is installed by itself."),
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
        muted("The report lists the version, folders, server names and account status. It never contains passwords, message text or email addresses."),
    ]
    .spacing(10);
    col = col.push(appearance(app.prefs.look, app.colors().dark));
    col = col.push(super::lock::settings_section(app));
    col = col.push(closing_section(app));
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
            muted("During this time an Undo button shows and nothing is sent yet. If you close EMAYL meanwhile, it is sent when you reopen it."),
        ]
        .spacing(10)
        .into(),
    ));
    col = col.push(section(
        "Filters and templates",
        column![
            muted("Block senders, route chosen senders to Junk or the archive, and keep saved replies."),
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
    col = col.push(section(
        "Data on this computer",
        column![
            muted("EMAYL keeps your mail, settings and saved passwords on this computer. Uninstalling on Windows removes them too. To clear everything without uninstalling (or on Linux before removing it), use this button. Server mail is untouched."),
            super::ui::danger_button("Delete all EMAYL data…", Some(Message::AskDeleteAllData)),
        ]
        .spacing(10)
        .into(),
    ));
    for s in facts_sections(&facts) {
        col = col.push(s);
    }
    container(crate::theme::page_scroll(
        container(col.spacing(14).max_width(760)).padding(Padding::from([28, 32])),
    ))
    .width(Length::Fill)
    .height(Length::Fill)
    .style(theme::page)
    .into()
}
