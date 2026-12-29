// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 MDO and Claude. See the LICENSE and NOTICE files.
//! The "you have unread mail" mark.
//!
//! * **Windows**: a small red count bubble ([`overlay`]) shown on the program's taskbar button
//!   through the taskbar's own "overlay icon" feature (the few system calls it needs live in the
//!   separate `taskbar` crate).
//! * **Linux window icon** ([`with_badge`]): the program's own icon with a red count bubble in
//!   its corner, for window lists that show the icon.
//! * **Linux dock count** ([`launcher`]): the count shown by the Ubuntu dock, KDE Plasma and other
//!   docks that follow the "Unity launcher entry" convention.
//!
//! None of them sends anything over the internet, and none contains message text.

const RED: [u8; 3] = [0xE5, 0x39, 0x35];
const WHITE: [u8; 3] = [0xFF, 0xFF, 0xFF];

/// 5x7 pictures of the characters a badge can show; each row is 5 bits, top to bottom.
fn glyph(c: char) -> [u8; 7] {
    match c {
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1F],
        '3' => [0x1F, 0x02, 0x04, 0x02, 0x01, 0x11, 0x0E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        '+' => [0x00, 0x04, 0x04, 0x1F, 0x04, 0x04, 0x00],
        _ => [0; 7],
    }
}

/// What the bubble says: the number, or "99+" from a hundred up.
pub fn label(count: usize) -> String {
    if count > 99 {
        "99+".to_owned()
    } else {
        count.to_string()
    }
}

fn blend(px: &mut [u8], rgb: [u8; 3], cover: f32) {
    let cover = cover.clamp(0.0, 1.0);
    for i in 0..3 {
        px[i] = (f32::from(px[i]) * (1.0 - cover) + f32::from(rgb[i]) * cover).round() as u8;
    }
    // The bubble is opaque where it is drawn.
    let a = f32::from(px[3]) * (1.0 - cover) + 255.0 * cover;
    px[3] = a.round() as u8;
}

/// Paints a red bubble (with a white ring of width `ring`, if any) centred at (`cx`, `cy`) and
/// the characters of `text` in it, on a square RGBA picture `side` pixels wide.
fn paint_bubble(
    out: &mut [u8],
    side: u32,
    centre: (f32, f32),
    radius: f32,
    ring: f32,
    text: &str,
    big_digits: bool,
) {
    let side_us = side as usize;
    let (cx, cy) = centre;
    for y in 0..side_us {
        for x in 0..side_us {
            let d = ((x as f32 + 0.5 - cx).powi(2) + (y as f32 + 0.5 - cy).powi(2)).sqrt();
            let i = (y * side_us + x) * 4;
            // A white ring first, so the bubble stands out from any icon colour.
            if ring > 0.0 {
                blend(&mut out[i..i + 4], WHITE, radius + ring - d + 0.5);
            }
            blend(&mut out[i..i + 4], RED, radius - d + 0.5);
        }
    }
    // The characters, centred in the bubble.
    let chars: Vec<char> = text.chars().collect();
    if chars.is_empty() {
        return;
    }
    // The notification-area icon is shown at 16 to 32 pixels, so its digits are drawn as large
    // as the bubble allows.
    let scale = match (chars.len(), big_digits) {
        (1, true) => 5,
        (2, true) => 3,
        (1, false) => 3,
        _ => 2,
    };
    let width = chars.len() * 5 * scale + (chars.len() - 1) * scale;
    let height = 7 * scale;
    let left = (cx - width as f32 / 2.0).round() as i32;
    let top = (cy - height as f32 / 2.0).round() as i32;
    for (n, ch) in chars.iter().enumerate() {
        let rows = glyph(*ch);
        let gx = left + (n * 6 * scale) as i32;
        for (ry, row) in rows.iter().enumerate() {
            for rx in 0..5 {
                if row >> (4 - rx) & 1 == 1 {
                    for dy in 0..scale {
                        for dx in 0..scale {
                            let px = gx + (rx * scale + dx) as i32;
                            let py = top + (ry * scale + dy) as i32;
                            if (0..side as i32).contains(&px) && (0..side as i32).contains(&py) {
                                let i = (py as usize * side_us + px as usize) * 4;
                                blend(&mut out[i..i + 4], WHITE, 1.0);
                            }
                        }
                    }
                }
            }
        }
    }
}

/// `base` is a square RGBA picture `side` pixels wide. Returns it with a red bubble showing
/// `count` in the bottom-right corner; the same picture when `count` is 0.
pub fn with_badge(base: &[u8], side: u32, count: usize) -> Vec<u8> {
    let mut out = base.to_vec();
    let side_us = side as usize;
    if count == 0 || out.len() != side_us * side_us * 4 || side < 32 {
        return out;
    }
    let s = side as f32;
    let radius = s * 0.36;
    let c = s - radius - 1.0;
    paint_bubble(&mut out, side, (c, c), radius, 2.0, &label(count), false);
    out
}

/// The program's icon for the notification area with the unread count in a big red bubble in
/// its corner (the same picture when `count` is 0; from a hundred up it says 99). The area shows icons at 16 to 32 pixels, so
/// the bubble is larger than the one on window icons and the digits are as large as it allows.
pub fn tray_picture(base: &[u8], side: u32, count: usize) -> Vec<u8> {
    let mut out = base.to_vec();
    let side_us = side as usize;
    if count == 0 || out.len() != side_us * side_us * 4 || side < 32 {
        return out;
    }
    let s = side as f32;
    let radius = s * 0.38;
    let c = s - radius - 1.0;
    // "99+" would be unreadable at 16 to 24 pixels, so from a hundred up it says "99".
    paint_bubble(
        &mut out,
        side,
        (c, c),
        radius,
        2.0,
        &count.min(99).to_string(),
        true,
    );
    out
}

/// The side, in pixels, of the picture [`overlay`] makes.
pub const OVERLAY_SIDE: u32 = 32;

/// The picture for the Windows taskbar button: a red bubble on a clear background, as big as
/// the picture allows (Windows shrinks it into the button's corner). From a hundred up it says
/// "99", because "99+" is too small to read at that size. `None` when there is nothing unread.
pub fn overlay(count: usize) -> Option<Vec<u8>> {
    if count == 0 {
        return None;
    }
    let side = OVERLAY_SIDE;
    let mut out = vec![0u8; (side * side * 4) as usize];
    let text = count.min(99).to_string();
    let mid = side as f32 / 2.0;
    paint_bubble(&mut out, side, (mid, mid), mid - 1.0, 0.0, &text, false);
    Some(out)
}

/// What a screen reader says for the taskbar badge.
pub fn overlay_text(count: usize) -> String {
    match count {
        1 => "1 unread message".to_owned(),
        n => format!("{n} unread messages"),
    }
}

/// Tells the dock how many unread messages there are. Does nothing where there is no dock
/// to tell, and never fails loudly.
#[cfg(target_os = "linux")]
pub fn launcher(count: usize) {
    use std::sync::mpsc::{Sender, channel};
    use std::sync::{Mutex, OnceLock};

    // One small helper thread keeps one connection to the session bus for the whole run. Talking
    // to the bus can wait on another program, so it never happens on the window's own thread.
    static WORKER: OnceLock<Mutex<Option<Sender<usize>>>> = OnceLock::new();
    let slot = WORKER.get_or_init(|| Mutex::new(None));
    let Ok(mut slot) = slot.lock() else {
        return;
    };
    if let Some(tx) = slot.as_ref()
        && tx.send(count).is_ok()
    {
        return;
    }
    let (tx, rx) = channel();
    let started = std::thread::Builder::new()
        .name("dock-count".into())
        .spawn(move || dock_worker(&rx));
    if started.is_ok() && tx.send(count).is_ok() {
        *slot = Some(tx);
    }
}

#[cfg(not(target_os = "linux"))]
pub fn launcher(_count: usize) {}

/// How often the count is announced again while there is something to show, so a dock that
/// started after the program, or was restarted, still learns it.
#[cfg(target_os = "linux")]
const REANNOUNCE: std::time::Duration = std::time::Duration::from_secs(30);

#[cfg(target_os = "linux")]
fn dock_worker(rx: &std::sync::mpsc::Receiver<usize>) {
    use std::sync::mpsc::RecvTimeoutError;

    let mut bus: Option<zbus::Connection> = None;
    let mut count = 0usize;
    loop {
        let changed = match rx.recv_timeout(REANNOUNCE) {
            Ok(n) => {
                let changed = n != count;
                count = n;
                changed
            }
            Err(RecvTimeoutError::Timeout) => false,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        // Nothing to show and nothing new: leave the bus alone.
        if count == 0 && !changed {
            continue;
        }
        if bus.is_none() {
            bus = block_on(zbus::Connection::session()).ok();
        }
        if let Some(conn) = &bus
            && emit_launcher_count(conn, count).is_err()
        {
            // The bus went away; connect again next time.
            bus = None;
        }
    }
}

/// The name docks know the program by: the desktop file's name, `emayl.desktop`.
#[cfg(target_os = "linux")]
const DESKTOP_URI: &str = "application://emayl.desktop";

/// The "Unity launcher entry" convention: a signal on the user's own session bus, no files
/// and no network. Ubuntu's dock, KDE Plasma and several others listen for it.
#[cfg(target_os = "linux")]
fn emit_launcher_count(bus: &zbus::Connection, count: usize) -> zbus::Result<()> {
    use std::collections::HashMap;
    use zbus::Variant as Value;

    let mut props: HashMap<&str, Value<'_>> = HashMap::new();
    props.insert(
        "count",
        Value::I64(i64::try_from(count).unwrap_or(i64::MAX)),
    );
    props.insert("count-visible", Value::Bool(count > 0));
    block_on(bus.emit_signal(
        None::<&str>,
        "/com/canonical/unity/launcherentry/1",
        "com.canonical.Unity.LauncherEntry",
        "Update",
        &(DESKTOP_URI, props),
    ))
}

/// The worker thread has nothing else to do while it talks to the bus, so it simply waits for
/// each call (zbus 6 only has the asynchronous interface).
#[cfg(target_os = "linux")]
fn block_on<T>(call: impl std::future::Future<Output = T>) -> T {
    futures_executor::block_on(call)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn base() -> Vec<u8> {
        // A plain blue square, fully opaque.
        std::iter::repeat_n([0x20, 0x50, 0xE0, 0xFF], 64 * 64)
            .flatten()
            .collect()
    }

    fn px(img: &[u8], x: usize, y: usize) -> [u8; 4] {
        let i = (y * 64 + x) * 4;
        [img[i], img[i + 1], img[i + 2], img[i + 3]]
    }

    #[test]
    fn the_tray_picture_has_a_larger_bubble_and_larger_digits() {
        assert_eq!(tray_picture(&base(), 64, 0), base());
        let reds = |img: &[u8]| {
            (0..64 * 64)
                .filter(|i| {
                    let p = &img[i * 4..i * 4 + 4];
                    p[0] > 0xC0 && p[1] < 0x60 && p[2] < 0x60
                })
                .count()
        };
        let window = with_badge(&base(), 64, 7);
        let tray = tray_picture(&base(), 64, 7);
        assert!(
            reds(&tray) > reds(&window),
            "{} vs {}",
            reds(&tray),
            reds(&window)
        );
        // The top-left corner of the icon is untouched.
        assert_eq!(px(&tray, 2, 2), [0x20, 0x50, 0xE0, 0xFF]);
        // Every size of count fits inside the bubble: no white digit pixel outside the ring.
        for n in [1, 9, 10, 42, 99, 100, 5000] {
            let img = tray_picture(&base(), 64, n);
            assert_ne!(img, base(), "{n}");
            for y in 0..64 {
                for x in 0..64 {
                    if px(&img, x, y) != [0x20, 0x50, 0xE0, 0xFF] {
                        assert!(
                            x >= 12 && y >= 12,
                            "{n}: pixel {x},{y} changed far from the corner"
                        );
                    }
                }
            }
        }
        assert_ne!(tray_picture(&base(), 64, 1), tray_picture(&base(), 64, 2));
        assert_eq!(
            tray_picture(&base(), 64, 100),
            tray_picture(&base(), 64, 12345)
        );
        assert_eq!(
            tray_picture(&base(), 64, 99),
            tray_picture(&base(), 64, 100)
        );
    }

    #[test]
    fn no_unread_mail_means_the_plain_icon() {
        assert_eq!(with_badge(&base(), 64, 0), base());
    }

    #[test]
    fn a_bubble_is_drawn_in_the_corner_and_nowhere_else() {
        let img = with_badge(&base(), 64, 3);
        assert_ne!(img, base());
        // Top-left stays as it was; the bubble's edge area is red.
        assert_eq!(px(&img, 2, 2), [0x20, 0x50, 0xE0, 0xFF]);
        assert_eq!(px(&img, 32, 5), [0x20, 0x50, 0xE0, 0xFF]);
        let red = px(&img, 41, 55);
        assert!(red[0] > 0xC0 && red[1] < 0x60 && red[2] < 0x60, "{red:?}");
        // White digit pixels exist inside it.
        let whites = (36..62)
            .flat_map(|y| (36..62).map(move |x| (x, y)))
            .filter(|&(x, y)| px(&img, x, y)[..3] == [255, 255, 255])
            .count();
        assert!(whites > 20, "{whites}");
    }

    #[test]
    fn different_counts_look_different_and_big_counts_say_99_plus() {
        let one = with_badge(&base(), 64, 1);
        let two = with_badge(&base(), 64, 2);
        let many = with_badge(&base(), 64, 250);
        assert_ne!(one, two);
        assert_ne!(two, many);
        assert_eq!(label(7), "7");
        assert_eq!(label(99), "99");
        assert_eq!(label(100), "99+");
        assert_eq!(with_badge(&base(), 64, 100), with_badge(&base(), 64, 5000));
    }

    #[test]
    fn wrong_sized_input_is_returned_unchanged() {
        let odd = vec![7u8; 10];
        assert_eq!(with_badge(&odd, 64, 3), odd);
        assert_eq!(with_badge(&base(), 16, 3), base());
    }

    #[test]
    fn transparent_corners_become_a_solid_bubble() {
        let clear = vec![0u8; 64 * 64 * 4];
        let img = with_badge(&clear, 64, 5);
        assert_eq!(px(&img, 1, 1)[3], 0);
        assert_eq!(px(&img, 41, 55)[3], 255);
    }

    #[test]
    fn the_taskbar_bubble_is_clear_around_a_round_red_bubble() {
        assert!(overlay(0).is_none());
        let img = overlay(3).unwrap();
        assert_eq!(img.len(), (OVERLAY_SIDE * OVERLAY_SIDE * 4) as usize);
        let at = |x: usize, y: usize| {
            let i = (y * OVERLAY_SIDE as usize + x) * 4;
            [img[i], img[i + 1], img[i + 2], img[i + 3]]
        };
        assert_eq!(at(0, 0)[3], 0, "the corner is clear");
        assert_eq!(at(31, 31)[3], 0);
        let edge = at(16, 3);
        assert_eq!(edge[3], 255, "the bubble is solid");
        assert!(edge[0] > 0xC0 && edge[1] < 0x60, "{edge:?}");
        let whites = (0..32)
            .flat_map(|y| (0..32).map(move |x| (x, y)))
            .filter(|&(x, y)| at(x, y)[..3] == [255, 255, 255] && at(x, y)[3] == 255)
            .count();
        assert!(whites > 20, "{whites}");
    }

    #[test]
    fn the_taskbar_bubble_stops_at_99_and_has_a_spoken_text() {
        assert_ne!(overlay(5), overlay(6));
        assert_eq!(overlay(99), overlay(100));
        assert_eq!(overlay(100), overlay(9999));
        assert_eq!(overlay_text(1), "1 unread message");
        assert_eq!(overlay_text(12), "12 unread messages");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_dock_receives_the_count_over_the_session_bus() {
        use futures_util::StreamExt;
        use zbus::MatchRule;
        use zbus::Variant as Value;
        use zbus::message::Type;
        // Without a session bus (a build server, say) there is no dock to tell.
        if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() {
            eprintln!("no session bus here; dock test skipped");
            return;
        }
        let listener = block_on(zbus::Connection::session()).unwrap();
        let rule = MatchRule::builder()
            .msg_type(Type::Signal)
            .interface("com.canonical.Unity.LauncherEntry")
            .build()
            .unwrap();
        let mut seen =
            block_on(zbus::MessageStream::for_match_rule(rule, &listener, None)).unwrap();
        launcher(7);
        let first = block_on(seen.next()).unwrap().unwrap();
        {
            let body = first.body();
            let (uri, props): (String, std::collections::HashMap<String, Value<'_>>) =
                body.deserialize().unwrap();
            assert_eq!(uri, "application://emayl.desktop");
            assert_eq!(props["count"], Value::I64(7));
            assert_eq!(props["count-visible"], Value::Bool(true));
        }
        // A later change comes over the same connection, and hides the count at zero.
        launcher(0);
        let second = block_on(seen.next()).unwrap().unwrap();
        let body = second.body();
        let (_, props): (String, std::collections::HashMap<String, Value<'_>>) =
            body.deserialize().unwrap();
        assert_eq!(props["count-visible"], Value::Bool(false));
        assert_eq!(
            first.header().sender().map(ToString::to_string),
            second.header().sender().map(ToString::to_string),
            "one connection is kept for the whole run"
        );
    }
}
