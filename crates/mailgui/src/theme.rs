// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 MDO and Claude. See the LICENSE and NOTICE files.
//! The bright theme: white surfaces, soft grey panels, one blue accent.

use iced::widget::{button, container, pick_list, text_editor, text_input};
use iced::{Background, Border, Color, Theme, theme::Palette};

/// White, for text that sits on a coloured button or avatar in every theme.
pub const WHITE: Color = Color::WHITE;

/// Every colour the program uses. Read it with [`c`]; never keep a copy across frames, because
/// the choice of theme and accent can change while the program runs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Colors {
    pub dark: bool,
    /// The glass look: the window shows a soft two-colour ground, and the side bar, the panes and
    /// the cards are see-through veils over it. `None` for the usual solid look.
    pub glass: Option<Glass>,
    /// Cards, dialogs, the reading area and the window itself.
    pub surface: Color,
    /// The sidebar, chips and code blocks.
    pub panel: Color,
    pub text: Color,
    pub muted: Color,
    pub faint: Color,
    pub accent: Color,
    pub accent_hover: Color,
    /// The fill of a main button (white text sits on it), and the same when hovered.
    pub accent_fill: Color,
    pub accent_fill_hover: Color,
    pub accent_soft: Color,
    pub border: Color,
    pub hover: Color,
    pub danger: Color,
    pub danger_soft: Color,
    /// The fill of a destructive button (white text sits on it).
    pub danger_fill: Color,
    pub warn: Color,
    pub warn_soft: Color,
    /// Yellow: the background of a searched word (black text sits on it).
    pub mark: Color,
    /// Yellow, stronger: the match that Ctrl+F is on.
    pub mark_now: Color,
    /// Yellow: stars.
    pub star: Color,
    pub ok: Color,
    pub ok_soft: Color,
}

const fn rgb(hex: u32) -> Color {
    Color::from_rgb(
        ((hex >> 16) & 0xFF) as f32 / 255.0,
        ((hex >> 8) & 0xFF) as f32 / 255.0,
        (hex & 0xFF) as f32 / 255.0,
    )
}

/// Which look the person chose.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThemeChoice {
    Light,
    Dark,
    /// Follow the operating system (light when it cannot be found out).
    #[default]
    System,
}

impl ThemeChoice {
    pub const ALL: [ThemeChoice; 3] = [ThemeChoice::Light, ThemeChoice::Dark, ThemeChoice::System];

    pub fn label(self) -> &'static str {
        match self {
            ThemeChoice::Light => "Light",
            ThemeChoice::Dark => "Dark",
            ThemeChoice::System => "Match my computer",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            ThemeChoice::Light => "light",
            ThemeChoice::Dark => "dark",
            ThemeChoice::System => "system",
        }
    }

    pub fn from_key(k: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.key() == k)
    }
}

/// The accent colour choices.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Accent {
    #[default]
    Blue,
    Indigo,
    Teal,
    Green,
    Orange,
    Rose,
}

impl Accent {
    pub const ALL: [Accent; 6] = [
        Accent::Blue,
        Accent::Indigo,
        Accent::Teal,
        Accent::Green,
        Accent::Orange,
        Accent::Rose,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Accent::Blue => "Blue",
            Accent::Indigo => "Indigo",
            Accent::Teal => "Teal",
            Accent::Green => "Green",
            Accent::Orange => "Orange",
            Accent::Rose => "Rose",
        }
    }

    pub fn key(self) -> &'static str {
        self.name()
    }

    pub fn from_key(k: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.key() == k)
    }

    /// The shade used on white (strong enough for text) and on dark surfaces (lighter).
    fn shade(self, dark: bool) -> Color {
        match (self, dark) {
            (Accent::Blue, false) => rgb(0x3561DD),
            (Accent::Blue, true) => rgb(0x6B9BFF),
            (Accent::Indigo, false) => rgb(0x5B4BDB),
            (Accent::Indigo, true) => rgb(0x9A8CFF),
            (Accent::Teal, false) => rgb(0x0E7584),
            (Accent::Teal, true) => rgb(0x3FC8D8),
            (Accent::Green, false) => rgb(0x1B7943),
            (Accent::Green, true) => rgb(0x4CCB86),
            (Accent::Orange, false) => rgb(0xAB4F0A),
            (Accent::Orange, true) => rgb(0xFF9A4D),
            (Accent::Rose, false) => rgb(0xC02F69),
            (Accent::Rose, true) => rgb(0xFF6FA0),
        }
    }
}

/// The soft background choices. `Plain` is the original white / near-black look; the others tint
/// the window, the side bar and the panels very lightly (the text colours never change, and a
/// test checks that every text colour stays readable on every choice).
/// The direction of the gradient of the glass look.
const GLASS_ANGLE: f32 = std::f32::consts::FRAC_PI_4 * 1.5;

/// The two colours of the ground behind the glass, and how solid the veils over it are.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Glass {
    pub ground_a: Color,
    pub ground_b: Color,
    /// Opacity of the veils (0..1). High enough that the ground never fights with the text.
    pub veil: f32,
}

/// A soft colour laid over the window, and how much of it (0 = none, 1 = the full soft tint).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tint {
    pub color: Color,
    pub k: f32,
}

impl Tint {
    pub const NONE: Tint = Tint {
        color: Color {
            r: 0.5,
            g: 0.5,
            b: 0.5,
            a: 1.0,
        },
        k: 0.0,
    };

    pub fn of(b: Backdrop) -> Self {
        match b.tint() {
            Some(color) => Tint { color, k: 1.0 },
            None => Tint::NONE,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Backdrop {
    #[default]
    Plain,
    Cream,
    Mint,
    Sky,
    Lavender,
    Blush,
    Peach,
    Stone,
}

impl Backdrop {
    pub const ALL: [Backdrop; 8] = [
        Backdrop::Plain,
        Backdrop::Cream,
        Backdrop::Mint,
        Backdrop::Sky,
        Backdrop::Lavender,
        Backdrop::Blush,
        Backdrop::Peach,
        Backdrop::Stone,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Backdrop::Plain => "Plain",
            Backdrop::Cream => "Cream",
            Backdrop::Mint => "Mint",
            Backdrop::Sky => "Sky",
            Backdrop::Lavender => "Lavender",
            Backdrop::Blush => "Blush",
            Backdrop::Peach => "Peach",
            Backdrop::Stone => "Stone",
        }
    }

    pub fn key(self) -> &'static str {
        self.name()
    }

    pub fn from_key(k: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|b| b.key() == k)
    }

    /// The colour the window is tinted with (`None` for the plain look).
    fn tint(self) -> Option<Color> {
        Some(match self {
            Backdrop::Plain => return None,
            Backdrop::Cream => rgb(0xE9C46A),
            Backdrop::Mint => rgb(0x7FD1A8),
            Backdrop::Sky => rgb(0x7DB7F0),
            Backdrop::Lavender => rgb(0xA99BF0),
            Backdrop::Blush => rgb(0xF29BB5),
            Backdrop::Peach => rgb(0xF0B38A),
            Backdrop::Stone => rgb(0xB8B2A7),
        })
    }
}

fn luminance(c: Color) -> f32 {
    let f = |v: f32| {
        if v <= 0.03928 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * f(c.r) + 0.7152 * f(c.g) + 0.0722 * f(c.b)
}

/// `c`, made darker (same hue) when its luminance is above `max`.
fn dim(c: Color, max: f32) -> Color {
    let l = luminance(c);
    if l <= max {
        return c;
    }
    let f = (max / l).powf(1.0 / 2.2);
    Color::from_rgb(c.r * f, c.g * f, c.b * f)
}

fn contrast(a: Color, b: Color) -> f32 {
    let (x, y) = (luminance(a), luminance(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

/// `fg`, moved toward `toward` in small steps until it has at least `min` contrast on every
/// colour of `beds` (unchanged when it already has).
fn lead(fg: Color, beds: &[Color], toward: Color, min: f32) -> Color {
    let mut c = fg;
    for step in 1..=20 {
        if beds.iter().all(|b| contrast(c, *b) >= min) {
            return c;
        }
        c = mix(fg, toward, step as f32 * 0.05);
    }
    c
}

fn mix(a: Color, b: Color, t: f32) -> Color {
    Color::from_rgb(
        a.r + (b.r - a.r) * t,
        a.g + (b.g - a.g) * t,
        a.b + (b.b - a.b) * t,
    )
}

/// How much of black is mixed into the white page in a dark theme (0 is pure white).
const PAPER_DIM: f32 = 0.16;

impl Colors {
    pub fn build(dark: bool, accent: Accent) -> Self {
        Self::build_with(dark, accent, Backdrop::Plain)
    }

    /// The colours of a white page to read on: the plain light theme with the chosen accent,
    /// whatever the theme of the rest of the program is.
    ///
    /// In a dark theme the page is subdued: not pure white but a soft light grey, so that it
    /// does not glare against the dark window around it. The text stays dark on it.
    pub fn paper(accent: Accent) -> Self {
        Self::paper_for(c().dark, accent)
    }

    /// [`Colors::paper`] for a given theme (`dark`: the theme around the page is dark).
    pub fn paper_for(dark: bool, accent: Accent) -> Self {
        let plain = Self::build(false, accent);
        if !dark {
            return plain;
        }
        // Every fill is mixed a little with black; the colours of text and marks are kept.
        let dim = |c: Color| mix(c, Color::BLACK, PAPER_DIM);
        Self {
            surface: dim(plain.surface),
            panel: dim(plain.panel),
            border: dim(plain.border),
            hover: dim(plain.hover),
            accent_soft: dim(plain.accent_soft),
            danger_soft: dim(plain.danger_soft),
            warn_soft: dim(plain.warn_soft),
            ok_soft: dim(plain.ok_soft),
            // Secondary text is a shade darker, so that it reads as well on grey as on white.
            muted: mix(plain.muted, Color::BLACK, 0.25),
            faint: mix(plain.faint, Color::BLACK, 0.25),
            accent: mix(plain.accent, Color::BLACK, 0.12),
            accent_hover: mix(plain.accent_hover, Color::BLACK, 0.12),
            ..plain
        }
    }

    /// All colours for a theme, an accent and a soft background.
    pub fn build_with(dark: bool, accent: Accent, backdrop: Backdrop) -> Self {
        Self::build_tinted(dark, accent, Tint::of(backdrop), false)
    }

    /// All colours for a theme, an accent, a tint (the chosen background) and the glass look
    /// on or off.
    pub fn build_tinted(dark: bool, accent: Accent, tint: Tint, glass: bool) -> Self {
        let mut k = Self::base(dark, accent);
        let (t, q) = (tint.color, tint.k.clamp(0.0, 1.0));
        // On a dark ground a very bright tint would lift the surfaces too far for light text;
        // such a tint is dimmed (the soft backgrounds on offer are all below this).
        let t = if dark { dim(t, 0.62) } else { t };
        if q > 0.0 {
            if dark {
                k.surface = mix(k.surface, t, 0.14 * q);
                k.panel = mix(k.panel, t, 0.14 * q);
                k.hover = mix(k.hover, t, 0.17 * q);
                k.border = mix(k.border, t, 0.20 * q);
                // A tinted dark ground is a little lighter, so grey and accent text get lighter too.
                k.muted = mix(k.muted, k.text, 0.40 * q);
                k.accent = mix(k.accent, Color::WHITE, 0.28 * q);
                k.accent_hover = mix(k.accent, Color::WHITE, 0.18);
                // The soft fill is made from the original accent, so the text on it keeps its lead.
                k.accent_soft = mix(k.surface, accent.shade(true), 0.20);
            } else {
                k.surface = mix(Color::WHITE, t, 0.12 * q);
                k.panel = mix(k.panel, mix(Color::WHITE, t, 0.22), q);
                k.hover = mix(k.hover, mix(Color::WHITE, t, 0.30), q);
                k.border = mix(k.border, t, 0.45 * q);
                // Grey text needs a little more weight on a tinted ground.
                k.muted = mix(k.muted, k.text, 0.22 * q);
                // The same for accent-coloured text and icons.
                k.accent = mix(k.accent, Color::BLACK, 0.10 * q);
                k.accent_hover = mix(k.accent, Color::BLACK, 0.15);
                k.accent_soft = mix(k.surface, k.accent, 0.11);
            }
        }
        if q > 0.0 {
            // Whatever the tint, grey and accent text keep their lead over every
            // surface: they are darkened (lightened on dark) as far as that takes.
            let toward = if dark { Color::WHITE } else { Color::BLACK };
            let beds = [k.surface, k.panel, k.hover, k.accent_soft];
            k.muted = lead(k.muted, &beds, toward, 4.7);
            k.accent = lead(k.accent, &beds, toward, 4.7);
            k.accent_hover = lead(k.accent_hover, &beds, toward, 4.7);
        }
        if glass {
            // The ground takes its colour from the tint when there is one, else from the accent,
            // and a second, neighbouring colour makes it a soft gradient rather than a flat wash.
            let base = mix(accent.shade(dark), t, q);
            let other = Color::from_rgb(base.b, base.r, base.g);
            let (a, b) = if dark {
                (
                    mix(rgb(0x151922), base, 0.30),
                    mix(rgb(0x0F1218), other, 0.24),
                )
            } else {
                (
                    mix(Color::WHITE, base, 0.32),
                    mix(Color::WHITE, other, 0.26),
                )
            };
            k.glass = Some(Glass {
                ground_a: a,
                ground_b: b,
                veil: if dark { 0.74 } else { 0.76 },
            });
        }
        k
    }

    /// The fill of a pane or card: the colour itself, or a veil of it when the glass look is on.
    /// What a veil of `fill` looks like over the ground at `t` (0 at one end of the gradient, 1
    /// at the other), as a solid colour. The program paints these ready-mixed instead of laying
    /// a see-through fill over the ground: it looks the same and costs far less to paint.
    pub fn over_ground(&self, fill: Color, t: f32) -> Color {
        match self.glass {
            Some(g) => {
                let below = mix(g.ground_a, g.ground_b, t);
                let a = g.veil;
                Color::from_rgb(
                    fill.r * a + below.r * (1.0 - a),
                    fill.g * a + below.g * (1.0 - a),
                    fill.b * a + below.b * (1.0 - a),
                )
            }
            None => fill,
        }
    }

    /// A pane of glass: the diagonal gradient of the ground with the veil of `fill` already in it.
    fn pane(&self, fill: Color) -> Background {
        Background::Gradient(
            iced::gradient::Linear::new(iced::Radians(GLASS_ANGLE))
                .add_stop(0.0, self.over_ground(fill, 0.0))
                .add_stop(1.0, self.over_ground(fill, 1.0))
                .into(),
        )
    }

    pub fn veil(&self, fill: Color) -> Color {
        match self.glass {
            Some(g) => Color { a: g.veil, ..fill },
            None => fill,
        }
    }

    fn base(dark: bool, accent: Accent) -> Self {
        let a = accent.shade(dark);
        if dark {
            let surface = rgb(0x151922);
            Self {
                dark,
                glass: None,
                surface,
                panel: rgb(0x0F1218),
                text: rgb(0xE8EBF2),
                muted: rgb(0x9CA5B8),
                faint: rgb(0x6F7A90),
                accent: a,
                accent_hover: mix(a, Color::WHITE, 0.18),
                accent_fill: mix(a, Color::BLACK, 0.40),
                accent_fill_hover: mix(a, Color::BLACK, 0.28),
                accent_soft: mix(surface, a, 0.20),
                border: rgb(0x2A3141),
                hover: rgb(0x1E2431),
                danger: rgb(0xF47272),
                danger_soft: rgb(0x3A2024),
                danger_fill: mix(rgb(0xF47272), Color::BLACK, 0.45),
                warn: rgb(0xE5A94F),
                warn_soft: rgb(0x362C17),
                mark: rgb(0xFFEB3B),
                mark_now: rgb(0xFFB300),
                star: rgb(0xFFD93D),
                ok: rgb(0x45C48D),
                ok_soft: rgb(0x14312A),
            }
        } else {
            let surface = Color::WHITE;
            Self {
                dark,
                glass: None,
                surface,
                panel: rgb(0xF6F7FB),
                text: rgb(0x1F2430),
                muted: rgb(0x626978),
                faint: rgb(0x9CA3AF),
                accent: a,
                accent_hover: mix(a, Color::BLACK, 0.15),
                accent_fill: a,
                accent_fill_hover: mix(a, Color::BLACK, 0.15),
                accent_soft: mix(surface, a, 0.11),
                border: rgb(0xE5E7EB),
                hover: rgb(0xF0F2F8),
                danger: rgb(0xD64545),
                danger_soft: rgb(0xFEEDED),
                danger_fill: rgb(0xCC3B3B),
                warn: rgb(0xB7791F),
                warn_soft: rgb(0xFFF7E6),
                mark: rgb(0xFFF176),
                mark_now: rgb(0xFFC400),
                star: rgb(0xF9C80E),
                ok: rgb(0x1F9D6B),
                ok_soft: rgb(0xEAF8F2),
            }
        }
    }
}

thread_local! {
    /// The colours in use on this thread. The window runs on one thread, and each test thread has
    /// its own, so tests can use different themes at the same time.
    static COLORS: std::cell::Cell<Colors> = std::cell::Cell::new(Colors::build(false, Accent::Blue));
}

/// The colours to draw with right now.
pub fn c() -> Colors {
    COLORS.with(std::cell::Cell::get)
}

/// Makes `colors` the ones [`c`] returns. Called at the start of every frame.
pub fn use_colors(colors: Colors) {
    COLORS.with(|cell| cell.set(colors));
}

pub fn iced_theme(colors: &Colors) -> Theme {
    Theme::custom(
        if colors.dark {
            "EMAYL Dark"
        } else {
            "EMAYL Light"
        },
        Palette {
            background: colors.surface,
            text: colors.text,
            primary: colors.accent,
            success: colors.ok,
            warning: colors.warn,
            danger: colors.danger,
        },
    )
}

fn border(color: Color, radius: f32) -> Border {
    Border {
        color,
        width: 1.0,
        radius: radius.into(),
    }
}

/// A fill, or nothing when the colour is fully transparent. iced draws a rounded box even for a
/// transparent fill, and on the processor drawing path that costs about as much as a visible
/// one, so a button that looks "empty" must say `None` instead.
fn fill(color: Color) -> Option<Background> {
    (color.a > 0.0).then_some(Background::Color(color))
}

/// The side-bar entries below the folders. Each has its own colour so that they stand apart from
/// the folders above them. White icons sit on these, so every one is dark enough for that.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    Outbox,
    Stats,
    Accounts,
    Settings,
}

impl Tool {
    pub const ALL: [Tool; 4] = [Tool::Outbox, Tool::Stats, Tool::Accounts, Tool::Settings];

    pub fn color(self) -> Color {
        match self {
            Tool::Outbox => rgb(0xBF5A0B),
            Tool::Stats => rgb(0x0E7C86),
            Tool::Accounts => rgb(0x7447DB),
            Tool::Settings => rgb(0x56637A),
        }
    }
}

/// The small coloured square behind a side-bar icon.
pub fn tool_tile(color: Color) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(color)),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 8.0.into(),
        },
        ..Default::default()
    }
}

/// A side-bar entry for a tool: always lightly tinted in its own colour, a little stronger when
/// the pointer is over it or when it is the page being shown.
pub fn tool_row(color: Color, selected: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let strength = if selected {
            0.26
        } else {
            match status {
                button::Status::Hovered | button::Status::Pressed => 0.20,
                _ => 0.10,
            }
        };
        button::Style {
            background: Some(Background::Color(mix(c().panel, color, strength))),
            text_color: c().text,
            border: Border {
                color: if selected {
                    Color { a: 0.55, ..color }
                } else {
                    Color::TRANSPARENT
                },
                width: if selected { 1.0 } else { 0.0 },
                radius: 10.0.into(),
            },
            ..Default::default()
        }
    }
}

/// The dividing line between the list and the message, and the handle for dragging it. It is a
/// little wider than the line so that it is easy to grab.
pub fn grip_pill(_: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(c().faint)),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 999.0.into(),
        },
        ..Default::default()
    }
}

/// A mark with rounded corners instead of a circle (the second set of account marks).
pub fn square_dot(color: Color) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(color)),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 7.0.into(),
        },
        ..Default::default()
    }
}

// ----- containers -----------------------------------------------------------

pub fn page(_: &Theme) -> container::Style {
    container::Style {
        // The window is already cleared to white; painting it again is wasted work. With the
        // glass look the pane is a veil over the ground instead.
        background: c().glass.map(|_| c().pane(c().surface)),
        text_color: Some(c().text),
        ..Default::default()
    }
}

/// What is behind everything: nothing of its own normally (the window is cleared to the
/// surface colour), and with the glass look the middle of the glass, like a pane.
pub fn ground(_: &Theme) -> container::Style {
    container::Style {
        // One solid colour: the panes on it carry the gradient themselves (see `Colors::pane`).
        background: c()
            .glass
            .map(|_| Background::Color(c().over_ground(c().surface, 0.5))),
        text_color: Some(c().text),
        ..Default::default()
    }
}

pub fn sidebar(_: &Theme) -> container::Style {
    container::Style {
        background: Some(match c().glass {
            Some(_) => c().pane(c().panel),
            None => Background::Color(c().panel),
        }),
        text_color: Some(c().text),
        border: Border {
            color: c().border,
            width: 0.0,
            radius: 0.0.into(),
        },
        ..Default::default()
    }
}

pub fn pane_edge(_: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(c().border)),
        ..Default::default()
    }
}

/// The divider line while it is being dragged.
pub fn drag_line(_: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(c().accent)),
        ..Default::default()
    }
}

// No widget in this program may use a shadow. The processor drawing code in iced 0.14 does not
// clip a shadow to the area being repainted, so every small repaint (a blinking cursor, a hover)
// paints the shadow again and the surface slowly turns grey and then black. The tests/no_shadows.rs
// test keeps this true.
pub fn card(_: &Theme) -> container::Style {
    container::Style {
        // With the glass look: a veil over the pane that lies on the ground, mixed in advance.
        background: Some(Background::Color(match c().glass {
            Some(_) => {
                let pane = c().over_ground(c().surface, 0.5);
                let a = c().glass.map_or(1.0, |g| g.veil);
                Color::from_rgb(
                    c().surface.r * a + pane.r * (1.0 - a),
                    c().surface.g * a + pane.g * (1.0 - a),
                    c().surface.b * a + pane.b * (1.0 - a),
                )
            }
            None => c().surface,
        })),
        // The glass look: a pale edge, like light on the rim of a pane of glass.
        border: border(glass_edge(c().border), 12.0),
        ..Default::default()
    }
}

/// The edge of a veil: the usual border colour, or a pale rim with the glass look.
fn glass_edge(usual: Color) -> Color {
    match c().glass {
        Some(_) if c().dark => Color {
            a: 0.55,
            ..mix(usual, Color::WHITE, 0.35)
        },
        Some(_) => Color {
            a: 0.9,
            ..mix(usual, Color::WHITE, 0.55)
        },
        None => usual,
    }
}

pub fn dialog(_: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(c().surface)),
        border: border(c().border, 14.0),
        ..Default::default()
    }
}

pub fn scrim(_: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(Color {
            a: 0.35,
            ..Color::BLACK
        })),
        ..Default::default()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Info,
    Warning,
    Danger,
    Good,
}

pub fn banner(tone: Tone) -> impl Fn(&Theme) -> container::Style {
    move |_| {
        let (bg, fg) = match tone {
            Tone::Info => (c().accent_soft, c().accent),
            Tone::Warning => (c().warn_soft, c().warn),
            Tone::Danger => (c().danger_soft, c().danger),
            Tone::Good => (c().ok_soft, c().ok),
        };
        container::Style {
            background: Some(Background::Color(bg)),
            border: border(Color { a: 0.35, ..fg }, 10.0),
            text_color: Some(c().text),
            ..Default::default()
        }
    }
}

pub fn tone_color(tone: Tone) -> Color {
    match tone {
        Tone::Info => c().accent,
        Tone::Warning => c().warn,
        Tone::Danger => c().danger,
        Tone::Good => c().ok,
    }
}

/// A small floating box: a hover hint, or the list of suggested addresses.
pub fn tooltip_box(_: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(c().panel)),
        border: border(c().border, 8.0),
        text_color: Some(c().text),
        ..Default::default()
    }
}

/// The badge that marks a conversation of several messages in the list.
/// A solid fill (white text sits on it, as on a main button) so that it stands out in a list.
pub fn thread_badge(_: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(c().accent_fill)),
        border: border(c().accent_fill, 999.0),
        ..Default::default()
    }
}

pub fn chip(_: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(c().panel)),
        border: border(c().border, 999.0),
        text_color: Some(c().muted),
        ..Default::default()
    }
}

/// An attachment tag in a message: a whole-width button that saves the file.
pub fn attachment_tag(_: &Theme, status: button::Status) -> button::Style {
    let hot = matches!(status, button::Status::Hovered | button::Status::Pressed);
    button::Style {
        background: fill(if hot { c().accent_soft } else { c().panel }),
        text_color: c().text,
        border: border(if hot { c().accent } else { c().border }, 12.0),
        ..Default::default()
    }
}

pub fn avatar(color: Color) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(color)),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 999.0.into(),
        },
        text_color: Some(WHITE),
        ..Default::default()
    }
}

/// A round picture, or a rounded square for the second set of account marks.
pub fn avatar_shaped(color: Color, square: bool) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(color)),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: if square { 11.0 } else { 999.0 }.into(),
        },
        text_color: Some(WHITE),
        ..Default::default()
    }
}

/// The dark colour of the star on its gold disc (enough contrast on both golds).
pub const STAR_ON_GOLD: Color = Color {
    r: 0.29,
    g: 0.18,
    b: 0.0,
    a: 1.0,
};

/// The gold disc that marks a starred conversation on the sender's picture.
pub fn star_badge(_: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(c().star)),
        border: Border {
            color: c().surface,
            width: 2.0,
            radius: 999.0.into(),
        },
        ..Default::default()
    }
}

pub fn dot(color: Color) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(color)),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 999.0.into(),
        },
        ..Default::default()
    }
}

/// The tick box in front of a list row.
pub fn tick_box(on: bool) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: if on {
            fill(c().accent_fill)
        } else {
            fill(c().surface)
        },
        border: Border {
            color: if on { c().accent_fill } else { c().faint },
            width: 1.5,
            radius: 6.0.into(),
        },
        ..Default::default()
    }
}

pub fn code_block(_: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(c().panel)),
        border: border(c().border, 8.0),
        ..Default::default()
    }
}

pub fn quote_bar(_: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(c().border)),
        ..Default::default()
    }
}

// ----- buttons --------------------------------------------------------------

pub fn primary(_: &Theme, status: button::Status) -> button::Style {
    let (bg, text) = match status {
        button::Status::Active => (c().accent_fill, WHITE),
        button::Status::Hovered => (c().accent_fill_hover, WHITE),
        button::Status::Pressed => (mix(c().accent_fill_hover, Color::BLACK, 0.1), WHITE),
        button::Status::Disabled => (mix(c().accent_fill, c().surface, 0.6), WHITE),
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: text,
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 10.0.into(),
        },
        ..Default::default()
    }
}

pub fn secondary(_: &Theme, status: button::Status) -> button::Style {
    let (bg, text) = match status {
        button::Status::Active => (c().surface, c().text),
        button::Status::Hovered => (c().hover, c().text),
        button::Status::Pressed => (c().border, c().text),
        button::Status::Disabled => (c().surface, c().faint),
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: text,
        border: border(c().border, 10.0),
        ..Default::default()
    }
}

pub fn ghost(_: &Theme, status: button::Status) -> button::Style {
    let (bg, text) = match status {
        button::Status::Active => (Color::TRANSPARENT, c().muted),
        button::Status::Hovered => (c().hover, c().text),
        button::Status::Pressed => (c().border, c().text),
        button::Status::Disabled => (Color::TRANSPARENT, c().faint),
    };
    button::Style {
        background: fill(bg),
        text_color: text,
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 8.0.into(),
        },
        ..Default::default()
    }
}

pub fn danger_ghost(_: &Theme, status: button::Status) -> button::Style {
    let (bg, text) = match status {
        button::Status::Active => (Color::TRANSPARENT, c().danger),
        button::Status::Hovered | button::Status::Pressed => (c().danger_soft, c().danger),
        button::Status::Disabled => (Color::TRANSPARENT, c().faint),
    };
    button::Style {
        background: fill(bg),
        text_color: text,
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 8.0.into(),
        },
        ..Default::default()
    }
}

pub fn danger(_: &Theme, status: button::Status) -> button::Style {
    let bg = match status {
        button::Status::Active => c().danger_fill,
        button::Status::Hovered | button::Status::Pressed => {
            mix(c().danger_fill, Color::BLACK, 0.15)
        }
        button::Status::Disabled => mix(c().danger_fill, c().surface, 0.6),
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: WHITE,
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 10.0.into(),
        },
        ..Default::default()
    }
}

/// A list row or sidebar entry: transparent, tinted when selected or hovered.
pub fn row(selected: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let bg = if selected {
            c().accent_soft
        } else {
            match status {
                button::Status::Hovered | button::Status::Pressed => c().hover,
                _ => Color::TRANSPARENT,
            }
        };
        button::Style {
            background: fill(bg),
            text_color: c().text,
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 10.0.into(),
            },
            ..Default::default()
        }
    }
}

/// One email in a list: like `row`, with a faint outline so each message stands apart from the
/// next. The outline is drawn inside the row, so the rows keep their size.
pub fn mail_row(selected: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    let base = row(selected);
    move |t, status| {
        let mut st = base(t, status);
        if c().glass.is_some()
            && !selected
            && matches!(status, button::Status::Active | button::Status::Disabled)
        {
            // A tile of glass: a little lighter than the pane it lies on.
            st.background = Some(Background::Color(Color {
                a: 0.45,
                ..c().surface
            }));
        }
        st.border = Border {
            color: if selected {
                Color {
                    a: 0.45,
                    ..c().accent
                }
            } else {
                glass_edge(c().border)
            },
            width: 1.0,
            radius: 10.0.into(),
        };
        st
    }
}

/// A button that looks like a link inside a message.
pub fn link(_: &Theme, status: button::Status) -> button::Style {
    button::Style {
        background: None,
        text_color: if matches!(status, button::Status::Hovered) {
            c().accent_hover
        } else {
            c().accent
        },
        ..Default::default()
    }
}

// ----- inputs ---------------------------------------------------------------

pub fn input(_: &Theme, status: text_input::Status) -> text_input::Style {
    let (color, width) = match status {
        text_input::Status::Focused { .. } => (c().accent, 1.5),
        text_input::Status::Hovered => (c().faint, 1.0),
        _ => (c().border, 1.0),
    };
    text_input::Style {
        background: Background::Color(c().surface),
        border: Border {
            color,
            width,
            radius: 10.0.into(),
        },
        icon: c().muted,
        placeholder: c().faint,
        value: c().text,
        selection: Color {
            a: 0.25,
            ..c().accent
        },
    }
}

/// The look of drop-down lists, like the text boxes.
pub fn pick(_: &Theme, status: pick_list::Status) -> pick_list::Style {
    let border = match status {
        pick_list::Status::Opened { .. } => c().accent,
        pick_list::Status::Hovered => c().faint,
        pick_list::Status::Active => c().border,
    };
    pick_list::Style {
        text_color: c().text,
        placeholder_color: c().muted,
        handle_color: c().muted,
        background: Background::Color(c().surface),
        border: Border {
            color: border,
            width: 1.0,
            radius: 10.0.into(),
        },
    }
}

pub fn search_input(_: &Theme, status: text_input::Status) -> text_input::Style {
    let (bg, color) = match status {
        text_input::Status::Focused { .. } => (c().surface, c().accent),
        _ => (c().panel, Color::TRANSPARENT),
    };
    text_input::Style {
        background: Background::Color(bg),
        border: Border {
            color,
            width: 1.5,
            radius: 10.0.into(),
        },
        icon: c().muted,
        placeholder: c().faint,
        value: c().text,
        selection: Color {
            a: 0.25,
            ..c().accent
        },
    }
}

pub fn toast(bad: bool) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(if bad {
            Color::from_rgb(0.55, 0.14, 0.14)
        } else {
            Color::from_rgb(0.12, 0.14, 0.19)
        })),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 12.0.into(),
        },
        text_color: Some(WHITE),
        ..Default::default()
    }
}

/// A field without a box, for rows that are separated by thin lines (the address lines).
pub fn bare_input(_: &Theme, status: text_input::Status) -> text_input::Style {
    let _ = status;
    text_input::Style {
        background: Background::Color(Color::TRANSPARENT),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 0.0.into(),
        },
        icon: c().muted,
        placeholder: c().faint,
        value: c().text,
        selection: Color {
            a: 0.25,
            ..c().accent
        },
    }
}

/// The big writing area.
pub fn editor(_: &Theme, _status: text_editor::Status) -> text_editor::Style {
    text_editor::Style {
        background: Background::Color(Color::TRANSPARENT),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 0.0.into(),
        },
        placeholder: c().faint,
        value: c().text,
        selection: Color {
            a: 0.25,
            ..c().accent
        },
    }
}

/// The scroll area style: iced's own, minus the shadow it puts under the round marker shown
/// after a middle-click (see the note above [`card`]).
pub fn scroll(
    theme: &Theme,
    status: iced::widget::scrollable::Status,
) -> iced::widget::scrollable::Style {
    let mut style = iced::widget::scrollable::default(theme, status);
    style.auto_scroll.shadow = iced::Shadow::default();
    style
}

/// A scroll area with the program's style. Use this instead of `iced::widget::scrollable`.
/// The scroll area of a screen that is one column (Page Up/Down, Home and End act on it).
pub fn page_scroll<'a, M: 'a>(
    content: impl Into<iced::Element<'a, M>>,
) -> iced::widget::Scrollable<'a, M> {
    scrolling(content).id(iced::widget::Id::new(crate::app::PAGE_SCROLL))
}

pub fn scrolling<'a, M: 'a>(
    content: impl Into<iced::Element<'a, M>>,
) -> iced::widget::Scrollable<'a, M> {
    // The scroll bar has a lane of its own beside the content (only while there is something to
    // scroll) instead of lying over its right edge, where it would hide the borders of cards.
    iced::widget::scrollable(content)
        .spacing(SCROLL_GAP)
        .style(scroll)
}

/// The space between the content of a scroll area and its scroll bar.
pub const SCROLL_GAP: f32 = 6.0;

#[cfg(test)]
mod contrast_tests {
    #[test]
    fn the_subdued_white_page_is_softer_than_white_and_still_easy_to_read() {
        fn ratio(a: Color, b: Color) -> f32 {
            let (l1, l2) = (lum(a), lum(b));
            (l1.max(l2) + 0.05) / (l1.min(l2) + 0.05)
        }
        for accent in Accent::ALL {
            let plain = Colors::paper_for(false, accent);
            let soft = Colors::paper_for(true, accent);
            assert_eq!(plain.surface, Color::WHITE, "light theme: pure white");
            assert!(
                lum(soft.surface) < lum(plain.surface) - 0.1,
                "darker than white"
            );
            assert!(lum(soft.surface) > 0.55, "but still a light page");
            for bg in [soft.surface, soft.panel, soft.hover, soft.accent_soft] {
                assert!(ratio(soft.text, bg) >= 7.0, "text on {bg:?}");
                assert!(ratio(soft.muted, bg) >= 4.5, "muted on {bg:?}");
            }
            assert!(ratio(soft.accent, soft.surface) >= 4.5, "links");
        }
    }

    use super::*;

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

    fn ratio(a: Color, b: Color) -> f32 {
        let (x, y) = (lum(a), lum(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    #[test]
    fn tool_colours_carry_white_icons_and_differ_from_each_other() {
        for t in Tool::ALL {
            assert!(ratio(WHITE, t.color()) >= 4.0, "{t:?}");
        }
        for (i, a) in Tool::ALL.iter().enumerate() {
            for b in &Tool::ALL[i + 1..] {
                let (x, y) = (a.color(), b.color());
                let d = (x.r - y.r).abs() + (x.g - y.g).abs() + (x.b - y.b).abs();
                assert!(d > 0.35, "{a:?} and {b:?} are too alike");
            }
        }
    }

    #[test]
    fn plain_background_is_exactly_the_original_look() {
        for dark in [false, true] {
            assert_eq!(
                Colors::build(dark, Accent::Blue),
                Colors::build_with(dark, Accent::Blue, Backdrop::Plain)
            );
        }
    }

    fn over(top: Color, below: Color) -> Color {
        let a = top.a;
        Color::from_rgb(
            top.r * a + below.r * (1.0 - a),
            top.g * a + below.g * (1.0 - a),
            top.b * a + below.b * (1.0 - a),
        )
    }

    /// Text, grey text and accent text on every surface the glass look makes, including the
    /// worst places for it: a card on a pane on the ground, and a tile of a list.
    fn check_glass(k: &Colors, what: &str) {
        assert!(k.glass.is_some(), "glass is off: {what}");
        let ground = k.over_ground(k.surface, 0.5);
        for t in [0.0, 0.25, 0.5, 0.75, 1.0] {
            // What is painted: the panes are mixed in advance (`over_ground`), the card is solid.
            let page = k.over_ground(k.surface, t);
            let side = k.over_ground(k.panel, t);
            let card = over(k.veil(k.surface), k.over_ground(k.surface, 0.5));
            let tile = over(
                Color {
                    a: 0.45,
                    ..k.surface
                },
                page,
            );
            let soft = over(k.veil(k.accent_soft), page);
            for (name, bg) in [
                ("ground", ground),
                ("page", page),
                ("side", side),
                ("card", card),
                ("tile", tile),
                ("soft", soft),
            ] {
                assert!(ratio(k.text, bg) >= 7.0, "text on {name}: {what}");
                assert!(ratio(k.muted, bg) >= 4.5, "muted on {name}: {what}");
                assert!(ratio(k.accent, bg) >= 4.5, "accent on {name}: {what}");
            }
        }
    }

    #[test]
    fn a_pane_mixed_in_advance_looks_like_a_veil_over_the_ground() {
        let k = Colors::build_tinted(false, Accent::Blue, Tint::of(Backdrop::Sky), true);
        let g = k.glass.unwrap_or(Glass {
            ground_a: Color::WHITE,
            ground_b: Color::WHITE,
            veil: 1.0,
        });
        assert!(k.glass.is_some());
        for t in [0.0, 0.3, 0.5, 1.0] {
            let seen = over(k.veil(k.panel), mix(g.ground_a, g.ground_b, t));
            let mixed = k.over_ground(k.panel, t);
            assert!((seen.r - mixed.r).abs() < 1e-5);
            assert!((seen.g - mixed.g).abs() < 1e-5);
            assert!((seen.b - mixed.b).abs() < 1e-5);
            assert_eq!(mixed.a, 1.0, "solid: nothing to blend when painting");
        }
        // Without glass nothing changes.
        let plain = Colors::build_with(false, Accent::Blue, Backdrop::Sky);
        assert_eq!(plain.over_ground(plain.panel, 0.5), plain.panel);
    }

    #[test]
    fn the_glass_look_keeps_every_text_readable() {
        for dark in [false, true] {
            for accent in Accent::ALL {
                for backdrop in Backdrop::ALL {
                    let k = Colors::build_tinted(dark, accent, Tint::of(backdrop), true);
                    check_glass(&k, &format!("{dark} {accent:?} {backdrop:?}"));
                }
            }
        }
    }

    #[test]
    fn without_glass_the_colours_are_the_ones_without_it() {
        for dark in [false, true] {
            let k = Colors::build_tinted(dark, Accent::Blue, Tint::of(Backdrop::Mint), false);
            assert!(k.glass.is_none());
            assert_eq!(k, Colors::build_with(dark, Accent::Blue, Backdrop::Mint));
            let g = Colors::build_tinted(dark, Accent::Blue, Tint::of(Backdrop::Mint), true);
            assert_eq!(
                g.surface, k.surface,
                "glass changes how panes are filled, not the colours"
            );
        }
    }

    #[test]
    fn every_soft_background_stays_readable_and_differs_from_plain() {
        for dark in [false, true] {
            for accent in Accent::ALL {
                for backdrop in Backdrop::ALL {
                    let k = Colors::build_with(dark, accent, backdrop);
                    for bg in [k.surface, k.panel, k.hover, k.accent_soft] {
                        assert!(
                            ratio(k.text, bg) >= 7.0,
                            "text {dark} {accent:?} {backdrop:?}"
                        );
                        assert!(
                            ratio(k.muted, bg) >= 4.5,
                            "muted {dark} {accent:?} {backdrop:?}"
                        );
                        assert!(
                            ratio(k.accent, bg) >= 4.5,
                            "accent {dark} {accent:?} {backdrop:?}"
                        );
                    }
                    // Danger, warning and success text sits on the surface as well.
                    for fg in [k.danger, k.warn, k.ok] {
                        assert!(
                            ratio(fg, k.surface) >= 3.0,
                            "status {dark} {accent:?} {backdrop:?}"
                        );
                    }
                    if backdrop != Backdrop::Plain {
                        assert_ne!(k.surface, Colors::build(dark, accent).surface);
                    }
                    // The window, the side bar and the hover tint stay three different steps.
                    assert_ne!(k.surface, k.panel);
                    assert_ne!(k.panel, k.hover);
                }
            }
        }
    }

    #[test]
    fn text_is_readable_on_every_surface_in_every_theme_and_accent() {
        for dark in [false, true] {
            for accent in Accent::ALL {
                let k = Colors::build(dark, accent);
                for bg in [k.surface, k.panel, k.hover, k.accent_soft] {
                    // Body text: WCAG AA for normal text.
                    assert!(ratio(k.text, bg) >= 7.0, "text {dark} {accent:?}");
                    assert!(ratio(k.muted, bg) >= 4.5, "muted {dark} {accent:?}");
                    // Accent coloured text and icons.
                    assert!(
                        ratio(k.accent, bg) >= 4.5,
                        "accent {dark} {accent:?} {bg:?}"
                    );
                }
                // White text on a button of the accent colour.
                assert!(
                    ratio(WHITE, k.accent_fill) >= 4.5,
                    "button {dark} {accent:?}"
                );
                assert!(ratio(WHITE, k.danger_fill) >= 4.5, "danger button {dark}");
                for (fg, bg) in [
                    (k.danger, k.danger_soft),
                    (k.warn, k.warn_soft),
                    (k.ok, k.ok_soft),
                ] {
                    assert!(ratio(fg, bg) >= 3.0, "banner {dark}");
                }
            }
        }
    }

    #[test]
    fn marked_words_are_yellow_with_black_text_that_reads_well() {
        let black = Color::BLACK;
        for dark in [false, true] {
            let k = Colors::build(dark, Accent::ALL[0]);
            for bg in [k.mark, k.mark_now] {
                assert!(ratio(black, bg) >= 9.0, "marked text {dark}");
                // Yellow: lots of red and green, little blue.
                assert!(bg.r > 0.9 && bg.g > 0.65 && bg.b < 0.5, "{bg:?}");
            }
            assert!(
                k.star.r > 0.9 && k.star.g > 0.75 && k.star.b < 0.35,
                "star {dark}"
            );
            assert_ne!(k.mark, k.mark_now);
        }
    }
}
