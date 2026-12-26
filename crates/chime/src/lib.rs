// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 MDO and Claude. See the LICENSE and NOTICE files.
//! Short notification tones for EMAYL.
//!
//! The tones are made here, sample by sample, when they are needed: there are no sound files to
//! ship, license or tamper with, and nothing is read from disk or the network. A tone is turned
//! into a small WAV file in memory and handed to what the system offers for playing it:
//!
//! - Windows: the system's own sound player (`PlaySound`), in `win.rs`.
//! - Linux and other Unix systems: the first sound player found among the usual ones
//!   (`pw-play`, `paplay`, `aplay`), started from its fixed location (never searched for through
//!   `PATH`), with the sound in a private temporary file that is removed afterwards.
//!
//! Playing never blocks the program (it happens on a separate thread, one sound at a time) and
//! never fails loudly: with no player or no sound device the program stays silent, and the
//! settings page can ask for a test that says what is missing.

#![deny(unsafe_code)]

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod win;

use std::f32::consts::TAU;
use std::sync::atomic::{AtomicBool, Ordering};

const RATE: u32 = 44_100;

/// The sounds that can be chosen for a new message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tone {
    /// Two soft rising notes.
    #[default]
    Chime,
    /// One bell-like note that rings out.
    Bell,
    /// A short falling "blip", like a drop of water.
    Drop,
    /// A very short, light pop.
    Pop,
    /// Three quick rising notes.
    Harp,
}

impl Tone {
    pub const ALL: [Tone; 5] = [Tone::Chime, Tone::Bell, Tone::Drop, Tone::Pop, Tone::Harp];

    pub fn key(self) -> &'static str {
        match self {
            Tone::Chime => "chime",
            Tone::Bell => "bell",
            Tone::Drop => "drop",
            Tone::Pop => "pop",
            Tone::Harp => "harp",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.key() == key)
    }

    pub fn label(self) -> &'static str {
        match self {
            Tone::Chime => "Chime",
            Tone::Bell => "Bell",
            Tone::Drop => "Drop",
            Tone::Pop => "Pop",
            Tone::Harp => "Harp",
        }
    }
}

/// What a sound is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sound {
    NewMail(Tone),
    /// A message was sent: one soft rising sweep.
    Sent,
}

/// Why a sound could not be played, in words for the person using the program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayError {
    /// There is no program to play sounds with.
    NoPlayer,
    /// The system could not play it (no sound device, or it is busy or muted by the system).
    NoDevice,
}

impl std::fmt::Display for PlayError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            PlayError::NoPlayer => {
                "No sound player was found on this computer. Install the sound tools of your \
                 system (for example “pipewire-bin”, “pulseaudio-utils” or “alsa-utils”)."
            }
            PlayError::NoDevice => {
                "The sound could not be played. Check that a sound device is connected and that \
                 the computer is not muted."
            }
        })
    }
}

impl std::error::Error for PlayError {}

/// One note: where it starts, how long it is kept, its pitch (which may glide), the strength of
/// its overtones, and how fast it fades.
struct Note {
    start: f32,
    len: f32,
    from: f32,
    to: f32,
    overtones: &'static [(f32, f32)],
    fade: f32,
}

const PURE: &[(f32, f32)] = &[(1.0, 1.0), (2.0, 0.18)];
const BELL: &[(f32, f32)] = &[(1.0, 1.0), (2.0, 0.5), (2.76, 0.32), (5.4, 0.16)];

fn notes(sound: Sound) -> Vec<Note> {
    let n = |start, len, from, to, overtones, fade| Note {
        start,
        len,
        from,
        to,
        overtones,
        fade,
    };
    match sound {
        Sound::NewMail(Tone::Chime) => vec![
            n(0.0, 0.5, 659.25, 659.25, PURE, 0.16),
            n(0.14, 0.6, 880.0, 880.0, PURE, 0.2),
        ],
        Sound::NewMail(Tone::Bell) => vec![n(0.0, 1.1, 880.0, 880.0, BELL, 0.3)],
        Sound::NewMail(Tone::Drop) => vec![n(0.0, 0.35, 1250.0, 620.0, PURE, 0.09)],
        Sound::NewMail(Tone::Pop) => vec![n(0.0, 0.2, 520.0, 900.0, PURE, 0.035)],
        Sound::NewMail(Tone::Harp) => vec![
            n(0.0, 0.5, 523.25, 523.25, PURE, 0.16),
            n(0.09, 0.5, 659.25, 659.25, PURE, 0.16),
            n(0.18, 0.7, 783.99, 783.99, PURE, 0.2),
        ],
        Sound::Sent => vec![n(0.0, 0.25, 420.0, 760.0, PURE, 0.07)],
    }
}

/// The share of full scale a sound's loudest point reaches at volume 100: loud enough to be heard
/// over the quiet of a room, never close to the limit where it would distort.
const PEAK: f32 = 0.6;

/// The samples of a sound at a volume of 0 to 100 percent.
pub fn samples(sound: Sound, volume: u8) -> Vec<i16> {
    let list = notes(sound);
    let total = list.iter().map(|x| x.start + x.len).fold(0.0_f32, f32::max);
    let count = (total * RATE as f32) as usize;
    let mut mix = vec![0.0_f32; count];
    for note in &list {
        let first = (note.start * RATE as f32) as usize;
        let n = (note.len * RATE as f32) as usize;
        let mut phase = 0.0_f32;
        for i in 0..n {
            let Some(slot) = mix.get_mut(first + i) else {
                break;
            };
            let t = i as f32 / RATE as f32;
            let pitch = note.from + (note.to - note.from) * (t / note.len);
            phase += TAU * pitch / RATE as f32;
            if phase > TAU {
                phase -= TAU;
            }
            let wave: f32 = note
                .overtones
                .iter()
                .map(|&(ratio, amp)| amp * (phase * ratio).sin())
                .sum();
            // A quick rise (no click at the start) and then a steady fade.
            let attack = (t / 0.004).min(1.0);
            *slot += wave * attack * (-t / note.fade).exp();
        }
    }
    // Every tone is brought to the same peak, then set to the chosen volume; the last 20 ms fade
    // to nothing so the end never clicks.
    let peak = mix.iter().fold(0.0_f32, |m, v| m.max(v.abs()));
    let gain = if peak > 0.0 {
        PEAK * (f32::from(volume.min(100)) / 100.0) / peak
    } else {
        0.0
    };
    let tail = (0.02 * RATE as f32) as usize;
    let len = mix.len();
    mix.iter()
        .enumerate()
        .map(|(i, v)| {
            let out = len - i;
            let edge = if out < tail {
                out as f32 / tail as f32
            } else {
                1.0
            };
            (v * gain * edge * f32::from(i16::MAX)).round() as i16
        })
        .collect()
}

/// A complete WAV file (16-bit, mono) of a sound at a volume of 0 to 100 percent.
pub fn wav(sound: Sound, volume: u8) -> Vec<u8> {
    let data = samples(sound, volume);
    let bytes = (data.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data.len() * 2);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + bytes).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&RATE.to_le_bytes());
    out.extend_from_slice(&(RATE * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&bytes.to_le_bytes());
    for s in data {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

/// Plays a finished WAV file with what the system has, and returns when it is over.
fn play_wav(wav: &[u8]) -> Result<(), PlayError> {
    #[cfg(windows)]
    {
        win::play_blocking(wav)
    }
    #[cfg(unix)]
    {
        unix::play_blocking(wav)
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = wav;
        Err(PlayError::NoPlayer)
    }
}

/// Only one sound plays at a time: a second request while one is playing is dropped, so a burst
/// of new mail makes one sound and never a pile of them.
static PLAYING: AtomicBool = AtomicBool::new(false);

/// Plays a sound and returns at once (it plays on a thread of its own). Silent when there is no
/// sound player or device.
pub fn play(sound: Sound, volume: u8) {
    if volume == 0 || PLAYING.swap(true, Ordering::AcqRel) {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("emayl-sound".into())
        .spawn(move || {
            let _ = play_wav(&wav(sound, volume));
            PLAYING.store(false, Ordering::Release);
        });
    if spawned.is_err() {
        PLAYING.store(false, Ordering::Release);
    }
}

/// Plays a sound and returns when it is over, saying what is wrong if it cannot be played. For a
/// "Play" button on a thread of its own, never for the user interface thread.
pub fn test(sound: Sound, volume: u8) -> Result<(), PlayError> {
    if PLAYING.swap(true, Ordering::AcqRel) {
        return Ok(());
    }
    let result = play_wav(&wav(sound, volume.max(1)));
    PLAYING.store(false, Ordering::Release);
    result
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const ALL: [Sound; 6] = [
        Sound::NewMail(Tone::Chime),
        Sound::NewMail(Tone::Bell),
        Sound::NewMail(Tone::Drop),
        Sound::NewMail(Tone::Pop),
        Sound::NewMail(Tone::Harp),
        Sound::Sent,
    ];

    /// Goes through the real system call of the computer the tests run on (on Windows the real
    /// `PlaySound`): it must come back, and with either success or one of the two plain reasons,
    /// never a crash or a hang. (A test computer usually has no sound device; the volume is the
    /// lowest there is.)
    #[test]
    fn the_real_player_answers_with_success_or_a_plain_reason() {
        for s in [Sound::Sent, Sound::NewMail(Tone::Pop)] {
            let started = std::time::Instant::now();
            let r = test(s, 1);
            assert!(
                matches!(r, Ok(()) | Err(PlayError::NoPlayer | PlayError::NoDevice)),
                "{r:?}"
            );
            assert!(started.elapsed() < std::time::Duration::from_secs(10));
        }
    }

    #[test]
    fn the_file_is_a_well_formed_wav_of_the_right_length() {
        for s in ALL {
            let w = wav(s, 70);
            assert_eq!(&w[0..4], b"RIFF");
            assert_eq!(&w[8..16], b"WAVEfmt ");
            assert_eq!(&w[36..40], b"data");
            let riff = u32::from_le_bytes(w[4..8].try_into().unwrap()) as usize;
            let data = u32::from_le_bytes(w[40..44].try_into().unwrap()) as usize;
            assert_eq!(riff, w.len() - 8, "{s:?}");
            assert_eq!(data, w.len() - 44, "{s:?}");
            // Short: between a tenth of a second and a second and a half.
            let seconds = data as f32 / 2.0 / RATE as f32;
            assert!((0.1..=1.5).contains(&seconds), "{s:?}: {seconds}");
        }
    }

    #[test]
    fn no_tone_is_loud_or_clips_and_none_clicks() {
        for s in ALL {
            let d = samples(s, 100);
            let peak = d.iter().map(|v| i32::from(*v).abs()).max().unwrap();
            assert!(
                peak <= (0.62 * f32::from(i16::MAX)) as i32,
                "{s:?} loud: {peak}"
            );
            assert!(
                peak >= (0.55 * f32::from(i16::MAX)) as i32,
                "{s:?} faint: {peak}"
            );
            assert!(d[0].abs() < 600, "{s:?} starts with a click");
            assert!(d[d.len() - 1].abs() < 600, "{s:?} ends with a click");
            // No jump between neighbouring samples large enough to be heard as a crack.
            let jump = d
                .windows(2)
                .map(|w| (i32::from(w[1]) - i32::from(w[0])).abs())
                .max()
                .unwrap();
            assert!(jump < 12_000, "{s:?} jump {jump}");
        }
    }

    #[test]
    fn the_volume_steps_are_ordered_and_zero_is_silent() {
        for s in ALL {
            let peak = |v| {
                samples(s, v)
                    .iter()
                    .map(|x| i32::from(*x).abs())
                    .max()
                    .unwrap()
            };
            assert_eq!(peak(0), 0);
            assert!(peak(35) < peak(65) && peak(65) < peak(100), "{s:?}");
            assert_eq!(peak(200), peak(100), "above 100 is the same as 100");
        }
    }

    #[test]
    fn the_tones_differ_from_each_other_and_are_always_the_same() {
        for (i, a) in ALL.iter().enumerate() {
            assert_eq!(wav(*a, 65), wav(*a, 65));
            for b in &ALL[i + 1..] {
                assert_ne!(wav(*a, 65), wav(*b, 65), "{a:?} and {b:?}");
            }
        }
    }

    #[test]
    fn tone_keys_round_trip_and_unknown_ones_are_refused() {
        for t in Tone::ALL {
            assert_eq!(Tone::from_key(t.key()), Some(t));
            assert!(!t.label().is_empty());
        }
        assert_eq!(Tone::from_key("../../etc/passwd"), None);
        assert_eq!(Tone::from_key(""), None);
    }

    #[test]
    fn a_zero_volume_request_plays_nothing_and_leaves_the_player_free() {
        play(Sound::Sent, 0);
        assert!(!PLAYING.load(Ordering::Acquire));
    }
}
