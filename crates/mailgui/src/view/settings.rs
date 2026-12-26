// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 MDO and Claude. See the LICENSE and NOTICE files.
use iced::widget::{column, container, row, text};
use iced::{Alignment, Element, Length, Padding};

use super::ui::{SEMIBOLD, hline, muted, primary_button, title};
use crate::about;
use crate::app::{App, Message};
use crate::theme;

thread_local! {
    /// Whether the page is wide enough to put each label beside its choices. Set once per frame
    /// when the screen is built (like the colours), so the helper functions need no extra argument.
    static WIDE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Pages at least this wide show a label on the left and its choices on the right.
const WIDE_FROM: f32 = 640.0;
/// Width of the column of labels on a wide page.
const LABEL_W: f32 = 190.0;

/// A group of settings: a thin line, a heading and the settings. No box around it, so the page
/// is lighter to look at and to draw.
pub(super) fn section<'a>(
    heading: &'static str,
    body: Element<'a, Message>,
) -> Element<'a, Message> {
    column![
        hline(),
        column![text(heading).size(15).font(SEMIBOLD), body]
            .spacing(10)
            .padding(Padding {
                top: 12.0,
                right: 2.0,
                bottom: 14.0,
                left: 2.0,
            }),
    ]
    .width(Length::Fill)
    .into()
}

pub(super) fn choice(
    label: String,
    selected: bool,
    on_press: Message,
) -> Element<'static, Message> {
    iced::widget::button(text(label).size(13).font(SEMIBOLD))
        .padding(Padding::from([5, 12]))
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
    if WIDE.get() {
        row![
            container(text(label).size(13).color(theme::c().muted))
                .padding(Padding::from([5, 0]))
                .width(LABEL_W),
            container(control).width(Length::Fill),
        ]
        .spacing(12)
        .into()
    } else {
        column![text(label).size(13).color(theme::c().muted), control]
            .spacing(5)
            .into()
    }
}

fn appearance(look: crate::prefs::Look, dark: bool) -> Element<'static, Message> {
    let themes = row(theme::ThemeChoice::ALL
        .map(|t| choice(t.label().to_owned(), look.theme == t, Message::SetTheme(t))))
    .spacing(8)
    .wrap();
    let accents = row(theme::Accent::ALL.map(|a| swatch(a, dark, look.accent == a)))
        .spacing(6)
        .wrap();
    let backdrops = row(theme::Backdrop::ALL.map(|b| backdrop_swatch(b, look, dark)))
        .spacing(4)
        .wrap();
    let glass = row![
        choice("Off".to_owned(), !look.glass, Message::SetGlass(false)),
        choice("On".to_owned(), look.glass, Message::SetGlass(true)),
    ]
    .spacing(8)
    .wrap();
    let paper = row![
        choice("Off".to_owned(), !look.paper, Message::SetPaper(false)),
        choice("On".to_owned(), look.paper, Message::SetPaper(true)),
    ]
    .spacing(8)
    .wrap();
    let sizes = row(crate::prefs::SCALES
        .map(|s| choice(format!("{s}%"), look.scale == s, Message::SetScale(s))))
    .spacing(8)
    .wrap();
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
    .spacing(8)
    .wrap();
    let previews = row![
        choice("Show".to_owned(), look.previews, Message::SetPreviews(true)),
        choice(
            "Hide".to_owned(),
            !look.previews,
            Message::SetPreviews(false)
        ),
    ]
    .spacing(8)
    .wrap();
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
    .spacing(8)
    .wrap();
    section(
        "Appearance",
        column![
            labelled("Theme", themes.into()),
            labelled("Accent colour", accents.into()),
            labelled("Soft background colour", backdrops.into()),
            labelled("Glass look", glass.into()),
            muted("A soft, see-through look for the panels. Text keeps the same strong contrast. On slower computers it can make the program feel less smooth; switch it off if so."),
            labelled("White page for reading", paper.into()),
            muted("Shows the text of a message on a white page with dark text, like paper. The rest of the program keeps your theme and colours."),
            labelled("Interface size", sizes.into()),
            labelled("Message list rows", density.into()),
            labelled("First words of each message in the list", previews.into()),
            labelled("Where a message opens", pane.into()),
            labelled("Width of the message list", widths.into()),
            muted("You can also drag the line between the list and the message; double-click it to reset to this width."),
            muted("Small windows show the list and the message one at a time."),
            muted("These choices are remembered on this computer."),
        ]
        .spacing(10)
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
                "On Windows, closing hides EMAYL in the notification area (click the icon to open it; right-click for “Quit EMAYL”). If the icon is hidden, drag it out from under the small arrow. Elsewhere, closing minimises to the taskbar. EMAYL keeps fetching mail, sending queued messages and showing the unread count. “Quit EMAYL” ends it for good."
            } else {
                "Closing ends EMAYL: nothing runs and no mail is fetched until you reopen it."
            }),
            row![super::ui::secondary_button("Quit EMAYL now", Some(Message::QuitNow))],
        ]
        .spacing(9)
        .into(),
    )
}

/// The sounds EMAYL makes.
fn sound_section(app: &App) -> Element<'static, Message> {
    let p = &app.prefs;
    let mut col = column![labelled(
        "Play a sound when new mail arrives",
        row![
            choice("On".to_owned(), p.sound, Message::SetSound(true)),
            choice("Off".to_owned(), !p.sound, Message::SetSound(false)),
        ]
        .spacing(8)
        .wrap()
        .into(),
    )]
    .spacing(9);
    if p.sound {
        col = col
            .push(labelled(
                "Sound",
                row(chime::Tone::ALL
                    .map(|t| choice(t.label().to_owned(), p.tone == t, Message::SetTone(t))))
                .spacing(8)
                .wrap()
                .into(),
            ))
            .push(labelled(
                "Volume",
                row(crate::prefs::VOLUMES.map(|v| {
                    let name = match v {
                        0..=40 => "Low",
                        41..=80 => "Medium",
                        _ => "High",
                    };
                    choice(name.to_owned(), p.volume == v, Message::SetVolume(v))
                }))
                .spacing(8)
                .wrap()
                .into(),
            ))
            .push(labelled(
                "Play a sound when I press Send",
                row![
                    choice(
                        "Off".to_owned(),
                        !p.sound_sent,
                        Message::SetSoundSent(false)
                    ),
                    choice("On".to_owned(), p.sound_sent, Message::SetSoundSent(true)),
                ]
                .spacing(8)
                .wrap()
                .into(),
            ))
            .push(
                row![super::ui::secondary_button(
                    "Play sample",
                    Some(Message::PlaySample(false))
                )]
                .wrap(),
            );
        if let Some(note) = &app.sound_note {
            col = col.push(muted(note.clone()));
        }
    }
    col = col.push(muted(
        "One short sound for a batch of new mail, never a pile of them. Nothing plays while EMAYL is locked.",
    ));
    section("Sounds", col.into())
}

fn updates_section(app: &App) -> Element<'static, Message> {
    let on = app.prefs.check_updates;
    let state: Element<'static, Message> = match (&app.update, on) {
        (Some(r), true) => row![
            text(format!("Version {} is available.", r.version)).size(14),
            primary_button("Download", Some(Message::OpenLink(r.url.clone()))),
        ]
        .spacing(9)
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
            muted("At each start, EMAYL checks whether a newer version exists. No mail or account data is sent, and nothing is installed by itself."),
        ]
        .spacing(9)
        .into(),
    )
}

pub fn view(app: &App) -> Element<'_, Message> {
    WIDE.set(app.page_width() >= WIDE_FROM);
    let mut col = column![title("Settings")].spacing(8);
    col = col.push(appearance(app.prefs.look, app.colors().dark));
    col = col.push(super::lock::settings_section(app));
    col = col.push(sound_section(app));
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
        .spacing(8)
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
        .spacing(8)
        .into(),
    ));
    col = col.push(section(
        "Data on this computer",
        column![
            muted("EMAYL keeps your mail, settings and saved passwords on this computer. To clear all of it, use this button. Mail on your servers is untouched."),
            super::ui::danger_button("Delete all EMAYL data…", Some(Message::AskDeleteAllData)),
        ]
        .spacing(8)
        .into(),
    ));
    col = col.push(section(
        "About",
        column![
            muted(format!("EMAYL version {}.", about::VERSION)),
            muted("Copyright © 2026 MDO and Claude. Free software under the GNU General Public License, version 3: you may share and change it, but every copy must stay free, include its source and keep this notice."),
        ]
        .spacing(4)
        .into(),
    ));
    container(crate::theme::page_scroll(
        container(col.spacing(10).max_width(760)).padding(Padding::from([20, 28])),
    ))
    .width(Length::Fill)
    .height(Length::Fill)
    .style(theme::page)
    .into()
}
