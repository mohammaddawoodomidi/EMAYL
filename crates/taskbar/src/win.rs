// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 MDO and Claude. See the LICENSE and NOTICE files.
//! The calls into the Windows shell. This is the only file of the program with `unsafe` code.
//!
//! Each call is a plain request to the system with values made here: a window handle given by the
//! window toolkit, and icon pictures built from our own pixels by [`crate::icon_bits`].

#![allow(unsafe_code)]

use std::cell::{Cell, RefCell};

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::Win32::UI::Shell::{ITaskbarList3, TaskbarList};
use windows::Win32::UI::WindowsAndMessaging::{CreateIcon, DestroyIcon, HICON};
use windows::core::PCWSTR;

thread_local! {
    /// The taskbar object. It belongs to the window's thread, so it is kept per thread.
    static LIST: RefCell<Option<ITaskbarList3>> = const { RefCell::new(None) };
    static COM_STARTED: Cell<bool> = const { Cell::new(false) };
}

/// An icon handle that is given back to Windows when it is no longer needed.
struct OwnedIcon(HICON);

impl Drop for OwnedIcon {
    fn drop(&mut self) {
        // The taskbar keeps its own copy of the picture, so ours can go at once.
        let _ = unsafe { DestroyIcon(self.0) };
    }
}

/// The taskbar object, created on first use. `None` if Windows does not give one.
fn taskbar_list() -> Option<ITaskbarList3> {
    LIST.with(|slot| {
        let mut slot = slot.borrow_mut();
        if slot.is_none() {
            COM_STARTED.with(|started| {
                if !started.get() {
                    started.set(true);
                    // The window toolkit has normally done this already; asking again is
                    // harmless, and a "different mode" answer does not matter for our use.
                    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
                }
            });
            let list: ITaskbarList3 =
                unsafe { CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER) }.ok()?;
            unsafe { list.HrInit() }.ok()?;
            *slot = Some(list);
        }
        slot.clone()
    })
}

fn forget_taskbar_list() {
    LIST.with(|slot| *slot.borrow_mut() = None);
}

fn make_icon(rgba: &[u8], side: u32) -> Option<OwnedIcon> {
    let bits = crate::icon_bits(rgba, side)?;
    let size = i32::try_from(side).ok()?;
    let icon = unsafe {
        CreateIcon(
            None,
            size,
            size,
            1,
            32,
            bits.mask.as_ptr(),
            bits.colour.as_ptr(),
        )
    }
    .ok()?;
    Some(OwnedIcon(icon))
}

pub fn set_overlay(hwnd: isize, icon: Option<(&[u8], u32)>, description: &str) -> bool {
    if hwnd == 0 {
        return false;
    }
    let Some(list) = taskbar_list() else {
        return false;
    };
    let hwnd = HWND(hwnd as *mut core::ffi::c_void);
    let done = match icon {
        Some((rgba, side)) => {
            let Some(icon) = make_icon(rgba, side) else {
                return false;
            };
            let text: Vec<u16> = description.encode_utf16().chain(Some(0)).collect();
            unsafe { list.SetOverlayIcon(hwnd, icon.0, PCWSTR(text.as_ptr())) }.is_ok()
        }
        None => unsafe { list.SetOverlayIcon(hwnd, HICON::default(), PCWSTR::null()) }.is_ok(),
    };
    if !done {
        // The taskbar may have restarted; make a new object next time.
        forget_taskbar_list();
    }
    done
}
