// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 MDO and Claude. See the LICENSE and NOTICE files.
//! "Match my computer": whether the desktop is set to a light or a dark look.
//!
//! * **Windows** (and any other system): asked from the window toolkit, as before.
//! * **Linux**: asked from the desktop's own settings service (the "settings portal" that GNOME,
//!   KDE Plasma, Cinnamon, XFCE and others offer), once at the start and again whenever the person
//!   changes the look. Nothing is sent anywhere; it is a read-only question to a program on the
//!   same computer. Without such a service the answer simply stays "light".
//!
//! The toolkit's own Linux detection is left off on purpose: it brings an older, vulnerable copy of
//! the D-Bus library into the program (see SECURITY.md).

use crate::app::Message;
use iced::{Subscription, Task};

/// The question to ask once at the start. On Linux the stream of [`changes`] already begins with
/// the current look, so there is nothing to ask here.
pub fn at_start() -> Task<Message> {
    #[cfg(target_os = "linux")]
    {
        Task::none()
    }
    #[cfg(not(target_os = "linux"))]
    {
        iced::system::theme().map(Message::SystemTheme)
    }
}

/// The current look, followed by every change of it.
pub fn changes() -> Subscription<Message> {
    #[cfg(target_os = "linux")]
    {
        Subscription::run(portal::stream).map(Message::SystemTheme)
    }
    #[cfg(not(target_os = "linux"))]
    {
        iced::system::theme_changes().map(Message::SystemTheme)
    }
}

#[cfg(target_os = "linux")]
mod portal {
    use iced::futures::channel::mpsc;
    use iced::futures::{SinkExt, Stream, StreamExt};
    use iced::theme::Mode;
    use zbus::{OwnedVariant as OwnedValue, Variant as Value};

    const SERVICE: &str = "org.freedesktop.portal.Desktop";
    const PATH: &str = "/org/freedesktop/portal/desktop";
    const INTERFACE: &str = "org.freedesktop.portal.Settings";
    const NAMESPACE: &str = "org.freedesktop.appearance";
    const KEY: &str = "color-scheme";

    /// What the desktop's "colour scheme" setting means: 1 is dark, 2 is light, 0 (and anything
    /// unknown that is still a number) is "no preference". Older portals wrapped the number in a
    /// second variant; both shapes are understood. Anything that is not a number gives `None`.
    pub(super) fn mode_of(value: &Value<'_>) -> Option<Mode> {
        match value {
            Value::Variant(inner) => mode_of(inner),
            Value::U32(1) => Some(Mode::Dark),
            Value::U32(2) => Some(Mode::Light),
            Value::U32(_) => Some(Mode::None),
            _ => None,
        }
    }

    /// The look now, then each change of it. Ends only if the program stops listening.
    pub(super) fn stream() -> impl Stream<Item = Mode> {
        iced::stream::channel(4, async |mut out: mpsc::Sender<Mode>| {
            // No session bus or no settings service is normal (a bare window manager, a
            // container); the look then stays as it is.
            if let Ok(connection) = zbus::Connection::session().await {
                let _ = follow(&connection, SERVICE, &mut out).await;
            }
        })
    }

    /// Reads the setting from `service` over `connection` and then reports every change of it.
    pub(super) async fn follow(
        connection: &zbus::Connection,
        service: &str,
        out: &mut mpsc::Sender<Mode>,
    ) -> zbus::Result<()> {
        let proxy = zbus::Proxy::new(connection, service, PATH, INTERFACE).await?;
        // Listen first, then read, so a change between the two cannot be missed.
        let mut changes = proxy.receive_signal("SettingChanged").await?;
        if let Ok(value) = proxy
            .call::<_, _, OwnedValue>("Read", &(NAMESPACE, KEY))
            .await
            && let Some(mode) = mode_of(&value)
            && out.send(mode).await.is_err()
        {
            return Ok(());
        }
        while let Some(message) = changes.next().await {
            let body = message.body();
            let Ok((namespace, key, value)) = body.deserialize::<(String, String, OwnedValue)>()
            else {
                continue;
            };
            if namespace == NAMESPACE
                && key == KEY
                && let Some(mode) = mode_of(&value)
                && out.send(mode).await.is_err()
            {
                break;
            }
        }
        Ok(())
    }

    #[cfg(test)]
    #[allow(clippy::unwrap_used, clippy::expect_used)]
    mod tests {
        use super::*;
        use std::time::{Duration, Instant};
        use zbus::object_server::SignalEmitter;

        #[test]
        fn the_setting_is_read_as_dark_light_or_no_preference() {
            assert_eq!(mode_of(&Value::U32(1)), Some(Mode::Dark));
            assert_eq!(mode_of(&Value::U32(2)), Some(Mode::Light));
            assert_eq!(mode_of(&Value::U32(0)), Some(Mode::None));
            assert_eq!(mode_of(&Value::U32(77)), Some(Mode::None));
            // The older portals' shape: a number inside a variant inside a variant.
            let wrapped = Value::Variant(Box::new(Value::Variant(Box::new(Value::U32(1)))));
            assert_eq!(mode_of(&wrapped), Some(Mode::Dark));
            // Something that is not a number is not an answer.
            assert_eq!(mode_of(&Value::Bool(true)), None);
            assert_eq!(mode_of(&Value::Str("dark".into())), None);
        }

        /// A stand-in for the desktop's settings service.
        struct Standin {
            scheme: u32,
            wrapped: bool,
        }

        #[zbus::interface(name = "org.freedesktop.portal.Settings")]
        impl Standin {
            fn read(&self, namespace: &str, key: &str) -> zbus::fdo::Result<Value<'static>> {
                if namespace != NAMESPACE || key != KEY {
                    return Err(zbus::fdo::Error::Failed("no such setting".into()));
                }
                let number = Value::U32(self.scheme);
                Ok(if self.wrapped {
                    Value::Variant(Box::new(number))
                } else {
                    number
                })
            }

            #[zbus(signal)]
            async fn setting_changed(
                emitter: &SignalEmitter<'_>,
                namespace: &str,
                key: &str,
                value: Value<'_>,
            ) -> zbus::Result<()>;
        }

        fn block_on<F: std::future::Future>(f: F) -> F::Output {
            futures_executor::block_on(f)
        }

        fn next_within(rx: &mut mpsc::Receiver<Mode>) -> Option<Mode> {
            let until = Instant::now() + Duration::from_secs(10);
            while Instant::now() < until {
                if let Ok(mode) = rx.try_recv() {
                    return Some(mode);
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            None
        }

        #[test]
        fn the_look_is_read_at_the_start_and_followed_over_the_session_bus() {
            // Without a session bus (a build server, say) there is nothing to ask.
            if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() {
                eprintln!("no session bus here; theme test skipped");
                return;
            }
            // A name of its own, so a real settings service on this computer is never touched.
            let name = format!("org.emayl.test.Portal{}", std::process::id());
            let standin = block_on(zbus::Connection::session()).unwrap();
            block_on(standin.object_server().at(
                PATH,
                Standin {
                    scheme: 1,
                    wrapped: true,
                },
            ))
            .unwrap();
            block_on(standin.request_name(name.as_str())).unwrap();

            let (mut tx, mut rx) = mpsc::channel::<Mode>(4);
            let listener = block_on(zbus::Connection::session()).unwrap();
            let service = name.clone();
            let worker = std::thread::spawn(move || {
                let _ = block_on(follow(&listener, &service, &mut tx));
            });

            // The first answer is the current look (here in the older, doubly wrapped shape).
            assert_eq!(next_within(&mut rx), Some(Mode::Dark));

            // A change of another setting is ignored; a change of the look is reported.
            let emitter = SignalEmitter::new(&standin, PATH).unwrap();
            block_on(Standin::setting_changed(
                &emitter,
                "org.freedesktop.appearance",
                "accent-color",
                Value::U32(2),
            ))
            .unwrap();
            block_on(Standin::setting_changed(
                &emitter,
                NAMESPACE,
                KEY,
                Value::Variant(Box::new(Value::U32(2))),
            ))
            .unwrap();
            assert_eq!(next_within(&mut rx), Some(Mode::Light));
            block_on(Standin::setting_changed(
                &emitter,
                NAMESPACE,
                KEY,
                Value::U32(1),
            ))
            .unwrap();
            assert_eq!(next_within(&mut rx), Some(Mode::Dark));

            // Closing the receiving end lets the follower finish at its next report.
            drop(rx);
            block_on(Standin::setting_changed(
                &emitter,
                NAMESPACE,
                KEY,
                Value::U32(2),
            ))
            .unwrap();
            worker.join().unwrap();
        }

        #[test]
        fn a_missing_settings_service_is_not_an_error_that_stops_the_program() {
            if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() {
                eprintln!("no session bus here; theme test skipped");
                return;
            }
            let connection = block_on(zbus::Connection::session()).unwrap();
            let (mut tx, mut rx) = mpsc::channel::<Mode>(4);
            // The read fails (nobody answers to this name); nothing is reported and the follower
            // keeps waiting, so it is stopped by dropping the receiver after a signal below.
            let name = format!("org.emayl.test.Nobody{}", std::process::id());
            let worker = std::thread::spawn(move || {
                let _ = block_on(follow(&connection, &name, &mut tx));
            });
            std::thread::sleep(Duration::from_millis(300));
            assert!(rx.try_recv().is_err());
            drop(rx);
            // The thread is left waiting for a signal that never comes; it ends with the test run.
            drop(worker);
        }
    }
}
