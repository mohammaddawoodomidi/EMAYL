// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 MDO and Claude. See the LICENSE and NOTICE files.
//! The unread-mail badge on the program's button in the Windows taskbar.
//!
//! Windows has a feature made for this, the taskbar "overlay icon": a small picture that sits on
//! the corner of the program's button. Drawing the badge into the window's own icon does not work
//! there, because the taskbar button does not use that icon. The feature needs a few calls into
//! the Windows shell, which cannot be made without `unsafe` code. They are kept here, in one file
//! (`win.rs`), so that every other crate of the program can go on forbidding `unsafe` code.
//!
//! Nothing here reads mail, touches the network or the disk. The only inputs are a window
//! handle, a small picture and a short text such as "3 unread messages".

#![deny(unsafe_code)]

/// The two pictures Windows wants for an icon, made from plain RGBA pixels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IconBits {
    /// Width and height in pixels (icons are square).
    pub side: u32,
    /// Colour plane: blue, green, red, alpha for every pixel, top row first.
    pub colour: Vec<u8>,
    /// Transparency mask: one bit per pixel, rows padded to 16 bits, the top bit of a byte
    /// is the left-most pixel; a set bit means "fully transparent here".
    pub mask: Vec<u8>,
}

/// The largest icon accepted; a badge is tiny, so anything bigger is a mistake.
pub const MAX_SIDE: u32 = 256;

/// Turns `side` x `side` RGBA pixels into the pictures Windows wants. `None` when the size is
/// not a sensible icon size or the pixel data does not match it.
pub fn icon_bits(rgba: &[u8], side: u32) -> Option<IconBits> {
    if side == 0 || side > MAX_SIDE {
        return None;
    }
    let n = usize::try_from(side).ok()?;
    if rgba.len() != n.checked_mul(n)?.checked_mul(4)? {
        return None;
    }
    let mut colour = Vec::with_capacity(rgba.len());
    for px in rgba.chunks_exact(4) {
        colour.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
    }
    let stride = n.div_ceil(16) * 2;
    let mut mask = vec![0u8; stride * n];
    for y in 0..n {
        for x in 0..n {
            if rgba[(y * n + x) * 4 + 3] == 0 {
                mask[y * stride + x / 8] |= 0x80 >> (x % 8);
            }
        }
    }
    Some(IconBits { side, colour, mask })
}

#[cfg(windows)]
mod win;

/// Shows `icon` (RGBA pixels and their side length) as the badge on the taskbar button of the
/// window with this handle, with `description` as its text for screen readers; `None` removes
/// the badge. Returns whether the taskbar accepted it. A refusal is normal for a moment after
/// the window opens (its button does not exist yet), so the caller tries again later.
///
/// Must be called on the thread that owns the window.
#[cfg(windows)]
pub fn set_overlay(hwnd: isize, icon: Option<(&[u8], u32)>, description: &str) -> bool {
    win::set_overlay(hwnd, icon, description)
}

/// Only Windows has a taskbar overlay; elsewhere this does nothing and says so.
#[cfg(not(windows))]
pub fn set_overlay(_hwnd: isize, _icon: Option<(&[u8], u32)>, _description: &str) -> bool {
    false
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn colours_are_swapped_to_the_order_windows_wants() {
        // One red pixel with some transparency, then three more.
        let rgba = [
            200, 10, 20, 128, //
            1, 2, 3, 255, //
            4, 5, 6, 255, //
            7, 8, 9, 255,
        ];
        let bits = icon_bits(&rgba, 2).unwrap();
        assert_eq!(&bits.colour[..4], &[20, 10, 200, 128]);
        assert_eq!(&bits.colour[4..8], &[3, 2, 1, 255]);
        assert_eq!(bits.colour.len(), 16);
    }

    #[test]
    fn the_transparency_mask_marks_only_fully_transparent_pixels() {
        // 3 x 1 would be too small an icon to matter, so use 2 x 2 and a 20 x 1 style check below.
        let rgba = [
            0, 0, 0, 0, //
            9, 9, 9, 1, //
            9, 9, 9, 255, //
            0, 0, 0, 0,
        ];
        let bits = icon_bits(&rgba, 2).unwrap();
        // Rows are padded to 2 bytes; the left-most pixel is the top bit.
        assert_eq!(bits.mask, vec![0b1000_0000, 0, 0b0100_0000, 0]);
    }

    #[test]
    fn mask_rows_are_padded_to_sixteen_bits() {
        let side = 20u32;
        let mut rgba = vec![255u8; (side * side * 4) as usize];
        // Make the last pixel of the first row transparent.
        let i = ((19) * 4) as usize + 3;
        rgba[i] = 0;
        let bits = icon_bits(&rgba, side).unwrap();
        // 20 pixels need 3 bytes' worth of bits, padded to 4.
        assert_eq!(bits.mask.len(), 4 * 20);
        assert_eq!(bits.mask[2], 0b0001_0000, "pixel 19 is bit 3 of byte 2");
        assert!(bits.mask[4..].iter().all(|b| *b == 0));
    }

    #[test]
    fn wrong_sizes_and_data_are_refused() {
        assert!(icon_bits(&[], 0).is_none());
        assert!(
            icon_bits(&[0; 16], 3).is_none(),
            "data does not fit the size"
        );
        assert!(
            icon_bits(&vec![0; 4 * 300 * 300], 300).is_none(),
            "too large"
        );
        assert!(icon_bits(&[0; 15], 2).is_none());
        assert!(icon_bits(&[0; 16], 2).is_some());
    }

    #[test]
    fn without_a_windows_taskbar_nothing_is_shown() {
        if cfg!(not(windows)) {
            assert!(!set_overlay(1, None, ""));
        }
    }
}
