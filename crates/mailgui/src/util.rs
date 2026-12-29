// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 MDO and Claude. See the LICENSE and NOTICE files.
//! Small pure helpers: dates, names and colours for the list.

use chrono::{DateTime, Datelike, FixedOffset, Local, Offset, TimeZone, Utc};
use iced::Color;

/// Local time zone offset in seconds east of UTC (0 if unknown).
pub fn local_offset_secs() -> i32 {
    Local::now().offset().fix().local_minus_utc()
}

fn at(ts: i64, offset: i32) -> Option<DateTime<FixedOffset>> {
    let tz = FixedOffset::east_opt(offset)?;
    Utc.timestamp_opt(ts, 0)
        .single()
        .map(|d| d.with_timezone(&tz))
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// Short date for the message list: "14:05" today, "Nov 13" this year, "13 Nov 2025" before.
pub fn short_when(ts: i64, now: i64, offset: i32) -> String {
    let (Some(d), Some(n)) = (at(ts, offset), at(now, offset)) else {
        return String::new();
    };
    if ts <= 0 {
        return String::new();
    }
    if d.date_naive() == n.date_naive() {
        return d.format("%H:%M").to_string();
    }
    let month = MONTHS[d.month0() as usize];
    if d.year() == n.year() {
        format!("{month} {}", d.day())
    } else {
        format!("{} {month} {}", d.day(), d.year())
    }
}

/// "3 Nov" for a moment in time (empty if the time is out of range).
pub fn day_month(ts: i64, offset: i32) -> String {
    at(ts, offset)
        .map(|d| format!("{} {}", d.day(), MONTHS[d.month0() as usize]))
        .unwrap_or_default()
}

/// "3 Nov 2026" for a moment in time (empty if the time is out of range).
pub fn day_month_year(ts: i64, offset: i32) -> String {
    at(ts, offset)
        .map(|d| format!("{} {} {}", d.day(), MONTHS[d.month0() as usize], d.year()))
        .unwrap_or_default()
}

/// "Tue 3 Nov" for a moment in time.
pub fn weekday_day_month(ts: i64, offset: i32) -> String {
    at(ts, offset)
        .map(|d| {
            format!(
                "{} {} {}",
                d.format("%a"),
                d.day(),
                MONTHS[d.month0() as usize]
            )
        })
        .unwrap_or_default()
}

/// Which day of the week it is (0 = Monday ... 6 = Sunday) for a moment in time.
pub fn weekday_index(ts: i64, offset: i32) -> u32 {
    at(ts, offset).map_or(0, |d| d.weekday().num_days_from_monday())
}

/// Full date for the reader header: "Tue 17 Nov 2026, 10:00".
pub fn long_when(ts: i64, offset: i32) -> String {
    match at(ts, offset) {
        Some(d) if ts > 0 => format!(
            "{} {} {} {}, {}",
            d.format("%a"),
            d.day(),
            MONTHS[d.month0() as usize],
            d.year(),
            d.format("%H:%M")
        ),
        _ => String::new(),
    }
}

/// The name to show for a sender: the display name, else the address.
pub fn display_sender(name: &str, addr: &str) -> String {
    let n = name.trim();
    if n.is_empty() {
        addr.trim().to_owned()
    } else {
        n.to_owned()
    }
}

/// First letter (or digit) for the round avatar; "?" if there is none.
pub fn initial(name: &str, addr: &str) -> String {
    display_sender(name, addr)
        .chars()
        .find(|c| c.is_alphanumeric())
        .map_or_else(|| "?".to_owned(), |c| c.to_uppercase().collect())
}

const AVATARS: [(u8, u8, u8); 8] = [
    (0x3B, 0x6C, 0xF6),
    (0x8B, 0x5C, 0xF6),
    (0xE0, 0x6C, 0x9F),
    (0xF0, 0x8A, 0x3C),
    (0x1F, 0x9D, 0x6B),
    (0x0E, 0x9F, 0xB5),
    (0xD6, 0x45, 0x45),
    (0x64, 0x74, 0x8B),
];

/// A stable colour per sender (same address, same colour).
pub fn avatar_color(addr: &str) -> Color {
    let mut h: u32 = 2_166_136_261;
    for b in addr.trim().to_ascii_lowercase().bytes() {
        h = (h ^ u32::from(b)).wrapping_mul(16_777_619);
    }
    let (r, g, b) = AVATARS[(h as usize) % AVATARS.len()];
    Color::from_rgb8(r, g, b)
}

/// Twelve colours for accounts, chosen to be far apart from each other (different hues, and the
/// neutral slate), each dark enough to carry a white letter.
const ACCOUNT_PALETTE: [(u8, u8, u8); 12] = [
    (0xD1, 0x3B, 0x3B), // red
    (0xC4, 0x56, 0x0C), // orange
    (0x9A, 0x70, 0x00), // mustard
    (0x5A, 0x8A, 0x12), // lime
    (0x1B, 0x7A, 0x4A), // green
    (0x0E, 0x7C, 0x86), // teal
    (0x0A, 0x74, 0xB8), // sky
    (0x35, 0x58, 0xE0), // blue
    (0x7C, 0x3A, 0xED), // violet
    (0xA8, 0x3A, 0xB0), // magenta
    (0xC2, 0x33, 0x6F), // pink
    (0x5B, 0x64, 0x75), // slate
];

/// How an account is marked: a colour, and a shape (circle or rounded square).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AccountMark {
    pub color: Color,
    /// False: round mark. True: rounded square. The second set of twelve uses squares, so the
    /// first 24 accounts are all different even for someone who cannot tell two colours apart.
    pub square: bool,
}

/// The number of accounts that can be told apart by colour and shape.
pub const DISTINCT_MARKS: usize = ACCOUNT_PALETTE.len() * 2;

/// The mark for the account at this place in the account list. No two of the first
/// [`DISTINCT_MARKS`] accounts share a mark, and accounts next to each other in the list get
/// colours that are far apart.
pub fn account_mark(index: usize) -> AccountMark {
    // 5 and 12 have no common factor, so stepping by 5 visits every colour once before it
    // repeats, and neighbours are five steps (150 degrees of hue) apart.
    let slot = index % DISTINCT_MARKS;
    let colour = (slot * 5) % ACCOUNT_PALETTE.len();
    let (r, g, b) = ACCOUNT_PALETTE[colour];
    AccountMark {
        color: Color::from_rgb8(r, g, b),
        square: slot >= ACCOUNT_PALETTE.len(),
    }
}

/// The colour part of [`account_mark`].
pub fn account_color(index: usize) -> Color {
    account_mark(index).color
}

/// Human-readable size: "12 KB", "3.4 MB".
pub fn size_text(bytes: usize) -> String {
    const KB: f64 = 1024.0;
    let b = bytes as f64;
    if b < KB {
        format!("{bytes} B")
    } else if b < KB * KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{:.1} MB", b / (KB * KB))
    }
}

/// Cuts text to `max` characters, adding an ellipsis.
pub fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_owned();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Shortens a file name to at most `max` characters by dropping letters from the middle of
/// the name. The end is always kept whole: it holds the extension (`.pdf.exe`), which is what
/// tells a person what kind of file this really is.
pub fn elide_name(name: &str, max: usize) -> String {
    let chars: Vec<char> = name.chars().collect();
    if chars.len() <= max {
        return name.to_owned();
    }
    // The tail starts at the second-to-last dot, so a double extension stays visible, and is
    // never allowed to take more than two thirds of the room.
    let dots: Vec<usize> = chars
        .iter()
        .enumerate()
        .filter(|(_, c)| **c == '.')
        .map(|(i, _)| i)
        .collect();
    let room = max.saturating_sub(1);
    let cap = room * 2 / 3;
    let from = match dots.len() {
        0 => chars.len(),
        1 => dots[0],
        n => dots[n - 2],
    };
    let tail_len = (chars.len() - from).min(cap);
    let head_len = room.saturating_sub(tail_len);
    let head: String = chars[..head_len].iter().collect();
    let tail: String = chars[chars.len() - tail_len..].iter().collect();
    format!("{head}…{tail}")
}

/// The ending of a file name as a person should read it: the last extension, in lower case
/// (".exe"), or `None` when the name has none. Dots and spaces at the very end are ignored,
/// because Windows ignores them too.
pub fn extension_of(name: &str) -> Option<String> {
    let name = name.trim_end_matches(|c: char| c == '.' || c.is_whitespace());
    let (stem, ext) = name.rsplit_once('.')?;
    let ext = ext.trim();
    (!stem.is_empty() && !ext.is_empty()).then(|| format!(".{}", ext.to_lowercase()))
}

/// Longest web address handed to the operating system.
const MAX_OPEN_URL: usize = 16 * 1024;

/// The last check before an address is given to the operating system: it must be a plain
/// web address with no control characters or spaces (some openers split on those or pass
/// them on to other programs). The link check upstream already guarantees this for links
/// from messages; this keeps the promise even if a caller is changed later.
pub(crate) fn checked_web_url(url: &str) -> Result<&str, String> {
    let lower = url.to_ascii_lowercase();
    if !(lower.starts_with("https://") || lower.starts_with("http://")) {
        return Err("Only web addresses can be opened.".into());
    }
    if url.len() > MAX_OPEN_URL || url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("This web address is not safe to open.".into());
    }
    Ok(url)
}

/// Opens an address in the default browser. Only web addresses ever get here
/// (the link check refuses everything else).
pub fn open_in_browser(url: &str) -> Result<(), String> {
    let url = checked_web_url(url)?;
    open::that_detached(url).map_err(|_| "Could not open your web browser.".to_owned())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn long_file_names_lose_their_middle_and_never_their_extension() {
        let long = format!("{}.pdf.exe", "invoice".repeat(20));
        for max in [20, 32, 60] {
            let shown = elide_name(&long, max);
            assert!(shown.chars().count() <= max, "{shown}");
            assert!(shown.ends_with(".pdf.exe"), "{shown}");
            assert!(shown.contains('…'));
        }
        assert_eq!(elide_name("report.pdf", 32), "report.pdf");
        // No extension, a dotfile, and a very long extension still fit and keep their end.
        let plain = "a".repeat(100);
        assert!(elide_name(&plain, 30).chars().count() <= 30);
        assert!(
            elide_name(&format!(".{}", "b".repeat(100)), 30)
                .chars()
                .count()
                <= 30
        );
        let odd = format!("x.{}", "e".repeat(100));
        let shown = elide_name(&odd, 30);
        assert!(
            shown.chars().count() <= 30 && shown.ends_with('e'),
            "{shown}"
        );
        // Letters from other scripts are counted as characters, not bytes.
        let thai = format!("{}.exe", "ก".repeat(80));
        let shown = elide_name(&thai, 24);
        assert!(
            shown.chars().count() <= 24 && shown.ends_with(".exe"),
            "{shown}"
        );
    }

    #[test]
    fn the_extension_is_read_the_way_windows_reads_it() {
        assert_eq!(extension_of("invoice.pdf.exe").as_deref(), Some(".exe"));
        assert_eq!(extension_of("Setup.EXE").as_deref(), Some(".exe"));
        assert_eq!(extension_of("setup.exe. . ").as_deref(), Some(".exe"));
        assert_eq!(extension_of("archive.tar.gz").as_deref(), Some(".gz"));
        assert_eq!(extension_of("README"), None);
        assert_eq!(extension_of(".bashrc"), None);
        assert_eq!(extension_of("trailing."), None);
    }

    fn lum(c: Color) -> f32 {
        let f = |v: f32| {
            if v <= 0.03928 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * f(c.r) + 0.7152 * f(c.g) + 0.0722 * f(c.b)
    }

    #[test]
    fn the_first_twenty_four_accounts_all_look_different() {
        for a in 0..DISTINCT_MARKS {
            for b in a + 1..DISTINCT_MARKS {
                assert_ne!(account_mark(a), account_mark(b), "accounts {a} and {b}");
            }
        }
        // Past that, the marks start over rather than failing.
        assert_eq!(account_mark(DISTINCT_MARKS), account_mark(0));
        assert_eq!(account_mark(usize::MAX).color.a, 1.0);
    }

    /// CIE Lab colour of an sRGB colour, for a distance that matches what the eye sees.
    fn lab(c: Color) -> [f32; 3] {
        let lin = |v: f32| {
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        let (r, g, b) = (lin(c.r), lin(c.g), lin(c.b));
        let x = (0.4124 * r + 0.3576 * g + 0.1805 * b) / 0.95047;
        let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        let z = (0.0193 * r + 0.1192 * g + 0.9505 * b) / 1.08883;
        let f = |t: f32| {
            if t > 0.008856 {
                t.cbrt()
            } else {
                7.787 * t + 16.0 / 116.0
            }
        };
        let (fx, fy, fz) = (f(x), f(y), f(z));
        [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
    }

    fn delta_e(a: Color, b: Color) -> f32 {
        let (a, b) = (lab(a), lab(b));
        ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
    }

    #[test]
    fn account_colours_are_far_apart_and_carry_a_white_letter() {
        let colours: Vec<Color> = (0..12).map(|i| account_mark(i).color).collect();
        for (i, a) in colours.iter().enumerate() {
            // White letter on the mark: at least the contrast asked for large, bold text.
            assert!((1.05) / (lum(*a) + 0.05) >= 3.0, "colour {i} is too light");
            for (j, b) in colours.iter().enumerate().skip(i + 1) {
                // A difference of about 10 is already easy to see side by side.
                let d = delta_e(*a, *b);
                assert!(d >= 20.0, "colours {i} and {j} are too alike ({d})");
            }
        }
        // Accounts next to each other in the list get clearly different colours.
        for i in 0..11 {
            let d = delta_e(colours[i], colours[i + 1]);
            assert!(d >= 30.0, "neighbours {i} and {} too alike ({d})", i + 1);
        }
    }

    const NOW: i64 = 1_794_909_600; // 2026-11-17 10:00:00 UTC

    #[test]
    fn dates_in_the_list() {
        assert_eq!(short_when(NOW - 3600, NOW, 0), "09:00");
        assert_eq!(short_when(NOW - 86_400 * 4, NOW, 0), "Nov 13");
        assert_eq!(short_when(NOW - 86_400 * 400, NOW, 0), "13 Oct 2025");
        assert_eq!(short_when(0, NOW, 0), "");
    }

    #[test]
    fn the_time_zone_decides_what_today_is() {
        // 23:30 UTC the day before is already "today" for someone at UTC+2 at 01:00.
        let now = 1_794_909_600 - 9 * 3600; // 01:00 UTC on 17 Nov
        let ts = now - 3600; // 00:00 UTC
        assert_eq!(short_when(ts, now, 2 * 3600), "02:00");
        assert_eq!(short_when(ts - 7200, now, 0), "Nov 16");
    }

    #[test]
    fn long_date() {
        assert_eq!(long_when(NOW, 0), "Tue 17 Nov 2026, 10:00");
        assert_eq!(long_when(NOW, 3600), "Tue 17 Nov 2026, 11:00");
        assert_eq!(long_when(0, 0), "");
    }

    #[test]
    fn names_and_initials() {
        assert_eq!(display_sender(" ", "a@b.c"), "a@b.c");
        assert_eq!(initial("élodie", "x@y.z"), "É");
        assert_eq!(initial("", "bob@example.com"), "B");
        assert_eq!(initial("😀 ", "?@?"), "?");
        assert_eq!(
            avatar_color("Bob@Example.com"),
            avatar_color(" bob@example.com")
        );
    }

    #[test]
    fn only_plain_web_addresses_reach_the_operating_system() {
        assert!(checked_web_url("https://example.com/a?b=1#c").is_ok());
        assert!(checked_web_url("HTTP://example.com/").is_ok());
        for bad in [
            "file:///etc/passwd",
            "javascript:alert(1)",
            "mailto:a@example.com",
            "-https://example.com",
            "ms-msdt:/id PCWDiagnostic",
            "https://example.com/a b",
            "https://example.com/\n--flag",
            "https://example.com/\u{0}",
            "https://example.com/\u{85}",
            "",
        ] {
            assert!(checked_web_url(bad).is_err(), "{bad:?}");
        }
        let long = format!("https://example.com/{}", "a".repeat(MAX_OPEN_URL));
        assert!(checked_web_url(&long).is_err());
    }

    #[test]
    fn sizes_and_clipping() {
        assert_eq!(size_text(10), "10 B");
        assert_eq!(size_text(2048), "2 KB");
        assert_eq!(size_text(3_500_000), "3.3 MB");
        assert_eq!(clip("hello", 10), "hello");
        assert_eq!(clip("hello world", 6), "hello…");
        assert_eq!(clip("ééé", 2), "é…");
    }
}
