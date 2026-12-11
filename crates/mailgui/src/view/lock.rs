//! The passcode screen, and the passcode part of Settings.

use iced::widget::{column, container, row, text, text_input};
use iced::{Alignment, Element, Length};

use super::ui::{
    SEMIBOLD, banner, danger_button, fill_space, labelled, muted, primary_button, secondary_button,
};
use crate::app::{App, Message};
use crate::icons::{Icon, icon};
use crate::lock_flow::{FormKind, LockMsg};
use crate::services::Gate;
use crate::theme;

fn msg(m: LockMsg) -> Message {
    Message::Lock(m)
}

fn secret<'a>(
    placeholder: &'a str,
    value: &'a str,
    on_input: fn(String) -> Message,
    on_submit: Message,
) -> Element<'a, Message> {
    text_input(placeholder, value)
        .on_input(on_input)
        .on_submit(on_submit)
        .secure(true)
        .padding(11)
        .size(15)
        .style(theme::input)
        .into()
}

fn erase_box(app: &App) -> Element<'_, Message> {
    if !app.lock.confirm_erase {
        return secondary_button("Forgot the passcode?", Some(msg(LockMsg::Forgot)));
    }
    column![
        banner(
            theme::Tone::Warning,
            Icon::Warning,
            text(
                "A lost passcode cannot be recovered; it is never stored. You can delete the saved mail on this computer and download it again. Accounts and server mail stay. Drafts, queued messages, saved replies and rules use the same key and are lost too."
            )
            .size(13)
            .into(),
        ),
        row![
            danger_button(
                if app.lock.busy {
                    "Deleting…"
                } else {
                    "Delete the local copies and start over"
                },
                if app.lock.busy {
                    None
                } else {
                    Some(msg(LockMsg::EraseYes))
                },
            ),
            secondary_button("Cancel", Some(msg(LockMsg::ForgotCancel))),
        ]
        .spacing(8),
    ]
    .spacing(10)
    .into()
}

pub fn view(app: &App) -> Element<'_, Message> {
    let l = &app.lock;
    let mut col = column![
        row![
            icon(Icon::Shield, 26.0, theme::c().accent),
            text("EMAYL").size(26).font(SEMIBOLD),
        ]
        .spacing(10)
        .align_y(Alignment::Center),
    ]
    .spacing(14)
    .width(Length::Fill);
    match &l.gate {
        Gate::Passcode | Gate::Open => {
            col = col
                .push(muted("Enter your passcode to open your mail."))
                .push(secret(
                    "Passcode",
                    &l.input,
                    |s| msg(LockMsg::Input(s)),
                    msg(LockMsg::Submit),
                ));
            if let Some(e) = &l.error {
                col = col.push(banner(
                    theme::Tone::Danger,
                    Icon::Warning,
                    text(e.clone()).size(13).into(),
                ));
            }
            col = col
                .push(primary_button(
                    if l.busy { "Unlocking…" } else { "Unlock" },
                    if l.busy || l.input.is_empty() {
                        None
                    } else {
                        Some(msg(LockMsg::Submit))
                    },
                ))
                .push(erase_box(app));
        }
        Gate::NewPasscode(why) => {
            col = col
                .push(
                    text("Choose a passcode to protect your mail")
                        .size(16)
                        .font(SEMIBOLD),
                )
                .push(muted(format!(
                    "This computer's password store cannot keep the key that protects your mail ({why}), so EMAYL needs a passcode, asked at every start. It is never stored; if you forget it, it cannot be recovered."
                )))
                .push(secret(
                    "New passcode (at least 8 characters)",
                    &l.input,
                    |s| msg(LockMsg::Input(s)),
                    msg(LockMsg::Submit),
                ))
                .push(secret(
                    "Type it again",
                    &l.again,
                    |s| msg(LockMsg::Again(s)),
                    msg(LockMsg::Submit),
                ));
            if let Some(e) = &l.error {
                col = col.push(banner(
                    theme::Tone::Danger,
                    Icon::Warning,
                    text(e.clone()).size(13).into(),
                ));
            }
            col = col.push(primary_button(
                if l.busy { "Saving…" } else { "Set passcode" },
                if l.busy || l.input.is_empty() {
                    None
                } else {
                    Some(msg(LockMsg::Submit))
                },
            ));
        }
        Gate::Lost(why) => {
            col = col
                .push(
                    text("Your saved mail cannot be opened")
                        .size(16)
                        .font(SEMIBOLD),
                )
                .push(muted(format!(
                    "The key for your saved mail is missing or wrong ({why}), for example after a password-store reset or moving files between computers. The saved copies are unreadable; your mail is still on the servers."
                )))
                .push(erase_box(app));
            if !l.confirm_erase {
                // The explanation above is enough; the button below starts the way out.
                col = col.push(primary_button(
                    "Delete the local copies and start over",
                    Some(msg(LockMsg::Forgot)),
                ));
            }
        }
    }
    container(
        container(col)
            .padding(28)
            .max_width(440)
            .width(Length::Fill)
            .style(theme::card),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .center_x(Length::Fill)
    .center_y(Length::Fill)
    .padding(20)
    .into()
}

/// The "Privacy and lock" card in Settings.
pub fn settings_section(app: &App) -> Element<'_, Message> {
    let l = &app.lock;
    let mut col = column![muted(
        "Your mail is always stored encrypted here, with a key only this Windows or Linux user can reach. A passcode adds a second lock: without it, the saved mail is unreadable even to someone with your files who is signed in as you."
    )]
    .spacing(10);
    if let Some(f) = &l.form {
        let (heading, save) = match f.kind {
            FormKind::Set => ("Set a passcode", "Set passcode"),
            FormKind::Change => ("Change the passcode", "Change passcode"),
            FormKind::Remove => ("Remove the passcode", "Remove passcode"),
        };
        let mut form = column![text(heading).size(14).font(SEMIBOLD)].spacing(8);
        if f.kind != FormKind::Set {
            form = form.push(labelled(
                "Current passcode",
                secret(
                    "Current passcode",
                    &f.current,
                    |s| msg(LockMsg::FormCurrent(s)),
                    msg(LockMsg::FormSave),
                ),
            ));
        }
        if f.kind != FormKind::Remove {
            form = form
                .push(labelled(
                    "New passcode (at least 8 characters; a few random words work well)",
                    secret(
                        "New passcode",
                        &f.new,
                        |s| msg(LockMsg::FormNew(s)),
                        msg(LockMsg::FormSave),
                    ),
                ))
                .push(secret(
                    "Type it again",
                    &f.again,
                    |s| msg(LockMsg::FormAgain(s)),
                    msg(LockMsg::FormSave),
                ));
        }
        if f.kind == FormKind::Set {
            form = form.push(muted(
                "The passcode is never stored. If you forget it, delete the saved mail on this computer and download it again; accounts and server mail are unaffected.",
            ));
        }
        if let Some(e) = &f.error {
            form = form.push(banner(
                theme::Tone::Danger,
                Icon::Warning,
                text(e.clone()).size(13).into(),
            ));
        }
        let save_btn: Element<'static, Message> = if f.busy {
            primary_button("Working…", None)
        } else {
            primary_button(save, Some(msg(LockMsg::FormSave)))
        };
        form = form.push(
            row![
                save_btn,
                secondary_button("Cancel", Some(msg(LockMsg::FormCancel)))
            ]
            .spacing(8),
        );
        col = col.push(container(form).padding(12).style(theme::card));
    } else if l.passcode_on {
        col = col
            .push(
                row![
                    icon(Icon::Check, 16.0, theme::c().ok),
                    text("A passcode is set.").size(14),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            )
            .push(
                row![
                    primary_button("Lock now", Some(msg(LockMsg::Now))),
                    secondary_button(
                        "Change passcode",
                        Some(msg(LockMsg::FormOpen(FormKind::Change)))
                    ),
                    secondary_button(
                        "Remove passcode",
                        Some(msg(LockMsg::FormOpen(FormKind::Remove)))
                    ),
                ]
                .spacing(8),
            )
            .push(labelled(
                "Lock by itself after this time without use",
                row(crate::prefs::LOCK_AFTER.map(|m| {
                    super::settings::choice(
                        if m == 0 {
                            "Never".to_owned()
                        } else {
                            format!("{m} min")
                        },
                        app.prefs.lock_after == m,
                        msg(LockMsg::AutoLock(m)),
                    )
                }))
                .spacing(8)
                .wrap()
                .into(),
            ));
    } else {
        col = col.push(row![
            secondary_button(
                "Set a passcode",
                Some(msg(LockMsg::FormOpen(FormKind::Set)))
            ),
            fill_space(),
        ]);
    }
    container(column![text("Privacy and lock").size(16).font(SEMIBOLD), col].spacing(10))
        .padding(18)
        .width(Length::Fill)
        .style(theme::card)
        .into()
}
