// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 MDO and Claude. See the LICENSE and NOTICE files.
//! Settings made for the whole program as the first thing at start-up.
//!
//! Linux: the program is marked "not dumpable". Other programs of the same user can then not
//! attach to it with a debugger or read its memory through `/proc`, and a crash leaves no core
//! file with the passcode or mail in it. The limit on core files is set to zero as well, so a
//! crash handler that ignores the first setting still finds nothing to write.
//!
//! This is no defence against a program that already has full control of the account or the
//! computer; it closes the cheap ways of reading memory from outside.
//!
//! Windows has no equivalent that could be made and checked here; nothing is done there.

/// Applies what the system offers. A refusal is ignored: the program works without it.
pub fn apply() {
    #[cfg(target_os = "linux")]
    {
        use rustix::process::{
            DumpableBehavior, Resource, Rlimit, set_dumpable_behavior, setrlimit,
        };
        let _ = set_dumpable_behavior(DumpableBehavior::NotDumpable);
        let zero = Rlimit {
            current: Some(0),
            maximum: Some(0),
        };
        let _ = setrlimit(Resource::Core, zero);
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    #[test]
    fn the_program_is_not_dumpable_and_makes_no_core_files() {
        super::apply();
        assert_eq!(
            rustix::process::dumpable_behavior(),
            Ok(rustix::process::DumpableBehavior::NotDumpable)
        );
        let limit = rustix::process::getrlimit(rustix::process::Resource::Core);
        assert_eq!(limit.current, Some(0));
        assert_eq!(limit.maximum, Some(0));
    }
}
