// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 MDO and Claude. See the LICENSE and NOTICE files.
//! Words to show on a coloured background inside an open message: the words of the search that
//! found it, or what was typed into the find bar (Ctrl+F).

use std::cell::Cell;
use std::ops::Range;

/// How a needle is looked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    /// Anywhere in the text (the find bar).
    #[default]
    Contains,
    /// At the start of a word and up to the end of that word (a search: the index matches the
    /// beginnings of words).
    WordStart,
}

/// What to mark, and which of the marked places is the one the person is looking at.
#[derive(Debug, Default)]
pub struct Marks {
    needles: Vec<Vec<char>>,
    mode: Mode,
    current: Option<usize>,
    /// How many marked places have been drawn so far, so that every place has a number in
    /// the order it appears on screen.
    seen: Cell<usize>,
    /// How many top-level blocks of text have been drawn so far (each gets a number, see
    /// [`block_id`]), counted across all messages in draw order.
    blocks: Cell<usize>,
}

/// The name under which the `n`th block of an open message is drawn, so that its position can be
/// asked for when scrolling to a found place.
pub fn block_id(n: usize) -> iced::widget::Id {
    iced::widget::Id::from(format!("find-block-{n}"))
}

fn lower(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

/// Lower-case letters that carry an accent, with the plain letter they are looked for as
/// (from Unicode's own decomposition; Latin, Greek, Cyrillic, Vietnamese). Sorted.
const PLAIN: [(u32, u32); 291] = [
    (0xE0, 0x61),
    (0xE1, 0x61),
    (0xE2, 0x61),
    (0xE3, 0x61),
    (0xE4, 0x61),
    (0xE5, 0x61),
    (0xE7, 0x63),
    (0xE8, 0x65),
    (0xE9, 0x65),
    (0xEA, 0x65),
    (0xEB, 0x65),
    (0xEC, 0x69),
    (0xED, 0x69),
    (0xEE, 0x69),
    (0xEF, 0x69),
    (0xF1, 0x6E),
    (0xF2, 0x6F),
    (0xF3, 0x6F),
    (0xF4, 0x6F),
    (0xF5, 0x6F),
    (0xF6, 0x6F),
    (0xF9, 0x75),
    (0xFA, 0x75),
    (0xFB, 0x75),
    (0xFC, 0x75),
    (0xFD, 0x79),
    (0xFF, 0x79),
    (0x101, 0x61),
    (0x103, 0x61),
    (0x105, 0x61),
    (0x107, 0x63),
    (0x109, 0x63),
    (0x10B, 0x63),
    (0x10D, 0x63),
    (0x10F, 0x64),
    (0x113, 0x65),
    (0x115, 0x65),
    (0x117, 0x65),
    (0x119, 0x65),
    (0x11B, 0x65),
    (0x11D, 0x67),
    (0x11F, 0x67),
    (0x121, 0x67),
    (0x123, 0x67),
    (0x125, 0x68),
    (0x129, 0x69),
    (0x12B, 0x69),
    (0x12D, 0x69),
    (0x12F, 0x69),
    (0x135, 0x6A),
    (0x137, 0x6B),
    (0x13A, 0x6C),
    (0x13C, 0x6C),
    (0x13E, 0x6C),
    (0x144, 0x6E),
    (0x146, 0x6E),
    (0x148, 0x6E),
    (0x14D, 0x6F),
    (0x14F, 0x6F),
    (0x151, 0x6F),
    (0x155, 0x72),
    (0x157, 0x72),
    (0x159, 0x72),
    (0x15B, 0x73),
    (0x15D, 0x73),
    (0x15F, 0x73),
    (0x161, 0x73),
    (0x163, 0x74),
    (0x165, 0x74),
    (0x169, 0x75),
    (0x16B, 0x75),
    (0x16D, 0x75),
    (0x16F, 0x75),
    (0x171, 0x75),
    (0x173, 0x75),
    (0x175, 0x77),
    (0x177, 0x79),
    (0x17A, 0x7A),
    (0x17C, 0x7A),
    (0x17E, 0x7A),
    (0x1A1, 0x6F),
    (0x1B0, 0x75),
    (0x1CE, 0x61),
    (0x1D0, 0x69),
    (0x1D2, 0x6F),
    (0x1D4, 0x75),
    (0x1D6, 0x75),
    (0x1D8, 0x75),
    (0x1DA, 0x75),
    (0x1DC, 0x75),
    (0x1DF, 0x61),
    (0x1E1, 0x61),
    (0x1E3, 0xE6),
    (0x1E7, 0x67),
    (0x1E9, 0x6B),
    (0x1EB, 0x6F),
    (0x1ED, 0x6F),
    (0x1EF, 0x292),
    (0x1F0, 0x6A),
    (0x1F5, 0x67),
    (0x1F9, 0x6E),
    (0x1FB, 0x61),
    (0x1FD, 0xE6),
    (0x1FF, 0xF8),
    (0x201, 0x61),
    (0x203, 0x61),
    (0x205, 0x65),
    (0x207, 0x65),
    (0x209, 0x69),
    (0x20B, 0x69),
    (0x20D, 0x6F),
    (0x20F, 0x6F),
    (0x211, 0x72),
    (0x213, 0x72),
    (0x215, 0x75),
    (0x217, 0x75),
    (0x219, 0x73),
    (0x21B, 0x74),
    (0x21F, 0x68),
    (0x227, 0x61),
    (0x229, 0x65),
    (0x22B, 0x6F),
    (0x22D, 0x6F),
    (0x22F, 0x6F),
    (0x231, 0x6F),
    (0x233, 0x79),
    (0x385, 0xA8),
    (0x390, 0x3B9),
    (0x3AC, 0x3B1),
    (0x3AD, 0x3B5),
    (0x3AE, 0x3B7),
    (0x3AF, 0x3B9),
    (0x3B0, 0x3C5),
    (0x3CA, 0x3B9),
    (0x3CB, 0x3C5),
    (0x3CC, 0x3BF),
    (0x3CD, 0x3C5),
    (0x3CE, 0x3C9),
    (0x3D3, 0x3D2),
    (0x3D4, 0x3D2),
    (0x439, 0x438),
    (0x450, 0x435),
    (0x451, 0x435),
    (0x453, 0x433),
    (0x457, 0x456),
    (0x45C, 0x43A),
    (0x45D, 0x438),
    (0x45E, 0x443),
    (0x477, 0x475),
    (0x4C2, 0x436),
    (0x4D1, 0x430),
    (0x4D3, 0x430),
    (0x4D7, 0x435),
    (0x4DB, 0x4D9),
    (0x4DD, 0x436),
    (0x4DF, 0x437),
    (0x4E3, 0x438),
    (0x4E5, 0x438),
    (0x4E7, 0x43E),
    (0x4EB, 0x4E9),
    (0x4ED, 0x44D),
    (0x4EF, 0x443),
    (0x4F1, 0x443),
    (0x4F3, 0x443),
    (0x4F5, 0x447),
    (0x4F9, 0x44B),
    (0x1E01, 0x61),
    (0x1E03, 0x62),
    (0x1E05, 0x62),
    (0x1E07, 0x62),
    (0x1E09, 0x63),
    (0x1E0B, 0x64),
    (0x1E0D, 0x64),
    (0x1E0F, 0x64),
    (0x1E11, 0x64),
    (0x1E13, 0x64),
    (0x1E15, 0x65),
    (0x1E17, 0x65),
    (0x1E19, 0x65),
    (0x1E1B, 0x65),
    (0x1E1D, 0x65),
    (0x1E1F, 0x66),
    (0x1E21, 0x67),
    (0x1E23, 0x68),
    (0x1E25, 0x68),
    (0x1E27, 0x68),
    (0x1E29, 0x68),
    (0x1E2B, 0x68),
    (0x1E2D, 0x69),
    (0x1E2F, 0x69),
    (0x1E31, 0x6B),
    (0x1E33, 0x6B),
    (0x1E35, 0x6B),
    (0x1E37, 0x6C),
    (0x1E39, 0x6C),
    (0x1E3B, 0x6C),
    (0x1E3D, 0x6C),
    (0x1E3F, 0x6D),
    (0x1E41, 0x6D),
    (0x1E43, 0x6D),
    (0x1E45, 0x6E),
    (0x1E47, 0x6E),
    (0x1E49, 0x6E),
    (0x1E4B, 0x6E),
    (0x1E4D, 0x6F),
    (0x1E4F, 0x6F),
    (0x1E51, 0x6F),
    (0x1E53, 0x6F),
    (0x1E55, 0x70),
    (0x1E57, 0x70),
    (0x1E59, 0x72),
    (0x1E5B, 0x72),
    (0x1E5D, 0x72),
    (0x1E5F, 0x72),
    (0x1E61, 0x73),
    (0x1E63, 0x73),
    (0x1E65, 0x73),
    (0x1E67, 0x73),
    (0x1E69, 0x73),
    (0x1E6B, 0x74),
    (0x1E6D, 0x74),
    (0x1E6F, 0x74),
    (0x1E71, 0x74),
    (0x1E73, 0x75),
    (0x1E75, 0x75),
    (0x1E77, 0x75),
    (0x1E79, 0x75),
    (0x1E7B, 0x75),
    (0x1E7D, 0x76),
    (0x1E7F, 0x76),
    (0x1E81, 0x77),
    (0x1E83, 0x77),
    (0x1E85, 0x77),
    (0x1E87, 0x77),
    (0x1E89, 0x77),
    (0x1E8B, 0x78),
    (0x1E8D, 0x78),
    (0x1E8F, 0x79),
    (0x1E91, 0x7A),
    (0x1E93, 0x7A),
    (0x1E95, 0x7A),
    (0x1E96, 0x68),
    (0x1E97, 0x74),
    (0x1E98, 0x77),
    (0x1E99, 0x79),
    (0x1E9B, 0x17F),
    (0x1EA1, 0x61),
    (0x1EA3, 0x61),
    (0x1EA5, 0x61),
    (0x1EA7, 0x61),
    (0x1EA9, 0x61),
    (0x1EAB, 0x61),
    (0x1EAD, 0x61),
    (0x1EAF, 0x61),
    (0x1EB1, 0x61),
    (0x1EB3, 0x61),
    (0x1EB5, 0x61),
    (0x1EB7, 0x61),
    (0x1EB9, 0x65),
    (0x1EBB, 0x65),
    (0x1EBD, 0x65),
    (0x1EBF, 0x65),
    (0x1EC1, 0x65),
    (0x1EC3, 0x65),
    (0x1EC5, 0x65),
    (0x1EC7, 0x65),
    (0x1EC9, 0x69),
    (0x1ECB, 0x69),
    (0x1ECD, 0x6F),
    (0x1ECF, 0x6F),
    (0x1ED1, 0x6F),
    (0x1ED3, 0x6F),
    (0x1ED5, 0x6F),
    (0x1ED7, 0x6F),
    (0x1ED9, 0x6F),
    (0x1EDB, 0x6F),
    (0x1EDD, 0x6F),
    (0x1EDF, 0x6F),
    (0x1EE1, 0x6F),
    (0x1EE3, 0x6F),
    (0x1EE5, 0x75),
    (0x1EE7, 0x75),
    (0x1EE9, 0x75),
    (0x1EEB, 0x75),
    (0x1EED, 0x75),
    (0x1EEF, 0x75),
    (0x1EF1, 0x75),
    (0x1EF3, 0x79),
    (0x1EF5, 0x79),
    (0x1EF7, 0x79),
    (0x1EF9, 0x79),
];

/// The letter a character is compared as: lower case, accents left off (the search index
/// does the same, so a word that the search found is marked even if it is spelt with accents).
fn fold(c: char) -> char {
    let c = lower(c);
    if (c as u32) < 0xC0 {
        return c;
    }
    match PLAIN.binary_search_by_key(&(c as u32), |p| p.0) {
        Ok(i) => char::from_u32(PLAIN[i].1).unwrap_or(c),
        Err(_) => c,
    }
}

/// Hiragana, katakana and Han: written without spaces between words.
fn is_unspaced(c: char) -> bool {
    matches!(c as u32,
        0x3040..=0x30FF | 0x31F0..=0x31FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF
        | 0xF900..=0xFAFF | 0xFF66..=0xFF9F | 0x20000..=0x2FA1F)
}

/// Accent marks on their own (U+0300..=U+036F) are skipped when comparing.
fn is_mark(c: char) -> bool {
    matches!(c as u32, 0x300..=0x36F)
}

impl Marks {
    pub fn none() -> Self {
        Self::default()
    }

    pub fn new<S: AsRef<str>>(
        words: impl IntoIterator<Item = S>,
        mode: Mode,
        current: Option<usize>,
    ) -> Self {
        let needles = words
            .into_iter()
            .map(|w| {
                w.as_ref()
                    .chars()
                    .filter(|c| !is_mark(*c))
                    .map(fold)
                    .collect::<Vec<char>>()
            })
            .filter(|n| !n.is_empty() && n.iter().any(|c| !c.is_whitespace()))
            .collect();
        Self {
            needles,
            mode,
            current,
            seen: Cell::new(0),
            blocks: Cell::new(0),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.needles.is_empty()
    }

    /// The place (a number counted from 0) that is drawn in the stronger colour.
    pub fn current(&self) -> Option<usize> {
        self.current
    }

    /// How many marked places were drawn so far.
    pub fn seen(&self) -> usize {
        self.seen.get()
    }

    /// The number of the next top-level block to be drawn.
    pub(super) fn next_block(&self) -> usize {
        let n = self.blocks.get();
        self.blocks.set(n + 1);
        n
    }

    /// How many top-level blocks were drawn so far.
    pub fn blocks_seen(&self) -> usize {
        self.blocks.get()
    }

    /// Takes `n` numbers for the places of one piece of text; returns the first.
    pub(super) fn claim(&self, n: usize) -> usize {
        let first = self.seen.get();
        self.seen.set(first + n);
        first
    }

    /// Where the needles are in `text` (byte ranges, in order, not overlapping). Upper and
    /// lower case, and accents, are not told apart ("cafe" finds "Café").
    pub fn ranges(&self, text: &str) -> Vec<Range<usize>> {
        if self.needles.is_empty() || text.is_empty() {
            return Vec::new();
        }
        let chars: Vec<(usize, char)> = text
            .char_indices()
            .filter(|(_, c)| !is_mark(*c))
            .map(|(i, c)| (i, fold(c)))
            .collect();
        let byte_at = |k: usize| chars.get(k).map_or(text.len(), |(i, _)| *i);
        let mut found: Vec<Range<usize>> = Vec::new();
        for needle in &self.needles {
            let n = needle.len();
            if n > chars.len() {
                continue;
            }
            let mut i = 0;
            while i + n <= chars.len() {
                let same = chars[i..i + n].iter().map(|(_, c)| c).eq(needle.iter());
                if !same {
                    i += 1;
                    continue;
                }
                // Chinese and Japanese have no spaces: there every character begins a "word".
                if self.mode == Mode::WordStart
                    && i > 0
                    && chars[i - 1].1.is_alphanumeric()
                    && !is_unspaced(chars[i - 1].1)
                    && !is_unspaced(chars[i].1)
                {
                    i += 1;
                    continue;
                }
                let mut end = i + n;
                if self.mode == Mode::WordStart {
                    while end < chars.len()
                        && chars[end].1.is_alphanumeric()
                        && !is_unspaced(chars[end].1)
                        && !is_unspaced(chars[end - 1].1)
                    {
                        end += 1;
                    }
                }
                found.push(byte_at(i)..byte_at(end));
                i = end;
            }
        }
        found.sort_by_key(|r| (r.start, r.end));
        let mut merged: Vec<Range<usize>> = Vec::new();
        for r in found {
            match merged.last_mut() {
                Some(last) if r.start <= last.end => last.end = last.end.max(r.end),
                _ => merged.push(r),
            }
        }
        merged
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cut<'a>(text: &'a str, m: &Marks) -> Vec<&'a str> {
        m.ranges(text).into_iter().map(|r| &text[r]).collect()
    }

    #[test]
    fn find_marks_anywhere_and_ignores_case() {
        let m = Marks::new(["ina"], Mode::Contains, None);
        assert_eq!(cut("Final INAUGURAL ina", &m), ["ina", "INA", "ina"]);
    }

    #[test]
    fn a_search_marks_whole_words_that_begin_with_the_word() {
        let m = Marks::new(["rep"], Mode::WordStart, None);
        assert_eq!(
            cut("Report, prep, reporting; REPLY", &m),
            ["Report", "reporting", "REPLY"]
        );
    }

    #[test]
    fn works_with_other_scripts_and_never_cuts_a_letter() {
        let m = Marks::new(["привет", "日本"], Mode::Contains, None);
        assert_eq!(cut("Ну, ПРИВЕТ! 日本語 text", &m), ["ПРИВЕТ", "日本"]);
        // A letter that grows when lowered (İ) keeps the byte positions right.
        let m = Marks::new(["x"], Mode::Contains, None);
        assert_eq!(cut("İİ x İ", &m), ["x"]);
    }

    #[test]
    fn accents_are_not_told_apart_in_either_direction() {
        let m = Marks::new(["cafe", "ÉCOLE"], Mode::Contains, None);
        assert_eq!(cut("Un Café, une école", &m), ["Café", "école"]);
        let m = Marks::new(["café"], Mode::WordStart, None);
        assert_eq!(cut("CAFE cafés", &m), ["CAFE", "cafés"]);
        // A letter followed by a loose accent mark (e + U+0301) is one letter.
        let m = Marks::new(["cafe"], Mode::Contains, None);
        assert_eq!(cut("cafe\u{301} x", &m), ["cafe\u{301}"]);
        // Greek, Cyrillic and Vietnamese too; other letters are untouched.
        let m = Marks::new(["ελλαδα", "еж", "viet"], Mode::Contains, None);
        assert_eq!(cut("Ελλάδα ёж Việt", &m), ["Ελλάδα", "ёж", "Việt"]);
        let m = Marks::new(["o"], Mode::Contains, None);
        assert!(m.ranges("ø").is_empty());
    }

    #[test]
    fn a_search_marks_a_word_inside_a_sentence_without_spaces() {
        let m = Marks::new(["本語"], Mode::WordStart, None);
        assert_eq!(
            cut("私は日本語を話す。Japanese 日本語", &m),
            ["本語", "本語"]
        );
        // Latin words still run to their end, and stop where the other script begins.
        let m = Marks::new(["rep"], Mode::WordStart, None);
        assert_eq!(cut("report日本 prep", &m), ["report"]);
    }

    #[test]
    fn overlapping_words_are_joined_and_blanks_are_ignored() {
        let m = Marks::new(["abc", "bcd", "  ", ""], Mode::Contains, None);
        assert_eq!(cut("abcd", &m), ["abcd"]);
        assert!(Marks::new(["  "], Mode::Contains, None).is_empty());
    }

    #[test]
    fn places_are_numbered_in_the_order_they_are_claimed() {
        let m = Marks::new(["a"], Mode::Contains, Some(1));
        assert_eq!(m.claim(2), 0);
        assert_eq!(m.claim(1), 2);
        assert_eq!(m.seen(), 3);
    }
}
