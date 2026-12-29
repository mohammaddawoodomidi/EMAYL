// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 MDO and Claude. See the LICENSE and NOTICE files.
//! Windows: plays a finished sound held in memory with the system's own sound player. This is the
//! only file of the crate with `unsafe` code.

#![allow(unsafe_code)]

use windows::Win32::Foundation::HMODULE;
use windows::Win32::Media::Audio::{PlaySoundW, SND_MEMORY, SND_NODEFAULT};
use windows::core::PCWSTR;

/// Plays `wav` (a complete WAV file) and returns when it has finished. `Err` if the system could
/// not play it (no sound device, or the device is in use in exclusive mode).
pub fn play_blocking(wav: &[u8]) -> Result<(), crate::PlayError> {
    // SAFETY: `wav` is a valid, complete WAV file that stays alive and unchanged for the whole
    // call. Without `SND_ASYNC` the call returns only after playing, so the system never reads
    // the buffer after it is gone. With `SND_MEMORY` the first argument is the address of the
    // sound data rather than a file name, which is why the pointer is cast.
    let ok = unsafe {
        PlaySoundW(
            PCWSTR(wav.as_ptr().cast()),
            HMODULE::default(),
            SND_MEMORY | SND_NODEFAULT,
        )
    };
    if ok.as_bool() {
        Ok(())
    } else {
        Err(crate::PlayError::NoDevice)
    }
}
