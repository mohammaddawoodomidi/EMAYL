// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 MDO and Claude. See the LICENSE and NOTICE files.
//! What the program remembers between runs: how big the window was, whether it was
//! maximised, which folder was open, and the "search all folders" choice.
//!
//! One small text file (`ui-state`) in the program's data folder. Anything missing,
//! damaged or out of range is ignored, so this file can never stop the program from
//! starting. It holds no mail, no addresses and no passwords.

use std::fs;
use std::path::Path;

use iced::Size;

use crate::theme::{Accent, Backdrop, ThemeChoice};

pub const FILE: &str = "ui-state";
/// A second copy, written after every good save, used when the main file is empty or damaged.
pub const BACKUP: &str = "ui-state.bak";
/// A main file that could not be understood is kept here (once) before anything replaces it.
pub const DAMAGED: &str = "ui-state.damaged";

/// Smaller than this the three-column layout would be unusable.
pub const MIN_SIZE: Size = Size::new(900.0, 560.0);
/// Fits a 1366 x 768 screen with its taskbar, so a first start is never cut off.
pub const DEFAULT_SIZE: Size = Size::new(1100.0, 680.0);

const MAX_SIDE: u32 = 10_000;
const MAX_TEXT: usize = 200;

/// The interface sizes on offer, in percent.
pub const SCALES: [u16; 5] = [90, 100, 106, 110, 115];

/// How long a message waits before it is really sent, in seconds (0 = send at once).
/// While it waits, "Undo" brings it back.
/// Choices for locking after a time without use, in minutes (0 = never).
pub const LOCK_AFTER: [u16; 5] = [0, 5, 15, 30, 60];
pub const DEFAULT_LOCK_AFTER: u16 = 15;
pub const SEND_DELAYS: [u8; 5] = [0, 5, 10, 20, 30];
pub const DEFAULT_SEND_DELAY: u8 = 10;
/// Choices for the volume of the sounds, in percent (low, medium, high).
pub const VOLUMES: [u8; 3] = [35, 65, 100];
pub const DEFAULT_VOLUME: u8 = 65;

/// How wide the list of conversations is when the message is shown beside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ListWidth {
    Slim,
    #[default]
    Normal,
    Wide,
}

impl ListWidth {
    pub const ALL: [Self; 3] = [Self::Slim, Self::Normal, Self::Wide];

    /// Width in logical pixels.
    pub fn px(self) -> f32 {
        match self {
            Self::Slim => 330.0,
            Self::Normal => 390.0,
            Self::Wide => 480.0,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Slim => "slim",
            Self::Normal => "normal",
            Self::Wide => "wide",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|w| w.key() == key)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Slim => "Slim",
            Self::Normal => "Normal",
            Self::Wide => "Wide",
        }
    }
}

/// How the program looks. Nothing here is private: it only holds choices of colour and size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Look {
    pub theme: ThemeChoice,
    pub accent: Accent,
    /// Interface size in percent; always one of [`SCALES`].
    pub scale: u16,
    /// Tighter list rows.
    pub compact: bool,
    /// Show the first words of each message in the list.
    pub previews: bool,
    /// The open message is shown beside the list (when the window is wide enough); otherwise
    /// the list and the message each take the whole window, one at a time.
    pub side_by_side: bool,
    pub list_width: ListWidth,
    /// The soft background colour of the window.
    pub backdrop: Backdrop,
    /// The page a message is read on is white (with dark text), whatever the theme.
    pub paper: bool,
    /// The glass look: a soft gradient behind see-through panels.
    pub glass: bool,
    /// A width the person dragged the list to, in logical pixels; it wins over `list_width`.
    pub list_px: Option<u16>,
    /// A width the person dragged the side bar to, in logical pixels.
    pub side_px: Option<u16>,
}

/// The side bar's usual width, and the narrowest and widest it can be dragged to.
pub const SIDE_DEFAULT_PX: f32 = 236.0;
pub const SIDE_MIN_PX: f32 = 200.0;
pub const SIDE_MAX_PX: f32 = 420.0;

/// The narrowest the list can be dragged to.
pub const LIST_MIN_PX: f32 = 280.0;
/// The widest the list can be dragged to (the window can limit it further).
pub const LIST_MAX_PX: f32 = 900.0;
/// The message beside the list is never squeezed below this width.
pub const READER_MIN_PX: f32 = 380.0;

impl Look {
    /// The side bar width the person asked for, before the window size limits it.
    pub fn wanted_side_px(&self) -> f32 {
        self.side_px
            .map_or(SIDE_DEFAULT_PX, f32::from)
            .clamp(SIDE_MIN_PX, SIDE_MAX_PX)
    }

    /// The list width the person asked for, before the window size limits it.
    pub fn wanted_list_px(&self) -> f32 {
        self.list_px
            .map_or_else(|| self.list_width.px(), f32::from)
            .clamp(LIST_MIN_PX, LIST_MAX_PX)
    }
}

impl Default for Look {
    fn default() -> Self {
        Self {
            theme: ThemeChoice::default(),
            accent: Accent::default(),
            scale: 100,
            compact: false,
            previews: true,
            side_by_side: true,
            list_width: ListWidth::default(),
            backdrop: Backdrop::default(),
            paper: false,
            glass: false,
            list_px: None,
            side_px: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prefs {
    pub look: Look,
    /// The window's size when it was last not maximised, in logical pixels.
    pub size: Option<(u32, u32)>,
    pub maximized: bool,
    /// The account and folder that were open; `None` means "all inboxes".
    pub view: Option<(String, i64)>,
    /// "All starred" was open (only meaningful when `view` is `None`).
    pub starred_view: bool,
    /// A search also asks the mail servers (finds mail that was never downloaded).
    pub server_search: bool,
    /// "Only unread" was switched on in the conversation list.
    pub unread_only: bool,
    /// Seconds a sent message can still be taken back; one of [`SEND_DELAYS`].
    pub send_delay: u8,
    /// Minutes without use after which a passcode-protected program locks itself; one of
    /// [`LOCK_AFTER`], 0 = never.
    pub lock_after: u16,
    /// Ask the project's public release page, once per start, whether a newer version exists.
    pub check_updates: bool,
    /// The close button only minimises the window, and mail keeps arriving in the background.
    /// Off (the program ends) unless the person chose it.
    pub background: bool,
    /// Play a sound when new mail arrives.
    pub sound: bool,
    pub tone: chime::Tone,
    /// Volume of the sounds in percent; one of [`VOLUMES`].
    pub volume: u8,
    /// Also play a soft sound when a message has been sent.
    pub sound_sent: bool,
    /// With several accounts: the ones whose folders are unfolded in the side bar. Folded is the
    /// default, so an account is only here after the person opened it.
    pub open_accounts: std::collections::BTreeSet<String>,
}

/// The most accounts whose open/closed state is remembered, and the longest id accepted.
const MAX_OPEN_ACCOUNTS: usize = 32;
const MAX_ACCOUNT_ID: usize = 64;

impl Default for Prefs {
    fn default() -> Self {
        Self {
            look: Look::default(),
            size: None,
            maximized: false,
            view: None,
            starred_view: false,
            server_search: false,
            unread_only: false,
            send_delay: DEFAULT_SEND_DELAY,
            lock_after: DEFAULT_LOCK_AFTER,
            check_updates: true,
            background: false,
            sound: true,
            tone: chime::Tone::default(),
            volume: DEFAULT_VOLUME,
            sound_sent: false,
            open_accounts: std::collections::BTreeSet::new(),
        }
    }
}

/// Account ids are made of letters, digits, `-` and `_`; anything else is not ours.
fn safe_account_id(a: &str) -> bool {
    !a.is_empty()
        && a.len() <= MAX_ACCOUNT_ID
        && a.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

impl Prefs {
    /// The size to open the window at.
    pub fn window_size(&self) -> Size {
        match self.size {
            Some((w, h)) => Size::new(
                (w as f32).max(MIN_SIZE.width),
                (h as f32).max(MIN_SIZE.height),
            ),
            None => DEFAULT_SIZE,
        }
    }

    pub fn encode(&self) -> String {
        let mut out = String::from("version=1\n");
        if let Some((w, h)) = self.size {
            out.push_str(&format!("width={w}\nheight={h}\n"));
        }
        out.push_str(&format!("maximized={}\n", u8::from(self.maximized)));
        if let Some((account, folder)) = &self.view
            && !account.is_empty()
            && account.len() <= MAX_TEXT
            && !account.chars().any(char::is_control)
        {
            out.push_str(&format!("account={account}\nfolder={folder}\n"));
        }
        out.push_str(&format!("starred_view={}\n", u8::from(self.starred_view)));
        out.push_str(&format!(
            "server_search={}\nunread_only={}\n",
            u8::from(self.server_search),
            u8::from(self.unread_only)
        ));
        out.push_str(&format!("send_delay={}\n", self.send_delay));
        out.push_str(&format!("lock_after={}\n", self.lock_after));
        out.push_str(&format!("check_updates={}\n", u8::from(self.check_updates)));
        out.push_str(&format!("background={}\n", u8::from(self.background)));
        out.push_str(&format!(
            "sound={}\ntone={}\nvolume={}\nsound_sent={}\n",
            u8::from(self.sound),
            self.tone.key(),
            self.volume,
            u8::from(self.sound_sent)
        ));
        let open: Vec<&str> = self
            .open_accounts
            .iter()
            .map(String::as_str)
            .filter(|a| safe_account_id(a))
            .take(MAX_OPEN_ACCOUNTS)
            .collect();
        if !open.is_empty() {
            out.push_str(&format!("open_accounts={}\n", open.join(",")));
        }
        let l = &self.look;
        out.push_str(&format!(
            "theme={}\naccent={}\nbackdrop={}\npaper={}\nglass={}\nscale={}\ncompact={}\npreviews={}\nside_by_side={}\nlist_width={}\n",
            l.theme.key(),
            l.accent.key(),
            l.backdrop.key(),
            u8::from(l.paper),
            u8::from(l.glass),
            l.scale,
            u8::from(l.compact),
            u8::from(l.previews),
            u8::from(l.side_by_side),
            l.list_width.key()
        ));
        if let Some(px) = l.list_px {
            out.push_str(&format!("list_px={px}\n"));
        }
        if let Some(px) = l.side_px {
            out.push_str(&format!("side_px={px}\n"));
        }
        out
    }

    /// Reads what [`encode`](Self::encode) wrote. Never fails: a line that is not
    /// understood is skipped, and a number outside a sensible range is ignored.
    pub fn decode(text: &str) -> Self {
        Self::parse(text).0
    }

    /// Whether the text holds at least one setting this program knows (an empty or
    /// foreign file does not).
    fn recognised(text: &str) -> bool {
        const KEYS: [&str; 30] = [
            "paper",
            "glass",
            "sound",
            "tone",
            "volume",
            "sound_sent",
            "starred_view",
            "width",
            "height",
            "maximized",
            "search_everywhere",
            "server_search",
            "unread_only",
            "theme",
            "accent",
            "backdrop",
            "list_px",
            "side_px",
            "scale",
            "send_delay",
            "check_updates",
            "background",
            "lock_after",
            "open_accounts",
            "compact",
            "previews",
            "side_by_side",
            "list_width",
            "account",
            "folder",
        ];
        text.lines()
            .take(64)
            .filter_map(|l| l.split_once('='))
            .any(|(k, _)| KEYS.contains(&k.trim()))
    }

    fn parse(text: &str) -> (Self, bool) {
        let known = Self::recognised(text);
        let (mut width, mut height) = (None, None);
        let (mut account, mut folder) = (None, None);
        let mut prefs = Self::default();
        for line in text.lines().take(64) {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let value = value.trim();
            match key.trim() {
                "width" => width = value.parse::<u32>().ok(),
                "height" => height = value.parse::<u32>().ok(),
                "maximized" => prefs.maximized = value == "1",
                // Kept in old files; the choice no longer exists (see `App::search_scope`).
                "search_everywhere" => {}
                "server_search" => prefs.server_search = value == "1",
                "unread_only" => prefs.unread_only = value == "1",
                "starred_view" => prefs.starred_view = value == "1",
                "theme" => {
                    if let Some(t) = ThemeChoice::from_key(value) {
                        prefs.look.theme = t;
                    }
                }
                "accent" => {
                    if let Some(a) = Accent::from_key(value) {
                        prefs.look.accent = a;
                    }
                }
                "backdrop" => {
                    if let Some(b) = Backdrop::from_key(value) {
                        prefs.look.backdrop = b;
                    }
                }
                "paper" => prefs.look.paper = value == "1",
                "glass" => prefs.look.glass = value == "1",
                "sound" => prefs.sound = value != "0",
                "sound_sent" => prefs.sound_sent = value == "1",
                "tone" => {
                    if let Some(t) = chime::Tone::from_key(value) {
                        prefs.tone = t;
                    }
                }
                "volume" => {
                    if let Some(v) = value.parse::<u8>().ok().filter(|v| VOLUMES.contains(v)) {
                        prefs.volume = v;
                    }
                }
                "list_px" => {
                    prefs.look.list_px = value
                        .parse::<u16>()
                        .ok()
                        .filter(|px| (LIST_MIN_PX as u16..=LIST_MAX_PX as u16).contains(px));
                }
                "side_px" => {
                    prefs.look.side_px = value
                        .parse::<u16>()
                        .ok()
                        .filter(|px| (SIDE_MIN_PX as u16..=SIDE_MAX_PX as u16).contains(px));
                }
                "scale" => {
                    // The largest sizes used to be 125 and 130; a saved value of those becomes the
                    // largest size now, so nobody's choice is lost by the change.
                    let size = value.parse::<u16>().ok().map(|s| match s {
                        125 | 130 => 115,
                        other => other,
                    });
                    if let Some(s) = size.filter(|s| SCALES.contains(s)) {
                        prefs.look.scale = s;
                    }
                }
                "send_delay" => {
                    if let Some(s) = value.parse::<u8>().ok().filter(|s| SEND_DELAYS.contains(s)) {
                        prefs.send_delay = s;
                    }
                }
                "check_updates" => {
                    prefs.check_updates = value != "0";
                }
                "background" => prefs.background = value == "1",
                "lock_after" => {
                    if let Some(m) = value.parse::<u16>().ok().filter(|m| LOCK_AFTER.contains(m)) {
                        prefs.lock_after = m;
                    }
                }
                "open_accounts" => {
                    prefs.open_accounts = value
                        .split(',')
                        .filter(|a| safe_account_id(a))
                        .take(MAX_OPEN_ACCOUNTS)
                        .map(str::to_owned)
                        .collect();
                }
                "compact" => prefs.look.compact = value == "1",
                "previews" => prefs.look.previews = value != "0",
                "side_by_side" => prefs.look.side_by_side = value != "0",
                "list_width" => {
                    if let Some(w) = ListWidth::from_key(value) {
                        prefs.look.list_width = w;
                    }
                }
                "account" if !value.is_empty() && value.len() <= MAX_TEXT => {
                    account = Some(value.to_owned());
                }
                "folder" => folder = value.parse::<i64>().ok(),
                _ => {}
            }
        }
        if let (Some(w), Some(h)) = (width, height)
            && (400..=MAX_SIDE).contains(&w)
            && (300..=MAX_SIDE).contains(&h)
        {
            prefs.size = Some((w, h));
        }
        if let (Some(a), Some(f)) = (account, folder)
            && f > 0
        {
            prefs.view = Some((a, f));
        }
        (prefs, known)
    }

    /// Reads one of the files. A file that is busy (a virus scanner or the indexer looking at it,
    /// which happens right after a restart) is tried again a few times before giving up.
    fn read_file(path: &Path) -> Option<String> {
        for attempt in 0..4 {
            match fs::File::open(path) {
                Ok(f) => {
                    use std::io::Read as _;
                    let mut bytes = Vec::new();
                    // Only the first bytes matter; a huge file is not ours.
                    if f.take(16 * 1024).read_to_end(&mut bytes).is_ok() {
                        return Some(String::from_utf8_lossy(&bytes).into_owned());
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
                Err(_) => {}
            }
            if attempt < 3 {
                std::thread::sleep(std::time::Duration::from_millis(150));
            }
        }
        None
    }

    /// What was remembered. The main file first; if it is empty, damaged or unreadable the
    /// second copy; only if there is nothing usable, the defaults. A main file that held
    /// something we could not use is set aside (not deleted) so it is never lost for good.
    pub fn load(dir: &Path) -> Self {
        let main = Self::read_file(&dir.join(FILE));
        if let Some(text) = &main
            && Self::recognised(text)
        {
            return Self::decode(text);
        }
        if let Some(text) = Self::read_file(&dir.join(BACKUP))
            && Self::recognised(&text)
        {
            return Self::decode(&text);
        }
        if main.as_ref().is_some_and(|t| !t.trim().is_empty()) {
            let _ = fs::copy(dir.join(FILE), dir.join(DAMAGED));
        }
        Self::default()
    }

    /// Writes the file in one piece (a half-written file is never seen) and waits until it is
    /// on the disk, then refreshes the second copy. Returns whether the main file was written,
    /// so the caller can try again later instead of forgetting the change.
    pub fn save(&self, dir: &Path) -> bool {
        if fs::create_dir_all(dir).is_err() {
            return false;
        }
        let text = self.encode();
        let main = dir.join(FILE);
        let temporary = dir.join(format!("{FILE}.tmp"));
        let replaced = crate::privfile::write_durable(&temporary, text.as_bytes()).is_ok()
            && fs::rename(&temporary, &main).is_ok();
        // Windows refuses to replace a file that something else has open for a moment; then the
        // file is rewritten in place, which that does not prevent.
        let written = replaced || crate::privfile::write_durable(&main, text.as_bytes()).is_ok();
        if written {
            let _ = crate::privfile::write_durable(&dir.join(BACKUP), text.as_bytes());
        }
        let _ = fs::remove_file(&temporary);
        written
    }
}

/// Shrinks a window that would not fit on the screen. The screen size is only
/// known once the window exists, so this runs just after it opens.
pub fn fit_to_screen(window: Size, screen: Size) -> Option<Size> {
    if screen.width < 100.0 || screen.height < 100.0 {
        return None;
    }
    // Room for the title bar and the taskbar.
    let width = window.width.min(screen.width * 0.94);
    let height = window.height.min(screen.height * 0.9);
    let fitted = Size::new(
        // Never below the minimum, unless the screen itself is smaller than that.
        width.max(MIN_SIZE.width.min(screen.width * 0.97)),
        height.max(MIN_SIZE.height.min(screen.height * 0.95)),
    );
    ((fitted.width - window.width).abs() > 1.0 || (fitted.height - window.height).abs() > 1.0)
        .then_some(fitted)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn what_was_saved_comes_back() {
        let p = Prefs {
            size: Some((1234, 777)),
            maximized: true,
            view: Some(("acct-1".into(), 42)),
            starred_view: true,
            server_search: true,
            unread_only: false,
            send_delay: 20,
            lock_after: 30,
            check_updates: false,
            background: true,
            look: Look {
                theme: ThemeChoice::Dark,
                accent: Accent::Teal,
                scale: 110,
                compact: true,
                previews: false,
                side_by_side: false,
                list_width: ListWidth::Wide,
                backdrop: Backdrop::Lavender,
                paper: true,
                glass: true,
                list_px: Some(512),
                side_px: Some(300),
            },
            sound: false,
            tone: chime::Tone::Bell,
            volume: 35,
            sound_sent: true,
            open_accounts: ["acct-1".to_owned(), "acct-2".to_owned()].into(),
        };
        assert_eq!(Prefs::decode(&p.encode()), p);
        // Odd values are ignored, the defaults stay.
        let odd = Prefs::decode("tone=../x\nvolume=7\nsound=maybe\nglass=2\npaper=2\nfade=1\n");
        assert_eq!(odd.tone, chime::Tone::default());
        assert_eq!(odd.volume, DEFAULT_VOLUME);
        assert!(odd.sound, "anything but 0 keeps the sound on");
        assert!(!odd.look.glass && !odd.look.paper);
        let q = Prefs::default();
        assert_eq!(Prefs::decode(&q.encode()), q);
    }

    #[test]
    fn look_choices_outside_the_offered_ones_are_ignored() {
        let p = Prefs::decode(
            "theme=neon\naccent=Plaid\nscale=999\nsend_delay=3600\nlist_width=huge\n",
        );
        assert_eq!(p.look, Look::default());
        assert_eq!(p.send_delay, DEFAULT_SEND_DELAY);
        assert_eq!(
            Prefs::decode("lock_after=7\n").lock_after,
            DEFAULT_LOCK_AFTER
        );
        assert_eq!(Prefs::decode("lock_after=0\n").lock_after, 0);
        let p = Prefs::decode("scale=106\ntheme=dark\n");
        assert_eq!(p.look.scale, 106);
        // The sizes that were offered before and are gone move to the largest one.
        assert_eq!(Prefs::decode("scale=125\n").look.scale, 115);
        assert_eq!(Prefs::decode("scale=130\n").look.scale, 115);
        assert_eq!(Prefs::decode("scale=115\n").look.scale, 115);
        assert_eq!(
            Prefs::decode("scale=120\n").look.scale,
            100,
            "not a size: ignored"
        );
        assert_eq!(p.look.theme, ThemeChoice::Dark);
        // Files from before these choices existed still load, with the defaults.
        let old = Prefs::decode("version=1\nwidth=1000\nheight=700\nmaximized=0\n");
        assert_eq!(old.look, Look::default());
    }

    #[test]
    fn a_dragged_width_outside_the_allowed_range_is_ignored() {
        assert_eq!(Prefs::decode("list_px=500\n").look.list_px, Some(500));
        for bad in [
            "list_px=10\n",
            "list_px=99999\n",
            "list_px=-4\n",
            "list_px=x\n",
        ] {
            assert_eq!(Prefs::decode(bad).look.list_px, None, "{bad}");
        }
        assert_eq!(
            Prefs::decode("backdrop=Mint\n").look.backdrop,
            Backdrop::Mint
        );
        assert_eq!(
            Prefs::decode("backdrop=Neon\n").look.backdrop,
            Backdrop::Plain
        );
        let mut look = Look::default();
        assert_eq!(look.wanted_list_px(), ListWidth::Normal.px());
        look.list_px = Some(300);
        assert_eq!(look.wanted_list_px(), 300.0);
    }

    #[test]
    fn a_dragged_side_bar_width_outside_the_allowed_range_is_ignored() {
        assert_eq!(Prefs::decode("side_px=300\n").look.side_px, Some(300));
        for bad in [
            "side_px=10\n",
            "side_px=5000\n",
            "side_px=-4\n",
            "side_px=x\n",
        ] {
            assert_eq!(Prefs::decode(bad).look.side_px, None, "{bad}");
        }
        let mut look = Look::default();
        assert_eq!(look.wanted_side_px(), SIDE_DEFAULT_PX);
        look.side_px = Some(380);
        assert_eq!(look.wanted_side_px(), 380.0);
    }

    #[test]
    fn nonsense_is_ignored_and_never_fails() {
        assert_eq!(Prefs::decode(""), Prefs::default());
        assert_eq!(
            Prefs::decode("\u{0}\u{1}garbage\nwidth=abc\n=\n"),
            Prefs::default()
        );
        // Out-of-range sizes and folder numbers are dropped, not trusted.
        let p = Prefs::decode("width=99999\nheight=5\naccount=a\nfolder=-3\nmaximized=1\n");
        assert_eq!(p.size, None);
        assert_eq!(p.view, None);
        assert!(p.maximized);
        // A huge file is harmless.
        let _ = Prefs::decode(&"x=1\n".repeat(200_000));
    }

    #[test]
    fn a_remembered_size_is_never_smaller_than_the_minimum() {
        let p = Prefs {
            size: Some((500, 400)),
            ..Prefs::default()
        };
        assert_eq!(p.window_size(), MIN_SIZE);
        assert_eq!(Prefs::default().window_size(), DEFAULT_SIZE);
    }

    #[test]
    fn the_file_round_trips_on_disk_and_a_missing_one_is_fine() {
        let dir = std::env::temp_dir().join(format!("emayl-prefs-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(Prefs::load(&dir), Prefs::default());
        let p = Prefs {
            size: Some((1000, 700)),
            view: Some(("x".into(), 7)),
            ..Prefs::default()
        };
        p.save(&dir);
        assert_eq!(Prefs::load(&dir), p);
        // A damaged main file is covered by the second copy ...
        fs::write(dir.join(FILE), [0xff, 0xfe, 0x00]).unwrap_or_default();
        assert_eq!(Prefs::load(&dir), p);
        // ... and with nothing usable anywhere the defaults apply, without failing.
        fs::remove_file(dir.join(BACKUP)).unwrap();
        assert_eq!(Prefs::load(&dir), Prefs::default());
        let _ = fs::remove_dir_all(&dir);
    }

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("emayl-prefs-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn customised() -> Prefs {
        let mut p = Prefs {
            size: Some((1234, 777)),
            maximized: true,
            view: Some(("acc".into(), 5)),
            starred_view: true,
            unread_only: true,
            send_delay: 20,
            lock_after: 5,
            open_accounts: ["acc".to_owned()].into_iter().collect(),
            ..Prefs::default()
        };
        p.look.theme = ThemeChoice::Dark;
        p.look.scale = 115;
        p.look.compact = true;
        p.look.list_px = Some(420);
        p
    }

    #[test]
    fn every_customisation_survives_a_save_and_a_load() {
        let dir = temp_dir("all");
        let p = customised();
        assert!(p.save(&dir));
        assert_eq!(Prefs::load(&dir), p);
        // The second copy holds the same.
        let bak = fs::read_to_string(dir.join(BACKUP)).unwrap();
        assert_eq!(Prefs::decode(&bak), p);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_empty_main_file_after_a_restart_falls_back_to_the_second_copy() {
        // What a computer restarted a moment after a save can leave behind.
        let dir = temp_dir("empty");
        let p = customised();
        assert!(p.save(&dir));
        fs::write(dir.join(FILE), b"").unwrap();
        assert_eq!(Prefs::load(&dir), p, "the settings were forgotten");
        fs::write(dir.join(FILE), vec![0u8; 300]).unwrap();
        assert_eq!(
            Prefs::load(&dir),
            p,
            "a file of zero bytes is not a setting"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_main_file_nobody_can_use_is_set_aside_not_lost() {
        let dir = temp_dir("damaged");
        fs::write(dir.join(FILE), b"theme dark, honest\nwidth: 900").unwrap();
        assert_eq!(Prefs::load(&dir), Prefs::default());
        let kept = fs::read(dir.join(DAMAGED)).unwrap();
        assert!(kept.starts_with(b"theme dark"), "the old file was not kept");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn saving_still_works_when_the_usual_way_of_replacing_the_file_is_blocked() {
        // On Windows a file that something else has open cannot be replaced by a rename.
        // Here the temporary name is blocked by a folder, which makes the first way fail too.
        let dir = temp_dir("blocked");
        fs::create_dir_all(dir.join(format!("{FILE}.tmp"))).unwrap();
        let p = customised();
        assert!(p.save(&dir), "the save was reported as failed");
        assert_eq!(Prefs::load(&dir), p);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failed_save_is_reported_so_it_can_be_tried_again() {
        let dir = temp_dir("fail");
        // The "folder" is a file: nothing can be written inside it.
        let not_a_folder = dir.join("file");
        fs::write(&not_a_folder, b"x").unwrap();
        assert!(!Prefs::default().save(&not_a_folder));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_window_bigger_than_the_screen_is_shrunk_and_a_fitting_one_is_left_alone() {
        // 1366 x 768 laptop at 100 %.
        let screen = Size::new(1366.0, 768.0);
        assert_eq!(fit_to_screen(DEFAULT_SIZE, screen), None);
        let big = fit_to_screen(Size::new(1600.0, 900.0), screen).unwrap_or(Size::ZERO);
        assert!(
            big.width <= 1366.0 * 0.94 + 0.5 && big.height <= 768.0 * 0.9 + 0.5,
            "{big:?}"
        );
        // 1366 x 768 at 125 % scaling is 1092 x 614 logical pixels.
        let scaled = fit_to_screen(DEFAULT_SIZE, Size::new(1092.0, 614.0)).unwrap_or(Size::ZERO);
        assert!(
            scaled.width <= 1092.0 && scaled.height <= 614.0,
            "{scaled:?}"
        );
        assert!(
            scaled.width >= MIN_SIZE.width && scaled.height >= MIN_SIZE.height,
            "{scaled:?}"
        );
        // No usable screen size: leave the window alone.
        assert_eq!(fit_to_screen(DEFAULT_SIZE, Size::new(0.0, 0.0)), None);
    }
}
