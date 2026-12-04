//! The icon in the notification area ("system tray"), used when EMAYL is set to keep running
//! in the background. Only Windows has one; elsewhere [`install`] says "no" and the program
//! keeps the earlier behaviour (the window goes to the taskbar).
//!
//! The icon must be created and used on the thread that runs the window, so it lives in
//! a thread-local here and the rest of the program only calls these four functions.

/// What the person did with the icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayEvent {
    /// Left click, double click or "Open EMAYL": show the window.
    Open,
    /// "Quit EMAYL": end the program.
    Quit,
}

#[cfg(windows)]
#[path = "tray_win.rs"]
mod imp;

#[cfg(not(windows))]
mod imp {
    use super::TrayEvent;

    pub fn install(_tooltip: &str) -> bool {
        false
    }
    pub fn remove() {}
    pub fn set_tooltip(_text: &str) {}
    pub fn poll() -> Vec<TrayEvent> {
        Vec::new()
    }
}

/// Puts the icon in the notification area. False when that did not work (the caller then falls
/// back to the taskbar, so the window can never be hidden with no way back).
pub fn install(tooltip: &str) -> bool {
    imp::install(tooltip)
}

/// Takes the icon away.
pub fn remove() {
    imp::remove();
}

/// The text shown when the pointer rests on the icon.
pub fn set_tooltip(text: &str) {
    imp::set_tooltip(text);
}

/// What happened since the last call.
pub fn poll() -> Vec<TrayEvent> {
    imp::poll()
}

/// What pressing the close button does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseAction {
    /// The program ends.
    End,
    /// The window goes to the taskbar.
    Minimise,
    /// The window is hidden; the notification-area icon is the way back.
    HideToTray,
}

/// `keeps_running` is the program's own decision that closing must not end it (see
/// `App::keeps_running_on_close`); `tray_on` says the icon is really in place. The window is
/// hidden only when both hold: a hidden window with no icon could not be found again.
pub fn close_action(keeps_running: bool, tray_on: bool) -> CloseAction {
    match (keeps_running, tray_on) {
        (false, _) => CloseAction::End,
        (true, false) => CloseAction::Minimise,
        (true, true) => CloseAction::HideToTray,
    }
}

/// The tooltip for a number of unread messages.
pub fn tooltip_for(unread: u32) -> String {
    match unread {
        0 => "EMAYL".to_owned(),
        1 => "EMAYL: 1 unread message".to_owned(),
        n => format!("EMAYL: {n} unread messages"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_is_hidden_only_when_the_icon_is_there() {
        assert_eq!(close_action(false, false), CloseAction::End);
        assert_eq!(close_action(false, true), CloseAction::End);
        assert_eq!(close_action(true, false), CloseAction::Minimise);
        assert_eq!(close_action(true, true), CloseAction::HideToTray);
    }

    #[test]
    fn the_tooltip_says_how_many_are_unread() {
        assert_eq!(tooltip_for(0), "EMAYL");
        assert_eq!(tooltip_for(1), "EMAYL: 1 unread message");
        assert_eq!(tooltip_for(12), "EMAYL: 12 unread messages");
    }

    #[cfg(not(windows))]
    #[test]
    fn without_a_notification_area_nothing_is_installed() {
        assert!(!install("EMAYL"));
        assert!(poll().is_empty());
    }
}
