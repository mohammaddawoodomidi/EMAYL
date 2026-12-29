// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 MDO and Claude. See the LICENSE and NOTICE files.
//! The Windows notification-area icon, made with the `tray-icon` library.
//! Only compiled on Windows (see `tray.rs`).

use std::cell::RefCell;

use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use super::TrayEvent;

/// The program's icon as raw pixels (64 x 64, RGBA), the same picture the window uses.
const ICON_RGBA: &[u8] = include_bytes!("../../../assets/icon/window-64.rgba");
const ICON_SIDE: u32 = 64;

struct Installed {
    icon: TrayIcon,
    open: MenuId,
    quit: MenuId,
}

thread_local! {
    static TRAY: RefCell<Option<Installed>> = const { RefCell::new(None) };
}

fn build(tooltip: &str) -> Option<Installed> {
    let icon = Icon::from_rgba(ICON_RGBA.to_vec(), ICON_SIDE, ICON_SIDE).ok()?;
    let open = MenuItem::new("Open EMAYL", true, None);
    let quit = MenuItem::new("Quit EMAYL", true, None);
    let menu = Menu::new();
    menu.append_items(&[&open, &PredefinedMenuItem::separator(), &quit])
        .ok()?;
    let icon = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        // The left button opens the window; the menu is on the right button.
        .with_menu_on_left_click(false)
        .with_tooltip(tooltip)
        .with_icon(icon)
        .build()
        .ok()?;
    Some(Installed {
        icon,
        open: open.id().clone(),
        quit: quit.id().clone(),
    })
}

pub fn install(tooltip: &str) -> bool {
    TRAY.with(|t| {
        if t.borrow().is_some() {
            return true;
        }
        // Clicks from an earlier icon must not act on this one.
        while MenuEvent::receiver().try_recv().is_ok() {}
        while TrayIconEvent::receiver().try_recv().is_ok() {}
        match build(tooltip) {
            Some(i) => {
                *t.borrow_mut() = Some(i);
                true
            }
            None => false,
        }
    })
}

pub fn remove() {
    // Dropping the icon takes it out of the notification area.
    TRAY.with(|t| *t.borrow_mut() = None);
}

pub fn set_tooltip(text: &str) {
    TRAY.with(|t| {
        if let Some(i) = t.borrow().as_ref() {
            // A tooltip that cannot be set is not worth a message.
            let _ = i.icon.set_tooltip(Some(text));
        }
    });
}

/// Puts the unread count on the icon as a red bubble. A picture that cannot be made or set
/// leaves the icon as it was; the tooltip still carries the number.
pub fn set_unread(count: usize) {
    let rgba = crate::badge::tray_picture(ICON_RGBA, ICON_SIDE, count);
    let Ok(picture) = Icon::from_rgba(rgba, ICON_SIDE, ICON_SIDE) else {
        return;
    };
    TRAY.with(|t| {
        if let Some(i) = t.borrow().as_ref() {
            let _ = i.icon.set_icon(Some(picture));
        }
    });
}

pub fn poll() -> Vec<TrayEvent> {
    TRAY.with(|t| {
        let guard = t.borrow();
        let Some(i) = guard.as_ref() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        while let Ok(e) = MenuEvent::receiver().try_recv() {
            if e.id == i.open {
                out.push(TrayEvent::Open);
            } else if e.id == i.quit {
                out.push(TrayEvent::Quit);
            }
        }
        while let Ok(e) = TrayIconEvent::receiver().try_recv() {
            match e {
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
                | TrayIconEvent::DoubleClick {
                    button: MouseButton::Left,
                    ..
                } => out.push(TrayEvent::Open),
                _ => {}
            }
        }
        out
    })
}

/// True while the icon is installed. Windows tells the library when Explorer restarts and the
/// icon is re-created by it, so being installed is the best answer available.
pub fn alive() -> bool {
    TRAY.with(|t| t.borrow().is_some())
}
