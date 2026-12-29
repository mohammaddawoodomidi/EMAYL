// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 MDO and Claude. See the LICENSE and NOTICE files.
//! The Linux notification-area icon, a StatusNotifierItem made with the `ksni` library.
//! Only compiled on Linux (see `tray.rs`).
//!
//! Most desktops (KDE Plasma, XFCE, Cinnamon, MATE, Budgie, COSMIC, and GNOME with the
//! "AppIndicator" extension) have a host for such icons. Stock GNOME does not; there
//! `install` says "no" and the program keeps the window in the taskbar, so a hidden window
//! can never be left without a way back.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};

use ksni::blocking::{Handle, TrayMethods};
use ksni::menu::StandardItem;
use ksni::{Error, Icon, MenuItem, ToolTip, Tray};

use super::TrayEvent;

/// The program's icon as raw pixels (64 x 64, RGBA), the same picture the window uses.
const ICON_RGBA: &[u8] = include_bytes!("../../../assets/icon/window-64.rgba");
const ICON_SIDE: u32 = 64;

/// What the person did with the icon, waiting for the window thread to pick it up.
static EVENTS: Mutex<Vec<TrayEvent>> = Mutex::new(Vec::new());
/// The running icon service, if any.
static HANDLE: Mutex<Option<Handle<EmaylTray>>> = Mutex::new(None);
/// Whether a host for the icon is there right now (it can leave and come back, for example
/// when the desktop shell restarts).
static ONLINE: AtomicBool = AtomicBool::new(false);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // A poisoned lock only means another thread panicked; the data is still fine to use.
    m.lock().unwrap_or_else(|p| p.into_inner())
}

fn push(event: TrayEvent) {
    lock(&EVENTS).push(event);
}

/// ksni wants ARGB32 in network byte order; the program's pictures are RGBA.
fn argb(rgba: &[u8]) -> Vec<u8> {
    rgba.chunks_exact(4)
        .flat_map(|p| [p[3], p[0], p[1], p[2]])
        .collect()
}

fn picture(rgba: &[u8]) -> Icon {
    Icon {
        width: ICON_SIDE as i32,
        height: ICON_SIDE as i32,
        data: argb(rgba),
    }
}

struct EmaylTray {
    tooltip: String,
    icon: Icon,
}

impl Tray for EmaylTray {
    fn id(&self) -> String {
        "emayl".to_owned()
    }
    fn title(&self) -> String {
        "EMAYL".to_owned()
    }
    fn icon_pixmap(&self) -> Vec<Icon> {
        vec![Icon {
            width: self.icon.width,
            height: self.icon.height,
            data: self.icon.data.clone(),
        }]
    }
    fn tool_tip(&self) -> ToolTip {
        ToolTip {
            title: self.tooltip.clone(),
            ..ToolTip::default()
        }
    }
    fn activate(&mut self, _x: i32, _y: i32, _token: Option<String>) {
        push(TrayEvent::Open);
    }
    fn secondary_activate(&mut self, _x: i32, _y: i32, _token: Option<String>) {
        push(TrayEvent::Open);
    }
    fn menu(&self) -> Vec<MenuItem<Self>> {
        vec![
            MenuItem::Standard(StandardItem {
                label: "Open EMAYL".to_owned(),
                activate: Box::new(|_, _| push(TrayEvent::Open)),
                ..StandardItem::default()
            }),
            MenuItem::Separator,
            MenuItem::Standard(StandardItem {
                label: "Quit EMAYL".to_owned(),
                activate: Box::new(|_, _| push(TrayEvent::Quit)),
                ..StandardItem::default()
            }),
        ]
    }
    fn tray_available(&self) {
        ONLINE.store(true, Ordering::SeqCst);
    }
    fn tray_unavailable(&self, _reason: Error) -> bool {
        // Keep the service: the host usually comes back. Meanwhile `alive` says "no", so the
        // window is brought back instead of staying hidden.
        ONLINE.store(false, Ordering::SeqCst);
        true
    }
}

pub fn install(tooltip: &str) -> bool {
    let mut slot = lock(&HANDLE);
    if let Some(h) = slot.as_ref() {
        if !h.is_stopped() {
            return ONLINE.load(Ordering::SeqCst);
        }
        *slot = None;
    }
    lock(&EVENTS).clear();
    let tray = EmaylTray {
        tooltip: tooltip.to_owned(),
        icon: picture(ICON_RGBA),
    };
    // `spawn` fails when there is no session bus, no icon host on this desktop, or the host
    // is not ready yet; the caller tries again later.
    match tray.spawn() {
        Ok(handle) => {
            ONLINE.store(true, Ordering::SeqCst);
            *slot = Some(handle);
            true
        }
        Err(_) => {
            ONLINE.store(false, Ordering::SeqCst);
            false
        }
    }
}

pub fn remove() {
    let taken = lock(&HANDLE).take();
    if let Some(h) = taken {
        // Dropping the handle alone would leave the service running.
        h.shutdown().wait();
    }
    ONLINE.store(false, Ordering::SeqCst);
    lock(&EVENTS).clear();
}

pub fn set_tooltip(text: &str) {
    if let Some(h) = lock(&HANDLE).as_ref() {
        let text = text.to_owned();
        let _ = h.update(move |t| t.tooltip = text);
    }
}

/// Puts the unread count on the icon as a red bubble. A picture that cannot be made leaves the
/// icon as it was; the tooltip still carries the number.
pub fn set_unread(count: usize) {
    let rgba = crate::badge::tray_picture(ICON_RGBA, ICON_SIDE, count);
    let icon = picture(&rgba);
    if let Some(h) = lock(&HANDLE).as_ref() {
        let _ = h.update(move |t| t.icon = icon);
    }
}

pub fn poll() -> Vec<TrayEvent> {
    std::mem::take(&mut *lock(&EVENTS))
}

/// True while the icon is really on screen.
pub fn alive() -> bool {
    lock(&HANDLE)
        .as_ref()
        .is_some_and(|h| !h.is_stopped() && ONLINE.load(Ordering::SeqCst))
}

#[cfg(test)]
mod tests {
    #[test]
    fn pictures_are_turned_from_rgba_to_argb() {
        assert_eq!(
            super::argb(&[1, 2, 3, 4, 5, 6, 7, 8]),
            vec![4, 1, 2, 3, 8, 5, 6, 7]
        );
    }
}

/// Needs a StatusNotifierWatcher on the session bus; run by hand (see `TESTING.md`, Batch 22).
#[cfg(test)]
mod live {
    #[test]
    #[ignore = "needs a session bus with an icon host"]
    fn the_icon_registers_answers_clicks_and_notices_the_host_leaving() {
        use super::super::TrayEvent;
        assert!(super::install("EMAYL: test"), "no icon host answered");
        assert!(super::alive());
        super::set_unread(5);
        super::set_tooltip("EMAYL: 5 unread messages");
        // The test driver (a shell script) clicks the icon; wait for it.
        let mut got = Vec::new();
        for _ in 0..100 {
            got.extend(super::poll());
            if got.contains(&TrayEvent::Open) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        assert!(got.contains(&TrayEvent::Open), "no click arrived: {got:?}");
        super::remove();
        assert!(!super::alive());
    }
}
